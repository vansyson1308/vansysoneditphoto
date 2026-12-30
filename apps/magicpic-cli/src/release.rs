//! MagicPic releases: which archive fits this machine, downloading and verifying it, the newest
//! version (for `update` and doctor's `updateAvailable`), and the CHANGELOG entries between two
//! versions.
//!
//! Downloads go through `curl` (Windows' own `System32\curl.exe` there, as `install.ps1` does)
//! and unpacking through `tar` (Windows' `tar.exe` reads zip archives too), so no TLS stack or
//! archive code is built into `magicpic-cli`. The archive's SHA-256 is checked against the
//! release's `SHA256SUMS` before anything is unpacked.
//!
//! `MAGICPIC_RELEASE_SOURCE` points at a folder that stands in for the GitHub releases (tests, an
//! offline mirror): `<folder>/latest` holds the newest tag, `<folder>/<tag>/` that release's files.

use std::cmp::Ordering;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::{CliError, Result};

/// The GitHub repository releases come from.
pub(crate) const REPO: &str = "vansyson1308/vansysoneditphoto";

/// The release archive for this machine, as `agent-binaries.yml` names it. Windows on ARM runs
/// the x64 build.
pub(crate) fn archive_name() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64" | "aarch64") => Some("magicpic-windows-x86_64.zip"),
        ("macos", "aarch64") => Some("magicpic-macos-aarch64.tar.gz"),
        ("macos", "x86_64") => Some("magicpic-macos-x86_64.tar.gz"),
        ("linux", "x86_64") => Some("magicpic-linux-x86_64.tar.gz"),
        _ => None,
    }
}

/// Where release files come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Source {
    /// GitHub releases of `repo`; `tag` None is the latest.
    GitHub { repo: String, tag: Option<String> },
    /// A folder holding one release's files (`--from`).
    Dir(PathBuf),
}

/// The stand-in for GitHub releases, if `MAGICPIC_RELEASE_SOURCE` names one.
pub(crate) fn mirror() -> Option<PathBuf> {
    std::env::var_os("MAGICPIC_RELEASE_SOURCE").filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Why a file could not be fetched.
#[derive(Debug)]
pub(crate) enum FetchError {
    /// HTTP 404, or missing from the folder: that release (or any release) does not exist.
    NotFound(String),
    Other(String),
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FetchError::NotFound(what) => write!(
                f,
                "no MagicPic release at {what} (HTTP 404): none is published yet, or not that version. Build from source instead: https://github.com/{REPO}/blob/main/docs/agent-setup-source.md"
            ),
            FetchError::Other(e) => f.write_str(e),
        }
    }
}

/// The `curl` to use: Windows' own in System32 (not whatever PATH finds first), else `curl`.
fn curl() -> PathBuf {
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        let p = PathBuf::from(root).join("System32").join("curl.exe");
        if p.is_file() {
            return p;
        }
    }
    PathBuf::from("curl")
}

/// The `tar` to use: Windows' own (bsdtar, which reads zip; Git for Windows' GNU tar reads
/// `C:\...` as a remote host), else `tar`.
fn tar() -> PathBuf {
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        let p = PathBuf::from(root).join("System32").join("tar.exe");
        if p.is_file() {
            return p;
        }
    }
    PathBuf::from("tar")
}

/// The URL of `name` in `repo`'s release `tag` (None: the latest).
pub(crate) fn url(repo: &str, tag: Option<&str>, name: &str) -> String {
    match tag {
        Some(t) => format!("https://github.com/{repo}/releases/download/{t}/{name}"),
        None => format!("https://github.com/{repo}/releases/latest/download/{name}"),
    }
}

/// Fetch release file `name` from `source` into `dest`.
pub(crate) fn fetch(source: &Source, name: &str, dest: &Path) -> std::result::Result<(), FetchError> {
    match source {
        Source::Dir(dir) => {
            let from = dir.join(name);
            if !from.is_file() {
                return Err(FetchError::NotFound(from.display().to_string()));
            }
            std::fs::copy(&from, dest).map(|_| ()).map_err(|e| FetchError::Other(format!("{}: {e}", from.display())))
        }
        Source::GitHub { repo, tag } => {
            if let Some(m) = mirror() {
                let tag = match tag {
                    Some(t) => t.clone(),
                    None => read_trimmed(&m.join("latest")).ok_or_else(|| FetchError::NotFound(m.join("latest").display().to_string()))?,
                };
                return fetch(&Source::Dir(m.join(tag)), name, dest);
            }
            let u = url(repo, tag.as_deref(), name);
            let out = Command::new(curl())
                .args(["-sSL", "--retry", "3", "--connect-timeout", "20", "-w", "%{http_code}", "-o"])
                .arg(dest)
                .arg(&u)
                .stdin(Stdio::null())
                .output()
                .map_err(|e| FetchError::Other(format!("could not run curl to download {u}: {e}")))?;
            let code = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if code == "404" {
                return Err(FetchError::NotFound(u));
            }
            if !out.status.success() || !code.starts_with('2') {
                let why = String::from_utf8_lossy(&out.stderr).trim().chars().take(300).collect::<String>();
                return Err(FetchError::Other(format!("download failed: {u} (HTTP {code}) {why}")));
            }
            Ok(())
        }
    }
}

fn read_trimmed(p: &Path) -> Option<String> {
    let mut s = String::new();
    std::fs::File::open(p).ok()?.take(4096).read_to_string(&mut s).ok()?;
    let t = s.trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// The newest release's tag (`v0.24.0`): where `releases/latest` redirects to, which needs no API
/// token and has no rate limit, or the mirror's `latest` file.
pub(crate) fn latest_tag(repo: &str) -> std::result::Result<String, FetchError> {
    if let Some(m) = mirror() {
        return read_trimmed(&m.join("latest")).ok_or_else(|| FetchError::NotFound(m.join("latest").display().to_string()));
    }
    let u = format!("https://github.com/{repo}/releases/latest");
    let out = Command::new(curl())
        .args([
            "-sSI",
            "-o",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
            "-L",
            "--connect-timeout",
            "10",
            "--max-time",
            "20",
            "-w",
            "%{http_code} %{url_effective}",
        ])
        .arg(&u)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| FetchError::Other(format!("could not run curl: {e}")))?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let (code, effective) = text.split_once(' ').unwrap_or((text.as_str(), ""));
    if code == "404" {
        return Err(FetchError::NotFound(u));
    }
    match effective.rsplit_once("/tag/") {
        Some((_, tag)) if !tag.is_empty() && out.status.success() => Ok(tag.to_string()),
        // `releases/latest` with no release redirects to the releases page.
        _ if out.status.success() => Err(FetchError::NotFound(u)),
        _ => Err(FetchError::Other(format!("could not reach {u} (HTTP {code})"))),
    }
}

/// The SHA-256 of a file, as lowercase hex.
pub(crate) fn sha256_file(p: &Path) -> Result<String> {
    use sha2::Digest as _;
    let mut f = std::fs::File::open(p).map_err(|e| CliError::Other(format!("{}: {e}", p.display())))?;
    let mut h = sha2::Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf).map_err(|e| CliError::Other(format!("{}: {e}", p.display())))?;
        if n == 0 {
            break;
        }
        h.update(buf.get(..n).unwrap_or_default());
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The checksum `SHA256SUMS` lists for `name` (`<hex>  <name>` or `<hex> *<name>`).
pub(crate) fn expected_sum(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let (sum, file) = (parts.next()?, parts.next()?);
        (file.trim_start_matches('*') == name && sum.len() == 64 && sum.chars().all(|c| c.is_ascii_hexdigit())).then(|| sum.to_ascii_lowercase())
    })
}

/// Unpack `archive` (zip or .tar.gz) into the empty folder `dest`.
pub(crate) fn unpack(archive: &Path, dest: &Path) -> Result<()> {
    let gz = archive.extension().is_some_and(|e| e == "gz");
    let mut c = Command::new(tar());
    c.arg(if gz { "-xzf" } else { "-xf" }).arg(archive).arg("-C").arg(dest).stdin(Stdio::null());
    let out = c.output().map_err(|e| CliError::Other(format!("could not run tar to unpack {}: {e}", archive.display())))?;
    if !out.status.success() {
        return Err(CliError::Other(format!("could not unpack {}: {}", archive.display(), String::from_utf8_lossy(&out.stderr).trim())));
    }
    Ok(())
}

/// `[major, minor, patch]` of `v0.24.0`, `0.24.0` or `magicpic-cli 0.24.0 (...)`: the first
/// dotted number in the text. A pre-release suffix is ignored.
pub(crate) fn version_of(text: &str) -> Option<[u64; 3]> {
    text.split(|c: char| !(c.is_ascii_digit() || c == '.')).find_map(|tok| {
        let mut it = tok.split('.');
        let a = it.next()?.parse().ok()?;
        let b = it.next()?.parse().ok()?;
        let c = it.next().map_or(Some(0), |c| c.parse().ok())?;
        Some([a, b, c])
    })
}

/// Compare two version texts; an unreadable one is the older.
pub(crate) fn compare(a: &str, b: &str) -> Ordering {
    version_of(a).cmp(&version_of(b))
}

/// The CHANGELOG sections for versions after `from` up to and including `to`, newest first:
/// `[{version, notes}]`. Version headings are `## 0.24.0`, `## v0.24.0` or `## [0.24.0]`, with
/// anything after them (a date). The `Unreleased` section is left out.
pub(crate) fn changes_between(changelog: &str, from: &str, to: &str) -> Vec<Value> {
    let (Some(lo), Some(hi)) = (version_of(from), version_of(to)) else { return Vec::new() };
    let mut out = Vec::new();
    let mut current: Option<([u64; 3], String, Vec<&str>)> = None;
    let flush = |c: Option<([u64; 3], String, Vec<&str>)>, out: &mut Vec<Value>| {
        if let Some((v, title, lines)) = c
            && v > lo
            && v <= hi
        {
            out.push(json!({"version": title, "notes": lines.join("\n").trim()}));
        }
    };
    for line in changelog.lines() {
        if let Some(h) = line.strip_prefix("## ") {
            flush(current.take(), &mut out);
            let head = h.trim().trim_start_matches('[');
            let word = head.split([']', ' ', '\t']).next().unwrap_or_default();
            current = word
                .trim_start_matches('v')
                .chars()
                .next()
                .filter(char::is_ascii_digit)
                .and_then(|_| version_of(word))
                .map(|v| (v, word.to_string(), Vec::new()));
        } else if let Some((_, _, lines)) = current.as_mut() {
            lines.push(line);
        }
    }
    flush(current.take(), &mut out);
    out
}

/// Where doctor remembers its last look for a newer release.
const UPDATE_CHECK_FILE: &str = "update-check.json";
/// How long a found version stays good, and how long a failed look waits before trying again.
const CHECK_EVERY: u64 = 24 * 3600;
const RETRY_AFTER_ERROR: u64 = 3600;

fn now_unix() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Whether `MAGICPIC_NO_UPDATE_CHECK` turns the check off (set, and not `0` or empty).
pub(crate) fn check_disabled_by_env() -> bool {
    std::env::var_os("MAGICPIC_NO_UPDATE_CHECK").is_some_and(|v| !v.is_empty() && v != "0")
}

/// The newest release's tag, looked up at most once a day (an error, once an hour) and cached in
/// `home/update-check.json`: `(latest, checked_unix, from_cache, error)`.
fn latest_cached(home: &Path, repo: &str, now: u64) -> (Option<String>, u64, bool, Option<String>) {
    let path = home.join(UPDATE_CHECK_FILE);
    let cached: Option<Value> = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok());
    if let Some(c) = &cached {
        let checked = c["checked"].as_u64().unwrap_or(0);
        let error = c["error"].as_str().map(str::to_string);
        let fresh_for = if error.is_some() { RETRY_AFTER_ERROR } else { CHECK_EVERY };
        if now >= checked && now - checked < fresh_for {
            return (c["latest"].as_str().map(str::to_string), checked, true, error);
        }
    }
    let (latest, error) = match latest_tag(repo) {
        Ok(t) => (Some(t), None),
        // No release yet is an answer, not an error.
        Err(FetchError::NotFound(_)) => (None, None),
        Err(e) => (None, Some(e.to_string())),
    };
    let record = json!({"checked": now, "latest": latest, "error": error});
    let _ = std::fs::write(&path, format!("{record}\n"));
    (latest, now, false, error)
}

/// doctor's `updateCheck` and `updateAvailable`: the newer release's tag, or null. `enabled` false
/// when turned off (`--no-update-check`, `MAGICPIC_NO_UPDATE_CHECK=1`, or `"updateCheck": false` in
/// config.json).
pub(crate) fn update_status(home: &Path, enabled: bool, current: &str) -> (Value, Value) {
    if !enabled {
        return (json!({"enabled": false}), Value::Null);
    }
    let (latest, checked, cached, error) = latest_cached(home, REPO, now_unix());
    let newer = latest.as_deref().filter(|l| compare(l, current) == Ordering::Greater).map(str::to_string);
    (json!({"enabled": true, "latest": latest, "checkedUnix": checked, "cached": cached, "error": error}), json!(newer))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_number() {
        assert_eq!(version_of("v0.24.0"), Some([0, 24, 0]));
        assert_eq!(version_of("magicpic-cli 0.23.1 (abc1234 2026-11-13)"), Some([0, 23, 1]));
        assert_eq!(version_of("1.2"), Some([1, 2, 0]));
        assert_eq!(version_of("none"), None);
        assert_eq!(compare("v0.10.0", "0.9.9"), Ordering::Greater);
        assert_eq!(compare("v0.24.0", "0.24.0"), Ordering::Equal);
        assert_eq!(compare("junk", "0.1.0"), Ordering::Less);
    }

    #[test]
    fn sums_are_read_in_both_formats() {
        let a = "a".repeat(64);
        let b = "B".repeat(64);
        let sums = format!("{a}  magicpic-linux-x86_64.tar.gz\n{b} *magicpic-windows-x86_64.zip\nnot a line\n");
        assert_eq!(expected_sum(&sums, "magicpic-linux-x86_64.tar.gz"), Some(a));
        assert_eq!(expected_sum(&sums, "magicpic-windows-x86_64.zip"), Some("b".repeat(64)));
        assert_eq!(expected_sum(&sums, "install.ps1"), None);
        assert_eq!(expected_sum("xyz  install.ps1", "install.ps1"), None, "not a checksum");
    }

    #[test]
    fn changes_are_the_sections_after_from_up_to_to() {
        let log = "# Changelog\n\n## Unreleased\n\n- next\n\n## [0.25.0] - 2026-12-20\n\n- c\n\n## v0.24.1\n\n- b\n\n## 0.24.0\n\n- a\n\n## 0.23.0\n\n- old\n";
        let c = changes_between(log, "0.23.0", "v0.24.1");
        assert_eq!(c, vec![json!({"version": "v0.24.1", "notes": "- b"}), json!({"version": "0.24.0", "notes": "- a"})]);
        assert!(changes_between(log, "0.25.0", "0.25.0").is_empty());
        assert_eq!(changes_between(log, "0.24.1", "0.25.0").len(), 1);
    }

    #[test]
    fn the_archive_fits_this_machine() {
        if cfg!(any(windows, all(target_os = "macos", any(target_arch = "aarch64", target_arch = "x86_64")), all(target_os = "linux", target_arch = "x86_64")))
        {
            assert!(archive_name().is_some());
        }
        assert_eq!(url("o/r", None, "SHA256SUMS"), "https://github.com/o/r/releases/latest/download/SHA256SUMS");
        assert_eq!(url("o/r", Some("v1.0.0"), "x.zip"), "https://github.com/o/r/releases/download/v1.0.0/x.zip");
    }
}
