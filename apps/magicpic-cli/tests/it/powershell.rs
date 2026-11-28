//! C2: the PowerShell an agent runs on Windows (`install.ps1`, the launcher, and every PowerShell
//! snippet in the agent docs) works in Windows PowerShell 5.1 in Constrained Language Mode. The
//! person's machine was locked down by a system policy, under which property setters, `New-Object`
//! and even method calls on strings (`$_.Line.Trim()`, `.Substring()`, `.ToString()`) failed with
//! "Method invocation is supported only on core types in this language mode".
//!
//! - On every OS: a lint finds method calls, property setters and blocked constructs.
//! - On Windows: the scripts run under Constrained Language Mode. On a CI runner (GitHub Actions)
//!   it is a real system lockdown policy (`__PSLockdownPolicy`, set machine-wide for the test and
//!   removed after it); elsewhere the session is put in Constrained Language Mode, which refuses
//!   the same calls.

use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The files whose PowerShell agents run or copy.
const DOCS: &[&str] = &["docs/agent-setup.md", "docs/agent-setup-source.md", "docs/agent-troubleshooting.md", "docs/vi/cai-dat-va-ket-noi.md", "README.md"];

/// The ```powershell (or ps1 / pwsh) blocks of a Markdown file: `(first line number, text)`.
fn snippets(markdown: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut current: Option<(usize, String)> = None;
    for (i, line) in markdown.lines().enumerate() {
        let fence = line.trim_start();
        match &mut current {
            None if fence.starts_with("```") => {
                let lang = fence.trim_start_matches('`').trim();
                if matches!(lang, "powershell" | "ps1" | "pwsh" | "ps") {
                    current = Some((i + 2, String::new()));
                }
            }
            Some(_) if fence.starts_with("```") => out.extend(current.take()),
            Some((_, text)) => {
                text.push_str(line);
                text.push('\n');
            }
            None => {}
        }
    }
    out
}

/// `line` without its `#` comment and with single-quoted literals blanked (they are never code).
fn code_of(line: &str) -> String {
    let mut out = String::new();
    let (mut single, mut double) = (false, false);
    for c in line.chars() {
        match c {
            '\'' if !double => {
                single = !single;
                out.push(c);
            }
            '"' if !single => {
                double = !double;
                out.push(c);
            }
            '#' if !single && !double => break,
            _ if single => out.push(' '),
            _ => out.push(c),
        }
    }
    out
}

fn ident(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// What Constrained Language Mode refuses on the system that was tested, in one line of code.
fn violations(code: &str) -> Vec<String> {
    let mut found = Vec::new();
    let chars: Vec<char> = code.chars().collect();
    // Past either end is NUL, so scans for spaces stop there.
    let at = |i: usize| chars.get(i).copied().unwrap_or('\0');
    for i in 0..chars.len() {
        // `x.Name(` (an instance method) and `]::Name(` (a static one).
        if at(i) == '.' && (ident(at(i.wrapping_sub(1))) || matches!(at(i.wrapping_sub(1)), ')' | ']')) && at(i + 1).is_ascii_alphabetic() {
            let mut j = i + 1;
            while ident(at(j)) {
                j += 1;
            }
            let before: String = chars.get(..i).unwrap_or_default().iter().rev().take_while(|c| ident(**c)).collect();
            let number = !before.is_empty() && before.chars().all(|c| c.is_ascii_digit());
            if at(j) == '(' && !number {
                found.push(format!("method call `{}`", chars.get(i..=j).unwrap_or_default().iter().collect::<String>()));
            }
            // `$x.Name = ...`: a property setter (`==` and `-eq` are comparisons).
            let mut k = j;
            while at(k) == ' ' {
                k += 1;
            }
            if at(k) == '=' && at(k + 1) != '=' && !matches!(at(k.wrapping_sub(1)), '-' | '!' | '<' | '>') {
                let start = chars.get(..i).unwrap_or_default().iter().rposition(|c| *c == '$');
                if start.is_some() || at(i.wrapping_sub(1)) == ']' {
                    found.push(format!("property setter `{}`", chars.get(i..=k).unwrap_or_default().iter().collect::<String>()));
                }
            }
        }
        if at(i) == ':' && at(i + 1) == ':' && at(i.wrapping_sub(1)) == ']' {
            let mut j = i + 2;
            while ident(at(j)) {
                j += 1;
            }
            let mut k = j;
            while at(k) == ' ' {
                k += 1;
            }
            if at(j) == '(' || (at(k) == '=' && at(k + 1) != '=') {
                found.push(format!("static member `{}`", chars.get(i..j).unwrap_or_default().iter().collect::<String>()));
            }
        }
    }
    let lower = code.to_ascii_lowercase();
    for blocked in ["new-object", "add-type", "[system.text.", "[text.encoding]", "[console]::"] {
        if lower.contains(blocked) {
            found.push(format!("`{blocked}`"));
        }
    }
    found
}

#[test]
fn the_lint_finds_what_constrained_language_refuses() {
    for bad in [
        "$_.Line.Trim()",
        "$s.Substring(1)",
        "$x.ToString()",
        "[Console]::OutputEncoding = $u",
        "$p.Name = 3",
        "New-Object System.Text.UTF8Encoding",
        "[IO.Path]::Combine($a, $b)",
    ] {
        assert!(!violations(&code_of(bad)).is_empty(), "{bad}");
    }
    for fine in [
        "$parts = $line -split '\\s+', 2",
        "if ($a.Count -eq 2) { $b = $a[0] }",
        "$x = (Get-FileHash -Path $zip).Hash",
        "Say 'see docs/agent-setup.md (step 1)'",
        "$env:MAGICPIC_HOME = $home_",
        "$q = [char]34; Start-Process -FilePath 'a.exe' -ArgumentList ('x ' + $q)",
        "Write-Output 1.5 # a comment with x.Trim()",
        "\"$($quit.unsaved -join ', ')\"",
    ] {
        assert!(violations(&code_of(fine)).is_empty(), "{fine}: {:?}", violations(&code_of(fine)));
    }
}

/// Every line of `install.ps1` and of the documented PowerShell snippets is free of what
/// Constrained Language Mode refuses.
#[test]
fn installer_and_documented_powershell_use_no_method_calls_or_setters() {
    let mut problems = Vec::new();
    let installer = std::fs::read_to_string(root().join("packaging/install/install.ps1")).unwrap();
    for (n, line) in installer.lines().enumerate() {
        for v in violations(&code_of(line)) {
            problems.push(format!("packaging/install/install.ps1:{}: {v}", n + 1));
        }
    }
    let mut count = 0;
    for doc in DOCS {
        let Ok(text) = std::fs::read_to_string(root().join(doc)) else { continue };
        for (first, snippet) in snippets(&text) {
            count += 1;
            for (n, line) in snippet.lines().enumerate() {
                for v in violations(&code_of(line)) {
                    problems.push(format!("{doc}:{}: {v}", first + n));
                }
            }
        }
    }
    assert!(count >= 3, "found only {count} PowerShell snippets");
    assert!(problems.is_empty(), "Constrained Language Mode refuses:\n{}", problems.join("\n"));
}

#[cfg(windows)]
mod windows {
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    use serde_json::Value;

    const LOCKDOWN_KEY: &str = r"HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment";

    /// A system lockdown policy for as long as it lives: `__PSLockdownPolicy=4` machine-wide, which
    /// Windows PowerShell 5.1 reads as an enforced policy for every new session. Removed on drop.
    struct Lockdown;

    impl Lockdown {
        fn set() -> Option<Lockdown> {
            let ok = Command::new("reg.exe")
                .args(["add", LOCKDOWN_KEY, "/v", "__PSLockdownPolicy", "/t", "REG_SZ", "/d", "4", "/f"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            ok.then_some(Lockdown)
        }
    }

    impl Drop for Lockdown {
        fn drop(&mut self) {
            // reg.exe, not PowerShell: PowerShell itself is locked down now.
            let _ =
                Command::new("reg.exe").args(["delete", LOCKDOWN_KEY, "/v", "__PSLockdownPolicy", "/f"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
        }
    }

    fn powershell() -> PathBuf {
        PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\WindowsPowerShell\v1.0\powershell.exe")
    }

    /// How the scripts are put in Constrained Language Mode here.
    enum Mode {
        /// A system lockdown policy (CI runners, which run as administrator).
        System(#[allow(dead_code)] Lockdown),
        /// The session's own language mode (a developer's machine).
        Session,
    }

    /// Run `script` in Windows PowerShell 5.1 under `mode`, with `env`. `(exit code, stdout, stderr)`.
    fn run(mode: &Mode, script: &str, env: &[(&str, &Path)]) -> (i32, String, String) {
        let body = match mode {
            Mode::System(_) => script.to_string(),
            Mode::Session => format!("$ExecutionContext.SessionState.LanguageMode = 'ConstrainedLanguage'\n{script}"),
        };
        let mut c = Command::new(powershell());
        c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &body]).stdin(Stdio::null());
        for (k, v) in env {
            c.env(k, v);
        }
        let o = c.output().unwrap();
        (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned())
    }

    fn json_in(what: &str, stdout: &str, stderr: &str) -> Value {
        serde_json::from_str(stdout.trim()).unwrap_or_else(|e| panic!("{what}: stdout is not one JSON object ({e}):\n{stdout}\nstderr:\n{stderr}"))
    }

    /// The errors Constrained Language Mode gives.
    fn assert_no_clm_error(what: &str, out: &str, err: &str) {
        for e in ["language mode", "Method invocation is supported only", "Cannot create type", "Property setting is supported only"] {
            assert!(!out.contains(e) && !err.contains(e), "{what}: Constrained Language Mode refused something:\n{out}\n{err}");
        }
    }

    fn sha256(p: &Path) -> String {
        use sha2::Digest as _;
        sha2::Sha256::digest(std::fs::read(p).unwrap()).iter().map(|b| format!("{b:02x}")).collect()
    }

    /// A Windows release folder with this build as both programs, packed as `package.sh` packs it.
    fn release(dir: &Path) -> PathBuf {
        let stage = dir.join("stage");
        std::fs::create_dir_all(&stage).unwrap();
        for name in ["magicpic.exe", "magicpic-cli.exe"] {
            std::fs::copy(crate::binary(), stage.join(name)).unwrap();
        }
        let out = dir.join("release");
        std::fs::create_dir_all(&out).unwrap();
        let zip = out.join("magicpic-windows-x86_64.zip");
        let tar = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\tar.exe");
        assert!(Command::new(tar).arg("-a").arg("-cf").arg(&zip).arg("-C").arg(&stage).args(["magicpic.exe", "magicpic-cli.exe"]).status().unwrap().success());
        std::fs::write(out.join("SHA256SUMS"), format!("{}  magicpic-windows-x86_64.zip\n", sha256(&zip))).unwrap();
        out
    }

    #[test]
    fn install_ps1_the_launcher_and_the_snippets_run_in_constrained_language_mode() {
        let in_ci = std::env::var("GITHUB_ACTIONS").is_ok_and(|v| v == "true");
        let mode = match in_ci.then(Lockdown::set).flatten() {
            Some(l) => Mode::System(l),
            None => Mode::Session,
        };
        // The mode really is Constrained Language.
        let (_, out, err) = run(&mode, "$ExecutionContext.SessionState.LanguageMode", &[]);
        assert_eq!(out.trim(), "ConstrainedLanguage", "{err}");

        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let magicpic_home = home.join(".magicpic");
        let rel = release(tmp.path());
        let procs = tmp.path().join("procs.json");
        std::fs::write(&procs, "[]").unwrap();
        let installer = super::root().join("packaging/install/install.ps1");
        // PowerShell's $HOME is HOMEDRIVE + HOMEPATH.
        let home_text = home.to_str().unwrap();
        let (drive, rest) = home_text.split_at(2);
        let env: Vec<(&str, &Path)> = vec![
            ("HOMEDRIVE", Path::new(drive)),
            ("HOMEPATH", Path::new(rest)),
            ("USERPROFILE", home.as_path()),
            ("HOME", home.as_path()),
            ("APPDATA", home.as_path()),
            ("LOCALAPPDATA", home.as_path()),
            ("MAGICPIC_HOME", magicpic_home.as_path()),
            ("MAGICPIC_TEST_PROCESSES", procs.as_path()),
            ("MAGICPIC_NO_NOTIFY", Path::new("1")),
            ("MAGICPIC_NO_UPDATE_CHECK", Path::new("1")),
        ];

        // 1. install.ps1 -From, with setup: one JSON object on stdout, run in Constrained Language.
        let photos = home.join("Photos");
        let script = format!("& '{}' -From '{}' -Photos '{}' -Port 7899", installer.display(), rel.display(), photos.display());
        let (code, out, err) = run(&mode, &script, &env);
        assert_no_clm_error("install.ps1", &out, &err);
        assert_eq!(code, 0, "install.ps1 failed:\n{out}\n{err}");
        let v = json_in("install.ps1", &out, &err);
        assert_eq!(v["ok"], true, "{v}");
        assert_eq!(v["install"]["languageMode"], "ConstrainedLanguage", "{v}");
        assert!(v["install"]["notes"].as_array().is_some_and(|n| n.iter().any(|t| t.as_str().is_some_and(|t| t.contains("checksum ok")))), "{v}");
        assert!(magicpic_home.join(r"bin\magicpic-cli.exe").is_file());

        // 2. The `irm | iex` form, offline: the same script as text, piped to Invoke-Expression.
        let script = format!("Get-Content -Raw -LiteralPath '{}' | Invoke-Expression", installer.display());
        let mut env2 = env.clone();
        env2.push(("MAGICPIC_INSTALL_FROM", rel.as_path()));
        let (code, out, err) = run(&mode, &script, &env2);
        assert_no_clm_error("install.ps1 | iex", &out, &err);
        assert_eq!(code, 0, "{out}\n{err}");
        assert_eq!(json_in("install.ps1 | iex", &out, &err)["ok"], true);

        // 3. A tampered archive is refused, nothing replaced.
        let before = std::fs::read(magicpic_home.join(r"bin\magicpic-cli.exe")).unwrap();
        let zip = rel.join("magicpic-windows-x86_64.zip");
        let mut bytes = std::fs::read(&zip).unwrap();
        bytes.push(b'x');
        std::fs::write(&zip, bytes).unwrap();
        let script = format!("& '{}' -From '{}' -NoSetup", installer.display(), rel.display());
        let (code, out, err) = run(&mode, &script, &env);
        assert_no_clm_error("install.ps1 (tampered)", &out, &err);
        assert_ne!(code, 0);
        assert!(format!("{out}{err}").contains("checksum mismatch"), "{out}\n{err}");
        assert_eq!(std::fs::read(magicpic_home.join(r"bin\magicpic-cli.exe")).unwrap(), before);

        // 4. The launcher (start-magicpic.cmd) from a locked-down PowerShell: `launch` starts the
        // app through PowerShell's Start-Process. The stand-in app is the CLI, which exits at once,
        // so `launch` says it started the app but nothing listens: proof the start went through.
        let launcher = magicpic_home.join("start-magicpic.cmd");
        assert!(launcher.is_file());
        let (_, out, err) = run(&mode, &format!("& '{}' --wait 3", launcher.display()), &env);
        assert_no_clm_error("start-magicpic.cmd", &out, &err);
        assert!(err.contains("started the app, but nothing listens") || out.contains("\"started\""), "start-magicpic.cmd:\n{out}\n{err}");

        // 5. The documented snippets that are safe to run here (not the network installer, winget
        // or explorer.exe): Start-Process with the app's arguments.
        let mut ran = 0;
        for doc in super::DOCS {
            let Ok(text) = std::fs::read_to_string(super::root().join(doc)) else { continue };
            for (line, snippet) in super::snippets(&text) {
                if !snippet.contains("Start-Process") {
                    continue;
                }
                let (code, out, err) = run(&mode, &snippet, &env);
                assert_no_clm_error(&format!("{doc}:{line}"), &out, &err);
                assert_eq!(code, 0, "{doc}:{line}:\n{out}\n{err}");
                ran += 1;
            }
        }
        assert!(ran >= 1, "no runnable snippet found");
        drop(mode);
    }
}
