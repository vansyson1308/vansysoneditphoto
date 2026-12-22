//! Showing a photograph to whoever judges it: as it is, beside its former self, where it changed,
//! what a mask covers, where contrast draws the eye, what was recorded about it.
//!
//! Every picture is a reduced copy that is returned and never stored. Delivering the present
//! state (alone or beside the original) is remembered for the session, so a verdict or a
//! "delivered" on a state nobody was shown can be refused.

use base64::Engine as _;
use magicpic_algo::photo as measure;
use magicpic_algo::seeing::Frame;
use magicpic_doc::Document;
use serde_json::{Value, json};

use super::look::{self, Shot, unmeasurable};
use super::record::{Area, Record, here};
use super::{bad, known, mask, opt, plan, review, spec};
use crate::commands::CommandSpec;
use crate::seeing_cmds::{count_param, encode_view, max_side_param};
use crate::{Result, Session};

/// Width, height and straight RGBA.
pub(crate) type Picture = (u32, u32, Vec<[f32; 4]>);

const VIEW: &str = "photo.view";
const SHOWS: &[&str] = &["picture", "before", "compare", "difference", "mask", "attention", "clipping", "notes", "plan"];
/// Colours of drawn marks, told apart by hue and lightness, each with a dark border.
const MARKS: [[f32; 3]; 6] = [[1.0, 0.85, 0.1], [0.2, 0.85, 1.0], [1.0, 0.45, 0.85], [0.45, 1.0, 0.45], [1.0, 0.6, 0.2], [0.75, 0.7, 1.0]];

// --- drawing -------------------------------------------------------------------------------

/// 3 × 5 dots per digit, row by row.
const DIGITS: [u16; 10] = [
    0b111_101_101_101_111,
    0b010_110_010_010_111,
    0b111_001_111_100_111,
    0b111_001_111_001_111,
    0b101_101_111_001_001,
    0b111_100_111_001_111,
    0b111_100_111_101_111,
    0b111_001_001_010_010,
    0b111_101_111_101_111,
    0b111_101_111_001_111,
];

fn put(p: &mut Picture, x: i64, y: i64, c: [f32; 3]) {
    let (w, h) = (i64::from(p.0), i64::from(p.1));
    if (0..w).contains(&x)
        && (0..h).contains(&y)
        && let Some(q) = p.2.get_mut((y * w + x) as usize)
    {
        *q = [c[0], c[1], c[2], 1.0];
    }
}

fn fill(p: &mut Picture, x: i64, y: i64, w: i64, h: i64, c: [f32; 3]) {
    for j in y..y + h {
        for i in x..x + w {
            put(p, i, j, c);
        }
    }
}

/// A number in a dark box, readable on anything.
fn label(p: &mut Picture, x: i64, y: i64, n: u64, dot: i64, c: [f32; 3]) {
    let digits: Vec<usize> = n.to_string().bytes().map(|b| usize::from(b.saturating_sub(b'0')).min(9)).collect();
    let width = digits.len() as i64 * 4 * dot + dot;
    fill(p, x, y, width, 7 * dot, [0.05; 3]);
    for (k, d) in digits.iter().enumerate() {
        for bit in 0..15i64 {
            if DIGITS[*d] >> (14 - bit) & 1 == 1 {
                fill(p, x + dot + k as i64 * 4 * dot + bit % 3 * dot, y + dot + bit / 3 * dot, dot, dot, c);
            }
        }
    }
}

fn dot_of(p: &Picture) -> i64 {
    (i64::from(p.0.max(p.1)) / 320).clamp(2, 5)
}

fn line(p: &mut Picture, a: [f64; 2], b: [f64; 2], c: [f32; 3]) {
    let clamp = |v: f64| v.clamp(-10_000.0, 10_000.0);
    let (a, b) = (a.map(clamp), b.map(clamp));
    let n = ((b[0] - a[0]).abs().max((b[1] - a[1]).abs()).ceil() as i64).clamp(1, 40_000);
    let at = |i: i64| {
        let t = i as f64 / n as f64;
        ((a[0] + (b[0] - a[0]) * t).round() as i64, (a[1] + (b[1] - a[1]) * t).round() as i64)
    };
    for pass in 0..2 {
        for i in 0..=n {
            let (x, y) = at(i);
            if pass == 0 { fill(p, x - 1, y - 1, 4, 4, [0.05; 3]) } else { fill(p, x, y, 2, 2, c) }
        }
    }
}

fn outline(p: &mut Picture, a: &Area, to: &dyn Fn([f64; 2]) -> [f64; 2], c: [f32; 3]) {
    let mut closed = |pts: &[[f64; 2]]| {
        for (i, q) in pts.iter().enumerate() {
            line(p, to(*q), to(pts[(i + 1) % pts.len()]), c);
        }
    };
    match a {
        Area::Polygon(pts) => closed(pts),
        Area::Box([x, y, w, h]) => closed(&[[*x, *y], [x + w, *y], [x + w, y + h], [*x, y + h]]),
        Area::Ellipse([x, y, w, h]) => {
            let pts: Vec<[f64; 2]> = (0..48)
                .map(|i| (f64::from(i) * std::f64::consts::TAU / 48.0).sin_cos())
                .map(|(s, k)| [x + w / 2.0 * (1.0 + k), y + h / 2.0 * (1.0 + s)])
                .collect();
            closed(&pts);
        }
        Area::Point(q) => {
            let [x, y] = to(*q);
            line(p, [x - 8.0, y], [x + 8.0, y], c);
            line(p, [x, y - 8.0], [x, y + 8.0], c);
        }
        Area::Mask(_) => {}
    }
}

/// Pictures side by side, or one above the other when they are wide, numbered from 1.
pub(crate) fn sheet(cells: &[Picture]) -> Picture {
    let (cw, ch) = cells.iter().fold((1, 1), |(w, h), c| (w.max(c.0), h.max(c.1)));
    let n = cells.len().max(1) as u32;
    let gap = 10;
    // The grid whose shape is nearest to a screen's.
    let columns = (1..=n)
        .min_by(|a, b| {
            let off = |c: u32| {
                let (w, h) = (f64::from(c * (cw + gap)), f64::from(n.div_ceil(c) * (ch + gap)));
                ((w / h) / 1.4).ln().abs() + f64::from(c * n.div_ceil(c) - n) * 0.15
            };
            off(*a).total_cmp(&off(*b))
        })
        .unwrap_or(1);
    let (w, h) = (columns * (cw + gap) + gap, n.div_ceil(columns) * (ch + gap) + gap);
    let mut out: Picture = (w, h, vec![[0.22, 0.22, 0.22, 1.0]; w as usize * h as usize]);
    for (i, c) in cells.iter().enumerate() {
        let (x0, y0) = (gap + i as u32 % columns * (cw + gap), gap + i as u32 / columns * (ch + gap));
        for (y, row) in c.2.chunks(c.0.max(1) as usize).enumerate() {
            let at = (y0 as usize + y) * w as usize + x0 as usize;
            if let Some(to) = out.2.get_mut(at..at + row.len()) {
                for (o, p) in to.iter_mut().zip(row) {
                    let a = p[3].clamp(0.0, 1.0);
                    *o = [p[0] * a + 1.0 - a, p[1] * a + 1.0 - a, p[2] * a + 1.0 - a, 1.0];
                }
            }
        }
        if cells.len() > 1 {
            let dot = dot_of(&out);
            label(&mut out, i64::from(x0), i64::from(y0), i as u64 + 1, dot, [1.0; 3]);
        }
    }
    out
}

/// Most bytes of an encoded picture: what the MCP server sends at most.
const MAX_BYTES: usize = 5 << 20;

fn encode(p: &Value, cmd: &str, pic: &Picture) -> Result<Value> {
    let jpeg = match p.get("format") {
        None | Some(Value::Null) => None,
        Some(Value::String(f)) if f == "png" => None,
        Some(Value::String(f)) if f == "jpeg" => Some(count_param(cmd, p, "quality", 85, 1, 100)? as u8),
        Some(_) => return Err(bad(cmd, "`format` must be \"png\" or \"jpeg\"")),
    };
    let (mime, bytes) = encode_view(pic.0, pic.1, &pic.2, jpeg)?;
    // Refused here, before it counts as seen: a reply this large never reaches anybody.
    if bytes.len() > MAX_BYTES {
        return Err(bad(cmd, "the picture is too large for one reply; pass a smaller `maxSide`, a `region`, or \"format\":\"jpeg\""));
    }
    Ok(json!({"mime": mime, "width": pic.0, "height": pic.1, "bytes": bytes.len(), "base64": base64::engine::general_purpose::STANDARD.encode(bytes)}))
}

/// `cells` as one encoded sheet: `mime`, `base64`, `width`, `height`, `bytes`.
pub(crate) fn sheet_json(p: &Value, cmd: &str, cells: &[Picture]) -> Result<Value> {
    encode(p, cmd, &sheet(cells))
}

/// Lines at round document pixels, about ten along the longer side, labelled, so a place seen can
/// be named.
fn draw_grid(pic: &mut Picture, shown: Frame) {
    let dot = dot_of(pic).min(3);
    let size = [i64::from(pic.0), i64::from(pic.1)];
    let (from, long) = ([i64::from(shown.x), i64::from(shown.y)], [i64::from(shown.width).max(1), i64::from(shown.height).max(1)]);
    // 1, 2 or 5 times a power of ten.
    let wish = long[0].max(long[1]) / 10;
    let mut step = 1i64;
    while step < wish {
        step = if step.to_string().starts_with('2') { step / 2 * 5 } else { step * 2 };
    }
    let lines = |axis: usize| (1..=64i64).map(move |k| (from[axis] / step + k) * step).take_while(move |v| *v < from[axis] + long[axis]);
    for axis in 0..2 {
        for v in lines(axis) {
            let at = (v - from[axis]) * size[axis] / long[axis];
            for i in 0..size[1 - axis] {
                let c = if i / 4 % 2 == 0 { 0.95 } else { 0.1 };
                let (x, y) = if axis == 0 { (at, i) } else { (i, at) };
                put(pic, x, y, [c; 3]);
            }
        }
    }
    for axis in 0..2 {
        for v in lines(axis).step_by(2) {
            let at = (v - from[axis]) * size[axis] / long[axis];
            let (x, y) = if axis == 0 { (at + 2, 2) } else { (2, at + 2) };
            label(pic, x, y, v.unsigned_abs(), dot, [1.0; 3]);
        }
    }
}

/// Keep `pic` where `m` is 1; elsewhere a dark red veil, as masks are shown.
fn veil(pic: &mut Picture, m: &[f32]) {
    for (p, m) in pic.2.iter_mut().zip(m) {
        let grey = (p[0] + p[1] + p[2]) / 3.0 * 0.45;
        let v = [grey + 0.3, grey, grey];
        for c in 0..3 {
            p[c] = v[c] + (p[c] - v[c]) * m.clamp(0.0, 1.0);
        }
    }
}

/// Part of a full-canvas mask at the size of a view of `f`.
fn mask_view(m: &[f32], w: usize, h: usize, f: Frame, to: (u32, u32)) -> Vec<f32> {
    (0..to.0 as usize * to.1 as usize)
        .map(|i| {
            let (tw, th) = (to.0 as usize, to.1 as usize);
            let x = f.x as usize + (i % tw * 2 + 1) * f.width as usize / (tw * 2);
            let y = f.y as usize + (i / tw * 2 + 1) * f.height as usize / (th * 2);
            m.get(y.min(h.saturating_sub(1)) * w + x.min(w.saturating_sub(1))).copied().unwrap_or(0.0)
        })
        .collect()
}

fn whole(doc: &Document) -> Frame {
    Frame { x: 0, y: 0, width: doc.size.width, height: doc.size.height }
}

// --- photo.view ----------------------------------------------------------------------------

fn view(s: &mut Session, p: &Value) -> Result<Value> {
    known(VIEW, p, &["show", "region", "element", "mask", "operation", "plan", "maxSide", "grid", "format", "quality"])?;
    let show: String = opt(VIEW, p, "show")?.unwrap_or_else(|| "picture".into());
    if !SHOWS.contains(&show.as_str()) {
        return Err(bad(VIEW, format!("unknown `show` `{show}`: {}", SHOWS.join(", "))));
    }
    let side = max_side_param(VIEW, p, if show == "compare" || show == "plan" { 900 } else { 1024 })?;
    let picture = look::fingerprint(s)?;
    let st = s.active().ok_or(crate::EngineError::NoDocument)?;
    let doc = st.doc.clone();
    let mut record = super::record::load(&doc)?;
    if let Some(r) = record.as_mut() {
        plan::reconcile(r, &doc);
    }
    let mine = record.as_ref().map(|r| plan::ours(&doc, r)).unwrap_or_default();
    let mut region = look::region_param(VIEW, p, &doc)?;
    // Coming close to a recorded element: its box and some room around it.
    if let Some(id) = opt::<String>(VIEW, p, "element")?
        && show != "mask"
    {
        if region.is_some() {
            return Err(bad(VIEW, "pass `region` or `element`, not both"));
        }
        region = Some(element_frame(VIEW, s, &doc, record.as_ref(), &id)?);
    }
    let shown = region.unwrap_or_else(|| whole(&doc));
    let need = |what: &str| record.as_ref().ok_or_else(|| bad(VIEW, format!("\"show\":\"{what}\" needs a photo record: photo.begin first")));
    let base = || -> Result<Document> {
        if mine.is_empty() {
            Err(bad(VIEW, "no plan is applied, so there is no “before”: \"show\":\"picture\" shows the photograph"))
        } else {
            Ok(plan::without(&doc, &mine))
        }
    };
    let mut extra = serde_json::Map::new();
    let mut saw = false;
    let pic = match show.as_str() {
        "picture" => {
            saw = true;
            look::display(VIEW, s, &doc, region, side)?
        }
        "before" => look::display(VIEW, s, &base()?, region, side)?,
        "compare" => {
            saw = true;
            extra.insert("legend".into(), json!("1 is the picture without the plans' layers, 2 is the picture now"));
            sheet(&[look::display(VIEW, s, &base()?, region, side)?, look::display(VIEW, s, &doc, region, side)?])
        }
        "difference" => {
            let (a, b) = (look::shot(VIEW, &base()?, region, side)?, look::shot(VIEW, &doc, region, side)?);
            let mut pic = look::display(VIEW, s, &doc, region, side)?;
            for (p, (x, y)) in pic.2.iter_mut().zip(a.lab.iter().zip(&b.lab)) {
                let d = ((x[0] - y[0]).hypot(x[1] - y[1]).hypot(x[2] - y[2]) / 20.0).clamp(0.0, 1.0);
                let grey = (p[0] + p[1] + p[2]) / 3.0 * 0.35;
                // Lighter and darker are told apart: yellow and blue.
                let c = if y[0] >= x[0] { [1.0, 0.85, 0.2] } else { [0.3, 0.6, 1.0] };
                (0..3).for_each(|k| p[k] = grey + (c[k] - grey) * d.sqrt());
            }
            extra.insert("legend".into(), json!("grey: unchanged; yellow: changed and lighter; blue: changed and darker; full colour at ΔE 20"));
            pic
        }
        "mask" => {
            let expression = mask_wanted(p, record.as_ref(), &doc)?;
            let under = if mine.is_empty() { (*doc).clone() } else { plan::without(&doc, &mine) };
            let g = mask::Ground::new(VIEW, s, &under, &doc, record.as_ref())?;
            let m = g.eval(VIEW, &mask::parse(VIEW, &expression)?, 0)?;
            let shot = look::shot(VIEW, &under, None, look::MEASURE_SIDE)?;
            let (stats, warnings) = mask::describe(VIEW, &g, &m, &shot, None)?;
            let mut pic = look::display(VIEW, s, &doc, region, side)?;
            let size = (pic.0, pic.1);
            veil(&mut pic, &mask_view(&m, doc.size.width as usize, doc.size.height as usize, shown, size));
            extra.insert("legend".into(), json!("selected parts look normal; what is left out is under a dark red veil"));
            extra.insert("mask".into(), json!({"expression": expression, "stats": stats, "warnings": warnings}));
            pic
        }
        "attention" => {
            let shot = look::shot(VIEW, &doc, region, side.min(1024))?;
            let photo = shot.photo()?;
            let map = measure::attention(&photo).map_err(unmeasurable)?;
            let places = look::places_json(&photo, [f64::from(shown.x), f64::from(shown.y)], [f64::from(shown.width), f64::from(shown.height)], 5)?;
            let mut pic = look::display(VIEW, s, &doc, region, side.min(1024))?;
            let top = map.iter().copied().fold(0.0f32, f32::max).max(1e-6);
            for (p, m) in pic.2.iter_mut().zip(&map) {
                let (grey, k) = ((p[0] + p[1] + p[2]) / 3.0 * 0.4, (m / top * 1.6).clamp(0.0, 1.0));
                (0..3).for_each(|c| p[c] = grey + (p[c] - grey) * k);
            }
            for (i, q) in places.iter().enumerate() {
                if let Ok(b) = serde_json::from_value::<[f64; 4]>(q["box"].clone()) {
                    mark(&mut pic, &[Area::Box(b)], shown, i);
                }
            }
            extra.insert("places".into(), json!(places));
            extra.insert("legend".into(), json!("lit: where contrast of tone, colour and detail is strongest, numbered. Measured contrast, not where people look: faces, text and meaning are not in it"));
            pic
        }
        "clipping" => {
            let mut pic = look::display(VIEW, s, &doc, region, side)?;
            let (w, h, raw) = crate::seeing_cmds::render_view(VIEW, &doc, false, region, side, None, Default::default())?;
            let mut n = [0u64; 2];
            for (p, q) in pic.2.iter_mut().zip(&raw) {
                let grey = (p[0] + p[1] + p[2]) / 3.0;
                *p = [grey, grey, grey, 1.0];
                if q[..3].iter().any(|v| *v >= 0.998) {
                    *p = if q[..3].iter().all(|v| *v >= 0.998) { [1.0, 0.1, 0.1, 1.0] } else { [1.0, 0.6, 0.1, 1.0] };
                    n[0] += 1;
                } else if q[..3].iter().all(|v| *v <= 0.002) {
                    *p = [0.1, 0.3, 1.0, 1.0];
                    n[1] += 1;
                }
            }
            let all = f64::from(w) * f64::from(h) / 100.0;
            let share = n.map(|v| (v as f64 / all * 100.0).round() / 100.0);
            extra.insert("percent".into(), json!({"top": share[0], "black": share[1]}));
            extra.insert(
                "legend".into(),
                json!("red: pure white; orange: at least one channel at its top; blue: pure black. A lamp or the sun may be white, a silhouette black"),
            );
            pic
        }
        "notes" => {
            let r = need("notes")?;
            let map = r.from_source(&doc).ok_or_else(|| bad(VIEW, "the canvas was changed outside a plan, so recorded places can't be drawn on it"))?;
            let mut pic = look::display(VIEW, s, &doc, region, side)?;
            let mut legend = Vec::new();
            for (i, e) in r.elements.iter().enumerate() {
                let area: Vec<Area> = e.area.iter().map(|a| a.mapped(&map)).collect();
                let drawn = mark(&mut pic, &area, shown, i);
                legend.push(json!({"number": i + 1, "id": e.id, "role": e.role, "protect": e.protect, "drawn": drawn}));
            }
            extra.insert("elements".into(), json!(legend));
            extra.insert(
                "legend".into(),
                json!("outlines of the recorded elements; one described by a mask expression is not drawn (\"show\":\"mask\",\"element\":id)"),
            );
            pic
        }
        _ => {
            let r = need("plan")?.clone();
            let id: Option<String> = opt(VIEW, p, "plan")?;
            let found = r.plans.iter().rev().find(|x| id.as_ref().map_or(x.applied.is_empty(), |id| x.id == *id));
            let x = found.ok_or_else(|| bad(VIEW, "there is no such plan waiting: photo.status lists them"))?;
            if plan::state_word(x, &doc) != "planned" || x.picture != picture {
                return Err(bad(
                    VIEW,
                    format!("`{}` was made for another state of the picture (or is applied already); photo.view \"compare\" shows what is applied", x.id),
                ));
            }
            let back = r.from_source(&doc).ok_or_else(|| bad(VIEW, "the canvas was changed outside a plan"))?;
            let ops = plan::on_canvas(&x.operations, &back);
            let shot = look::shot(VIEW, &doc, None, look::MEASURE_SIDE)?;
            let tried = plan::rehearse(s, VIEW, &doc, &ops, &shot, &r)?;
            let after = if region.is_some() { &tried.after } else { &tried.finished };
            extra.insert("legend".into(), json!("1 is the picture now, 2 is what the plan would make of it; nothing is applied"));
            sheet(&[look::display(VIEW, s, &doc, region, side)?, look::display(VIEW, s, after, region, side)?])
        }
    };
    let mut pic = pic;
    if opt::<bool>(VIEW, p, "grid")?.unwrap_or(false) {
        if matches!(show.as_str(), "compare" | "plan") {
            return Err(bad(VIEW, "`grid` goes with a single picture, not with \"compare\" or \"plan\""));
        }
        draw_grid(&mut pic, shown);
        extra.insert("grid".into(), json!("labels are document pixels"));
    }
    let mut out = encode(p, VIEW, &pic)?;
    if saw {
        review::note_look(s, &picture, &show, region);
    }
    let st = s.active().ok_or(crate::EngineError::NoDocument)?;
    if let Some(o) = out.as_object_mut() {
        o.insert("show".into(), json!(show));
        o.insert("region".into(), json!(shown));
        // Document pixels per picture pixel, for turning a place seen into a place in the document.
        if !matches!(show.as_str(), "compare" | "plan") {
            o.insert("documentPixelsPerPixel".into(), json!((f64::from(shown.width) / f64::from(pic.0.max(1)) * 1000.0).round() / 1000.0));
        }
        o.extend(extra);
        o.insert("document".into(), here(st));
    }
    Ok(out)
}

/// Outline `area` with number `i + 1`. `false` when nothing of it can be drawn.
fn mark(pic: &mut Picture, area: &[Area], shown: Frame, i: usize) -> bool {
    let c = MARKS[i % MARKS.len()];
    let (kx, ky) = (f64::from(pic.0) / f64::from(shown.width.max(1)), f64::from(pic.1) / f64::from(shown.height.max(1)));
    let to = move |[x, y]: [f64; 2]| [(x - f64::from(shown.x)) * kx, (y - f64::from(shown.y)) * ky];
    let mut drawn = false;
    for a in area {
        if let Some(b) = a.bounds() {
            outline(pic, a, &to, c);
            let at = to([b[0], b[1]]);
            let dot = dot_of(pic);
            let (w, h) = (i64::from(pic.0), i64::from(pic.1));
            label(
                pic,
                (at[0] as i64).saturating_add(3).clamp(0, (w - 9 * dot).max(0)),
                (at[1] as i64).saturating_add(3).clamp(0, (h - 7 * dot).max(0)),
                i as u64 + 1,
                dot,
                c,
            );
            drawn = true;
        }
    }
    drawn
}

/// The window to look at an element in: its box with a fifth more around it.
fn element_frame(cmd: &str, s: &Session, doc: &Document, r: Option<&Record>, id: &str) -> Result<Frame> {
    let r = r.ok_or_else(|| bad(cmd, "`element` needs a photo record: photo.begin first"))?;
    let e = r.element(id).ok_or_else(|| bad(cmd, format!("no element `{id}` is recorded")))?;
    let shot: Shot = look::shot(cmd, doc, None, 512)?;
    let m = mask::element_on(cmd, s, doc, r, e, &shot)?;
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
    for (i, _) in m.iter().enumerate().filter(|(_, v)| **v > 0.3) {
        let (x, y) = (i % shot.w, i / shot.w);
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
    }
    if x1 <= x0 {
        return Err(bad(cmd, format!("`{id}` is not on this canvas any more")));
    }
    let (sx, sy) = (f64::from(doc.size.width) / shot.w as f64, f64::from(doc.size.height) / shot.h as f64);
    let (px, py) = ((x1 - x0) as f64 * 0.2 + 1.0, (y1 - y0) as f64 * 0.2 + 1.0);
    let edge = |v: f64, k: f64, max: u32| (v * k).round().clamp(0.0, f64::from(max)) as u32;
    let (l, t) = (edge(x0 as f64 - px, sx, doc.size.width - 1), edge(y0 as f64 - py, sy, doc.size.height - 1));
    let (r, b) = (edge(x1 as f64 + px, sx, doc.size.width), edge(y1 as f64 + py, sy, doc.size.height));
    Ok(Frame { x: l, y: t, width: r.saturating_sub(l).max(1), height: b.saturating_sub(t).max(1) })
}

/// The mask to show: given, an operation's, an element's, or the selection.
fn mask_wanted(p: &Value, r: Option<&Record>, doc: &Document) -> Result<Value> {
    if let Some(m) = p.get("mask").filter(|m| !m.is_null()) {
        mask::check(VIEW, m)?;
        return Ok(m.clone());
    }
    if let Some(id) = opt::<String>(VIEW, p, "element")? {
        return Ok(json!({"element": id}));
    }
    if let Some(id) = opt::<String>(VIEW, p, "operation")? {
        let r = r.ok_or_else(|| bad(VIEW, "no plan is recorded"))?;
        let which: Option<String> = opt(VIEW, p, "plan")?;
        let op = r
            .plans
            .iter()
            .rev()
            .filter(|x| which.as_ref().is_none_or(|w| x.id == *w))
            .find_map(|x| x.operation(&id))
            .ok_or_else(|| bad(VIEW, format!("no plan has an operation `{id}`")))?;
        let m = op.mask.as_ref().ok_or_else(|| bad(VIEW, format!("`{id}` has no mask: it applies to the whole picture")))?;
        let back = r.from_source(doc).ok_or_else(|| bad(VIEW, "the canvas was changed outside a plan"))?;
        return Ok(mask::mapped(m, &back));
    }
    if doc.selection.is_some() {
        return Ok(json!({"selection": true}));
    }
    Err(bad(VIEW, "\"show\":\"mask\" needs `mask`, `operation`, `element` or a selection"))
}

pub(crate) fn specs() -> Vec<CommandSpec> {
    vec![spec(
        VIEW,
        "View Photograph",
        r##"{"show":"picture|before|compare|difference|mask|attention|clipping|notes|plan"="picture","region":{"x":px,"y":px,"width":px,"height":px}? (looking closer: a region no larger than maxSide is shown at full size),"element":id? (close up on a recorded element),"mask":mask? | "operation":id? (for "mask"; see photo.mask),"plan":id? (for "plan": rehearsed, not applied),"grid":bool=false (lines labelled in document pixels, to name a place),"maxSide":16..2048=1024,"format":"png|jpeg"="png","quality":1..100=85} → {mime,base64,width,height,region,documentPixelsPerPixel,legend,…,document} (an image to look at; a connected agent gets it as a picture; before: without the plans' layers; compare: 1 before, 2 now; changes nothing)"##,
        view,
    )]
}
