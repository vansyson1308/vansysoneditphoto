//! A desktop notification for the person, from the detached `mcp register --restart` helper: it
//! runs for up to an hour after the agent's shell call returned, so its result would otherwise
//! only reach `register.log`.
//!
//! - Windows: a toast through the WinRT `ToastNotificationManager` (the `windows` crate, safe
//!   calls only). It shows under Windows PowerShell's app id, which every Windows 10 and 11 has
//!   registered. Constrained Language Mode does not apply: no PowerShell runs.
//! - macOS: `osascript -e 'display notification …'`.
//! - Linux and BSD: `notify-send` when it is installed.
//!
//! Set `MAGICPIC_NO_NOTIFY=1` to turn them off (the tests do).

/// Whether notifications are turned off (`MAGICPIC_NO_NOTIFY` set to anything but `0` or empty).
pub(crate) fn disabled() -> bool {
    std::env::var_os("MAGICPIC_NO_NOTIFY").is_some_and(|v| !v.is_empty() && v != "0")
}

/// Show `title` and `body` (plain text) as a desktop notification. `Ok(false)` when turned off.
pub(crate) fn show(title: &str, body: &str) -> Result<bool, String> {
    if disabled() {
        return Ok(false);
    }
    platform(title, body).map(|()| true)
}

/// `text` for XML character data and attribute values.
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// The toast's XML (the generic template: a title line and a body line).
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn toast_xml(title: &str, body: &str) -> String {
    format!("<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual></toast>", xml_escape(title), xml_escape(body))
}

/// `text` as an AppleScript string literal.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn applescript_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(target_os = "windows")]
fn platform(title: &str, body: &str) -> Result<(), String> {
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
    use windows::core::HSTRING;
    /// Windows PowerShell's app id: registered on every Windows 10 and 11, so an unpackaged
    /// program's toast is shown instead of dropped.
    const APP_ID: &str = "{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe";
    let e = |what: &str, err: windows::core::Error| format!("{what}: {}", err.message());
    let xml = XmlDocument::new().map_err(|err| e("XmlDocument", err))?;
    xml.LoadXml(&HSTRING::from(toast_xml(title, body))).map_err(|err| e("toast XML", err))?;
    let toast = ToastNotification::CreateToastNotification(&xml).map_err(|err| e("toast", err))?;
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID)).map_err(|err| e("notifier", err))?;
    notifier.Show(&toast).map_err(|err| e("show", err))
}

#[cfg(target_os = "macos")]
fn platform(title: &str, body: &str) -> Result<(), String> {
    let script = format!("display notification {} with title {}", applescript_string(body), applescript_string(title));
    let status = std::process::Command::new("osascript")
        .args(["-e", &script])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|e| format!("osascript: {e}"))?;
    if status.success() { Ok(()) } else { Err(format!("osascript exited with {status}")) }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn platform(title: &str, body: &str) -> Result<(), String> {
    let status = std::process::Command::new("notify-send")
        .args(["--app-name=MagicPic", title, body])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|e| format!("notify-send: {e}"))?;
    if status.success() { Ok(()) } else { Err(format!("notify-send exited with {status}")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_are_escaped_for_the_toast_xml_and_applescript() {
        let x = toast_xml("MagicPic & <you>", "run \"doctor\"\nnow");
        assert_eq!(
            x,
            "<toast><visual><binding template=\"ToastGeneric\"><text>MagicPic &amp; &lt;you&gt;</text><text>run &quot;doctor&quot; now</text></binding></visual></toast>"
        );
        assert_eq!(applescript_string("say \"hi\" \\ bye\n"), "\"say \\\"hi\\\" \\\\ bye \"");
    }
}
