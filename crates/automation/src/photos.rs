//! Choosing among many photographs without opening them in the session: numbered contact sheets
//! of files below the read roots, and a selection written as a small JSON file.
//!
//! Files are only read. Nothing here moves, renames, rates or deletes a photograph; a selection
//! is always a new file.

use std::collections::HashMap;
use std::sync::Arc;

use magicpic_engine::photo::cull::{self, Thumb};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::headless::Headless;
use crate::{AutomationError, files};

/// Most pictures of a folder that are considered (the sheet pages through them).
const MAX_FOUND: usize = 5000;
/// Most thumbnails kept between calls.
const MAX_KEPT: usize = 240;
/// Most bytes of thumbnails kept.
const MAX_HELD: usize = 256 << 20;
/// Most pictures in one selection.
const MAX_CHOICES: usize = 2000;
const MAX_WORDS: usize = 600;
const VERSION: u64 = 1;

/// Pictures reduced earlier in this session, by content and size.
pub(crate) type Thumbs = HashMap<(String, u32), Arc<Thumb>>;

/// Which pictures a sheet shows.
#[derive(Debug, Default)]
pub struct Sheet {
    pub paths: Option<Vec<String>>,
    pub dir: Option<String>,
    /// A file written by [`Headless::photos_select`]: its picks and maybes.
    pub selection: Option<String>,
    pub offset: usize,
    pub limit: usize,
    pub side: u32,
    pub png: bool,
}

/// What was decided about one picture.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Choice {
    pub path: String,
    /// `pick`, `maybe` or `no`.
    pub choice: String,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub reason: String,
}

fn bad(m: impl Into<String>) -> AutomationError {
    AutomationError::BadRequest(m.into())
}

fn is_picture(path: &str) -> bool {
    const FLAT: [&str; 13] = ["jpg", "jpeg", "png", "tif", "tiff", "webp", "heic", "heif", "avif", "jxl", "psd", "psb", "pcraft"];
    std::path::Path::new(path).extension().and_then(|e| e.to_str()).is_some_and(|e| {
        let e = e.to_ascii_lowercase();
        FLAT.contains(&e.as_str()) || magicpic_io::raw::EXTENSIONS.contains(&e.as_str())
    })
}

/// The same picture has the same id wherever it is and whatever it is called.
fn id_of(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().take(6).map(|b| format!("{b:02x}")).collect()
}

impl Headless {
    /// One numbered contact sheet: `mime`, `base64`, and for every picture its path, id and
    /// measured facts. A file that can't be read is named with its error, not left out silently.
    pub fn photos_sheet(&mut self, p: &Sheet) -> Result<Value, AutomationError> {
        let chosen: Option<Vec<Choice>> = p.selection.as_deref().map(|path| self.read_selection(path)).transpose()?;
        let mut more = false;
        let all: Vec<String> = match (&p.paths, &chosen) {
            (Some(_), Some(_)) => return Err(bad("pass `paths`, `dir` or `selection`, not several")),
            (Some(v), None) => v.clone(),
            (None, Some(c)) => c.iter().filter(|c| c.choice != "no").map(|c| c.path.clone()).collect(),
            (None, None) => {
                let (mut v, cut) = self.pictures_in(p.dir.as_deref())?;
                more = cut;
                // By name: cameras number their files in the order they were taken.
                v.sort();
                v
            }
        };
        if all.is_empty() {
            return Err(bad(match p.dir.as_deref() {
                Some(d) => format!("no pictures in `{d}`"),
                None => "no pictures there".into(),
            }));
        }
        let page: Vec<&String> = all.iter().skip(p.offset).take(p.limit.clamp(1, cull::MOST)).collect();
        if page.is_empty() {
            return Err(bad(format!("`offset` {} is past the last of {} pictures", p.offset, all.len())));
        }
        let mut shown = Vec::new();
        let mut unread = Vec::new();
        for path in &page {
            match self.thumb(path, p.side) {
                Ok((id, bytes, t)) => shown.push((path.as_str(), id, bytes, t)),
                Err(e) => unread.push(json!({"path": path, "error": e.to_string()})),
            }
        }
        let next = p.offset + page.len();
        let mut v = if shown.is_empty() {
            json!({"pictures": []})
        } else {
            let thumbs: Vec<&Thumb> = shown.iter().map(|s| s.3.as_ref()).collect();
            cull::sheet(&thumbs, &if p.png { json!({}) } else { json!({"format": "jpeg", "quality": 88}) })?
        };
        if let Some(rows) = v["pictures"].as_array_mut() {
            for (row, (path, id, bytes, _)) in rows.iter_mut().zip(&shown) {
                row["path"] = json!(path);
                row["id"] = json!(id);
                row["bytes"] = json!(bytes);
                if let Some(c) = chosen.as_ref().and_then(|c| c.iter().find(|c| c.path == *path)) {
                    row["chosen"] = json!(c);
                }
            }
        }
        v["unread"] = json!(unread);
        v["total"] = json!(all.len());
        if more {
            v["warning"] = json!(format!(
                "the folder holds more than {MAX_FOUND} files; only the newest were looked through. Use folders of fewer files, or name the pictures in `paths`"
            ));
        }
        v["nextOffset"] = json!((next < all.len()).then_some(next));
        v["advice"] = json!(
            "The numbers help to look, they don't choose. Open a picture with doc_open before you judge focus or a face, and say why in photos_select. A soft or dark picture may be the one the person cares about: keep it as a maybe and ask"
        );
        Ok(v)
    }

    /// Write what was chosen, with its reasons, as a new JSON file below the write root.
    pub fn photos_select(&mut self, file: &str, note: &str, choices: &[Choice]) -> Result<Value, AutomationError> {
        if !file.to_ascii_lowercase().ends_with(".json") {
            return Err(bad("`file` must end in .json, for example \"selection-1.json\""));
        }
        if choices.is_empty() || choices.len() > MAX_CHOICES {
            return Err(bad(format!("1 to {MAX_CHOICES} pictures")));
        }
        if note.chars().count() > MAX_WORDS {
            return Err(bad(format!("`note` is at most {MAX_WORDS} characters")));
        }
        let mut seen = std::collections::HashSet::new();
        let mut rows = Vec::new();
        for c in choices {
            if !matches!(c.choice.as_str(), "pick" | "maybe" | "no") {
                return Err(bad(format!("`{}`: `choice` must be pick, maybe or no", c.path)));
            }
            if c.reason.trim().is_empty() || c.reason.chars().count() > MAX_WORDS {
                return Err(bad(format!("`{}`: give a `reason` in a sentence (at most {MAX_WORDS} characters)", c.path)));
            }
            if !seen.insert(&c.path) {
                return Err(bad(format!("`{}` is named twice", c.path)));
            }
            // The file must be there, and the id names it if it is moved or renamed.
            let id = id_of(&self.picture_bytes(&c.path)?);
            rows.push(json!({"path": c.path, "id": id, "choice": c.choice, "favorite": c.favorite, "reason": c.reason}));
        }
        let text = serde_json::to_string_pretty(&json!({"magicpicSelection": VERSION, "note": note, "pictures": rows}))
            .map_err(|e| AutomationError::Other(e.to_string()))?;
        if self.exists_for_write(file) {
            return Err(bad(format!("`{file}` is already there and is not written over; choose a new name")));
        }
        self.write_render(std::path::Path::new(file), text.as_bytes())?;
        let count = |what: &str| choices.iter().filter(|c| c.choice == what).count();
        Ok(
            json!({"file": file, "picks": count("pick"), "maybes": count("maybe"), "nos": count("no"), "favorites": choices.iter().filter(|c| c.favorite).count(), "photographs": "none was moved, changed or deleted"}),
        )
    }

    fn read_selection(&self, path: &str) -> Result<Vec<Choice>, AutomationError> {
        let v: Value = serde_json::from_slice(&self.picture_bytes(path)?).map_err(|_| bad(format!("`{path}` is not a selection file")))?;
        if v["magicpicSelection"] != json!(VERSION) {
            return Err(bad(format!("`{path}` is not a selection file written by photos_select")));
        }
        serde_json::from_value(v["pictures"].clone()).map_err(|e| bad(format!("`{path}`: {e}")))
    }

    /// The pictures directly in `dir`, and whether the folder held more than were looked through.
    /// A name that is in several read roots is given by its whole path, or it would open the first
    /// root's picture twice.
    fn pictures_in(&self, dir: Option<&str>) -> Result<(Vec<String>, bool), AutomationError> {
        let v = self.list_files(dir.filter(|d| !d.is_empty()), MAX_FOUND)?;
        let entries = v["entries"].as_array().cloned().unwrap_or_default();
        let files = || entries.iter().filter(|e| e["kind"] == "file" && e["path"].as_str().is_some_and(is_picture));
        let mut names = std::collections::HashMap::new();
        files().for_each(|e| *names.entry(e["path"].as_str()).or_insert(0usize) += 1);
        let path = |e: &Value| {
            let twice = names.get(&e["path"].as_str()).is_some_and(|n| *n > 1);
            e[if twice { "absolutePath" } else { "path" }].as_str().map(str::to_owned)
        };
        Ok((files().filter_map(path).collect(), v["truncated"] == true))
    }

    /// The picture at `path` reduced: its id, its file's size and the thumbnail.
    fn thumb(&mut self, path: &str, side: u32) -> Result<(String, usize, Arc<Thumb>), AutomationError> {
        let bytes = self.picture_bytes(path)?;
        let key = (id_of(&bytes), side);
        if let Some(t) = self.thumbs.get(&key) {
            return Ok((key.0, bytes.len(), t.clone()));
        }
        let name = std::path::Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or(path);
        let doc = files::open_bytes_with_options(name, &bytes, &Default::default())?.document;
        let t = Arc::new(Thumb::of(&self.session, &doc, side)?);
        let held: usize = self.thumbs.values().map(|t| t.bytes()).sum();
        if self.thumbs.len() >= MAX_KEPT || held + t.bytes() > MAX_HELD {
            self.thumbs.clear();
        }
        self.thumbs.insert(key.clone(), t.clone());
        Ok((key.0, bytes.len(), t))
    }
}
