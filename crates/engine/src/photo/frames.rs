//! Framing: a few crops, each made for a reason and saying what it would gain and lose.
//!
//! They are worked out from the subject's place, the direction it looks in and the shape asked
//! for, so the same question gives the same frames. Which one is right is not decided here; that
//! none is needed is always the first answer.

use magicpic_algo::photo::{Aspect, round};
use magicpic_algo::seeing::Frame;
use magicpic_doc::Document;
use serde_json::{Value, json};

use super::look;
use super::record::{Record, Role, here};
use super::{bad, known, opt, spec};
use crate::commands::CommandSpec;
use crate::{EngineError, Result, Session};

const FRAMES: &str = "photo.frames";
/// Smallest share of the picture's pixels a frame may keep.
const LEAST: f64 = 0.12;

/// A box as left, top, right, bottom.
type Edges = [f64; 4];

struct Idea {
    id: &'static str,
    why: String,
    frame: Frame,
}

/// The frame of `aspect` and `height` with the subject's centre at (`ax`, `ay`) of it, pushed
/// back inside the canvas.
fn placed(canvas: [f64; 2], aspect: f64, height: f64, center: [f64; 2], ax: f64, ay: f64) -> Frame {
    let mut h = height.min(canvas[1]);
    let mut w = h * aspect;
    if w > canvas[0] {
        w = canvas[0];
        h = w / aspect;
    }
    let (w, h) = (w.round().max(1.0), h.round().max(1.0));
    let x = (center[0] - w * ax).clamp(0.0, (canvas[0] - w).max(0.0)).round();
    let y = (center[1] - h * ay).clamp(0.0, (canvas[1] - h).max(0.0)).round();
    Frame { x: x as u32, y: y as u32, width: w.min(canvas[0] - x).max(1.0) as u32, height: h.min(canvas[1] - y).max(1.0) as u32 }
}

fn edges(f: Frame) -> Edges {
    [f64::from(f.x), f64::from(f.y), f64::from(f.x) + f64::from(f.width), f64::from(f.y) + f64::from(f.height)]
}

/// Share of `b` inside `f`.
fn inside(b: Edges, f: Edges) -> f64 {
    let area = ((b[2] - b[0]) * (b[3] - b[1])).max(1.0);
    (b[2].min(f[2]) - b[0].max(f[0])).max(0.0) * (b[3].min(f[3]) - b[1].max(f[1])).max(0.0) / area
}

/// The recorded elements and their boxes on this canvas.
fn boxes(s: &Session, doc: &Document, r: Option<&Record>, unplaced: &mut Vec<String>) -> Result<Vec<(String, Role, bool, Edges)>> {
    let Some(r) = r else { return Ok(Vec::new()) };
    let shot = look::shot(FRAMES, doc, None, 512)?;
    let size = [f64::from(doc.size.width), f64::from(doc.size.height)];
    Ok(r.elements
        .iter()
        .filter_map(|e| {
            let b = super::mask::element_on(FRAMES, s, doc, r, e, &shot).ok().and_then(|m| super::review::bounds_of(&m, &shot, size));
            let Some(b) = b else {
                if !e.protect.is_empty() {
                    unplaced.push(e.id.clone());
                }
                return None;
            };
            Some((e.id.clone(), e.role, !e.protect.is_empty(), [b[0], b[1], b[0] + b[2], b[1] + b[3]]))
        })
        .collect())
}

fn ideas(canvas: [f64; 2], subject: Edges, looking: &str, aspects: &[(String, f64)]) -> Vec<Idea> {
    let mut out: Vec<Idea> = Vec::new();
    let c = [(subject[0] + subject[2]) / 2.0, (subject[1] + subject[3]) / 2.0];
    let (sw, sh) = (subject[2] - subject[0], subject[3] - subject[1]);
    // Room in front of the gaze: the subject stands on the side it looks away from.
    let side = match looking {
        "left" => 0.64,
        "right" => 0.36,
        _ => 0.5,
    };
    for (name, a) in aspects {
        let around = |k: f64| (sh * k).max(sw * k / a);
        let mut add = |id: &'static str, why: String, frame: Frame| {
            out.push(Idea { id, why: if aspects.len() > 1 { format!("{why} ({name})") } else { why }, frame });
        };
        add("closer", "The subject fills the frame; the surroundings stop competing.".into(), placed(canvas, *a, around(1.45), c, side, 0.5));
        add("room", "The subject keeps its place in its surroundings, with the edges calmer.".into(), placed(canvas, *a, around(2.4), c, side, 0.5));
        if looking == "left" || looking == "right" {
            add(
                "looking-room",
                format!("Space on the {looking}, where the subject looks; the picture gets somewhere to go."),
                placed(canvas, *a, around(2.0), c, if looking == "left" { 0.7 } else { 0.3 }, 0.48),
            );
        } else {
            add(
                "left-third",
                "The subject left of the middle; the right side becomes part of the story.".into(),
                placed(canvas, *a, around(2.1), c, 0.34, 0.5),
            );
            add(
                "right-third",
                "The subject right of the middle; the left side becomes part of the story.".into(),
                placed(canvas, *a, around(2.1), c, 0.66, 0.5),
            );
        }
        // Headroom: the top edge a tenth of the subject above it.
        let h = around(1.9).min(canvas[1]);
        let top = (subject[1] - h * 0.08).max(0.0);
        add("less-headroom", "Less empty space above; the subject stands higher and closer.".into(), placed(canvas, *a, h, [c[0], top], side, 0.0));
        add(
            "largest",
            format!("The largest frame of this shape, kept around the subject: only what {name} needs is given up."),
            placed(canvas, *a, f64::INFINITY, c, side, 0.5),
        );
    }
    out
}

fn frames(s: &mut Session, p: &Value) -> Result<Value> {
    known(FRAMES, p, &["subject", "aspect", "looking", "count", "maxSide", "format", "quality"])?;
    let st = s.active().ok_or(EngineError::NoDocument)?;
    let doc = st.doc.clone();
    let record = super::record::load(&doc)?;
    let canvas = [f64::from(doc.size.width), f64::from(doc.size.height)];
    let mut unplaced = Vec::new();
    let known_boxes = boxes(s, &doc, record.as_ref(), &mut unplaced)?;
    let subject = match p.get("subject") {
        None | Some(Value::Null) => known_boxes.iter().find(|b| b.1 == Role::Subject).map(|b| b.3).ok_or_else(|| {
            bad(FRAMES, "say what the picture is about: \"subject\":[x,y,width,height] in document pixels, or record an element with the role \"subject\" (photo.annotate)")
        })?,
        Some(Value::String(id)) => known_boxes.iter().find(|b| b.0 == *id).map(|b| b.3).ok_or_else(|| bad(FRAMES, format!("no element `{id}` on this canvas")))?,
        Some(v) => {
            let [x, y, w, h] = serde_json::from_value::<[f64; 4]>(v.clone()).map_err(|_| bad(FRAMES, "`subject` is an element id or [x, y, width, height]"))?;
            let e = [x.max(0.0), y.max(0.0), (x + w).min(canvas[0]), (y + h).min(canvas[1])];
            if !e.iter().all(|v| v.is_finite()) || e[2] - e[0] < 1.0 || e[3] - e[1] < 1.0 {
                return Err(bad(FRAMES, "`subject` lies outside the picture or is empty"));
            }
            e
        }
    };
    let looking: String = opt(FRAMES, p, "looking")?.unwrap_or_else(|| "viewer".into());
    if !["left", "right", "viewer"].contains(&looking.as_str()) {
        return Err(bad(FRAMES, "`looking` is \"left\", \"right\" (of the frame) or \"viewer\""));
    }
    let names: Vec<String> = match p.get("aspect") {
        None | Some(Value::Null) => vec!["original".into()],
        Some(Value::String(a)) => vec![a.clone()],
        Some(v) => serde_json::from_value(v.clone()).map_err(|_| bad(FRAMES, "`aspect` is \"4:5\", \"1:1\", \"original\", … or a list of them"))?,
    };
    if names.is_empty() || names.len() > 4 {
        return Err(bad(FRAMES, "pass 1 to 4 aspects"));
    }
    let mut aspects = Vec::new();
    for n in names {
        let a = if n == "original" {
            canvas[0] / canvas[1]
        } else {
            f64::from(Aspect::parse(&n).ok_or_else(|| bad(FRAMES, format!("`{n}` is not an aspect ratio such as \"4:5\"")))?.0)
        };
        aspects.push((n, a));
    }
    let count = super::number(FRAMES, p, "count", 5.0, 1.0, 8.0)? as usize;
    let cell = super::number(FRAMES, p, "maxSide", 420.0, 64.0, 800.0)? as u32;
    let all = canvas[0] * canvas[1];
    let mut kept: Vec<Idea> = Vec::new();
    let mut left_out = Vec::new();
    for idea in ideas(canvas, subject, &looking, &aspects) {
        let f = edges(idea.frame);
        let share = f64::from(idea.frame.width) * f64::from(idea.frame.height) / all;
        let twin = |o: Edges| (0..4).all(|i| (f[i] - o[i]).abs() < canvas[i % 2] * 0.03);
        let cut = known_boxes.iter().find(|b| b.2 && inside(b.3, f) < 0.97 && inside(b.3, f) > 0.03).map(|b| b.0.clone());
        if inside(subject, f) < 0.97 {
            left_out.push(json!({"id": idea.id, "because": "it would cut the subject"}));
        } else if let Some(id) = cut {
            left_out.push(json!({"id": idea.id, "because": format!("it would cut through `{id}`, which is protected")}));
        } else if share < LEAST {
            left_out.push(json!({"id": idea.id, "because": format!("it would keep only {} % of the pixels", (share * 100.0).round())}));
        } else if twin([0.0, 0.0, canvas[0], canvas[1]]) || kept.iter().any(|k| twin(edges(k.frame))) {
            // The same picture under another name.
        } else {
            kept.push(idea);
        }
    }
    kept.truncate(count);
    let mut cells = vec![look::display(FRAMES, s, &doc, None, cell)?];
    let mut out = vec![json!({"number": 1, "id": "as-it-is", "why": "The frame the photographer chose. Cropping needs a reason; this does not."})];
    for (i, k) in kept.iter().enumerate() {
        cells.push(look::display(FRAMES, s, &doc, Some(k.frame), cell)?);
        let f = edges(k.frame);
        let (w, h) = (f[2] - f[0], f[3] - f[1]);
        let which = |lo: f64, hi: f64| known_boxes.iter().filter(|b| (lo..=hi).contains(&inside(b.3, f))).map(|b| b.0.clone()).collect::<Vec<_>>();
        out.push(json!({
            "number": i + 2, "id": k.id, "why": k.why, "frame": k.frame,
            "keepsPercent": round((w * h / all * 100.0) as f32, 0), "megapixels": round((w * h / 1e6) as f32, 1),
            "headroomPercent": round(((subject[1] - f[1]) / h * 100.0) as f32, 0),
            "subjectAt": [round((((subject[0] + subject[2]) / 2.0 - f[0]) / w) as f32, 2), round((((subject[1] + subject[3]) / 2.0 - f[1]) / h) as f32, 2)],
            "keeps": which(0.97, 2.0), "cutsThrough": which(0.03, 0.97), "drops": which(-1.0, 0.03),
            "operation": {"id": "crop", "kind": "crop", "purpose": k.why, "params": {"x": k.frame.x, "y": k.frame.y, "width": k.frame.width, "height": k.frame.height}},
        }));
    }
    let image = super::view::sheet_json(p, FRAMES, &cells)?;
    let st = s.active().ok_or(EngineError::NoDocument)?;
    let mut v = json!({
        "shows": "1 is the whole picture; the frames follow, numbered",
        "frames": out, "leftOut": left_out,
        "note": "Check hands, feet and what the edges cut through before taking one: only recorded elements were considered. `operation` can go into a plan as it is, last.",
        "notChecked": unplaced,
        "document": here(st),
    });
    if let (Some(v), Some(i)) = (v.as_object_mut(), image.as_object()) {
        v.extend(i.clone());
    }
    Ok(v)
}

pub(crate) fn specs() -> Vec<CommandSpec> {
    vec![spec(
        FRAMES,
        "Suggest Frames",
        r##"{"subject":element id | [x,y,width,height]?=the recorded subject,"aspect":"original|1:1|4:5|3:2|16:9|…"|[…]="original","looking":"left|right|viewer"="viewer" (where the subject looks, in the frame),"count":1..8=5,"maxSide":64..800=420 (each picture),"format":"png|jpeg"="png","quality":1..100=85} → {mime,base64,width,height (one sheet, numbered; 1 the whole picture),frames:[{id,why,frame,keepsPercent,megapixels,headroomPercent,keeps,cutsThrough,drops,operation}],leftOut:[{id,because}],notChecked:[protected elements that could not be placed on this canvas],document} (a few crops with a reason each, never through a protected element, not ranked; same question, same frames; changes nothing)"##,
        frames,
    )]
}
