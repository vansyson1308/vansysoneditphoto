//! Photographic intelligence: the working memory and the tools an agent (or a person) needs to
//! develop a photograph deliberately (`photo.*`).
//!
//! The work is divided so that nothing claims more than it knows:
//!
//! * **Measuring** ([`look`], [`magicpic_algo::photo`]) is done here, deterministically, from
//!   pixels: tones, colour, light, detail, local contrast, what an edit changed.
//! * **Seeing and judging** is done by whoever looks: the connected agent's own vision, or the
//!   person. This module shows pictures (`photo.view`), and stores what the viewer says about
//!   them (`photo.annotate`) with where it is, what kind of statement it is and on which state of
//!   the picture it was made. It never invents such a statement.
//! * **Intention** is the person's: `photo.begin` keeps a brief that separates what they said
//!   from what was assumed.
//! * **Execution** ([`plan`]) turns a plan, a list of named operations with a purpose each, into
//!   ordinary commands on ordinary editable layers, all or nothing, refused when the picture is
//!   no longer the one the plan was made for.
//! * **Review** ([`review`]) measures the result against the original, the protected elements and
//!   the brief, and reports findings with their evidence and place. It gives no score, and a
//!   deliberate choice named in the brief is reported as accepted, not as a fault.
//!
//! What is remembered (brief, observations, elements, plans, decisions) is the [`record`]: one
//! note stored in the document, so it travels with `.pcraft` and PSD, can be read by a person in
//! the Notes panel, and is not a history step. See `docs/photographic-intelligence.md`.

pub mod cull;
pub mod frames;
pub mod guide;
pub mod look;
pub mod mask;
pub mod plan;
pub mod private;
pub mod record;
pub mod review;
pub mod series;
pub mod taste;
pub mod view;

use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::commands::CommandSpec;
use crate::{EngineError, Result, Session};

pub(crate) use record::carry_record;

/// The text of a note as a person reads it: a photo record without its data.
pub(crate) fn readable_note(n: &magicpic_doc::Note) -> &str {
    record::readable(n).unwrap_or(&n.text)
}

/// A picture of the active document's present state (or of `region`, `{x, y, width, height}` in
/// document pixels) was shown by other means than `photo.view`: it counts as a look. Without a
/// photo record nothing is kept.
pub fn delivered(s: &mut Session, region: Option<&Value>) {
    let region = region.filter(|r| !r.is_null()).and_then(|r| {
        let n = |k: &str| r.get(k).and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok());
        Some(magicpic_algo::seeing::Frame { x: n("x")?, y: n("y")?, width: n("width")?, height: n("height")? })
    });
    if s.active().is_some_and(|d| d.doc.notes.iter().any(record::is_record))
        && let Ok(picture) = look::fingerprint(s)
    {
        review::note_look(s, &picture, "picture", region);
    }
}

/// What the feature remembers for the running session only.
#[derive(Clone, Debug, Default)]
pub struct PhotoState {
    /// Pictures delivered to the caller, newest last: what a review may be based on.
    pub(crate) looks: Vec<review::Look>,
    /// The last fingerprint taken, and the document and picture revision it belongs to.
    pub(crate) fingerprint: Option<((magicpic_doc::DocId, u64), String)>,
    /// The person's taste profile, if they chose to keep one ([`taste`]).
    pub(crate) taste: Option<taste::Taste>,
}

pub(crate) fn bad(cmd: &str, msg: impl Into<String>) -> EngineError {
    EngineError::BadParams { cmd: cmd.into(), msg: msg.into() }
}

fn has_doc(s: &Session) -> std::result::Result<(), String> {
    s.active().map(|_| ()).ok_or_else(|| "no document open".into())
}

/// Refuse parameters a command does not have: a misspelt key is an error, not a silent default.
pub(crate) fn known(cmd: &str, p: &Value, keys: &[&str]) -> Result<()> {
    match p.as_object().and_then(|o| o.keys().find(|k| !keys.contains(&k.as_str()))) {
        Some(key) => Err(bad(cmd, format!("unknown parameter `{key}`; this command takes {}", keys.join(", ")))),
        None => Ok(()),
    }
}

/// `p[key]` read as `T`; absent or null is `None`.
pub(crate) fn opt<T: DeserializeOwned>(cmd: &str, p: &Value, key: &str) -> Result<Option<T>> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => serde_json::from_value(v.clone()).map(Some).map_err(|e| bad(cmd, format!("`{key}`: {e}"))),
    }
}

/// `p[key]` as a number in `lo..=hi`.
pub(crate) fn number(cmd: &str, p: &Value, key: &str, default: f64, lo: f64, hi: f64) -> Result<f64> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v.as_f64().filter(|f| (lo..=hi).contains(f)).ok_or_else(|| bad(cmd, format!("`{key}` must be a number from {lo} to {hi}"))),
    }
}

/// `text` cut to `max` characters, marked when something was cut.
pub(crate) fn clip_text(text: &str, max: usize) -> String {
    let mut it = text.trim().chars();
    let head: String = it.by_ref().take(max).collect();
    if it.next().is_some() { format!("{head}…") } else { head }
}

/// Every `photo.*` command.
pub fn specs() -> Vec<CommandSpec> {
    let mut v = record::specs();
    v.extend(look::specs());
    v.extend(view::specs());
    v.extend(frames::specs());
    v.extend(mask::specs());
    v.extend(plan::specs());
    v.extend(review::specs());
    v.extend(guide::specs());
    v.extend(taste::specs());
    v.extend(series::specs());
    v.extend(private::specs());
    v
}

/// A command spec: these commands take parameters, so they have no menu item, and they keep
/// their own record of what was done, so they are not journalled (their steps are).
pub(crate) fn spec(id: &'static str, label: &'static str, params: &'static str, run: fn(&mut Session, &Value) -> Result<Value>) -> CommandSpec {
    CommandSpec { id, label, menu: &[], shortcut: None, params, enabled: has_doc, run, journal: false }
}

/// [`spec`] for a command that needs no open document.
pub(crate) fn spec_always(id: &'static str, label: &'static str, params: &'static str, run: fn(&mut Session, &Value) -> Result<Value>) -> CommandSpec {
    CommandSpec { enabled: |_| Ok(()), ..spec(id, label, params, run) }
}

/// Whether `id` only reads: it may run beside a floating selection or a background job.
pub(crate) fn is_query(id: &str) -> bool {
    matches!(id, "photo.measure" | "photo.view" | "photo.frames" | "photo.status" | "photo.guide" | "photo.explore" | "photo.series" | "photo.check")
}

#[cfg(test)]
mod tests;
