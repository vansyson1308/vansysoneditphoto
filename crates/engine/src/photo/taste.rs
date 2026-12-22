//! What a person likes, if they want it remembered.
//!
//! Nothing is learned silently. An entry is made only by a call that says the person agreed, it
//! keeps the words it came from, and it can be shown, corrected, exported and deleted. It lives
//! in the running session; it leaves it only when the person asks for the text (`export`), and
//! comes back when they give it (`import`). It describes taste in pictures, never people: no
//! faces, no measurements of anyone.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::record::check_id;
use super::{bad, clip_text, known, opt, spec_always};
use crate::commands::CommandSpec;
use crate::{Result, Session};

const TASTE: &str = "photo.taste";
const VERSION: u32 = 1;
const MOST: usize = 100;

/// Where an entry came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Source {
    /// The person said it.
    Said,
    /// They chose it over something else.
    Chose,
    /// They corrected a result.
    Corrected,
    /// They showed a picture they like.
    Reference,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Scope {
    /// For everything they do.
    Person,
    /// For the work of this session only: left out of an export unless asked for.
    Project,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Entry {
    pub id: String,
    /// What they like, in a sentence: "warm evenings stay warm".
    pub likes: String,
    pub source: Source,
    /// Their own words, if there were any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub words: Option<String>,
    /// Only for this kind of picture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub genre: Option<String>,
    #[serde(default = "person")]
    pub scope: Scope,
}

fn person() -> Scope {
    Scope::Person
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Taste {
    pub magicpic_taste: u32,
    #[serde(default)]
    pub entries: Vec<Entry>,
}

impl Taste {
    fn new() -> Self {
        Taste { magicpic_taste: VERSION, entries: Vec::new() }
    }

    /// What bears on a picture of `genre`.
    pub(crate) fn hints(&self, genre: Option<&str>) -> Value {
        let fits: Vec<&Entry> = self.entries.iter().filter(|e| e.genre.is_none() || e.genre.as_deref() == genre).collect();
        json!({"entries": fits, "note": "Earlier preferences the person agreed to keep. What they say now, and what this picture needs, come first."})
    }
}

fn check(e: &mut Entry) -> Result<()> {
    check_id(TASTE, &e.id)?;
    if e.likes.trim().is_empty() {
        return Err(bad(TASTE, "`likes` must say something"));
    }
    e.likes = clip_text(&e.likes, 300);
    e.words = e.words.as_deref().map(|w| clip_text(w, 500));
    if let Some(g) = &e.genre
        && super::guide::genre(g).is_none()
    {
        return Err(bad(TASTE, format!("unknown genre `{g}`: {}", super::guide::genre_ids().join(", "))));
    }
    Ok(())
}

fn taste(s: &mut Session, p: &Value) -> Result<Value> {
    known(TASTE, p, &["action", "entry", "id", "agreed", "profile", "projectToo"])?;
    let action: String = opt(TASTE, p, "action")?.unwrap_or_else(|| "show".into());
    let agreed = opt::<bool>(TASTE, p, "agreed")?.unwrap_or(false);
    let consent = || {
        if agreed { Ok(()) } else { Err(bad(TASTE, "remembering needs the person's yes: ask them, and pass \"agreed\": true only when they said so")) }
    };
    match action.as_str() {
        "show" => {}
        "remember" => {
            consent()?;
            let mut e: Entry = opt(TASTE, p, "entry")?.ok_or_else(|| bad(TASTE, "pass `entry`: {\"id\",\"likes\",\"source\"}"))?;
            check(&mut e)?;
            let t = s.photo.taste.get_or_insert_with(Taste::new);
            if let Some(x) = t.entries.iter_mut().find(|x| x.id == e.id) {
                *x = e;
            } else if t.entries.len() >= MOST {
                return Err(bad(TASTE, format!("at most {MOST} entries: forget one first")));
            } else {
                t.entries.push(e);
            }
        }
        "forget" => match opt::<String>(TASTE, p, "id")? {
            Some(id) => {
                let gone = s.photo.taste.as_mut().is_some_and(|t| {
                    let n = t.entries.len();
                    t.entries.retain(|e| e.id != id);
                    t.entries.len() < n
                });
                if !gone {
                    return Err(bad(TASTE, format!("nothing is remembered under `{id}`")));
                }
            }
            None => s.photo.taste = None,
        },
        "export" => {
            let mut t = s.photo.taste.clone().unwrap_or_else(Taste::new);
            if !opt::<bool>(TASTE, p, "projectToo")?.unwrap_or(false) {
                t.entries.retain(|e| e.scope == Scope::Person);
            }
            let text = serde_json::to_string_pretty(&t).map_err(|e| bad(TASTE, e.to_string()))?;
            return Ok(json!({"profile": t, "text": text, "note": "Give this to the person; it is theirs. MagicPic wrote it nowhere."}));
        }
        "import" => {
            consent()?;
            let v = match p.get("profile") {
                Some(Value::String(t)) => serde_json::from_str(t).map_err(|e| bad(TASTE, format!("`profile`: {e}")))?,
                Some(v) if v.is_object() => v.clone(),
                _ => return Err(bad(TASTE, "pass `profile`, as exported")),
            };
            let mut t: Taste = serde_json::from_value(v).map_err(|e| bad(TASTE, format!("`profile`: {e}")))?;
            if t.magicpic_taste != VERSION || t.entries.len() > MOST {
                return Err(bad(TASTE, format!("`profile` must be version {VERSION} with at most {MOST} entries")));
            }
            for e in &mut t.entries {
                check(e)?;
            }
            s.photo.taste = Some(t);
        }
        a => return Err(bad(TASTE, format!("unknown action `{a}`: show, remember, forget, export, import"))),
    }
    let t = s.photo.taste.as_ref();
    Ok(json!({"remembered": t.map(|t| &t.entries), "kept": "in this session only; \"export\" gives the person the text to keep"}))
}

pub(crate) fn specs() -> Vec<CommandSpec> {
    vec![spec_always(
        TASTE,
        "Photographic Taste",
        r##"{"action":"show|remember|forget|export|import"="show","entry":{"id":str,"likes":str ("warm evenings stay warm"),"source":"said|chose|corrected|reference","words":str?,"genre":id?,"scope":"person|project"="person"}? (remember; the same id corrects it),"id":str? (forget one; without it, everything),"agreed":bool=false (the person said yes: needed to remember and to import),"profile":json|str? (import),"projectToo":bool=false (export)} → {remembered:[entry],kept} | {profile,text} (what the person likes, kept only with their consent and only in this session; photo.begin returns what fits; needs no document)"##,
        taste,
    )]
}
