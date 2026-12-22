//! Masks described rather than painted: a small expression of places, tones and colours that can
//! be stored with a plan, read by a person, moved with a crop, revised, and worked out again to
//! the same pixels.
//!
//! An expression names one shape and optional modifiers. Places are document pixels; a radius or
//! feather is pixels, or a text such as `"2%"` of the picture's longer side. Tones and colours are
//! read from the picture *without* the plan's own layers, so revising an exposure does not change
//! what a mask selects.

use std::cell::{Cell, OnceCell};

use magicpic_algo::matting::{box_mean, guided_filter_gray};
use magicpic_algo::{photo as measure, selection as sel};
use magicpic_doc::Document;
use magicpic_geom::Rect;
use rayon::prelude::*;
use serde_json::{Value, json};

use super::look::{self, Shot};
use super::record::{Area, Map, Record};
use super::{bad, known, opt, spec};
use crate::commands::CommandSpec;
use crate::{EngineError, Result, Session};

/// Deepest nesting and most parts of one expression.
const MAX_DEPTH: usize = 8;
const MAX_NODES: usize = 48;
const MAX_POINTS: usize = 512;
/// Largest canvas a mask is worked out on.
const MAX_PIXELS: u64 = 160 << 20;
/// Rows composited at a time, so memory stays bounded.
const BAND: i32 = 256;
/// Most parts one mask is worked out from, each the size of the picture.
const MAX_PARTS: usize = 256;

const SHAPES: &[&str] = &[
    "whole",
    "box",
    "ellipse",
    "polygon",
    "stroke",
    "gradient",
    "radial",
    "light",
    "color",
    "element",
    "selection",
    "channel",
    "layerMask",
    "subject",
    "sky",
    "all",
    "any",
    "subtract",
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Length {
    Px(f64),
    /// Percent of the longer side.
    Percent(f64),
}

impl Length {
    fn px(self, w: usize, h: usize) -> f32 {
        match self {
            Length::Px(v) => v as f32,
            Length::Percent(v) => (v / 100.0 * w.max(h) as f64) as f32,
        }
    }
    fn json(self) -> Value {
        match self {
            Length::Px(v) => json!(v),
            Length::Percent(v) => json!(format!("{v}%")),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Target {
    /// A colour in the document's own numbers.
    Rgb([f32; 3]),
    /// The colour the picture has at a place.
    At([f64; 2]),
}

#[derive(Clone, Debug, PartialEq)]
enum Shape {
    Whole,
    Area(Area),
    Stroke {
        points: Vec<[f64; 2]>,
        size: Length,
    },
    /// Full at `from`, nothing at `to`.
    Gradient {
        from: [f64; 2],
        to: [f64; 2],
    },
    /// Full within `inner` of the centre, nothing beyond `outer`.
    Radial {
        center: [f64; 2],
        inner: Length,
        outer: Length,
    },
    /// L* between `lo` and `hi`, fading over `falloff` outside.
    Light {
        lo: f32,
        hi: f32,
        falloff: f32,
    },
    /// Within ΔE `range` of a colour (lightness counts half).
    Color {
        target: Target,
        range: f32,
    },
    Element(String),
    Selection,
    Channel(String),
    LayerMask(u64),
    Subject,
    Sky,
    All(Vec<Node>),
    Any(Vec<Node>),
    /// The first without the others.
    Subtract(Vec<Node>),
}

/// A parsed expression.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Node {
    shape: Shape,
    invert: bool,
    grow: Option<Length>,
    refine: Option<Length>,
    feather: Option<Length>,
    density: f32,
}

fn wrong(cmd: &str, msg: impl std::fmt::Display) -> EngineError {
    bad(cmd, format!("mask: {msg}"))
}

fn point(cmd: &str, what: &str, v: &Value) -> Result<[f64; 2]> {
    serde_json::from_value::<[f64; 2]>(v.clone())
        .ok()
        .filter(|p| p.iter().all(|x| x.is_finite() && x.abs() < 1e7))
        .ok_or_else(|| wrong(cmd, format!("`{what}` must be [x, y]")))
}

fn length(cmd: &str, what: &str, v: &Value, signed: bool) -> Result<Length> {
    let ok = |x: f64| x.is_finite() && x.abs() <= 20_000.0 && (signed || x >= 0.0);
    match v {
        Value::Number(n) => n.as_f64().filter(|x| ok(*x)).map(Length::Px),
        Value::String(t) => t.trim().strip_suffix('%').and_then(|t| t.trim().parse::<f64>().ok()).filter(|x| ok(*x) && x.abs() <= 100.0).map(Length::Percent),
        _ => None,
    }
    .ok_or_else(|| {
        wrong(cmd, format!("`{what}` must be pixels, or a text like \"2%\" of the picture's longer side{}", if signed { "" } else { ", not negative" }))
    })
}

fn number(cmd: &str, what: &str, v: Option<&Value>, default: f32, lo: f32, hi: f32) -> Result<f32> {
    match v {
        None | Some(Value::Null) => Ok(default),
        Some(v) => {
            v.as_f64().map(|x| x as f32).filter(|x| (lo..=hi).contains(x)).ok_or_else(|| wrong(cmd, format!("`{what}` must be a number from {lo} to {hi}")))
        }
    }
}

fn hex(t: &str) -> Option<[f32; 3]> {
    let t = t.strip_prefix('#').filter(|t| t.len() == 6 && t.is_ascii())?;
    let c = |i: usize| t.get(i..i + 2).and_then(|x| u8::from_str_radix(x, 16).ok()).map(|v| f32::from(v) / 255.0);
    Some([c(0)?, c(2)?, c(4)?])
}

pub(crate) fn parse(cmd: &str, v: &Value) -> Result<Node> {
    let mut left = MAX_NODES;
    node(cmd, v, 0, &mut left)
}

/// Whether `v` is a well-formed expression.
pub(crate) fn check(cmd: &str, v: &Value) -> Result<()> {
    parse(cmd, v).map(|_| ())
}

fn node(cmd: &str, v: &Value, depth: usize, left: &mut usize) -> Result<Node> {
    if depth >= MAX_DEPTH {
        return Err(wrong(cmd, format!("nested more than {MAX_DEPTH} deep")));
    }
    *left = left.checked_sub(1).ok_or_else(|| wrong(cmd, format!("more than {MAX_NODES} parts")))?;
    let o = v.as_object().ok_or_else(|| wrong(cmd, format!("an object with one of {}", SHAPES.join(", "))))?;
    let named: Vec<&String> = o.keys().filter(|k| SHAPES.contains(&k.as_str())).collect();
    let [kind] = named.as_slice() else {
        return Err(wrong(cmd, format!("each part has exactly one of {}; combine several with \"all\", \"any\" or \"subtract\"", SHAPES.join(", "))));
    };
    let kind = kind.as_str();
    let own: &[&str] = match kind {
        "light" => &["falloff"],
        "color" => &["range"],
        _ => &[],
    };
    if let Some(k) =
        o.keys().find(|k| k.as_str() != kind && !own.contains(&k.as_str()) && !["invert", "grow", "refine", "feather", "density"].contains(&k.as_str()))
    {
        return Err(wrong(
            cmd,
            format!(
                "`{kind}` does not take `{k}`; the modifiers are invert, grow, refine, feather, density{}",
                if own.is_empty() { String::new() } else { format!(", {}", own.join(", ")) }
            ),
        ));
    }
    let x = o.get(kind).unwrap_or(&Value::Null);
    let flag = |k: &str| match o.get(k) {
        None | Some(Value::Null) => Ok(false),
        Some(v) => v.as_bool().ok_or_else(|| wrong(cmd, format!("`{k}` must be true or false"))),
    };
    let rect = || {
        serde_json::from_value::<[f64; 4]>(x.clone())
            .ok()
            .filter(|r| r.iter().all(|v| v.is_finite() && v.abs() < 1e7) && r[2] > 0.0 && r[3] > 0.0)
            .ok_or_else(|| wrong(cmd, format!("`{kind}` must be [x, y, width, height] with a positive size")))
    };
    let points = |v: &Value, at_least: usize| {
        serde_json::from_value::<Vec<[f64; 2]>>(v.clone())
            .ok()
            .filter(|p| (at_least..=MAX_POINTS).contains(&p.len()) && p.iter().flatten().all(|v| v.is_finite() && v.abs() < 1e7))
            .ok_or_else(|| wrong(cmd, format!("`{kind}` needs {at_least} to {MAX_POINTS} points [x, y]")))
    };
    let present = || match x {
        Value::Bool(true) => Ok(()),
        _ => Err(wrong(cmd, format!("write \"{kind}\": true"))),
    };
    let text = || x.as_str().map(str::to_string).filter(|t| !t.is_empty()).ok_or_else(|| wrong(cmd, format!("`{kind}` must be a name")));
    let mut parts = |at_least: usize| -> Result<Vec<Node>> {
        let list = x.as_array().filter(|a| a.len() >= at_least).ok_or_else(|| wrong(cmd, format!("`{kind}` needs a list of at least {at_least} masks")))?;
        list.iter().map(|v| node(cmd, v, depth + 1, left)).collect()
    };
    let shape = match kind {
        "whole" => present().map(|()| Shape::Whole)?,
        "selection" => present().map(|()| Shape::Selection)?,
        "subject" => present().map(|()| Shape::Subject)?,
        "sky" => present().map(|()| Shape::Sky)?,
        "box" => Shape::Area(Area::Box(rect()?)),
        "ellipse" => Shape::Area(Area::Ellipse(rect()?)),
        "polygon" => Shape::Area(Area::Polygon(points(x, 3)?)),
        "stroke" => {
            let size = x.get("size").ok_or_else(|| wrong(cmd, "`stroke` is {\"points\":[[x,y],…],\"size\":width}"))?;
            Shape::Stroke { points: points(x.get("points").unwrap_or(&Value::Null), 1)?, size: length(cmd, "size", size, false)? }
        }
        "gradient" => {
            let (from, to) =
                (point(cmd, "gradient.from", x.get("from").unwrap_or(&Value::Null))?, point(cmd, "gradient.to", x.get("to").unwrap_or(&Value::Null))?);
            if (from[0] - to[0]).hypot(from[1] - to[1]) < 1e-6 {
                return Err(wrong(cmd, "`gradient` needs two different points: full strength at `from`, none at `to`"));
            }
            Shape::Gradient { from, to }
        }
        "radial" => {
            let inner = x.get("inner").map_or(Ok(Length::Px(0.0)), |v| length(cmd, "radial.inner", v, false))?;
            let outer = length(cmd, "radial.outer", x.get("outer").unwrap_or(&Value::Null), false)?;
            Shape::Radial { center: point(cmd, "radial.center", x.get("center").unwrap_or(&Value::Null))?, inner, outer }
        }
        "light" => {
            let [lo, hi] = serde_json::from_value::<[f32; 2]>(x.clone())
                .ok()
                .filter(|[lo, hi]| (0.0..=100.0).contains(lo) && (0.0..=100.0).contains(hi) && lo <= hi)
                .ok_or_else(|| wrong(cmd, "`light` must be [darkest, lightest] in L*, 0 to 100"))?;
            Shape::Light { lo, hi, falloff: number(cmd, "falloff", o.get("falloff"), 10.0, 0.0, 100.0)? }
        }
        "color" => {
            let target = match x {
                Value::String(t) => hex(t).map(Target::Rgb),
                Value::Object(m) => m.get("at").map(|p| point(cmd, "color.at", p).map(Target::At)).transpose()?,
                _ => None,
            }
            .ok_or_else(|| wrong(cmd, "`color` is {\"at\":[x,y]} (the colour found there) or \"#rrggbb\" in the document's own numbers"))?;
            Shape::Color { target, range: number(cmd, "range", o.get("range"), 30.0, 1.0, 200.0)? }
        }
        "element" => Shape::Element(text()?),
        "channel" => Shape::Channel(text()?),
        "layerMask" => Shape::LayerMask(x.as_u64().ok_or_else(|| wrong(cmd, "`layerMask` must be a layer id"))?),
        "all" => Shape::All(parts(1)?),
        "any" => Shape::Any(parts(1)?),
        _ => Shape::Subtract(parts(2)?),
    };
    let modifier = |k: &str, signed: bool| match o.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => length(cmd, k, v, signed).map(Some),
    };
    Ok(Node {
        shape,
        invert: flag("invert")?,
        grow: modifier("grow", true)?,
        refine: modifier("refine", false)?,
        feather: modifier("feather", false)?,
        density: number(cmd, "density", o.get("density"), 1.0, 0.0, 1.0)?,
    })
}

impl Node {
    fn json(&self) -> Value {
        let list = |v: &[Node]| Value::Array(v.iter().map(Node::json).collect());
        let mut v = match &self.shape {
            Shape::Whole => json!({"whole": true}),
            Shape::Selection => json!({"selection": true}),
            Shape::Subject => json!({"subject": true}),
            Shape::Sky => json!({"sky": true}),
            Shape::Area(a) => serde_json::to_value(a).unwrap_or(Value::Null),
            Shape::Stroke { points, size } => json!({"stroke": {"points": points, "size": size.json()}}),
            Shape::Gradient { from, to } => json!({"gradient": {"from": from, "to": to}}),
            Shape::Radial { center, inner, outer } => json!({"radial": {"center": center, "inner": inner.json(), "outer": outer.json()}}),
            Shape::Light { lo, hi, falloff } => json!({"light": [lo, hi], "falloff": falloff}),
            Shape::Color { target, range } => match target {
                Target::Rgb(c) => {
                    let c = c.map(|v| (v * 255.0).round() as u8);
                    json!({"color": format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]), "range": range})
                }
                Target::At(p) => json!({"color": {"at": p}, "range": range}),
            },
            Shape::Element(id) => json!({"element": id}),
            Shape::Channel(name) => json!({"channel": name}),
            Shape::LayerMask(id) => json!({"layerMask": id}),
            Shape::All(v) => json!({"all": list(v)}),
            Shape::Any(v) => json!({"any": list(v)}),
            Shape::Subtract(v) => json!({"subtract": list(v)}),
        };
        if let Some(o) = v.as_object_mut() {
            if self.invert {
                o.insert("invert".into(), json!(true));
            }
            for (k, x) in [("grow", self.grow), ("refine", self.refine), ("feather", self.feather)] {
                if let Some(x) = x {
                    o.insert(k.into(), x.json());
                }
            }
            if self.density < 1.0 {
                o.insert("density".into(), json!(self.density));
            }
        }
        v
    }

    /// The expression with every place moved by `f`; lengths in pixels are left alone (a crop
    /// does not resize).
    fn moved(&self, area: &dyn Fn(&Area) -> Area, f: &dyn Fn([f64; 2]) -> [f64; 2]) -> Node {
        let list = |v: &[Node]| v.iter().map(|n| n.moved(area, f)).collect();
        let shape = match &self.shape {
            Shape::Area(a) => Shape::Area(area(a)),
            Shape::Stroke { points, size } => Shape::Stroke { points: points.iter().map(|p| f(*p)).collect(), size: *size },
            Shape::Gradient { from, to } => Shape::Gradient { from: f(*from), to: f(*to) },
            Shape::Radial { center, inner, outer } => Shape::Radial { center: f(*center), inner: *inner, outer: *outer },
            Shape::Color { target: Target::At(p), range } => Shape::Color { target: Target::At(f(*p)), range: *range },
            Shape::All(v) => Shape::All(list(v)),
            Shape::Any(v) => Shape::Any(list(v)),
            Shape::Subtract(v) => Shape::Subtract(list(v)),
            other => other.clone(),
        };
        Node { shape, ..self.clone() }
    }
}

/// `v` on another canvas. An expression that does not parse is returned as it is (it was checked
/// before it was stored).
pub(crate) fn mapped(v: &Value, m: &Map) -> Value {
    if *m == Map::IDENTITY {
        return v.clone();
    }
    parse("photo", v).map_or_else(|_| v.clone(), |n| n.moved(&|a| a.mapped(m), &|p| m.apply(p)).json())
}

/// `v`, given in fractions of a `w` × `h` canvas, in pixels.
pub(crate) fn from_fractions(v: &Value, w: f64, h: f64) -> Value {
    let scale = |a: &Area| match a {
        Area::Box([x, y, bw, bh]) => Area::Box([x * w, y * h, bw * w, bh * h]),
        Area::Ellipse([x, y, bw, bh]) => Area::Ellipse([x * w, y * h, bw * w, bh * h]),
        Area::Polygon(p) => Area::Polygon(p.iter().map(|[x, y]| [x * w, y * h]).collect()),
        Area::Point([x, y]) => Area::Point([x * w, y * h]),
        Area::Mask(v) => Area::Mask(v.clone()),
    };
    parse("photo", v).map_or_else(|_| v.clone(), |n| n.moved(&scale, &|[x, y]| [x * w, y * h]).json())
}

/// What an expression is worked out on.
pub(crate) struct Ground<'a> {
    s: &'a Session,
    /// The picture its tones and colours are read from.
    doc: &'a Document,
    /// The document selections, channels and layer masks come from.
    live: &'a Document,
    record: Option<&'a Record>,
    w: usize,
    h: usize,
    lightness: OnceCell<Vec<f32>>,
    /// The mask uses a place the program guessed (`subject`, `sky`).
    guessed: Cell<bool>,
    /// Parts worked out so far: elements that name one another could ask for millions.
    parts: Cell<usize>,
}

impl<'a> Ground<'a> {
    pub fn new(cmd: &str, s: &'a Session, doc: &'a Document, live: &'a Document, record: Option<&'a Record>) -> Result<Self> {
        let (w, h) = (doc.size.width, doc.size.height);
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_PIXELS {
            return Err(wrong(cmd, format!("a {w} x {h} canvas is outside what a mask can be worked out on")));
        }
        Ok(Ground { s, doc, live, record, w: w as usize, h: h as usize, lightness: OnceCell::new(), guessed: Cell::new(false), parts: Cell::new(0) })
    }

    /// The picture's Lab values band by band: `f(first pixel index, values)`.
    fn lab_bands(&self, mut f: impl FnMut(usize, &[[f32; 4]])) -> Result<()> {
        let b = self.doc.bounds();
        let mut y = b.y0;
        while y < b.y1 {
            let y1 = y.saturating_add(BAND).min(b.y1);
            let px = magicpic_compose::render(self.doc, Rect::new(b.x0, y, b.x1, y1)).into_px();
            f((y - b.y0) as usize * self.w, &look::to_lab(self.doc, &px)?);
            y = y1;
        }
        Ok(())
    }

    fn of_lab(&self, f: impl Fn(&[f32; 4]) -> f32 + Sync) -> Result<Vec<f32>> {
        let mut out = vec![0.0f32; self.w * self.h];
        self.lab_bands(|at, lab| {
            if let Some(out) = out.get_mut(at..) {
                out.par_iter_mut().zip(lab.par_iter()).for_each(|(o, p)| *o = if p[3] > 0.0 { f(p).clamp(0.0, 1.0) } else { 0.0 });
            }
        })?;
        Ok(out)
    }

    fn lightness(&self) -> Result<&Vec<f32>> {
        if self.lightness.get().is_none() {
            let l = self.of_lab(|p| p[0] / 100.0)?;
            let _ = self.lightness.set(l);
        }
        self.lightness.get().ok_or_else(|| EngineError::Other("mask: no lightness".into()))
    }

    fn selection_of(&self, cmd: &str, id: &str) -> Result<Vec<f32>> {
        self.guessed.set(true);
        let mut scratch = super::plan::scratch(self.s, self.doc);
        scratch.execute(id, json!({}))?;
        let d = scratch.active().ok_or(EngineError::NoDocument)?;
        let found =
            d.doc.selection.as_ref().ok_or_else(|| wrong(cmd, format!("`{id}` found nothing in this picture; draw the area yourself (polygon, ellipse)")))?;
        Ok(sel::mask_from_surface(Some(found), self.doc.bounds()))
    }

    fn eval_area(&self, cmd: &str, a: &Area, depth: usize) -> Result<Vec<f32>> {
        match a {
            Area::Mask(v) => self.eval(cmd, &parse(cmd, v)?, depth + 1),
            a => Ok(drawn(a, self.w, self.h)),
        }
    }

    fn fill(&self, f: impl Fn(f64, f64) -> f64 + Sync) -> Vec<f32> {
        filled(self.w, self.h, f)
    }

    fn stroke(&self, points: &[[f64; 2]], r: f64) -> Vec<f32> {
        let mut out = vec![0.0f32; self.w * self.h];
        let segments: Vec<([f64; 2], [f64; 2])> =
            if points.len() == 1 { vec![(points[0], points[0])] } else { points.windows(2).map(|p| (p[0], p[1])).collect() };
        // Row by row on every thread; a row only looks at the segments that reach it.
        out.par_chunks_mut(self.w.max(1)).enumerate().for_each(|(y, row)| {
            for (a, b) in &segments {
                stroke_row(row, y, *a, *b, r);
            }
        });
        out
    }

    pub fn eval(&self, cmd: &str, n: &Node, depth: usize) -> Result<Vec<f32>> {
        if depth > MAX_DEPTH {
            return Err(wrong(cmd, "an element's area refers to itself, or is nested too deep"));
        }
        self.parts.set(self.parts.get() + 1);
        if self.parts.get() > MAX_PARTS {
            return Err(wrong(cmd, format!("it is made of more than {MAX_PARTS} parts, counting those of the elements it names; draw it more simply")));
        }
        let (w, h) = (self.w, self.h);
        let px = |l: Length| f64::from(l.px(w, h));
        let mut m = match &n.shape {
            Shape::Whole => vec![1.0; w * h],
            Shape::Area(a) => self.eval_area(cmd, a, depth)?,
            Shape::Stroke { points, size } => self.stroke(points, px(*size) / 2.0),
            Shape::Gradient { from, to } => {
                let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
                let len = dx * dx + dy * dy;
                self.fill(|x, y| smooth(1.0 - ((x - from[0]) * dx + (y - from[1]) * dy) / len))
            }
            Shape::Radial { center, inner, outer } => {
                let (inner, outer) = (px(*inner), px(*outer));
                let fade = (outer - inner).max(1.0);
                self.fill(|x, y| smooth(1.0 - ((x - center[0]).hypot(y - center[1]) - inner) / fade))
            }
            Shape::Light { lo, hi, falloff } => {
                let (lo, hi, fall) = (f64::from(*lo), f64::from(*hi), f64::from(*falloff).max(0.01));
                self.lightness()?
                    .iter()
                    .map(|l| {
                        let l = f64::from(*l) * 100.0;
                        smooth(1.0 - (lo - l).max(l - hi).max(0.0) / fall) as f32
                    })
                    .collect()
            }
            Shape::Color { target, range } => {
                let rgb = match target {
                    Target::Rgb(c) => *c,
                    Target::At(p) => self.color_at(cmd, *p)?,
                };
                let lab = look::to_lab(self.doc, &[[rgb[0], rgb[1], rgb[2], 1.0]])?;
                let c = lab.first().copied().unwrap_or_default();
                let range = *range;
                self.of_lab(|p| {
                    let d = ((p[0] - c[0]) * 0.5).hypot(p[1] - c[1]).hypot(p[2] - c[2]);
                    smooth(f64::from(2.0 - 2.0 * d / range)) as f32
                })?
            }
            Shape::Element(id) => {
                let r = self.record.ok_or_else(|| wrong(cmd, format!("no element `{id}` is recorded (photo.annotate)")))?;
                let e = r.element(id).ok_or_else(|| {
                    wrong(cmd, format!("no element `{id}` is recorded; there are: {}", r.elements.iter().map(|e| e.id.as_str()).collect::<Vec<_>>().join(", ")))
                })?;
                let map =
                    r.from_source(self.doc).ok_or_else(|| wrong(cmd, "the canvas was changed outside a plan, so recorded elements can't be placed on it"))?;
                let mut out = vec![0.0f32; w * h];
                for a in &e.area {
                    let a = match a {
                        Area::Mask(v) => Area::Mask(mapped(v, &map)),
                        a => a.mapped(&map),
                    };
                    let part = self.eval_area(cmd, &a, depth + 1)?;
                    out.iter_mut().zip(part).for_each(|(o, v)| *o = o.max(v));
                }
                out
            }
            Shape::Selection => {
                let s = self.live.selection.as_ref().ok_or_else(|| wrong(cmd, "nothing is selected"))?;
                sel::mask_from_surface(Some(s), self.doc.bounds())
            }
            Shape::Channel(name) => {
                let c = self.live.channels.iter().find(|c| c.name == *name).ok_or_else(|| wrong(cmd, format!("no saved channel is called `{name}`")))?;
                sel::mask_from_surface(Some(&c.surface), self.doc.bounds())
            }
            Shape::LayerMask(id) => {
                let l =
                    self.live.layer(magicpic_doc::LayerId(*id)).and_then(|l| l.mask.as_ref()).ok_or_else(|| wrong(cmd, format!("layer {id} has no mask")))?;
                let mut out = Vec::new();
                l.values_into(self.doc.bounds(), &mut out);
                out
            }
            Shape::Subject => self.selection_of(cmd, "select.subject")?,
            Shape::Sky => self.selection_of(cmd, "select.sky")?,
            Shape::All(v) => self.fold(cmd, v, depth, |a, b| a.min(b))?,
            Shape::Any(v) => self.fold(cmd, v, depth, |a, b| a.max(b))?,
            Shape::Subtract(v) => self.fold(cmd, v, depth, |a, b| a.min(1.0 - b))?,
        };
        if m.len() != w * h {
            return Err(wrong(cmd, "internal size mismatch"));
        }
        // Shape, then edge, then amount.
        if let Some(g) = n.grow {
            let r = g.px(w, h);
            m = if r > 0.0 {
                sel::expand(&m, w, h, r)
            } else if r < 0.0 {
                sel::contract(&m, w, h, -r)
            } else {
                m
            };
        }
        if let Some(r) = n.refine {
            let r = r.px(w, h).round() as usize;
            if r > 0 {
                m = guided_filter_gray(self.lightness()?, &m, w, h, r, 1e-3);
                m.iter_mut().for_each(|v| *v = v.clamp(0.0, 1.0));
            }
        }
        if n.invert {
            m.iter_mut().for_each(|v| *v = 1.0 - *v);
        }
        if let Some(f) = n.feather {
            m = feather(m, w, h, f.px(w, h));
        }
        if n.density < 1.0 {
            m.iter_mut().for_each(|v| *v *= n.density);
        }
        Ok(m)
    }

    fn fold(&self, cmd: &str, parts: &[Node], depth: usize, f: impl Fn(f32, f32) -> f32) -> Result<Vec<f32>> {
        let mut it = parts.iter();
        let mut m = match it.next() {
            Some(n) => self.eval(cmd, n, depth + 1)?,
            None => vec![0.0; self.w * self.h],
        };
        for n in it {
            let o = self.eval(cmd, n, depth + 1)?;
            m.iter_mut().zip(o).for_each(|(a, b)| *a = f(*a, b));
        }
        Ok(m)
    }

    /// The mean colour of a few pixels around a place.
    fn color_at(&self, cmd: &str, [x, y]: [f64; 2]) -> Result<[f32; 3]> {
        let r = (self.w.max(self.h) / 400).clamp(1, 12) as i32;
        let (x, y) = (x.floor() as i32, y.floor() as i32);
        let area = Rect::new(x.saturating_sub(r), y.saturating_sub(r), x.saturating_add(r + 1), y.saturating_add(r + 1)).intersect(&self.doc.bounds());
        if area.is_empty() {
            return Err(wrong(cmd, "`color.at` lies outside the picture"));
        }
        let px = magicpic_compose::render(self.doc, area).into_px();
        let n = px.len().max(1) as f32;
        let sum = px.iter().fold([0.0f32; 3], |s, p| [s[0] + p[0], s[1] + p[1], s[2] + p[2]]);
        Ok(sum.map(|v| (v / n).clamp(0.0, 1.0)))
    }
}

/// One row of a line of radius `r` from `a` to `b`.
fn stroke_row(row: &mut [f32], y: usize, a: [f64; 2], b: [f64; 2], r: f64) {
    let y = y as f64 + 0.5;
    if y < a[1].min(b[1]) - r - 1.0 || y > a[1].max(b[1]) + r + 1.0 {
        return;
    }
    let from = (a[0].min(b[0]) - r - 1.0).max(0.0) as usize;
    let to = (a[0].max(b[0]) + r + 2.0).max(0.0) as usize;
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len = dx * dx + dy * dy;
    for (x, o) in row.iter_mut().enumerate().take(to).skip(from) {
        let (px, py) = (x as f64 + 0.5 - a[0], y - a[1]);
        let t = if len > 0.0 { ((px * dx + py * dy) / len).clamp(0.0, 1.0) } else { 0.0 };
        let d = (px - t * dx).hypot(py - t * dy);
        *o = o.max((r + 0.5 - d).clamp(0.0, 1.0) as f32);
    }
}

/// A mask from a function of the pixel centre.
fn filled(w: usize, h: usize, f: impl Fn(f64, f64) -> f64 + Sync) -> Vec<f32> {
    let mut out = vec![0.0f32; w * h];
    out.par_chunks_mut(w.max(1)).enumerate().for_each(|(j, row)| {
        for (i, o) in row.iter_mut().enumerate() {
            *o = f(i as f64 + 0.5, j as f64 + 0.5).clamp(0.0, 1.0) as f32;
        }
    });
    out
}

/// A drawn area on a `w` × `h` canvas. A mask expression needs a picture and gives nothing here.
fn drawn(a: &Area, w: usize, h: usize) -> Vec<f32> {
    match a {
        Area::Polygon(p) => {
            let pts: Vec<(f32, f32)> = p.iter().map(|q| (q[0] as f32, q[1] as f32)).collect();
            sel::polygon(&pts, Rect::new(0, 0, w as i32, h as i32), true)
        }
        Area::Box([x, y, bw, bh]) => {
            let cover = |at: usize, lo: f64, len: f64| ((at as f64 + 1.0).min(lo + len) - (at as f64).max(lo)).clamp(0.0, 1.0) as f32;
            let col: Vec<f32> = (0..w).map(|i| cover(i, *x, *bw)).collect();
            let mut out = vec![0.0f32; w * h];
            for (j, row) in out.chunks_mut(w.max(1)).enumerate() {
                let v = cover(j, *y, *bh);
                if v > 0.0 {
                    row.iter_mut().zip(&col).for_each(|(o, c)| *o = v * c);
                }
            }
            out
        }
        Area::Ellipse([x, y, bw, bh]) => {
            let (rx, ry) = (bw / 2.0, bh / 2.0);
            filled(w, h, |px, py| {
                let (dx, dy) = ((px - x - rx) / rx, (py - y - ry) / ry);
                0.5 - (dx.hypot(dy) - 1.0) * rx.min(ry)
            })
        }
        // A point stands for the small thing it marks.
        Area::Point([x, y]) => {
            let r = w.max(h) as f64 * 0.015;
            filled(w, h, |px, py| 0.5 + r - (px - x).hypot(py - y))
        }
        Area::Mask(_) => vec![0.0; w * h],
    }
}

/// Where `e` lies on a shot of the whole of `doc`.
pub(crate) fn element_on(cmd: &str, s: &Session, doc: &Document, r: &Record, e: &super::record::Element, shot: &Shot) -> Result<Vec<f32>> {
    let map = r.from_source(doc).ok_or_else(|| wrong(cmd, "the canvas was changed outside a plan"))?;
    if e.area.iter().any(|a| matches!(a, Area::Mask(_))) {
        // Read from the picture without the plans, as the plans' own masks are.
        let base = super::plan::without(doc, &super::plan::ours(doc, r));
        let g = Ground::new(cmd, s, &base, doc, Some(r))?;
        let node = Node { shape: Shape::Element(e.id.clone()), invert: false, grow: None, refine: None, feather: None, density: 1.0 };
        let m = g.eval(cmd, &node, 0)?;
        return Ok(reduced(&m, g.w, g.h, shot.w, shot.h));
    }
    let scale = Map([shot.w as f64 / f64::from(doc.size.width.max(1)), 0.0, 0.0, 0.0, shot.h as f64 / f64::from(doc.size.height.max(1)), 0.0]);
    let mut out = vec![0.0f32; shot.w * shot.h];
    for a in &e.area {
        out.iter_mut().zip(drawn(&a.mapped(&map).mapped(&scale), shot.w, shot.h)).for_each(|(o, v)| *o = o.max(v));
    }
    Ok(out)
}

/// Ease a 0..1 ramp so neither end shows as a line.
fn smooth(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A soft edge about `r` pixels wide to each side. Wide feathers of a large mask take three box
/// passes, which look the same as a Gaussian and cost the same at every radius.
fn feather(m: Vec<f32>, w: usize, h: usize, r: f32) -> Vec<f32> {
    if r < 0.3 {
        return m;
    }
    if r < 6.0 {
        return sel::feather(&m, w, h, r / 2.0);
    }
    // Three boxes of radius b have a deviation of √(b(b+1)); aim at r/2, so `r` reaches 2σ.
    let sigma = f64::from(r) / 2.0;
    let b = ((sigma * sigma + 0.25).sqrt() - 0.5).round().max(1.0) as usize;
    let m = box_mean(&m, w, h, b);
    let m = box_mean(&m, w, h, b);
    box_mean(&m, w, h, b).into_iter().map(|v| v.clamp(0.0, 1.0)).collect()
}

/// `m` (full size) sampled at the size of a shot of the whole canvas.
pub(crate) fn reduced(m: &[f32], w: usize, h: usize, to_w: usize, to_h: usize) -> Vec<f32> {
    (0..to_w * to_h)
        .map(|i| {
            let (x, y) = ((i % to_w * 2 + 1) * w / (to_w * 2), (i / to_w * 2 + 1) * h / (to_h * 2));
            m.get(y.min(h - 1) * w + x.min(w - 1)).copied().unwrap_or(0.0)
        })
        .collect()
}

/// What a mask covers, with warnings: of nothing, of everything, of edges that will show, and of
/// spill outside the element it is meant for.
pub(crate) fn describe(cmd: &str, g: &Ground, m: &[f32], shot: &Shot, target: Option<&str>) -> Result<(Value, Vec<String>)> {
    let small = reduced(m, g.w, g.h, shot.w, shot.h);
    let st = measure::mask_stats(&shot.photo()?, &small).map_err(look::unmeasurable)?;
    let pc = |v: f32| measure::round(v * 100.0, 1);
    let mut warnings = Vec::new();
    if st.touched < 1e-5 {
        warnings.push("the mask selects nothing here".into());
    } else if st.coverage > 0.97 {
        warnings.push("the mask covers practically the whole picture: this is not a local change".into());
    }
    if st.touched > 1e-5 && st.soft < 0.05 && st.follows_edges < 0.5 && st.coverage < 0.97 {
        warnings.push("the mask has a hard edge where the picture has none, so a strong change will show it: add \"feather\" or \"refine\"".into());
    }
    if g.guessed.get() {
        warnings.push("“subject” and “sky” are guesses from contrast and colour: parts may be missing and others included (water for sky). Look at photo.view {\"show\":\"mask\"} and add or subtract what is wrong".into());
    }
    let mut spill = Value::Null;
    if let Some(id) = target {
        let node = Node { shape: Shape::Element(id.into()), invert: false, grow: Some(Length::Percent(1.0)), refine: None, feather: None, density: 1.0 };
        let on = g.eval(cmd, &node, 0)?;
        let (mut all, mut out, mut hit, mut size) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        for (v, o) in m.iter().zip(&on) {
            all += f64::from(*v);
            out += f64::from(v * (1.0 - o));
            hit += f64::from(v.min(*o));
            size += f64::from(*o);
        }
        let outside = if all > 0.0 { (out / all) as f32 } else { 0.0 };
        spill = json!({"element": id, "outsidePercent": pc(outside), "elementCoveredPercent": pc(if size > 0.0 { (hit / size) as f32 } else { 0.0 })});
        if outside > 0.25 {
            warnings.push(format!(
                "{} % of the mask lies outside `{id}`, the element it is meant for: look at photo.view {{\"show\":\"mask\"}} and tighten it",
                pc(outside)
            ));
        }
    }
    let (w, h) = (g.w as f32, g.h as f32);
    Ok((
        json!({
            "coveragePercent": pc(st.coverage), "touchedPercent": pc(st.touched), "softPercent": pc(st.soft),
            "bounds": ([st.bounds[0] * w, st.bounds[1] * h, st.bounds[2] * w, st.bounds[3] * h].map(f32::round)),
            "edgesOnPictureEdgesPercent": pc(st.follows_edges), "pieces": st.pieces, "spill": spill,
        }),
        warnings,
    ))
}

const MASK: &str = "photo.mask";

/// Turn an expression into the selection.
fn select(s: &mut Session, p: &Value) -> Result<Value> {
    known(MASK, p, &["mask", "coords", "target"])?;
    let v = p.get("mask").ok_or_else(|| bad(MASK, "pass `mask`"))?;
    let node = parse(MASK, v)?;
    let target: Option<String> = opt(MASK, p, "target")?;
    let st = s.active().ok_or(EngineError::NoDocument)?;
    let doc = st.doc.clone();
    let node =
        if super::record::fraction_param(MASK, p)? { parse(MASK, &from_fractions(v, f64::from(doc.size.width), f64::from(doc.size.height)))? } else { node };
    let record = super::record::load(&doc)?;
    let (m, stats, warnings) = {
        // As every plan reads it: the picture without the plans' layers.
        let under = record.as_ref().map_or_else(|| (*doc).clone(), |r| super::plan::without(&doc, &super::plan::ours(&doc, r)));
        let g = Ground::new(MASK, s, &under, &doc, record.as_ref())?;
        let m = g.eval(MASK, &node, 0)?;
        let shot = look::shot(MASK, &under, None, look::MEASURE_SIDE)?;
        let (stats, warnings) = describe(MASK, &g, &m, &shot, target.as_deref())?;
        (m, stats, warnings)
    };
    let surface = sel::mask_to_surface(&m, doc.bounds());
    if surface.tile_count() == 0 {
        return Err(bad(MASK, "the mask selects nothing here; the selection was left as it was"));
    }
    s.edit("Photographic Mask", |doc, _| {
        doc.selection = Some(surface);
        Ok(())
    })?;
    let st = s.active().ok_or(EngineError::NoDocument)?;
    Ok(json!({"mask": node.json(), "stats": stats, "warnings": warnings, "document": super::record::here(st)}))
}

/// What `photo.*` says about masks wherever one is taken.
pub(crate) const HELP: &str = r##"mask: one shape {"whole":true} | {"box":[x,y,w,h]} | {"ellipse":[x,y,w,h]} | {"polygon":[[x,y],…]} | {"stroke":{"points":[[x,y],…],"size":len}} | {"gradient":{"from":[x,y] (full),"to":[x,y] (none)}} | {"radial":{"center":[x,y],"inner":len,"outer":len}} | {"light":[lo,hi] L* 0..100,"falloff":10} | {"color":{"at":[x,y]}|"#rrggbb","range":ΔE=30} | {"element":id} | {"selection":true} | {"channel":name} | {"layerMask":layerId} | {"subject":true} | {"sky":true} | {"all":[mask,…]} (where all overlap) | {"any":[mask,…]} | {"subtract":[mask, taken away,…]}, plus "grow":len (negative shrinks),"refine":len (follow the picture's edges),"invert":bool,"feather":len,"density":0..1, applied in that order; len is pixels or "2%" of the longer side"##;

pub(crate) fn specs() -> Vec<CommandSpec> {
    vec![spec(
        MASK,
        "Photographic Mask",
        r##"{"mask":mask,"coords":"pixels|fraction"="pixels","target":element id? (reports how much falls outside it)} → {mask,stats:{coveragePercent,softPercent,bounds,edgesOnPictureEdgesPercent,pieces,spill},warnings:[str],document}; mask: one shape {"whole":true} | {"box":[x,y,w,h]} | {"ellipse":[x,y,w,h]} | {"polygon":[[x,y],…]} | {"stroke":{"points":[[x,y],…],"size":len}} | {"gradient":{"from":[x,y] (full),"to":[x,y] (none)}} | {"radial":{"center":[x,y],"inner":len,"outer":len}} | {"light":[lo,hi] L* 0..100,"falloff":10} | {"color":{"at":[x,y]}|"#rrggbb","range":ΔE=30} | {"element":id} | {"selection":true} | {"channel":name} | {"layerMask":layerId} | {"subject":true} | {"sky":true} | {"all":[mask,…]} (where all overlap) | {"any":[mask,…]} | {"subtract":[mask, taken away,…]}, plus "grow":len (negative shrinks),"refine":len (follow the picture's edges),"invert":bool,"feather":len,"density":0..1, applied in that order; len is pixels or "2%" of the longer side (makes the active selection from places, tones and colours, one history step; "subject" and "sky" are guesses from contrast and colour: look at photo.view {"show":"mask"} before relying on one; a box is a region, not an outline)"##,
        select,
    )]
}

#[cfg(test)]
mod tests;
