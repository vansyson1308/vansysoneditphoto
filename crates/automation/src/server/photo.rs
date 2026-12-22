//! The photographic workflow over MCP: `photo.*` pictures as image content, contact sheets and
//! selections, starter prompts and the guide as resources.
use magicpic_engine::photo::guide;
use rmcp::model::{CallToolResult, ContentBlock as Content, GetPromptResult, ListPromptsResult, Prompt, PromptArgument, PromptMessage, Role};
use schemars::JsonSchema;
use serde::Deserialize;

use super::{AutomationError, MagicpicMcp, McpError, Value, bounded_tool_result, check_png, fail, json, ok_json};
use crate::photos::{Choice, Sheet};

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SheetParams {
    /// The pictures of this folder, by name (default: of the read roots themselves).
    #[serde(default)]
    pub dir: Option<String>,
    /// Or exactly these files.
    #[serde(default)]
    pub paths: Option<Vec<String>>,
    /// Or the picks and maybes of a file written by `photos_select`.
    #[serde(default)]
    pub selection: Option<String>,
    /// Skip this many (`nextOffset` of the last sheet).
    #[serde(default)]
    pub offset: Option<u32>,
    /// Pictures on the sheet, 1 to 24 (default 12).
    #[serde(default)]
    pub limit: Option<u32>,
    /// Longest side of each picture in pixels, 96 to 640 (default 256).
    #[serde(default)]
    pub max_side: Option<u32>,
    /// "jpeg" (default, smaller) or "png".
    #[serde(default)]
    pub format: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChoiceParams {
    /// The picture's `path`, as `photos_sheet` gave it.
    pub path: String,
    /// "pick", "maybe" or "no". A "no" stays where it is.
    pub choice: String,
    /// One of the person's favourites.
    #[serde(default)]
    pub favorite: bool,
    /// Why, in one sentence a person understands.
    pub reason: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SelectionParams {
    /// A new file below the write root, ending in .json. Never written over.
    pub file: String,
    /// What the selection is for.
    #[serde(default)]
    pub note: Option<String>,
    /// In the order they should be seen.
    pub pictures: Vec<ChoiceParams>,
}

/// The guide topics that are resources too, and what each is.
const TOPICS: [(&str, &str); 6] = [
    ("workflow", "How to develop a photograph: look, understand, protect, explore, plan, review, revise, deliver."),
    ("principles", "How to look at a photograph and when to leave it alone."),
    ("decisions", "Questions to answer before editing, cropping, exposing, colouring, retouching and finishing."),
    ("masks", "The mask expressions of a plan, with examples."),
    ("genres", "24 kinds of photograph and what matters in each."),
    ("phrases", "What people say, in English and Vietnamese, and what it may mean."),
];
const GUIDE: &str = "magicpic://photo/";

pub(super) fn resources() -> Vec<Value> {
    TOPICS
        .iter()
        .map(|(id, what)| json!({"uri": format!("{GUIDE}{id}"), "name": format!("photo-{id}"), "title": format!("Photography guide: {id}"), "mimeType": "application/json", "description": what}))
        .collect()
}

/// The guide topic a resource URI names.
pub(super) fn resource(uri: &str) -> Option<Value> {
    let id = uri.strip_prefix(GUIDE)?;
    TOPICS.iter().any(|t| t.0 == id).then(|| guide::topic_json(id, None))?
}

fn prompt(name: &str, title: &str, description: &str, arguments: &[(&str, &str, bool)]) -> Prompt {
    let arguments = arguments
        .iter()
        .map(|(name, what, required)| {
            let mut a = PromptArgument::new(*name);
            a.description = Some((*what).to_owned());
            a.required = Some(*required);
            a
        })
        .collect();
    let mut p = Prompt::new(name, Some(description), Some(arguments));
    p.title = Some(title.to_owned());
    p
}

pub(super) fn prompts() -> ListPromptsResult {
    ListPromptsResult::with_all_items(vec![
        prompt(
            "develop_photo",
            "Make this photo beautiful",
            "Look at a photograph, understand it, and develop it with care on editable layers.",
            &[
                ("photo", "File name or path; without it, the open picture or the newest in the folder", false),
                ("wish", "What you would like, in your own words and language", false),
                ("experience", "justDoIt (default), showMe (see different directions first) or teachMe (learn while it happens)", false),
            ],
        ),
        prompt(
            "choose_photos",
            "Help me choose",
            "Look through a folder together and write down which pictures to keep, and why. Nothing is deleted.",
            &[("folder", "The folder to look through", false), ("purpose", "What the pictures are for, and how many", false)],
        ),
        prompt(
            "review_photo",
            "What do you see?",
            "Look at a photograph and talk about it. Nothing is changed.",
            &[("photo", "File name or path; without it, the open picture", false)],
        ),
    ])
}

pub(super) fn get_prompt(name: &str, arguments: &serde_json::Map<String, Value>) -> Result<GetPromptResult, McpError> {
    let given = |k: &str| arguments.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty());
    let photo =
        given("photo").map_or_else(|| "the open picture, or the newest one files_list finds if none is open".to_owned(), |p| format!("the photograph `{p}`"));
    let text = match name {
        "develop_photo" => {
            let experience = match given("experience") {
                None => "justDoIt",
                Some(e @ ("justDoIt" | "showMe" | "teachMe")) => e,
                Some(e) => return Err(McpError::invalid_params(format!("`experience` must be justDoIt, showMe or teachMe, not `{e}`"), None)),
            };
            format!(
                "Please develop {photo} in MagicPic. What I would like: {}\n\nExperience: {experience}. Start with photo.guide (topic \"workflow\") through command_run, look at the picture before you decide anything, keep the original untouched, look again after every change, and stop when it is good, also if that means changing nothing. Tell me at the end, in my language and in ordinary words, what you changed and what you left alone.",
                given("wish").unwrap_or("make it beautiful")
            )
        }
        "choose_photos" => format!(
            "Please help me choose photographs from {}. They are for: {}\n\nUse photos_sheet to look through all of them page by page, open the close ones before deciding between them, and write the result with photos_select, a reason for each. Keep the imperfect ones that hold a moment as maybes and ask me about them. Don't delete, move or edit anything.",
            given("folder").map_or_else(|| "the folder you can read".to_owned(), |f| format!("the folder `{f}`")),
            given("purpose").unwrap_or("myself; ask me if you need to know more")
        ),
        "review_photo" => format!(
            "Please look at {photo} in MagicPic and tell me what you see: what it is about, how the light, colour and frame serve that, what is good and should stay, and at most two things that could make it stronger. Look at the whole picture and at least one part close up (photo.view). Say what you measured and what is your reading. Change nothing."
        ),
        other => return Err(McpError::invalid_params(format!("unknown prompt `{other}`"), None)),
    };
    Ok(GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)]))
}

/// A command result that holds a picture, as an image the model sees and its JSON beside it.
pub(super) fn with_picture(v: Value) -> Result<CallToolResult, Value> {
    let (Some(data), Some(mime)) = (v.get("base64").and_then(Value::as_str), v.get("mime").and_then(Value::as_str)) else {
        return Err(v);
    };
    // Base64 is 4 characters per 3 bytes: the same ceiling as a PNG preview.
    if let Err(e) = check_png(data.len() / 4 * 3) {
        return Ok(fail(format!("the picture is too large for one reply ({e}); pass a smaller `maxSide`, a `region`, or `format: \"jpeg\"`")));
    }
    let image = Content::image(data.to_string(), mime.to_string());
    let mut note = v;
    if let Some(o) = note.as_object_mut() {
        o.remove("base64");
    }
    Ok(bounded_tool_result(CallToolResult::success(vec![image, Content::text(note.to_string())])))
}

impl MagicpicMcp {
    pub(super) async fn sheet(&self, p: SheetParams) -> CallToolResult {
        let png = match p.format.as_deref() {
            None | Some("jpeg") => false,
            Some("png") => true,
            Some(_) => return fail("`format` must be \"jpeg\" or \"png\""),
        };
        let (limit, side) = (p.limit.unwrap_or(12), p.max_side.unwrap_or(256));
        if !(1..=24).contains(&limit) || !(96..=640).contains(&side) {
            return fail("`limit` must be 1 to 24 and `max_side` 96 to 640");
        }
        let sheet = Sheet { paths: p.paths, dir: p.dir, selection: p.selection, offset: p.offset.unwrap_or(0) as usize, limit: limit as usize, side, png };
        match self.headless_op(move |h| h.photos_sheet(&sheet)).await {
            None => only_headless("photos_sheet"),
            Some(Err(e)) => fail(e),
            Some(Ok(v)) => with_picture(v).unwrap_or_else(|v| ok_json(&v)),
        }
    }

    pub(super) async fn select(&self, p: SelectionParams) -> CallToolResult {
        let choices: Vec<Choice> = p.pictures.into_iter().map(|c| Choice { path: c.path, choice: c.choice, favorite: c.favorite, reason: c.reason }).collect();
        match self.headless_op(move |h| h.photos_select(&p.file, p.note.as_deref().unwrap_or(""), &choices)).await {
            None => only_headless("photos_select"),
            Some(Err(e)) => fail(e),
            Some(Ok(v)) => ok_json(&v),
        }
    }

    /// `expect_revision` and `expect_document` for a `photo.*` command: the edits have their own
    /// guard, and it reads the picture too.
    pub(super) fn photo_guard(id: &str, params: &mut Value, revision: Option<u64>, document: Option<u64>) -> Result<(), AutomationError> {
        if revision.is_none() && document.is_none() {
            return Ok(());
        }
        if !matches!(id, "photo.apply" | "photo.revise" | "photo.cleanMetadata") {
            return Err(AutomationError::BadRequest(format!(
                "`expect_revision` and `expect_document` guard edits; `{id}` is not one (photo.apply, photo.revise and photo.cleanMetadata are)"
            )));
        }
        let Some(o) = params.as_object_mut() else { return Err(AutomationError::BadRequest("`params` must be an object".into())) };
        for (key, v) in [("expectRevision", revision), ("expectDocument", document)] {
            if let Some(v) = v {
                o.insert(key.into(), json!(v));
            }
        }
        Ok(())
    }
}

fn only_headless(name: &str) -> CallToolResult {
    fail(format!(
        "`{name}` reads folders and works in headless mode; in bridge mode open the pictures in the app and compare them with command_run photo.series"
    ))
}

/// Decoding check for tests of picture results.
#[cfg(test)]
fn bytes_of(data: &str) -> Vec<u8> {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.decode(data).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_become_images_and_other_results_stay() {
        let r = with_picture(json!({"mime": "image/png", "base64": "QUJD", "width": 3})).unwrap();
        let image = r.content.iter().find_map(|c| c.as_image()).unwrap();
        assert_eq!((bytes_of(&image.data).as_slice(), image.mime_type.as_str()), (b"ABC".as_slice(), "image/png"));
        let note: Value = serde_json::from_str(&r.content[1].as_text().unwrap().text).unwrap();
        assert_eq!(note, json!({"mime": "image/png", "width": 3}));
        assert_eq!(with_picture(json!({"a": 1})).unwrap_err(), json!({"a": 1}));
        assert_eq!(with_picture(json!({"mime": "image/png", "base64": "A".repeat(12 << 20)})).unwrap().is_error, Some(true));
    }

    #[test]
    fn every_prompt_and_resource_answers() {
        for p in prompts().prompts {
            let r = get_prompt(&p.name, &Default::default()).unwrap();
            assert_eq!(r.messages.len(), 1);
        }
        assert!(get_prompt("beautify", &Default::default()).is_err());
        let bad: Value = json!({"experience": "best"});
        assert!(get_prompt("develop_photo", bad.as_object().unwrap()).is_err());
        for r in resources() {
            assert!(resource(r["uri"].as_str().unwrap()).is_some(), "{r}");
        }
        assert!(resource("magicpic://photo/secrets").is_none());
    }
}
