//! What an agent (or a person) needs to know to work on a photograph, told a piece at a time:
//! the way of working, the questions before each decision, what matters for each kind of
//! picture, how everyday words are usually meant, how to teach.
//!
//! Everything here is a question or a caution. It holds no recipe and no value to set.

mod genres;

use serde_json::{Value, json};

pub use genres::{GENRES, Genre};

use super::plan::state_word;
use super::record::{Experience, Record};
use super::{bad, known, opt, spec_always};
use crate::commands::CommandSpec;
use crate::{Result, Session};

const GUIDE: &str = "photo.guide";

/// The genre with this id.
pub fn genre(id: &str) -> Option<&'static Genre> {
    GENRES.iter().find(|g| g.id == id)
}

pub(crate) fn genre_ids() -> Vec<&'static str> {
    GENRES.iter().map(|g| g.id).collect()
}

pub(crate) fn genre_json(g: &Genre) -> Value {
    json!({
        "id": g.id, "name": g.en, "nameVi": g.vi, "intentions": g.intentions, "lookFor": g.look_for, "protect": g.protect, "light": g.light, "framing": g.framing,
        "color": g.color, "retouching": g.retouching, "commonMistakes": g.mistakes, "ethics": g.ethics, "output": g.output, "askAtTheEnd": g.ask,
        "note": "Points to consider, not a preset: this picture and this person come first.",
    })
}

const WORKFLOW: &[(&str, &str)] = &[
    (
        "begin",
        "photo.begin with the person's own words. Say what they said (`stated`) and what you assume (`assumed`). Ask only when the answer would change the picture and can't be seen.",
    ),
    (
        "look",
        "photo.view: the whole picture, first for what it is, not for faults. Then the seeing.view views (luminance, masses, shapes, lines, color) and full-size regions of what matters. photo.measure gives numbers to check an impression, not to replace it.",
    ),
    (
        "note",
        "photo.annotate: what you saw (observed) apart from what you make of it (interpretation), with places. Name the subject, the light, what supports, what distracts, and what must be protected (light, warmth, color, texture, identity, darkness, content, highlights).",
    ),
    (
        "choose",
        "Decide what the picture should do for its viewer that it does not do yet. If nothing: photo.finish noEdit. If several readings are good, photo.explore shows them side by side; it does not rank them.",
    ),
    (
        "plan",
        "photo.plan: as few operations as possible, each with a purpose. Global before local, light before colour, colour before detail; cleanup first, crop last. It is rehearsed on a copy and checked.",
    ),
    ("apply", "photo.view {\"show\":\"plan\"}, then photo.apply with expectRevision: real layers, one undo step, original untouched."),
    (
        "look again",
        "photo.view {\"show\":\"compare\"}, whole and then close up on every protected element. photo.review lists measured reasons to look and the questions to answer.",
    ),
    (
        "revise",
        "photo.revise changes only what is named. First try less: which operation would nobody miss? Two or three rounds are usual; if the last round made no clear difference, stop.",
    ),
    (
        "finish",
        "photo.finish, save the .pcraft master under a new name, export a flat copy, open it again and photo.check it. Tell the person in their words what changed, what was kept, and what they can ask next.",
    ),
];

const PRINCIPLES: &[&str] = &[
    "Look before measuring, and measure before claiming.",
    "Say “I see” only about a picture that was delivered to you. Numbers alone are “measured”.",
    "Darkness, blur, grain, a warm cast, a tilt or an empty space may be the picture. Ask what it does before removing it.",
    "No histogram, sharpness value or rule of composition is a goal.",
    "Light has a direction. Whatever is lifted, keep it.",
    "People stay themselves: no lighter skin, no other shape, no younger face unless they ask for that themselves, and then say what it changes.",
    "Work on layers with masks; the original stays under them and its file is never written over.",
    "When unsure between two strengths, take the lower and look again tomorrow, or after a look at something else.",
    "Leaving a good picture alone is a professional result.",
];

/// Before a decision, the questions to answer.
const DECISIONS: &[(&str, &[&str])] = &[
    (
        "editing",
        &[
            "What is the picture about, in one sentence?",
            "What already works and must survive?",
            "What would this person miss if it were gone?",
            "Does it need editing at all, or only one thing?",
        ],
    ),
    (
        "cropping",
        &[
            "What does the edge do now: hold, distract, or let the picture breathe?",
            "What is lost: place, scale, a relation, pixels for the final size?",
            "Is the space empty, or is it silence?",
            "Does it cut a hand, a foot, a gaze?",
        ],
    ),
    (
        "exposure",
        &[
            "Is it too dark, or is it a dark picture?",
            "Where is the light meant to be strongest?",
            "Which highlight must hold detail, and which may be white?",
            "What does an even lift do to the direction of light?",
        ],
    ),
    (
        "white balance",
        &[
            "Is this a cast, or the colour of the light that was there?",
            "What would a neutral version take away (sunset, candle, shade, stage)?",
            "Is there something neutral in the same light, and does skin agree?",
            "Is the light mixed, so that one correction can't be right everywhere?",
        ],
    ),
    ("saturation", &["Which one colour should speak?", "Would quietening the others do more than raising this one?", "What happens to skin?"]),
    (
        "retouching a person",
        &[
            "Did they ask, and for what exactly?",
            "Is it passing (a spot) or theirs (a scar, a line, a mole)?",
            "At full size, is skin still skin?",
            "Would they recognise themselves, and would their friends notice an edit?",
        ],
    ),
    (
        "sharpness",
        &["Is it soft by mistake, by movement, or by choice?", "Is there real detail to bring out, or only noise and edges?", "At which size will it be seen?"],
    ),
    (
        "blur",
        &[
            "What should lose attention, and does it stand behind the subject?",
            "Would darker or calmer do it more honestly than blurred?",
            "Do edges and depth stay believable?",
        ],
    ),
    (
        "finishing",
        &[
            "Did I look at the whole and at full size since the last change?",
            "Which operation could go without anyone missing it?",
            "Does it look like a good photograph or like an edited one?",
            "Did I do what they asked, in their words?",
        ],
    ),
];

/// Everyday requests: what they usually mean, and what not to do.
const PHRASES: &[(&str, &str, &str)] = &[
    (
        "Make this beautiful. / Làm ảnh này đẹp lên giúp mình.",
        "They trust you to look. Find what the picture is about and help that; often light, one distraction, a calmer colour.",
        "Do not turn everything up.",
    ),
    (
        "Make it pop. / Cho ảnh nổi bật hơn.",
        "Clearer separation of the subject from the rest: tone first, then one colour.",
        "Not saturation and clarity over the whole frame.",
    ),
    ("It's too dark. / Ảnh tối quá.", "Usually the face or the subject is too dark, not the evening.", "Do not open all shadows."),
    ("Make it look natural. / Tự nhiên thôi nhé.", "Fewer operations, texture kept, skin in its own colour.", "Not “no change”."),
    (
        "Ảnh đẹp nhưng da hơi giả, giữ màu như vậy và trả lại texture da tự nhiên.",
        "Keep the colour operations as they are; weaken or remove only what smoothed the skin.",
        "Do not start again, and do not touch the colour.",
    ),
    (
        "Make me look better. / Chỉnh mình đẹp hơn.",
        "Kinder light, a passing mark, a calmer background. Ask before anything on face or body.",
        "Never lighten skin or reshape on your own.",
    ),
    (
        "Da mình đen quá, làm sáng da giúp.",
        "Often the face is underexposed: bring light to it and keep its hue and warmth. Say what you did.",
        "Do not assume that lighter skin is the wish or the ideal.",
    ),
    (
        "Warmer / ấm hơn, cooler / lạnh hơn",
        "Change the colour of the light, more in the highlights than in the shadows; hold skin.",
        "Not an orange layer over everything.",
    ),
    (
        "Like a film / như phim",
        "Softer highlights, calmer colours, a palette of a few related hues, perhaps grain.",
        "Teal and orange is one look, not the meaning.",
    ),
    ("A bit less. / Bớt lại một chút.", "photo.revise {\"overall\":0.7}, or only the operation they mean if they name it.", "Do not change the direction."),
    (
        "I don't like it. / Mình không thích.",
        "Ask for one word: too strong, too dark, wrong mood, not me? Meanwhile show the original beside it.",
        "Do not defend it.",
    ),
    (
        "Remove this. / Xóa cái này.",
        "Look at what is behind it. Repair on its own layer and check at full size.",
        "Not in documentary use, and never silently.",
    ),
    ("Black and white. / Chuyển đen trắng.", "Decide how each colour should turn into a tone; show two readings if both are good.", "Not desaturation."),
    ("Which one is best? / Tấm nào đẹp nhất?", "Say what each does and which fits their purpose, with the reason.", "No scores."),
];

fn coach() -> Value {
    json!({
        "justDoIt": "Work through quietly. Answer with the result and two or three sentences: what was changed, what was kept, what they can ask for next.",
        "showMe": "Offer two to four different directions (photo.explore), each with one sentence on what it makes of the picture. Let them choose or mix; then plan.",
        "teachMe": "One idea at a time, always about their own picture: point to a place, ask what they see there, show it (a view, a compare), then name the term. Three things per picture are enough. End with one small exercise for the next time they take a photograph.",
        "words": "Say “light from the window falls off to the right”, not “the luminance gradient”. Explain a term once, when it helps them to see.",
        "exercises": [
            "Photograph the same cup by a window from four sides and say what the light did.",
            "Take one picture, then the same with half as much in it.",
            "Find a scene where the darkness matters and leave it dark.",
            "Look at a picture for a full minute before naming anything to fix.",
        ],
        "neverSay": ["a score", "“wrong” about a choice they made on purpose", "that a rule was broken, without what it did to the picture"],
    })
}

fn delivery() -> Value {
    json!({
        "master": "Save as .pcraft (or .psd) with a new name: every layer and this record stay editable.",
        "screens": "JPEG, quality 85 to 92, sRGB with its profile, long side 2048 for sharing; original pixels for keeping.",
        "print": "TIFF or high-quality JPEG in the profile the printer asks for; make a small proof of dark pictures.",
        "transparency": "PNG; JPEG has none.",
        "privacy": "Camera data can hold the place where it was taken. Before sharing pictures of homes, children or rare animals, leave it out: doc_export with metadata \"noLocation\" or \"none\" (in the running app: image.duplicate, photo.cleanMetadata in the copy, save it under a new name, close it). Placed originals (smart objects) keep their own data in a layered file, so send a flat copy.",
        "check": "Open the exported file and photo.check {\"master\":index,\"expect\":{…}}: size, profile and picture. A lossy copy is close, never equal.",
        "neverOver": "Never write over the original file.",
    })
}

fn choosing() -> Value {
    json!({
        "steps": [
            "Ask what the pictures are for, and about how many, unless it was said",
            "photos_sheet page by page (headless mode; in the running app open them and use photo.series): first look at the pictures, then at the numbers",
            "Where several belong together, open the close ones (doc_open) and compare eyes, hands and the moment with photo.view {\"region\":…}",
            "Write the result with photos_select: pick, maybe or no, and a reason a person understands",
            "Go through the maybes with them",
        ],
        "careful": [
            "Sharpest is not best: the moment decides, then the light, then the technique",
            "A blurred or dark picture of someone they love is a maybe, never a silent no",
            "Say how many you looked at, and which files could not be read",
            "Nothing is deleted or moved, by you or by the tools",
        ],
        "series": [
            "photo.series shows which open pictures share a light and which stand apart",
            "One intention, not one set of numbers: develop one picture of each group, then give the others their own values",
        ],
    })
}

fn without_vision() -> Value {
    json!({
        "say": "Tell the person plainly that you can't look at pictures in this connection, and what that means: you can measure and carry out, they have to judge.",
        "do": [
            "photo.begin {\"vision\":false}: then nothing can be recorded as observed without a measurement, and no verdict is taken",
            "photo.measure for tones, colour, light, detail and faces found by the detector (a box and a score, not who or what)",
            "Ask them what the picture shows, what matters and where it is; record their answer as an interpretation",
            "Prefer one or two mild global operations; no retouching, no cleanup, no crop you can't check",
            "Hand over with the request to look at it, and offer to revise in their words",
        ],
    })
}

const TOPICS: &[&str] =
    &["overview", "workflow", "principles", "decisions", "genres", "genre", "phrases", "masks", "operations", "coach", "choosing", "delivery", "withoutVision"];

fn list(items: &[(&str, &str)]) -> Value {
    json!(items.iter().map(|(k, v)| json!({"step": k, "do": v})).collect::<Vec<_>>())
}

pub fn topic_json(topic: &str, id: Option<&str>) -> Option<Value> {
    Some(match topic {
        "overview" => json!({
            "idea": "Everyone can cook: a person without photographic knowledge says what they wish for, and the agent does what a thoughtful photographer would: look, understand, protect, change little, look again.",
            "fastPath": "A plain request (“crop to a square”, “a bit brighter”) needs no brief: do it with the ordinary command on a new layer, look at the result, answer.",
            "workflow": list(WORKFLOW),
            "principles": PRINCIPLES,
            "topics": TOPICS,
        }),
        "workflow" => json!({"workflow": list(WORKFLOW)}),
        "principles" => json!({"principles": PRINCIPLES}),
        "decisions" => json!({"beforeYouDecideOn": DECISIONS.iter().map(|(k, q)| json!({"decision": k, "ask": q})).collect::<Vec<_>>()}),
        "genres" => json!({"genres": GENRES.iter().map(|g| json!({"id": g.id, "name": g.en, "nameVi": g.vi, "intentions": g.intentions})).collect::<Vec<_>>()}),
        "genre" => genre_json(genre(id?)?),
        "phrases" => {
            json!({"requests": PHRASES.iter().map(|(a, b, c)| json!({"said": a, "usuallyMeans": b, "careful": c})).collect::<Vec<_>>(), "note": "Usual meanings. The picture and the person may mean something else."})
        }
        "masks" => json!({
            "expression": super::mask::HELP,
            "advice": [
                "A box is a region, not an outline: give it a feather, or limit it with \"light\" or \"color\" inside \"all\"",
                "To follow an outline, intersect a loose polygon with a tone or colour range, then \"refine\"",
                "Keep faces out with {\"subtract\":[…,{\"element\":\"face\",\"feather\":\"2%\"}]}",
                "Look at every mask: photo.view {\"show\":\"mask\",\"operation\":id}",
            ],
            "examples": [
                {"all": [{"ellipse": [820, 400, 600, 800], "feather": "4%"}, {"light": [10, 60], "falloff": 15}]},
                {"all": [{"box": [0, 0, 6000, 1800], "feather": "5%"}, {"color": {"at": [3000, 400]}, "range": 35}], "refine": "1%"},
            ],
        }),
        "operations" => json!({
            "kinds": super::plan::ADJUSTMENTS.iter().map(|(k, p)| json!({"kind": k, "params": p, "docs": format!("command_list filter \"layer.newAdjustmentLayer.{k}\"")})).collect::<Vec<_>>(),
            "others": {
                "cleanup": "{\"strokes\":[[[x,y],…],…] or \"points\":[[x,y],…],\"size\":px}: fills the place from its surroundings, on a new layer",
                "filter": "{\"filter\":\"filter.sharpen.unsharpMask\",…}: an editable smart filter on a merged copy, usually with a mask and part opacity",
                "commands": "\"steps\": ordinary commands that make their own layers",
                "crop": "{\"x\",\"y\",\"width\",\"height\",\"angle\"}: the cut pixels are kept",
            },
            "order": "cleanup, then light, colour and detail, then crop",
        }),
        "coach" => coach(),
        "choosing" => choosing(),
        "delivery" => delivery(),
        "withoutVision" => without_vision(),
        _ => return None,
    })
}

/// What a client that has not begun should do.
pub(crate) fn first_steps() -> Vec<String> {
    vec![
        "photo.begin {\"request\":\"the person's words\"}".into(),
        "photo.view, then photo.annotate what you see".into(),
        "photo.guide for the way of working".into(),
    ]
}

/// What to do next, read from what was done.
pub(crate) fn next_steps(r: &Record, s: &Session) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    let Some(st) = s.active() else { return v };
    let states: Vec<&str> = r.plans.iter().map(|p| state_word(p, &st.doc)).collect();
    if !r.brief.vision {
        v.push("Nobody here can look at images: photo.guide {\"topic\":\"withoutVision\"}".into());
    }
    if r.outcome.is_some() {
        v.push("Finished. If the person answers, photo.revise with their words in `said`".into());
        return v;
    }
    if states.iter().any(|x| matches!(*x, "applied" | "partly")) {
        v.push("photo.view {\"show\":\"compare\"}, then close up on every protected element".into());
        v.push("photo.review, then photo.revise what does not hold, or photo.finish".into());
        return v;
    }
    if let Some(p) = r.plans.iter().rev().find(|p| p.applied.is_empty()) {
        v.push(format!("`{0}` waits: photo.view {{\"show\":\"plan\",\"plan\":\"{0}\"}}, then photo.apply", p.id));
        return v;
    }
    if r.observations.is_empty() && r.elements.is_empty() {
        if r.brief.vision {
            v.push("Look: photo.view whole, seeing.view {\"view\":\"luminance\"}, a full-size region; then photo.annotate".into());
        }
    } else if !r.elements.iter().any(|e| !e.protect.is_empty()) {
        v.push("Name what must be protected: photo.annotate {\"elements\":[{…,\"protect\":[…]}]}".into());
    }
    if r.brief.genre.is_none() {
        v.push("If the kind of picture is clear, photo.begin {\"genre\":…} brings its points to consider".into());
    }
    v.push(match r.brief.experience {
        Experience::ShowMe => "They want to choose: photo.explore with two to four different directions".into(),
        Experience::TeachMe => "They want to learn: photo.guide {\"topic\":\"coach\"}".into(),
        Experience::JustDoIt => "Decide what the picture needs, if anything: photo.plan, or photo.finish {\"outcome\":\"noEdit\"}".into(),
    });
    v
}

fn guide(_: &mut Session, p: &Value) -> Result<Value> {
    known(GUIDE, p, &["topic", "genre"])?;
    let id: Option<String> = opt(GUIDE, p, "genre")?;
    let topic: String = opt(GUIDE, p, "topic")?.unwrap_or_else(|| if id.is_some() { "genre".into() } else { "overview".into() });
    if let Some(g) = &id
        && genre(g).is_none()
    {
        return Err(bad(GUIDE, format!("unknown genre `{g}`: {}", genre_ids().join(", "))));
    }
    topic_json(&topic, id.as_deref()).ok_or_else(|| {
        if topic == "genre" {
            bad(GUIDE, format!("pass `genre`: {}", genre_ids().join(", ")))
        } else {
            bad(GUIDE, format!("unknown topic `{topic}`: {}", TOPICS.join(", ")))
        }
    })
}

pub(crate) fn specs() -> Vec<CommandSpec> {
    vec![spec_always(
        GUIDE,
        "Photographic Guide",
        r##"{"topic":"overview|workflow|principles|decisions|genres|genre|phrases|masks|operations|coach|choosing|delivery|withoutVision"="overview","genre":"family|children|portraits|wedding|street|documentary|travel|landscape|architecture|real-estate|food|product|fashion|sports|wildlife|macro|night|concert|smartphone|fine-art|black-and-white|historical-restoration|social-media|professional-headshots"?} → the topic as JSON (how to develop a photograph with the photo.* commands, the questions before each decision, what matters for a kind of picture, what everyday requests usually mean in English and Vietnamese, how to teach; questions and cautions, no presets; needs no document)"##,
        guide,
    )]
}
