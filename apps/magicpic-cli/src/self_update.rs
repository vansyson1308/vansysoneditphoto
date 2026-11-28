//! `magicpic-cli update [--version vX]`: update this install from a release in one command.
//!
//! 1. Find the release (the latest, or `--version`), download this machine's archive and
//!    `SHA256SUMS` into `~/.magicpic/update-<pid>`, check the checksum and unpack it.
//! 2. Install both programs as `install --from` does: ask the app to quit (refusing, with nothing
//!    changed, while a document has unsaved changes), copy in beside, and swap, renaming a running
//!    program aside on Windows. `config.json`, the photo folder and the token are not touched.
//! 3. Register again, with the new program, every client that had the servers (Claude Desktop with
//!    `--restart`, which returns at once and finishes once the person quits it).
//! 4. Run the new program's `doctor`, and print one JSON summary: `from`, `to`, the `changes`
//!    (CHANGELOG entries between the two versions), what was registered, and doctor's verdict.
//!
//! It succeeds, or refuses before the swap with nothing changed: a download, checksum or unpack
//! failure and unsaved documents all stop it before any file in `bin` is touched, and the swap
//! itself undoes what it did when one rename fails.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::{Value, json};

use crate::args::{Client, UpdateArgs};
use crate::output::print_json_ascii;
use crate::release::{self, FetchError, Source};
use crate::setup::{Config, absolute, exe_name, magicpic_home};
use crate::update::{Stop, place, remove_old_copies, stop_app};
use crate::{CliError, Result};

/// How long the new `doctor` may take before the summary goes without it.
const DOCTOR_TIMEOUT: Duration = Duration::from_secs(90);

/// The clients that have at least one MagicPic server registered now.
fn registered_clients() -> Vec<Client> {
    [Client::ClaudeDesktop, Client::ClaudeCode, Client::Codex]
        .into_iter()
        .filter(|c| {
            crate::register::client_status(*c, None)["files"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|f| crate::register::SERVERS.iter().any(|n| f["servers"][n]["registered"] == true))
        })
        .collect()
}

/// Run `program args`, capturing its output, and read its stdout as JSON (null when it is not).
fn run_json(program: &Path, args: &[&str], limit: Duration) -> (Option<i32>, Value, String) {
    let child = Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    let child = match child {
        Ok(c) => c,
        Err(e) => return (None, Value::Null, format!("could not run {}: {e}", program.display())),
    };
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    match rx.recv_timeout(limit) {
        Ok(Ok(o)) => {
            let text = String::from_utf8_lossy(&o.stdout).to_string();
            (o.status.code(), serde_json::from_str(text.trim()).unwrap_or(Value::Null), String::from_utf8_lossy(&o.stderr).trim().to_string())
        }
        Ok(Err(e)) => (None, Value::Null, e.to_string()),
        Err(_) => (None, Value::Null, format!("{} {} did not finish within {}s", program.display(), args.join(" "), limit.as_secs())),
    }
}

/// The version a program reports (`magicpic-cli --version`).
fn version_of_program(p: &Path) -> Option<String> {
    let o = Command::new(p).arg("--version").stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    let v = release::version_of(&String::from_utf8_lossy(&o.stdout))?;
    Some(format!("{}.{}.{}", v[0], v[1], v[2]))
}

/// Where the release comes from.
fn source(a: &UpdateArgs) -> Source {
    match &a.from {
        Some(dir) => Source::Dir(absolute(dir)),
        None => Source::GitHub { repo: release::REPO.into(), tag: a.version.clone() },
    }
}

/// Refuse with `{ok: false, error, ...extra}` on stdout, nothing changed.
fn refuse(out: &mut dyn Write, message: String, extra: Value) -> Result {
    let mut v = json!({"ok": false, "changed": false, "error": message});
    if let (Value::Object(m), Value::Object(e)) = (&mut v, extra) {
        m.extend(e);
    }
    print_json_ascii(out, &v)?;
    Err(CliError::Other(message))
}

/// `magicpic-cli update`.
pub(crate) fn update(a: &UpdateArgs, out: &mut dyn Write) -> Result {
    let from_version = magicpic_engine::build_info::VERSION.to_string();
    let Some(archive) = release::archive_name() else {
        return refuse(
            out,
            format!("no prebuilt MagicPic for {} {}: build from source (docs/agent-setup-source.md)", std::env::consts::OS, std::env::consts::ARCH),
            json!({"from": from_version}),
        );
    };
    let src = source(a);
    // The version asked for, when it is known before downloading: compare first, skip the work.
    let wanted = match (&src, &a.version) {
        (Source::Dir(_), _) => None,
        (_, Some(v)) => Some(v.clone()),
        (Source::GitHub { repo, .. }, None) => match release::latest_tag(repo) {
            Ok(t) => Some(t),
            Err(e) => return refuse(out, e.to_string(), json!({"from": from_version, "notFound": matches!(e, FetchError::NotFound(_))})),
        },
    };
    if let Some(w) = &wanted
        && !a.force
        && release::compare(w, &from_version) != std::cmp::Ordering::Greater
    {
        return print_json_ascii(out, &json!({"ok": true, "changed": false, "status": "up-to-date", "from": from_version, "to": w, "changes": []}));
    }
    // Pin the tag, so both files come from the same release.
    let src = match (src, &wanted) {
        (Source::GitHub { repo, tag: None }, Some(t)) => Source::GitHub { repo, tag: Some(t.clone()) },
        (s, _) => s,
    };

    let home = absolute(&magicpic_home()?);
    let bin = home.join("bin");
    let work = home.join(format!("update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(work.join("x")).map_err(|e| CliError::Other(format!("{}: {e}", work.display())))?;
    let result = download_and_install(a, out, &home, &bin, &work, archive, &src, &from_version);
    let _ = std::fs::remove_dir_all(&work);
    result
}

#[allow(clippy::too_many_arguments)]
fn download_and_install(a: &UpdateArgs, out: &mut dyn Write, home: &Path, bin: &Path, work: &Path, archive: &str, src: &Source, from_version: &str) -> Result {
    let base = json!({"from": from_version});
    let sums = work.join("SHA256SUMS");
    let zip = work.join(archive);
    for (name, dest) in [("SHA256SUMS", &sums), (archive, &zip)] {
        if let Err(e) = release::fetch(src, name, dest) {
            let mut extra = base.clone();
            extra["notFound"] = json!(matches!(e, FetchError::NotFound(_)));
            return refuse(out, format!("{e}. Nothing was changed"), extra);
        }
    }
    let text = std::fs::read_to_string(&sums).unwrap_or_default();
    let Some(expected) = release::expected_sum(&text, archive) else {
        return refuse(out, format!("SHA256SUMS has no line for {archive}: nothing was changed"), base);
    };
    let actual = release::sha256_file(&zip)?;
    if actual != expected {
        return refuse(out, format!("checksum mismatch for {archive} (expected {expected}, got {actual}): nothing was changed"), base);
    }
    let unpacked = work.join("x");
    if let Err(e) = release::unpack(&zip, &unpacked) {
        return refuse(out, format!("{e}. Nothing was changed"), base);
    }
    let names = [exe_name("magicpic"), exe_name("magicpic-cli")];
    if let Some(missing) = names.iter().find(|n| !unpacked.join(n).is_file()) {
        return refuse(out, format!("{archive} has no {missing}: nothing was changed"), base);
    }
    let new_cli = unpacked.join(exe_name("magicpic-cli"));
    let to_version = version_of_program(&new_cli).unwrap_or_else(|| "unknown".into());
    if !a.force && release::compare(&to_version, from_version) != std::cmp::Ordering::Greater {
        return print_json_ascii(out, &json!({"ok": true, "changed": false, "status": "up-to-date", "from": from_version, "to": to_version, "changes": []}));
    }

    // Which clients to register again, read before anything changes.
    let clients = if a.no_register { Vec::new() } else { registered_clients() };

    std::fs::create_dir_all(bin).map_err(|e| CliError::Other(format!("{}: {e}", bin.display())))?;
    let (_, still_old) = remove_old_copies(bin);
    let config = Config::load_or_default(home)?;
    let stop = if a.keep_app_running { None } else { Some(stop_app(&config, Duration::from_secs(20))) };
    if let Some(Stop::Unsaved(docs)) = &stop {
        let mut extra = base.clone();
        extra["unsaved"] = json!(docs);
        extra["to"] = json!(to_version);
        return refuse(
            out,
            format!(
                "MagicPic has unsaved changes in {}: nothing was changed. Save or close them in MagicPic, then run `magicpic-cli update` again",
                docs.join(", ")
            ),
            extra,
        );
    }
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let placed = place(&unpacked, bin, &names, cfg!(windows), &stamp)?;
    for f in ["LICENSE-MIT", "LICENSE-APACHE", "NOTICE"] {
        if unpacked.join(f).is_file() {
            let _ = std::fs::copy(unpacked.join(f), home.join(f));
        }
    }
    let changelog = std::fs::read_to_string(unpacked.join("CHANGELOG.md")).unwrap_or_default();
    let changes = release::changes_between(&changelog, from_version, &to_version);

    // Register again with the new program, so its paths and arguments are the current ones.
    let cli = bin.join(exe_name("magicpic-cli"));
    let mut registered = Vec::new();
    for c in &clients {
        let mut args = vec!["mcp", "register", "--client", c.name()];
        if *c == Client::ClaudeDesktop {
            args.push("--restart");
        }
        let (code, reply, err) = run_json(&cli, &args, Duration::from_secs(60));
        registered.push(json!({"client": c.name(), "ok": code == Some(0), "status": reply.get("status"), "reply": reply, "error": (!err.is_empty() && code != Some(0)).then_some(err)}));
    }
    let doctor_args = ["doctor", "--timeout", "20"];
    let (_, doctor, doctor_err) = run_json(&cli, &doctor_args, DOCTOR_TIMEOUT);
    let doctor = if doctor.is_null() {
        json!({"ok": false, "error": if doctor_err.is_empty() { "doctor printed no JSON".to_string() } else { doctor_err }})
    } else {
        json!({"ok": doctor.get("ok"), "problems": doctor.get("problems")})
    };
    let in_use: Vec<&PathBuf> = placed.iter().filter_map(|p| p.old.as_ref()).chain(still_old.iter()).collect();
    let desktop_waiting = registered.iter().any(|r| r["client"] == "claude-desktop" && r["status"] == "waiting");
    let mut next = Vec::new();
    if desktop_waiting {
        next.push(json!(
            "Tell the person: quit Claude Desktop from the tray icon now (not just close the window). It reopens by itself in a few seconds. If it has not reopened within a minute, open it yourself and write 'continue'. Then run `magicpic-cli doctor`."
        ));
    } else if !in_use.is_empty() {
        next.push(json!("Restart the agent client so it loads the new MagicPic servers, then run `magicpic-cli doctor`."));
    }
    print_json_ascii(
        out,
        &json!({
            "ok": true,
            "changed": true,
            "status": "updated",
            "from": from_version,
            "to": to_version,
            "changes": changes,
            "installed": placed.iter().map(|p| &p.path).collect::<Vec<_>>(),
            "appStopped": stop == Some(Stop::Stopped),
            // The app listened but could not be asked to quit: it keeps the old version until it
            // restarts (nothing of it is lost).
            "appNote": match &stop {
                Some(Stop::Failed(e)) => json!(format!("could not ask the app to quit ({e}); it keeps the old version until it restarts")),
                _ => Value::Null,
            },
            "oldCopiesInUse": in_use,
            "registered": registered,
            "doctor": doctor,
            "next": next,
        }),
    )
}
