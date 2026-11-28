//! `magicpic-cli update` as an agent runs it, from the installed program, against a release folder
//! made like the real one (an archive and SHA256SUMS): it installs and re-registers, refuses a
//! tampered archive, and refuses with unsaved documents in the app, changing nothing.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

fn exe(stem: &str) -> String {
    if cfg!(windows) { format!("{stem}.exe") } else { stem.to_string() }
}

/// `program args` with `home` as every home folder, nothing from the developer's environment.
fn run_at(program: &Path, home: &Path, args: &[&str], extra: &[(&str, &Path)]) -> (i32, Value, String) {
    let mut c = Command::new(program);
    c.args(args)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("APPDATA", home.join("AppData/Roaming"))
        .env("LOCALAPPDATA", home.join("AppData/Local"))
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("MAGICPIC_HOME", home.join(".magicpic"))
        .env("CARGO_HOME", home.join(".cargo"))
        .env("MAGICPIC_NO_NOTIFY", "1")
        .env("MAGICPIC_NO_UPDATE_CHECK", "1")
        // No Claude Desktop runs in these tests.
        .env("MAGICPIC_TEST_PROCESSES", home.join("procs.json"))
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("CODEX_HOME")
        .env_remove("MAGICPIC_CONTROL_PORT")
        .env_remove("MAGICPIC_RELEASE_SOURCE")
        .stdin(Stdio::null());
    for (k, v) in extra {
        c.env(k, v);
    }
    let o = c.output().unwrap();
    let stdout = String::from_utf8_lossy(&o.stdout).into_owned();
    (o.status.code().unwrap_or(-1), serde_json::from_str(stdout.trim()).unwrap_or(Value::Null), format!("{stdout}\n{}", String::from_utf8_lossy(&o.stderr)))
}

/// This machine's archive name, as the release names it.
fn archive_name() -> &'static str {
    if cfg!(windows) {
        "magicpic-windows-x86_64.zip"
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "magicpic-macos-aarch64.tar.gz"
    } else if cfg!(target_os = "macos") {
        "magicpic-macos-x86_64.tar.gz"
    } else {
        "magicpic-linux-x86_64.tar.gz"
    }
}

fn sha256(p: &Path) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(std::fs::read(p).unwrap()).iter().map(|b| format!("{b:02x}")).collect()
}

/// A release folder: this test build of magicpic-cli as both programs (the app is never started),
/// a CHANGELOG, packed like `packaging/install/package.sh` packs it, and SHA256SUMS.
fn release(dir: &Path) -> PathBuf {
    let stage = dir.join("stage");
    std::fs::create_dir_all(&stage).unwrap();
    for name in ["magicpic", "magicpic-cli"] {
        std::fs::copy(crate::binary(), stage.join(exe(name))).unwrap();
    }
    std::fs::write(stage.join("CHANGELOG.md"), "# Changelog\n\n## Unreleased\n\n## 0.0.1\n\n- the first\n").unwrap();
    let out = dir.join("release");
    std::fs::create_dir_all(&out).unwrap();
    let archive = out.join(archive_name());
    let tar = if cfg!(windows) { PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32").join("tar.exe") } else { PathBuf::from("tar") };
    let mut c = Command::new(tar);
    if cfg!(windows) {
        // bsdtar picks the zip format from the name.
        c.arg("-a").arg("-cf");
    } else {
        c.arg("-czf");
    }
    let ok = c.arg(&archive).arg("-C").arg(&stage).args([exe("magicpic"), exe("magicpic-cli"), "CHANGELOG.md".into()]).status().unwrap().success();
    assert!(ok, "packing the test release");
    std::fs::write(out.join("SHA256SUMS"), format!("{}  {}\n", sha256(&archive), archive_name())).unwrap();
    out
}

/// An install as `install.ps1` / `install.sh` leave it: both programs in ~/.magicpic/bin, set up.
fn installed(home: &Path, port: u16) -> PathBuf {
    std::fs::write(home.join("procs.json"), "[]").unwrap();
    let bin = home.join(".magicpic").join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    for name in ["magicpic", "magicpic-cli"] {
        std::fs::copy(crate::binary(), bin.join(exe(name))).unwrap();
    }
    let cli = bin.join(exe("magicpic-cli"));
    let photos = home.join("Photos");
    let (code, _, err) = run_at(&cli, home, &["setup", "--photos", photos.to_str().unwrap(), "--port", &port.to_string()], &[]);
    assert_eq!(code, 0, "{err}");
    cli
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// C1: one command updates the install and registers the clients again.
#[test]
fn update_installs_from_a_release_and_registers_the_clients_again() {
    let home = tempfile::tempdir().unwrap();
    let h = home.path();
    let cli = installed(h, free_port());
    let (code, _, err) = run_at(&cli, h, &["mcp", "register", "--client", "claude-code"], &[]);
    assert_eq!(code, 0, "{err}");
    let config_before = std::fs::read_to_string(h.join(".magicpic/config.json")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let rel = release(dir.path());

    // Not newer: nothing to do, nothing changed.
    let (code, v, err) = run_at(&cli, h, &["update", "--from", rel.to_str().unwrap()], &[]);
    assert_eq!((code, &v["status"], &v["changed"]), (0, &json!("up-to-date"), &json!(false)), "{err}");

    let (code, v, err) = run_at(&cli, h, &["update", "--from", rel.to_str().unwrap(), "--force"], &[]);
    assert_eq!(code, 0, "{err}");
    assert_eq!((&v["ok"], &v["status"]), (&json!(true), &json!("updated")), "{v}");
    assert_eq!(v["from"], env!("CARGO_PKG_VERSION"), "{v}");
    assert_eq!(v["to"], env!("CARGO_PKG_VERSION"), "{v}");
    assert!(v["changes"].is_array(), "{v}");
    let registered = v["registered"].as_array().unwrap();
    assert_eq!(registered.len(), 1, "{v}");
    assert_eq!((&registered[0]["client"], &registered[0]["ok"]), (&json!("claude-code"), &json!(true)), "{v}");
    assert!(v["doctor"].get("ok").is_some(), "the new doctor ran: {v}");
    assert!(err.is_ascii(), "{err}");
    // Settings stay as they were, and the work folder is gone.
    assert_eq!(std::fs::read_to_string(h.join(".magicpic/config.json")).unwrap(), config_before);
    let left: Vec<String> = std::fs::read_dir(h.join(".magicpic")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert!(!left.iter().any(|n| n.starts_with("update-")), "{left:?}");

    // A tampered archive is refused before anything changes.
    let before = std::fs::read(&cli).unwrap();
    let mut f = std::fs::OpenOptions::new().append(true).open(rel.join(archive_name())).unwrap();
    f.write_all(b"x").unwrap();
    drop(f);
    let (code, v, err) = run_at(&cli, h, &["update", "--from", rel.to_str().unwrap(), "--force"], &[]);
    assert_ne!(code, 0, "{err}");
    assert_eq!((&v["ok"], &v["changed"]), (&json!(false), &json!(false)), "{v}");
    assert!(v["error"].as_str().unwrap().contains("checksum mismatch"), "{v}");
    assert_eq!(std::fs::read(&cli).unwrap(), before, "the installed CLI is untouched");
    // No release at all: the error says how to build from source.
    let empty = dir.path().join("none");
    std::fs::create_dir_all(&empty).unwrap();
    let (code, v, _) = run_at(&cli, h, &["update", "--from", empty.to_str().unwrap()], &[]);
    assert_ne!(code, 0);
    assert_eq!(v["notFound"], true, "{v}");
    assert!(v["error"].as_str().unwrap().contains("agent-setup-source.md"), "{v}");
}

/// C1 + B9: with a document unsaved in the app, `update` refuses and changes nothing. The app here
/// is a stand-in that speaks the control channel and reports one dirty document.
#[test]
fn update_refuses_while_the_app_has_unsaved_changes() {
    let home = tempfile::tempdir().unwrap();
    let h = home.path();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let cli = installed(h, port);
    let config: Value = serde_json::from_str(&std::fs::read_to_string(h.join(".magicpic/config.json")).unwrap()).unwrap();
    let token = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let token_file = PathBuf::from(config["tokenFile"].as_str().unwrap());
    std::fs::write(&token_file, token).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&token_file, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let quit_asked = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let asked = quit_asked.clone();
    std::thread::spawn(move || {
        use magicpic_automation::security::{AuthStep, ServerHandshake};
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut writer = stream;
            let mut handshake = ServerHandshake::new();
            let mut authed = false;
            let mut line = String::new();
            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                if !authed {
                    let (reply, step) = handshake.reply(&line, token);
                    let _ = writeln!(writer, "{reply}");
                    match step {
                        AuthStep::Authenticated => authed = true,
                        AuthStep::Challenged => {}
                        AuthStep::Rejected => break,
                    }
                    continue;
                }
                let req: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
                if req["method"] == "app.quit" {
                    asked.store(true, std::sync::atomic::Ordering::SeqCst);
                }
                let result = json!({"active": 0, "documents": [{"index": 0, "id": 1, "name": "anh2.jpg", "dirty": true}]});
                let _ = writeln!(writer, "{}", json!({"id": req["id"], "ok": true, "result": result}));
            }
        }
    });
    let before = std::fs::read(&cli).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let rel = release(dir.path());
    let (code, v, err) = run_at(&cli, h, &["update", "--from", rel.to_str().unwrap(), "--force"], &[]);
    assert_ne!(code, 0, "{err}");
    assert_eq!((&v["ok"], &v["changed"]), (&json!(false), &json!(false)), "{v}");
    assert_eq!(v["unsaved"], json!(["anh2.jpg"]), "{v}");
    assert!(v["error"].as_str().unwrap().contains("nothing was changed"), "{v}");
    assert!(!quit_asked.load(std::sync::atomic::Ordering::SeqCst), "the app was not asked to quit");
    assert_eq!(std::fs::read(&cli).unwrap(), before);
}

/// C1: doctor says when a newer release exists, and looks at most once a day.
#[test]
fn doctor_reports_a_newer_release_and_caches_the_check() {
    let home = tempfile::tempdir().unwrap();
    let h = home.path();
    let cli = installed(h, free_port());
    let mirror = tempfile::tempdir().unwrap();
    std::fs::write(mirror.path().join("latest"), "v99.0.0\n").unwrap();
    let doctor = |extra: &[&str]| {
        let mut args = vec!["doctor", "--timeout", "30"];
        args.extend_from_slice(extra);
        let mut c = Command::new(&cli);
        c.args(&args)
            .env("HOME", h)
            .env("USERPROFILE", h)
            .env("APPDATA", h.join("AppData/Roaming"))
            .env("LOCALAPPDATA", h.join("AppData/Local"))
            .env("XDG_CONFIG_HOME", h.join(".config"))
            .env("MAGICPIC_HOME", h.join(".magicpic"))
            .env("MAGICPIC_TEST_PROCESSES", h.join("procs.json"))
            .env("MAGICPIC_RELEASE_SOURCE", mirror.path())
            .env_remove("MAGICPIC_NO_UPDATE_CHECK")
            .stdin(Stdio::null());
        let o = c.output().unwrap();
        serde_json::from_slice::<Value>(&o.stdout).unwrap_or(Value::Null)
    };
    let v = doctor(&[]);
    assert_eq!(v["updateAvailable"], "v99.0.0", "{v}");
    assert_eq!(v["updateCheck"]["cached"], false, "{v}");
    // Within a day the cached answer is used.
    std::fs::write(mirror.path().join("latest"), "v100.0.0\n").unwrap();
    let v = doctor(&[]);
    assert_eq!((&v["updateAvailable"], &v["updateCheck"]["cached"]), (&json!("v99.0.0"), &json!(true)), "{v}");
    // Turned off.
    let v = doctor(&["--no-update-check"]);
    assert_eq!((&v["updateAvailable"], &v["updateCheck"]["enabled"]), (&Value::Null, &json!(false)), "{v}");
}
