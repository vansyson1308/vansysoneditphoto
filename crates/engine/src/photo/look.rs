//! Rendering and measuring a picture for the photographic commands: composites reduced to a
//! working size, converted to Lab with the document's own profile, measured by
//! [`magicpic_algo::photo`]; and the fingerprint that tells one state of a picture from another.

use magicpic_algo::photo::{self as measure, Photo, round};
use magicpic_algo::seeing::Frame;
use magicpic_doc::Document;
use rayon::prelude::*;
use serde_json::{Value, json};

use super::{bad, known, number, opt, spec};
use crate::commands::CommandSpec;
use crate::seeing_cmds::{frame_of, is_linear, render_view};
use crate::{EngineError, Result, Session};

/// Long side pictures are measured at.
pub(crate) const MEASURE_SIDE: u32 = 1024;
/// Long side of the fingerprint's render.
const FINGERPRINT_SIDE: u32 = 384;
/// Side of the full-size window detail is measured in.
const DETAIL_SIDE: u32 = 768;

/// A reduced composite and its Lab values.
pub(crate) struct Shot {
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<[f32; 4]>,
    pub lab: Vec<[f32; 4]>,
}

impl Shot {
    pub fn photo(&self) -> Result<Photo<'_>> {
        Photo::new(self.w, self.h, &self.rgb, &self.lab).map_err(unmeasurable)
    }
}

pub(crate) fn unmeasurable(e: measure::PhotoError) -> EngineError {
    EngineError::Other(format!("can't measure this picture: {e}"))
}

/// Pixels one thread converts at a time.
const LAB_CHUNK: usize = 1 << 14;

/// RGBA composite values of `doc` → Lab D50 (L 0..100, a and b −128..127) with alpha, through
/// the document's own profile.
pub(crate) fn to_lab(doc: &Document, px: &[[f32; 4]]) -> Result<Vec<[f32; 4]>> {
    let src = crate::color_cmds::composite_profile(doc);
    let t = magicpic_cms::cached(&src, magicpic_cms::Builtin::LabD50.profile(), magicpic_cms::TransformOptions::default())
        .map_err(|e| EngineError::Other(format!("colour management: {e}")))?;
    let clean = |v: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    let input: Vec<[f32; 4]> = px.par_iter().map(|p| [clean(p[0]), clean(p[1]), clean(p[2]), clean(p[3])]).collect();
    let mut out = vec![[0.0f32; 4]; px.len()];
    out.par_chunks_mut(LAB_CHUNK).zip(input.par_chunks(LAB_CHUNK)).for_each(|(out, input)| {
        t.convert_f32(input.as_flattened(), 4, out.as_flattened_mut(), 4, true);
        // ICC v4 encodes Lab as 0..1.
        for p in out {
            *p = [p[0] * 100.0, p[1] * 255.0 - 128.0, p[2] * 255.0 - 128.0, p[3]];
        }
    });
    Ok(out)
}

/// `doc` (or `region` of it) reduced to at most `side`, for measuring. Linear light is measured as
/// it is: its profile says so, and Lab comes out right.
pub(crate) fn shot(cmd: &str, doc: &Document, region: Option<Frame>, side: u32) -> Result<Shot> {
    let (w, h, rgb) = render_view(cmd, doc, false, region, side, None, Default::default())?;
    let lab = to_lab(doc, &rgb)?;
    Ok(Shot { w: w as usize, h: h as usize, rgb, lab })
}

/// `doc` as it is shown on screen, reduced to at most `side`: width, height, straight RGBA.
pub(crate) fn display(cmd: &str, s: &Session, doc: &Document, region: Option<Frame>, side: u32) -> Result<(u32, u32, Vec<[f32; 4]>)> {
    render_view(cmd, doc, is_linear(s, doc), region, side, None, Default::default())
}

/// Identifies what the picture of `doc` looks like: equal for equal pictures, across sessions and
/// files, whatever was selected, renamed or noted in between. A change too small to show in a
/// reduced 8-bit render (one dust spot in 24 megapixels) may not change it.
pub(crate) fn fingerprint_of(cmd: &str, doc: &Document) -> Result<String> {
    let (w, h, px) = render_view(cmd, doc, false, None, FINGERPRINT_SIDE, None, Default::default())?;
    let mut hash = blake3::Hasher::new();
    hash.update(&doc.size.width.to_le_bytes());
    hash.update(&doc.size.height.to_le_bytes());
    hash.update(&w.to_le_bytes());
    hash.update(&h.to_le_bytes());
    let bytes: Vec<u8> = px.iter().flat_map(|p| p.map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)).collect();
    hash.update(&bytes);
    Ok(hash.finalize().to_hex().chars().take(16).collect())
}

/// [`fingerprint_of`] the active document, remembered per picture revision.
pub(crate) fn fingerprint(s: &mut Session) -> Result<String> {
    let st = s.active().ok_or(EngineError::NoDocument)?;
    let key = (st.doc.id, st.revision - st.view_revision.min(st.revision));
    if let Some((k, f)) = &s.photo.fingerprint
        && *k == key
    {
        return Ok(f.clone());
    }
    let f = fingerprint_of("photo", &st.doc)?;
    s.photo.fingerprint = Some((key, f.clone()));
    Ok(f)
}

fn round3(v: [f32; 3], places: i32) -> [f64; 3] {
    v.map(|x| round(x, places))
}

fn percent(v: f32) -> f64 {
    round(v * 100.0, 2)
}

pub(crate) fn tones_json(t: &measure::Tones) -> Value {
    let clip = |c: &measure::Clip| json!({"all": percent(c.all), "any": percent(c.any), "flat": percent(c.flat)});
    json!({
        "percentiles": {"p1": round(t.percentiles[0], 1), "p5": round(t.percentiles[1], 1), "p25": round(t.percentiles[2], 1), "p50": round(t.percentiles[3], 1),
            "p75": round(t.percentiles[4], 1), "p95": round(t.percentiles[5], 1), "p99": round(t.percentiles[6], 1)},
        "mean": round(t.mean, 1),
        "sharePercent": {"dark": percent(t.dark), "middle": percent(t.middle), "light": percent(t.light)},
        "pureWhitePercent": clip(&t.white),
        "pureBlackPercent": clip(&t.black),
        "brightButHoldingTonePercent": percent(t.light_with_detail),
        "darkButHoldingTonePercent": percent(t.dark_with_detail),
    })
}

fn hex(rgb: [f32; 3]) -> String {
    let c = rgb.map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn color_json(p: &Photo, colors: usize) -> Result<Value> {
    let c = measure::color_stats(p).map_err(unmeasurable)?;
    let palette: Vec<Value> = measure::palette(p, colors)
        .map_err(unmeasurable)?
        .iter()
        .map(|s| {
            json!({
                "name": s.name, "document": hex(s.rgb), "lab": round3(s.lab, 1), "chroma": round(s.chroma, 1), "sharePercent": percent(s.share),
                "center": [round(s.center[0], 3), round(s.center[1], 3)], "spread": round(s.spread, 3),
            })
        })
        .collect();
    let zone = |n: &measure::Neutral| json!({"a": round(n.a, 1), "b": round(n.b, 1), "sharePercent": percent(n.share)});
    Ok(json!({
        "meanAB": [round(c.mean_a, 1), round(c.mean_b, 1)],
        "meanChroma": round(c.mean_chroma, 1),
        "p95Chroma": round(c.p95_chroma, 1),
        "vividPercent": percent(c.vivid),
        "greyPercent": percent(c.neutral),
        "nearNeutrals": {"shadows": zone(&c.neutrals[0]), "midtones": zone(&c.neutrals[1]), "highlights": zone(&c.neutrals[2])},
        "palette": palette,
    }))
}

pub(crate) fn light_json(l: &measure::Light) -> Value {
    // The eight sides a person would name.
    let side = ["right", "upper right", "top", "upper left", "left", "lower left", "bottom", "lower right"][((l.brighter_towards + 22.5) / 45.0) as usize % 8];
    let even = l.fit < 0.15 || l.fall < 6.0;
    json!({
        "brighterTowards": if even { Value::Null } else { json!(side) },
        "degrees": round(l.brighter_towards, 0),
        "fallAcrossFrame": round(l.fall, 1),
        "explainedByOneSide": round(l.fit, 2),
        "brightestAt": [round(l.brightest_at[0], 3), round(l.brightest_at[1], 3)],
        "centerMinusEdge": round(l.center_minus_edge, 1),
    })
}

/// Why a place stands out, in words that stay with the numbers.
fn pull_words(p: &measure::Pull) -> Vec<&'static str> {
    let mut v = Vec::new();
    if p.lightness > 12.0 {
        v.push("lighter than its surroundings");
    } else if p.lightness < -12.0 {
        v.push("darker than its surroundings");
    }
    if p.color > 14.0 {
        v.push("a different colour from its surroundings");
    }
    if p.saturation > 12.0 {
        v.push("more saturated than its surroundings");
    }
    if p.detail > 1.8 {
        v.push("busier than the rest of the picture");
    }
    if v.is_empty() {
        v.push("a mix of small differences");
    }
    v
}

/// The strongest places of local contrast in document pixels.
pub(crate) fn places_json(p: &Photo, origin: [f64; 2], size: [f64; 2], count: usize) -> Result<Vec<Value>> {
    let map = measure::attention(p).map_err(unmeasurable)?;
    let found = measure::places(p, &map, count).map_err(unmeasurable)?;
    Ok(found
        .iter()
        .map(|q| {
            let r = [origin[0] + f64::from(q.rect[0]) * size[0], origin[1] + f64::from(q.rect[1]) * size[1], f64::from(q.rect[2]) * size[0], f64::from(q.rect[3]) * size[1]].map(f64::round);
            json!({
                "box": r,
                "strength": round(q.strength, 2),
                "because": pull_words(&q.pull),
                "lightness": round(q.pull.lightness, 1), "color": round(q.pull.color, 1), "saturation": round(q.pull.saturation, 1), "detail": round(q.pull.detail, 2),
                "touchesFrameEdge": q.touches_edge,
            })
        })
        .collect())
}

/// Faces found by the detector in a reduced picture, best first, in pixels of the shot. Empty
/// where detection is not available.
pub(crate) fn faces_in_shot(shot: &Shot) -> Vec<magicpic_algo::faces::Face> {
    magicpic_algo::faces::detect(&shot.rgb, shot.w, shot.h, crate::face_cmds::MIN_SCORE).unwrap_or_default()
}

/// Mean Lab of a rectangle (fractions of a shot).
fn mean_lab(shot: &Shot, x0: f32, y0: f32, x1: f32, y1: f32) -> Option<[f32; 3]> {
    let at = |v: f32, n: usize| (v.max(0.0) as usize).min(n);
    let (x0, y0, x1, y1) = (at(x0, shot.w), at(y0, shot.h), at(x1, shot.w), at(y1, shot.h));
    let mut s = [0.0f64; 4];
    for y in y0..y1 {
        for p in shot.lab.get(y * shot.w + x0..y * shot.w + x1)? {
            if p[3] >= 0.5 {
                (0..3).for_each(|c| s[c] += f64::from(p[c]));
                s[3] += 1.0;
            }
        }
    }
    (s[3] > 0.0).then(|| [0, 1, 2].map(|c| (s[c] / s[3]) as f32))
}

fn faces_json(shot: &Shot, origin: [f64; 2], size: [f64; 2]) -> Value {
    if !magicpic_algo::faces::AVAILABLE {
        return json!({"available": false, "found": []});
    }
    let (sx, sy) = (size[0] / shot.w as f64, size[1] / shot.h as f64);
    let found: Vec<Value> = faces_in_shot(shot)
        .iter()
        .take(24)
        .map(|f| {
            let [x, y, w, h] = f.rect;
            // The middle of the box, where skin is, halved: which side of the face is lighter.
            let (top, bottom, mid) = (y + h * 0.3, y + h * 0.85, x + w * 0.5);
            let left = mean_lab(shot, x + w * 0.15, top, mid, bottom);
            let right = mean_lab(shot, mid, top, x + w * 0.85, bottom);
            json!({
                "box": ([origin[0] + f64::from(x) * sx, origin[1] + f64::from(y) * sy, f64::from(w) * sx, f64::from(h) * sy].map(f64::round)),
                "score": round(f.score, 2),
                "leftOfFrameLab": left.map(|v| round3(v, 1)),
                "rightOfFrameLab": right.map(|v| round3(v, 1)),
            })
        })
        .collect();
    json!({"available": true, "found": found})
}

/// Fine detail in a full-size window around the crispest part, and a focus map.
fn detail_json(cmd: &str, doc: &Document, region: Option<Frame>, shot: &Shot) -> Result<Value> {
    let p = shot.photo()?;
    let (cols, rows) = if shot.w >= shot.h { (6, 4) } else { (4, 6) };
    let grid = measure::focus_grid(&p, cols, rows);
    let best = grid.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).map_or(0, |(i, _)| i);
    let whole = region.unwrap_or(Frame { x: 0, y: 0, width: doc.size.width, height: doc.size.height });
    let window = |at: usize, cells: usize, from: u32, len: u32| {
        let side = len.min(DETAIL_SIDE);
        let center = u64::from(from) + (at as u64 * 2 + 1) * u64::from(len) / (cells as u64 * 2);
        let lo = center.saturating_sub(u64::from(side) / 2).clamp(u64::from(from), u64::from(from + (len - side)));
        (lo as u32, side)
    };
    let ((x, width), (y, height)) = (window(best % cols, cols, whole.x, whole.width), window(best / cols, rows, whole.y, whole.height));
    let at = Frame { x, y, width, height };
    let full = self::shot(cmd, doc, Some(at), DETAIL_SIDE)?;
    let d = measure::detail(&full.photo()?).ok();
    Ok(json!({
        "focusGrid": {"columns": cols, "rows": rows, "edgeResponse": grid.iter().map(|v| round(*v, 1)).collect::<Vec<_>>()},
        "atFullSize": d.map(|d| json!({
            "window": at, "noise": round(d.noise, 2), "colorNoise": round(d.color_noise, 2), "sharpness": round(d.sharpness, 1),
            "directionRatio": round(d.direction, 2), "jpegBlocking": round(d.blocking, 2),
        })),
    }))
}

/// Statements a measurement supports, for a caller that cannot look and as a check for one that can.
fn readings(t: &measure::Tones, l: &measure::Light, c: &measure::ColorStats) -> Vec<String> {
    let mut v = Vec::new();
    let pc = |x: f32| round(x * 100.0, 1);
    if t.white.flat > 0.002 {
        v.push(format!("{} % of the picture is flat pure white: nothing is recorded there, and no adjustment can bring detail back.", pc(t.white.flat)));
    } else if t.white.any > 0.01 {
        v.push(format!("{} % touches the top of the scale in at least one channel, without flat white areas: bright, not lost.", pc(t.white.any)));
    }
    if t.black.flat > 0.01 {
        v.push(format!("{} % is flat pure black. Whether that is lost detail or a silhouette is for a viewer to say.", pc(t.black.flat)));
    }
    if t.dark > 0.6 {
        v.push(format!("{} % is dark (L* below 25). Dark is not the same as underexposed.", pc(t.dark)));
    }
    if t.light > 0.6 {
        v.push(format!("{} % is light (L* above 75). Light is not the same as overexposed.", pc(t.light)));
    }
    if l.fit > 0.35 && l.fall > 12.0 {
        v.push(format!("Brightness falls steadily across the frame, by about {} L*: an even lift or a flattening would work against it.", round(l.fall, 0)));
    }
    let n = &c.neutrals;
    let tinted: Vec<&measure::Neutral> = n.iter().filter(|z| z.share > 0.02).collect();
    if tinted.len() >= 2 && tinted.iter().all(|z| z.b > 4.0) {
        v.push("The near-greys are yellowish in every tonal zone: a warm cast, or warm light. The numbers can't tell which.".into());
    } else if tinted.len() >= 2 && tinted.iter().all(|z| z.b < -4.0) {
        v.push("The near-greys are bluish in every tonal zone: a cool cast, or shade or dusk. The numbers can't tell which.".into());
    }
    if c.vivid > 0.1 {
        v.push(format!("{} % is already strongly saturated.", pc(c.vivid)));
    }
    v
}

/// The facts `photo.begin` answers with.
pub(crate) fn facts(s: &Session) -> Result<Value> {
    const CMD: &str = "photo.begin";
    let st = s.active().ok_or(EngineError::NoDocument)?;
    let doc = &*st.doc;
    let shot = shot(CMD, doc, None, MEASURE_SIDE)?;
    let p = shot.photo()?;
    let (t, l, c) = (measure::tones(&p).map_err(unmeasurable)?, measure::light(&p).map_err(unmeasurable)?, measure::color_stats(&p).map_err(unmeasurable)?);
    let camera = crate::file_cmds::camera_data(doc.metadata.exif.as_deref().map(Vec::as_slice), doc.metadata.xmp.as_deref());
    let size = [f64::from(doc.size.width), f64::from(doc.size.height)];
    Ok(json!({
        "width": doc.size.width, "height": doc.size.height,
        "mode": format!("{:?}", doc.mode), "depth": format!("{:?}", doc.depth),
        "profile": crate::color_cmds::document_profile(doc).description,
        "layers": doc.walk().len(),
        "camera": camera,
        "tones": tones_json(&t),
        "light": light_json(&l),
        "faces": faces_json(&shot, [0.0; 2], size),
        "readings": readings(&t, &l, &c),
        "note": "Measured, not seen: what the picture shows and means is for whoever looks at it.",
    }))
}

const MEASURE: &str = "photo.measure";
const PARTS: &[&str] = &["tones", "color", "light", "attention", "detail", "faces"];

pub(crate) fn document_param<'a>(s: &'a Session, cmd: &str, p: &Value) -> Result<&'a crate::DocState> {
    match p.get("document") {
        None | Some(Value::Null) => s.active().ok_or(EngineError::NoDocument),
        Some(v) => {
            let i = v.as_u64().and_then(|i| usize::try_from(i).ok()).ok_or_else(|| bad(cmd, "`document` must be a document index"))?;
            s.documents().get(i).ok_or_else(|| bad(cmd, format!("no document at index {i} ({} open)", s.documents().len())))
        }
    }
}

pub(crate) fn region_param(cmd: &str, p: &Value, doc: &Document) -> Result<Option<Frame>> {
    match p.get("region") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => frame_of(cmd, "region", v, doc).map(Some),
    }
}

/// Numbers about the picture or a region of it.
fn measured(s: &mut Session, p: &Value) -> Result<Value> {
    known(MEASURE, p, &["include", "region", "document", "colors", "places"])?;
    let include: Vec<String> = opt(MEASURE, p, "include")?.unwrap_or_else(|| PARTS.iter().map(|s| (*s).to_string()).collect());
    if let Some(x) = include.iter().find(|x| !PARTS.contains(&x.as_str())) {
        return Err(bad(MEASURE, format!("unknown measurement `{x}`: {}", PARTS.join(", "))));
    }
    let colors = number(MEASURE, p, "colors", 6.0, 2.0, 12.0)? as usize;
    let places = number(MEASURE, p, "places", 5.0, 1.0, 12.0)? as usize;
    let st = document_param(s, MEASURE, p)?;
    let doc = &*st.doc;
    let region = region_param(MEASURE, p, doc)?;
    let shot = shot(MEASURE, doc, region, MEASURE_SIDE)?;
    let photo = shot.photo()?;
    let (origin, size) = match region {
        Some(f) => ([f64::from(f.x), f64::from(f.y)], [f64::from(f.width), f64::from(f.height)]),
        None => ([0.0; 2], [f64::from(doc.size.width), f64::from(doc.size.height)]),
    };
    let wants = |x: &str| include.iter().any(|i| i == x);
    let mut out = serde_json::Map::new();
    out.insert("region".into(), json!(region));
    if wants("tones") {
        out.insert("tones".into(), tones_json(&measure::tones(&photo).map_err(unmeasurable)?));
    }
    if wants("color") {
        out.insert("color".into(), color_json(&photo, colors)?);
    }
    if wants("light") {
        out.insert("light".into(), light_json(&measure::light(&photo).map_err(unmeasurable)?));
    }
    if wants("attention") {
        out.insert("attention".into(), json!({
            "places": places_json(&photo, origin, size, places)?,
            "note": "Where local contrast of tone, colour and detail is strongest. Not eye tracking: faces, text and meaning draw people whatever this says.",
        }));
    }
    if wants("detail") {
        out.insert("detail".into(), detail_json(MEASURE, doc, region, &shot)?);
    }
    if wants("faces") {
        out.insert("faces".into(), faces_json(&shot, origin, size));
    }
    let (t, l, c) =
        (measure::tones(&photo).map_err(unmeasurable)?, measure::light(&photo).map_err(unmeasurable)?, measure::color_stats(&photo).map_err(unmeasurable)?);
    out.insert("readings".into(), json!(readings(&t, &l, &c)));
    out.insert("document".into(), super::record::here(st));
    Ok(Value::Object(out))
}

pub(crate) fn specs() -> Vec<CommandSpec> {
    vec![spec(
        MEASURE,
        "Measure Photograph",
        r##"{"include":["tones|color|light|attention|detail|faces"]=all,"region":{"x":px,"y":px,"width":px,"height":px}?,"colors":2..12=6,"places":1..12=5,"document":index?=the active document} → {tones:{percentiles (L* 0..100),pureWhitePercent:{all,any,flat},…},color:{palette:[{name,lab,sharePercent,center (0..1)}],nearNeutrals},light:{brighterTowards,fallAcrossFrame,…},attention:{places:[{box,because,…}]},detail:{focusGrid,atFullSize:{noise,sharpness,jpegBlocking,…}},faces:{found:[{box,…}]},readings:[str],document} (deterministic measurements through the document's own colour profile; they say how the pixels are, never what the picture shows, whether it is good, or what to do; changes nothing)"##,
        measured,
    )]
}
