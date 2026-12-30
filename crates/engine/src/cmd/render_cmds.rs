//! Filter › Render › Flame…, Picture Frame… and Tree…: procedural renderers
//! (`magicpic_algo::render2`). They draw onto the active pixel layer (or a
//! new layer with `newLayer: true`, or when the active layer has no pixels),
//! inside the selection, in any colour mode and depth, as one undo step.
//! Results report what was drawn (`layer`, `bounds`, `primitives`) so agents
//! can verify them without screenshots.
//!
//! Starfield, Starburst and Bokeh are MagicPic's own (no Photoshop counterpart, so no menu item):
//! the dreamy-photo elements agents otherwise build from noise, blurs, levels and gradients. They
//! draw on a new Screen layer by default, seeded, so the same call gives the same picture.

use magicpic_algo::render2::{self, Blend, FlameSpec, FrameSpec, Prim, TreeSpec};
use magicpic_doc::{Layer, LayerContent};
use magicpic_geom::Rect;
use magicpic_raster::Surface;
use serde_json::{Map, Value, json};

use crate::commands::CommandSpec;
use crate::{EngineError, Result, Session};

/// `[r, g, b(, a)]` (0–1) or `#rrggbb` → `[r, g, b, a]`.
fn parse_colour(v: &Value) -> Option<[f32; 4]> {
    match v {
        Value::Array(a) if a.len() >= 3 => {
            let c = |j: usize, d: f64| a.get(j).and_then(Value::as_f64).unwrap_or(d) as f32;
            Some([c(0, 0.0), c(1, 0.0), c(2, 0.0), c(3, 1.0)])
        }
        Value::String(h) if h.len() == 7 && h.starts_with('#') => {
            let ch = |j: usize| h.get(j..j + 2).and_then(|s| u8::from_str_radix(s, 16).ok()).map_or(0.0, |v| v as f32 / 255.0);
            Some([ch(1), ch(3), ch(5), 1.0])
        }
        _ => None,
    }
}

/// Params as an object with the named colour keys normalized to arrays (invalid ones dropped).
fn normalized(p: &Value, colours: &[&str]) -> Map<String, Value> {
    let mut m = p.as_object().cloned().unwrap_or_default();
    m.remove("layer");
    m.remove("newLayer");
    m.remove("path");
    for k in colours {
        if let Some(v) = m.remove(*k)
            && let Some(c) = parse_colour(&v)
        {
            m.insert((*k).to_string(), json!(c));
        }
    }
    m
}

/// Integer fields of a spec (`u32` in [`FlameSpec`], [`TreeSpec`], [`FrameSpec`]) given as JSON
/// floats: dialogs send every number as a float (`1.0`) and agents may too, which serde refuses
/// for a `u32` ("invalid type: floating point `1.0`, expected u32", #2501). Finite floats round to
/// the nearest integer, like [`crate::commands::int`]; a negative or too-large result is then
/// still refused by `spec_from`. Strings (names) and other types are left alone.
fn whole_numbers(m: &mut Map<String, Value>, keys: &[&str]) {
    for k in keys {
        if let Some(Value::Number(n)) = m.get(*k)
            && !(n.is_u64() || n.is_i64())
            && let Some(f) = n.as_f64().filter(|f| f.is_finite())
        {
            m.insert((*k).to_string(), json!(f.round() as i64));
        }
    }
}

fn spec_from<T: serde::de::DeserializeOwned>(m: Map<String, Value>) -> Result<T> {
    serde_json::from_value(Value::Object(m)).map_err(|e| EngineError::Other(format!("invalid parameters: {e}")))
}

/// Accepts a 1-based number or a name (camelCase) for an enumerated option.
fn index_param(m: &mut Map<String, Value>, k: &str, names: &[&str]) {
    if let Some(Value::String(n)) = m.get(k) {
        let lower = n.to_ascii_lowercase().replace([' ', '-', '_'], "");
        let i = names.iter().position(|s| s.to_ascii_lowercase().replace([' ', '-', '_'], "") == lower).map_or(1, |i| i + 1);
        m.insert(k.to_string(), json!(i));
    }
}

/// Flattened polylines of the path Flame follows: `path` (a saved path name, `"work"`), else the
/// work path, else the first saved path. `None` when the document has no path.
fn flame_paths(s: &Session, p: &Value) -> Option<Vec<Vec<(f32, f32)>>> {
    let d = s.active()?;
    let doc = &d.doc;
    let path = match p.get("path").and_then(Value::as_str) {
        Some(n) if !n.is_empty() && !n.eq_ignore_ascii_case("work") => doc.paths.iter().find(|sp| sp.name == n).map(|sp| &sp.path),
        _ => doc.work_path.as_ref().or_else(|| doc.paths.first().map(|sp| &sp.path)),
    }?;
    let polys: Vec<Vec<(f32, f32)>> = magicpic_vector::flatten_path(path, 0.5)
        .into_iter()
        .map(|pl| {
            let mut v: Vec<(f32, f32)> = pl.pts.iter().map(|&(x, y)| (x as f32, y as f32)).collect();
            if pl.closed
                && let Some(&f) = v.first()
            {
                v.push(f);
            }
            v
        })
        .filter(|v| !v.is_empty())
        .collect();
    (!polys.is_empty()).then_some(polys)
}

/// Draws `prims` onto the target layer as one undo step. A layer created for them gets `blend`.
fn draw(s: &mut Session, label: &str, p: &Value, prims: Vec<Prim>, extra: Value) -> Result<Value> {
    draw_with(s, label, p, prims, extra, None)
}

fn draw_with(s: &mut Session, label: &str, p: &Value, prims: Vec<Prim>, extra: Value, blend: Option<magicpic_color::BlendMode>) -> Result<Value> {
    let want_new = p.get("newLayer").and_then(Value::as_bool).unwrap_or(false);
    let target = p.get("layer").map(|_| crate::commands::layer_param(s, p)).transpose()?;
    let count = prims.len();
    let (layer, created, used) = s.edit(label, |doc, active| {
        let id = target.or(*active);
        let raster = id.and_then(|i| doc.layer(i)).is_some_and(|l| matches!(l.content, LayerContent::Raster(_)));
        let (id, created) = if want_new || !raster {
            let mut l = Layer::new(label.trim_end_matches('…'), LayerContent::Raster(Surface::new(doc.pixel_format())));
            if let Some(mode) = blend {
                l.blend = mode;
            }
            let nid = crate::layer_place::insert_new(doc, *active, l, crate::layer_place::Place::AutoEditable);
            *active = Some(nid);
            (nid, true)
        } else {
            (id.ok_or(EngineError::Other("no active layer".into()))?, false)
        };
        let selection = doc.selection.clone();
        let mut clip = doc.bounds();
        if let Some(sel) = &selection {
            clip = clip.intersect(&sel.content_bounds());
        }
        let surf = crate::commands::paint_surface(doc, id, &Value::Null)?;
        let used = render2::composite(surf, &prims, clip, selection.as_ref());
        surf.prune();
        Ok((id, created, used))
    })?;
    let mut r = json!({
        "layer": layer.0,
        "newLayer": created,
        "bounds": if used.is_empty() { Value::Null } else { json!([used.x0, used.y0, used.x1, used.y1]) },
        "primitives": count,
    });
    if let (Value::Object(m), Value::Object(e)) = (&mut r, extra) {
        m.extend(e);
    }
    Ok(r)
}

fn canvas(s: &Session) -> Result<Rect> {
    Ok(s.active().ok_or(EngineError::NoDocument)?.doc.bounds())
}

fn run_flame(s: &mut Session, p: &Value) -> Result<Value> {
    let mut m = normalized(p, &["color"]);
    if !m.get("useCustomColor").and_then(Value::as_bool).unwrap_or(m.contains_key("color")) {
        m.remove("color");
    }
    m.remove("useCustomColor");
    if let Some(Value::Number(q)) = m.get("quality").cloned() {
        m.insert("quality".into(), json!(q.as_f64().unwrap_or(2.0).clamp(0.0, 4.0) as u32));
    } else if let Some(Value::String(q)) = m.get("quality").cloned() {
        let i = ["draft", "low", "medium", "high", "fine"].iter().position(|n| *n == q).unwrap_or(2);
        m.insert("quality".into(), json!(i));
    }
    whole_numbers(&mut m, &["seed"]);
    let spec: FlameSpec = spec_from(m)?;
    let found = flame_paths(s, p);
    let used_path = found.is_some();
    let paths = found.unwrap_or_else(|| {
        let c = canvas(s).unwrap_or(Rect::new(0, 0, 1, 1));
        if spec.flame_type == render2::FlameType::CandleLight {
            vec![vec![(c.x0 as f32 + c.width() as f32 * 0.5, c.y0 as f32 + c.height() as f32 * 0.75)]]
        } else {
            vec![render2::default_flame_path(c)]
        }
    });
    let prims = render2::flame(&spec, &paths);
    draw(s, "Flame…", p, prims, json!({ "usedPath": used_path }))
}

fn run_tree(s: &mut Session, p: &Value) -> Result<Value> {
    let mut m = normalized(p, &["leavesColor", "branchesColor"]);
    index_param(&mut m, "baseTreeType", &render2::tree_type_names());
    if m.contains_key("leavesColor") && !m.contains_key("defaultLeaves") {
        m.insert("defaultLeaves".into(), json!(false));
    }
    if m.contains_key("branchesColor") && !m.contains_key("customBranchColor") {
        m.insert("customBranchColor".into(), json!(true));
    }
    whole_numbers(&mut m, &["baseTreeType", "lightDirection", "seed"]);
    let spec: TreeSpec = spec_from(m)?;
    let prims = render2::tree(&spec, canvas(s)?);
    let name = render2::tree_type_names()[(spec.base_tree_type.clamp(1, 34) - 1) as usize];
    draw(s, "Tree…", p, prims, json!({ "treeType": name }))
}

fn run_frame(s: &mut Session, p: &Value) -> Result<Value> {
    let mut m = normalized(p, &["vineColor", "flowerColor", "leafColor"]);
    index_param(&mut m, "frame", &render2::FRAME_STYLES);
    whole_numbers(&mut m, &["frame", "lines", "seed"]);
    let spec: FrameSpec = spec_from(m)?;
    let prims = render2::picture_frame(&spec, canvas(s)?);
    let name = render2::FRAME_STYLES[(spec.frame.clamp(1, render2::FRAME_STYLES.len() as u32) - 1) as usize];
    draw(s, "Picture Frame…", p, prims, json!({ "frame": name }))
}

// ---------------------------------------------------------------------------
// Starfield, Starburst, Bokeh
// ---------------------------------------------------------------------------

/// Most primitives one call draws: each star or disc is one to three.
const MAX_ELEMENTS: usize = 50_000;
/// Most `points` a Starburst takes.
const MAX_POINTS: usize = 1_000;
const MAX_COLOURS: usize = 64;

/// A small seeded generator (SplitMix64): the same seed gives the same picture everywhere.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(seed ^ 0x9E37_79B9_7F4A_7C15)
    }
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// Uniform in [0, 1).
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
    fn between(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.unit()
    }
}

/// The render commands that draw on a layer of their own (`newLayer` is on by default): Starfield,
/// Starburst and Bokeh. They never edit a targeted mask or channel, so they run whatever the
/// active layer is (adjustment, fill, group, type, smart object) and neither the shell nor the
/// engine adds a Channels-panel `"target"` to them.
pub const OWN_LAYER_RENDERERS: &[&str] = &["filter.render.starfield", "filter.render.starburst", "filter.render.bokeh"];

/// Whether command `id` draws on a new layer of its own (see [`OWN_LAYER_RENDERERS`]).
pub fn draws_own_layer(id: &str) -> bool {
    OWN_LAYER_RENDERERS.contains(&id)
}

/// Only these keys; anything else is a typo the caller should hear about. `"target"` (the
/// Channels-panel target an older shell or a recorded action adds to every `filter.*` command)
/// is accepted and ignored: these renderers draw on a layer of their own.
fn only(cmd: &str, p: &Value, keys: &[&str]) -> Result<()> {
    if let Some(k) = p.as_object().and_then(|o| o.keys().find(|k| k.as_str() != "target" && !keys.contains(&k.as_str()))) {
        return Err(EngineError::Other(format!("{cmd}: unknown parameter `{k}` (takes {})", keys.join(", "))));
    }
    if !p.is_object() && !p.is_null() {
        return Err(EngineError::Other(format!("{cmd}: params must be an object")));
    }
    Ok(())
}

/// A number in `lo..=hi`, or `default` when absent.
fn number(cmd: &str, p: &Value, key: &str, default: f32, lo: f32, hi: f32) -> Result<f32> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v
            .as_f64()
            .map(|n| n as f32)
            .filter(|n| n.is_finite() && (lo..=hi).contains(n))
            .ok_or_else(|| EngineError::Other(format!("{cmd}: `{key}` must be a number from {lo} to {hi}, got {v}"))),
    }
}

/// `[min, max]` within `lo..=hi` (either order), or `default`.
fn span(cmd: &str, p: &Value, key: &str, default: (f32, f32), lo: f32, hi: f32) -> Result<(f32, f32)> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Array(a)) if a.len() == 2 => {
            let get = |i: usize| a.get(i).and_then(Value::as_f64).map(|n| n as f32).filter(|n| n.is_finite() && (lo..=hi).contains(n));
            match (get(0), get(1)) {
                (Some(x), Some(y)) => Ok((x.min(y), x.max(y))),
                _ => Err(EngineError::Other(format!("{cmd}: `{key}` must be [min, max] with numbers from {lo} to {hi}"))),
            }
        }
        Some(v) => Err(EngineError::Other(format!("{cmd}: `{key}` must be [min, max], got {v}"))),
    }
}

fn seed(cmd: &str, p: &Value) -> Result<u64> {
    match p.get("seed") {
        None | Some(Value::Null) => Ok(0),
        Some(v) => v
            .as_u64()
            .filter(|s| *s <= u64::from(u32::MAX))
            .ok_or_else(|| EngineError::Other(format!("{cmd}: `seed` must be a whole number from 0 to 4294967295"))),
    }
}

fn colour_param(cmd: &str, p: &Value, key: &str) -> Result<Option<[f32; 4]>> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => parse_colour(v)
            .filter(|c| c.iter().all(|x| x.is_finite()))
            .map(|c| Some(c.map(|x| x.clamp(0.0, 1.0))))
            .ok_or_else(|| EngineError::Other(format!("{cmd}: `{key}` must be \"#rrggbb\" or [r, g, b] from 0 to 1, got {v}"))),
    }
}

/// `region` `{x, y, width, height}` within the canvas, or the canvas.
fn region(cmd: &str, s: &Session, p: &Value) -> Result<Rect> {
    let c = canvas(s)?;
    let Some(v) = p.get("region").filter(|v| !v.is_null()) else { return Ok(c) };
    let field = |k: &str| v.get(k).and_then(Value::as_i64).and_then(|n| i32::try_from(n).ok());
    let (Some(x), Some(y), Some(w), Some(h)) = (field("x"), field("y"), field("width"), field("height")) else {
        return Err(EngineError::Other(format!("{cmd}: `region` needs whole `x`, `y`, `width` and `height` in pixels")));
    };
    let r = Rect::new(x, y, x.saturating_add(w.max(0)), y.saturating_add(h.max(0))).intersect(&c);
    if r.is_empty() { Err(EngineError::Other(format!("{cmd}: `region` lies outside the canvas"))) } else { Ok(r) }
}

fn with_alpha(c: [f32; 4], a: f32) -> [f32; 4] {
    [c[0], c[1], c[2], (c[3] * a).clamp(0.0, 1.0)]
}

/// `falloff` `{"from": [x, y], "to": [x, y]}` in pixels (D1): a linear fade of what a renderer
/// draws, full at `from` and gone at `to` and beyond, like a gradient on the layer. "Stars fade
/// out above the rooftop" is `from` on the roofline and `to` higher up.
struct Falloff {
    from: (f32, f32),
    along: (f32, f32),
    length2: f32,
}

impl Falloff {
    /// The strength at `(x, y)`: 1 on `from`'s side, 0 at `to` and beyond.
    fn at(&self, x: f32, y: f32) -> f32 {
        let t = ((x - self.from.0) * self.along.0 + (y - self.from.1) * self.along.1) / self.length2;
        (1.0 - t).clamp(0.0, 1.0)
    }
}

fn falloff(cmd: &str, p: &Value) -> Result<Option<Falloff>> {
    let Some(v) = p.get("falloff").filter(|v| !v.is_null()) else { return Ok(None) };
    let bad = || EngineError::Other(format!("{cmd}: `falloff` must be {{\"from\": [x, y], \"to\": [x, y]}} in pixels, two different points"));
    let point = |k: &str| -> Option<(f32, f32)> {
        let a = v.get(k)?.as_array().filter(|a| a.len() == 2)?;
        let n = |i: usize| a.get(i)?.as_f64().filter(|n| n.is_finite() && n.abs() <= 1e6).map(|n| n as f32);
        Some((n(0)?, n(1)?))
    };
    if v.as_object().is_some_and(|o| o.keys().any(|k| k != "from" && k != "to")) {
        return Err(bad());
    }
    let (Some(from), Some(to)) = (point("from"), point("to")) else { return Err(bad()) };
    let along = (to.0 - from.0, to.1 - from.1);
    let length2 = along.0 * along.0 + along.1 * along.1;
    if !(length2 >= 1e-6 && length2.is_finite()) {
        return Err(bad());
    }
    Ok(Some(Falloff { from, along, length2 }))
}

/// The brightness of the picture under `area` (D3), from a reduced composite (at most 512 px a
/// side): 0..1 by Photoshop's luminosity weights, as `document.histogram` counts it.
struct Brightness {
    area: Rect,
    w: usize,
    h: usize,
    lum: Vec<f32>,
}

impl Brightness {
    /// Longest side of the reduced composite.
    const SIDE: f32 = 512.0;

    fn of(s: &Session, area: Rect) -> Result<Brightness> {
        let st = s.active().ok_or(EngineError::NoDocument)?;
        let (aw, ah) = (area.width().max(1) as f32, area.height().max(1) as f32);
        let k = (Self::SIDE / aw.max(ah)).min(1.0);
        let (w, h) = (((aw * k).ceil() as u32).max(1), ((ah * k).ceil() as u32).max(1));
        let buf = magicpic_compose::render_reduced_rect(&st.doc, area, w, h);
        let lum = buf
            .into_px()
            .iter()
            .map(|q| if q.iter().all(|v| v.is_finite()) { (0.30 * q[0] + 0.59 * q[1] + 0.11 * q[2]).clamp(0.0, 1.0) } else { 0.0 })
            .collect();
        Ok(Brightness { area, w: w as usize, h: h as usize, lum })
    }

    fn at(&self, x: f32, y: f32) -> f32 {
        let fx = ((x - self.area.x0 as f32) / self.area.width().max(1) as f32 * self.w as f32).floor();
        let fy = ((y - self.area.y0 as f32) / self.area.height().max(1) as f32 * self.h as f32).floor();
        let (ix, iy) = ((fx.max(0.0) as usize).min(self.w.saturating_sub(1)), (fy.max(0.0) as usize).min(self.h.saturating_sub(1)));
        self.lum.get(iy * self.w + ix).copied().unwrap_or(0.0)
    }
}

/// How much of a star `avoidBright` `a` (0..1) keeps over brightness `l`: everything where the
/// picture is darker than `1 - a/2 - 0.15`, nothing where it is brighter than `1 - a/2`, a linear
/// fade between. At 1 a star over a sky brighter than mid-grey is gone.
fn keep_over(l: f32, a: f32) -> f32 {
    if a <= 0.0 {
        return 1.0;
    }
    let threshold = 1.0 - 0.5 * a;
    ((threshold - l) / 0.15).clamp(0.0, 1.0)
}

/// The params `draw` reads, with `newLayer` on unless the caller turned it off.
fn on_new_layer(p: &Value) -> Value {
    let mut m = p.as_object().cloned().unwrap_or_default();
    m.entry("newLayer").or_insert(json!(true));
    Value::Object(m)
}

/// `filter.render.starfield`: many small stars of varied size and brightness.
fn run_starfield(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "filter.render.starfield";
    only(CMD, p, &["density", "sizeRange", "seed", "color", "brightness", "region", "falloff", "glow", "glowColor", "avoidBright", "newLayer", "layer"])?;
    let density = number(CMD, p, "density", 600.0, 0.0, 20_000.0)?;
    let (r0, r1) = span(CMD, p, "sizeRange", (0.4, 2.2), 0.1, 50.0)?;
    let brightness = number(CMD, p, "brightness", 1.0, 0.0, 2.0)?;
    let colour = colour_param(CMD, p, "color")?;
    let glow = number(CMD, p, "glow", 0.0, 0.0, 1.0)?;
    let glow_colour = colour_param(CMD, p, "glowColor")?;
    let avoid = number(CMD, p, "avoidBright", 0.0, 0.0, 1.0)?;
    let fade = falloff(CMD, p)?;
    let seed = seed(CMD, p)?;
    let area = region(CMD, s, p)?;
    let under = if avoid > 0.0 { Some(Brightness::of(s, area)?) } else { None };
    let pixels = f64::from(area.width()) * f64::from(area.height());
    // A core, a glow for the big ones, and a coloured halo with `glow`.
    let per_star = if glow > 0.0 { 3 } else { 2 };
    let count = ((f64::from(density) * pixels / 1e6).round() as usize).min(MAX_ELEMENTS / per_star);
    let mut rng = Rng::new(seed);
    let mut prims = Vec::with_capacity(count * per_star);
    let mut drawn = 0usize;
    for _ in 0..count {
        let x = rng.between(area.x0 as f32, area.x1 as f32);
        let y = rng.between(area.y0 as f32, area.y1 as f32);
        // Many faint small stars, few big bright ones, as in a real sky.
        let t = rng.unit().powi(3);
        let r = r0 + (r1 - r0) * t;
        let light = ((0.25 + 0.75 * rng.unit()) * (0.6 + 0.4 * t) * brightness).min(1.0);
        // Faded toward `falloff.to` and over bright sky; the random draws above stay the same,
        // so the same seed places the same stars with or without these.
        let keep = fade.as_ref().map_or(1.0, |f| f.at(x, y)) * under.as_ref().map_or(1.0, |b| keep_over(b.at(x, y), avoid));
        let light = light * keep;
        let tint = colour.unwrap_or_else(|| {
            let k = rng.unit();
            if k < 0.15 {
                [0.75, 0.85, 1.0, 1.0]
            } else if k < 0.25 {
                [1.0, 0.9, 0.75, 1.0]
            } else {
                [1.0, 1.0, 1.0, 1.0]
            }
        });
        // The tint was drawn above either way, so a skipped star leaves the sequence as it was.
        if keep <= 0.002 {
            continue;
        }
        drawn += 1;
        // A star smaller than a pixel lights its pixel by its area instead.
        let (radius, alpha) = if r < 1.0 { (1.0, light * r) } else { (r, light) };
        let mut core = Prim::ellipse((x, y), radius, radius, 0.0, with_alpha(tint, alpha), with_alpha(tint, alpha * 0.15));
        core.soft = (radius * 0.6).max(1.0);
        core.blend = Blend::Add;
        prims.push(core);
        if r > 1.4 {
            let mut glow = Prim::ellipse((x, y), r * 3.5, r * 3.5, 0.0, with_alpha(tint, alpha * 0.18), with_alpha(tint, 0.0));
            glow.soft = r * 2.0;
            glow.blend = Blend::Add;
            prims.push(glow);
        }
        // D2: a soft coloured halo on every star, as the hand-made glow layer (a copy blurred
        // 7 px, brightened, colourised) gave: a few pixels wide even for the smallest stars.
        if glow > 0.0 {
            let c = glow_colour.unwrap_or(tint);
            let halo_r = (r * 5.0).max(3.0) * (0.6 + 0.4 * glow);
            let mut halo = Prim::ellipse((x, y), halo_r, halo_r, 0.0, with_alpha(c, light * glow * 0.45), with_alpha(c, 0.0));
            halo.soft = halo_r * 0.7;
            halo.blend = Blend::Add;
            prims.push(halo);
        }
    }
    let p = on_new_layer(p);
    draw_with(s, "Starfield", &p, prims, json!({"stars": count, "drawn": drawn, "seed": seed}), Some(magicpic_color::BlendMode::Screen))
}

/// One Starburst point: `{x, y, size?, rayLength?, angle?, color?}`.
struct Burst {
    x: f32,
    y: f32,
    size: f32,
    ray: Option<f32>,
    angle: Option<f32>,
    colour: Option<[f32; 4]>,
}

/// The Starburst points: `points`, or without it (Filter > Render > Starburst's dialog) one star
/// of `size` in the middle of the selection, else of the canvas.
fn bursts(cmd: &str, s: &Session, p: &Value) -> Result<Vec<Burst>> {
    if p.get("points").is_none_or(Value::is_null) {
        let st = s.active().ok_or(EngineError::NoDocument)?;
        let area = st.doc.selection.as_ref().map(|sel| sel.content_bounds()).filter(|r| !r.is_empty()).unwrap_or_else(|| st.doc.bounds());
        let centre = ((area.x0 as f32 + area.x1 as f32) / 2.0, (area.y0 as f32 + area.y1 as f32) / 2.0);
        return Ok(vec![Burst { x: centre.0, y: centre.1, size: number(cmd, p, "size", 4.0, 0.5, 500.0)?, ray: None, angle: None, colour: None }]);
    }
    let Some(points) = p.get("points").and_then(Value::as_array).filter(|a| !a.is_empty()) else {
        return Err(EngineError::Other(format!("{cmd}: `points` must be a non-empty list of {{\"x\", \"y\", \"size\"}} in pixels")));
    };
    if points.len() > MAX_POINTS {
        return Err(EngineError::Other(format!("{cmd}: at most {MAX_POINTS} points, got {}", points.len())));
    }
    points
        .iter()
        .enumerate()
        .map(|(i, pt)| {
            let at = |k: &str| pt.get(k).and_then(Value::as_f64).map(|v| v as f32).filter(|v| v.is_finite() && v.abs() <= 1e6);
            let (Some(x), Some(y)) = (at("x"), at("y")) else {
                return Err(EngineError::Other(format!("{cmd}: point {i} needs numeric `x` and `y` in pixels")));
            };
            Ok(Burst {
                x,
                y,
                size: number(cmd, pt, "size", 4.0, 0.5, 500.0)?,
                ray: pt.get("rayLength").map(|_| number(cmd, pt, "rayLength", 30.0, 1.0, 5_000.0)).transpose()?,
                angle: pt.get("angle").map(|_| number(cmd, pt, "angle", 0.0, -360.0, 360.0)).transpose()?,
                colour: colour_param(cmd, pt, "color")?,
            })
        })
        .collect()
}

/// `filter.render.starburst`: twinkling stars with soft, tapering rays.
fn run_starburst(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "filter.render.starburst";
    only(CMD, p, &["points", "size", "rays", "rayLength", "taper", "color", "glow", "angle", "newLayer", "layer"])?;
    let points = bursts(CMD, s, p)?;
    // A number, or the dialog's choice ("4", "6", "8").
    let rays = match p.get("rays") {
        None | Some(Value::Null) => 4,
        Some(v) => match v.as_u64().or_else(|| v.as_str().and_then(|t| t.trim().parse().ok())) {
            Some(n @ (4 | 6 | 8)) => n as usize,
            _ => return Err(EngineError::Other(format!("{CMD}: `rays` must be 4, 6 or 8, got {v}"))),
        },
    };
    // 0 (the dialog's default) is the same as leaving it out: 8 x each star's size.
    let ray_length = match p.get("rayLength") {
        None | Some(Value::Null) => None,
        Some(_) => Some(number(CMD, p, "rayLength", 0.0, 0.0, 5_000.0)?).filter(|l| *l >= 1.0),
    };
    let taper = number(CMD, p, "taper", 0.85, 0.0, 1.0)?;
    let glow = number(CMD, p, "glow", 0.5, 0.0, 1.0)?;
    let angle = number(CMD, p, "angle", 0.0, -360.0, 360.0)?;
    let colour = colour_param(CMD, p, "color")?.unwrap_or([1.0, 1.0, 1.0, 1.0]);
    let mut prims = Vec::new();
    for b in &points {
        let col = b.colour.unwrap_or(colour);
        let length = b.ray.or(ray_length).unwrap_or(b.size * 8.0);
        let rotation = b.angle.unwrap_or(angle).to_radians();
        if glow > 0.0 {
            let mut halo = Prim::ellipse((b.x, b.y), b.size * 4.0, b.size * 4.0, 0.0, with_alpha(col, 0.55 * glow), with_alpha(col, 0.0));
            halo.soft = b.size * 2.0;
            halo.blend = Blend::Add;
            prims.push(halo);
        }
        for k in 0..rays {
            // With 8 rays every other one is a shorter, fainter diagonal.
            let minor = rays == 8 && k % 2 == 1;
            let a = rotation + std::f32::consts::TAU * k as f32 / rays as f32;
            let len = if minor { length * 0.55 } else { length };
            let tip = (b.x + a.cos() * len, b.y + a.sin() * len);
            let base = (b.size * 0.45).max(0.6);
            // Narrowing and fading to nothing: no hard "plus sign" ends.
            let end = (base * (1.0 - taper)).max(0.3);
            let mut ray = Prim::capsule((b.x, b.y), tip, base, end, with_alpha(col, if minor { 0.6 } else { 0.9 }), with_alpha(col, 0.0));
            ray.soft = (base * 0.8).max(1.0);
            ray.blend = Blend::Add;
            prims.push(ray);
        }
        let white = [1.0, 1.0, 1.0, 1.0];
        let mut core = Prim::ellipse((b.x, b.y), b.size, b.size, 0.0, white, with_alpha(col, 0.6));
        core.soft = (b.size * 0.5).max(1.0);
        core.blend = Blend::Add;
        prims.push(core);
    }
    let p = on_new_layer(p);
    draw_with(s, "Starburst", &p, prims, json!({"points": points.len(), "rays": rays}), Some(magicpic_color::BlendMode::Screen))
}

/// `filter.render.bokeh`: soft out-of-focus discs of light.
fn run_bokeh(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "filter.render.bokeh";
    only(CMD, p, &["count", "sizeRange", "softness", "colors", "opacity", "seed", "region", "falloff", "newLayer", "layer"])?;
    let area = region(CMD, s, p)?;
    let fade = falloff(CMD, p)?;
    let short = area.width().min(area.height()) as f32;
    let count = number(CMD, p, "count", 40.0, 0.0, 5_000.0)?.round() as usize;
    // Proportional to the image, with no pixel floor: the Filter dialog previews on a reduced
    // proxy, and a floor there would draw relatively bigger discs than OK applies.
    let (r0, r1) = span(CMD, p, "sizeRange", ((short * 0.015).max(0.25), (short * 0.06).max(0.5)), 1.0, 2_000.0)?;
    let softness = number(CMD, p, "softness", 0.3, 0.0, 1.0)?;
    let opacity = number(CMD, p, "opacity", 0.35, 0.0, 1.0)?;
    let seed = seed(CMD, p)?;
    let colours: Vec<[f32; 4]> = match p.get("colors") {
        None | Some(Value::Null) => vec![[1.0, 0.84, 0.63, 1.0], [0.63, 0.78, 1.0, 1.0], [1.0, 0.69, 0.88, 1.0]],
        Some(Value::Array(a)) if !a.is_empty() && a.len() <= MAX_COLOURS => a
            .iter()
            .map(|v| parse_colour(v).filter(|c| c.iter().all(|x| x.is_finite())).map(|c| c.map(|x| x.clamp(0.0, 1.0))))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| EngineError::Other(format!("{CMD}: every `colors` entry must be \"#rrggbb\" or [r, g, b]")))?,
        Some(_) => return Err(EngineError::Other(format!("{CMD}: `colors` must be a list of 1 to {MAX_COLOURS} colours"))),
    };
    let mut rng = Rng::new(seed);
    let mut prims = Vec::with_capacity(count);
    for _ in 0..count {
        let x = rng.between(area.x0 as f32, area.x1 as f32);
        let y = rng.between(area.y0 as f32, area.y1 as f32);
        let r = rng.between(r0, r1);
        let pick = (rng.unit() * colours.len() as f32) as usize;
        let col = colours.get(pick.min(colours.len().saturating_sub(1))).copied().unwrap_or([1.0; 4]);
        let a = opacity * rng.between(0.6, 1.0) * fade.as_ref().map_or(1.0, |f| f.at(x, y));
        if a <= 0.001 {
            continue;
        }
        // Out-of-focus highlights are flat with a slightly brighter rim.
        let mut disc = Prim::ellipse((x, y), r, r, 0.0, with_alpha(col, a * 0.75), with_alpha(col, a));
        disc.soft = (r * softness).max(1.0);
        disc.blend = Blend::Add;
        prims.push(disc);
    }
    let p = on_new_layer(p);
    draw_with(s, "Bokeh", &p, prims, json!({"discs": count, "seed": seed}), Some(magicpic_color::BlendMode::Screen))
}

fn has_doc(s: &Session) -> std::result::Result<(), String> {
    s.active().map(|_| ()).ok_or_else(|| "no document open".into())
}

/// The Render commands of this module.
pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: "filter.render.flame",
            label: "Flame…",
            menu: &["Filter", "Render"],
            shortcut: None,
            params: r##"{"flameType":"oneFlameAlongPath|multipleFlamesAlongPath|multipleFlamesPathDirections|multipleFlamesVariousLength|candleLight|multipleFlamesOneDirection","length":1..1000=150,"randomizeLength":bool,"width":1..1000=40,"angle":-180..180=0,"interval":1..1000=60,"adjustIntervalForLoops":bool=true,"useCustomColor":bool,"color":color,"turbulent":0..100=25,"jag":0..100=25,"opacity":0..100=75,"flameLines":1..100=20,"flameBottomAlignment":0..100=20,"flameStyle":"normal|violent|flat","flameShape":"parallel|toCenter|spread|oval|pointed","randomizeShapes":bool,"seed":u32=0,"quality":"draft|low|medium|high|fine","path":text,"newLayer":bool} → {layer,newLayer,bounds,primitives,usedPath}"##,
            enabled: has_doc,
            run: run_flame,
            journal: true,
        },
        CommandSpec {
            id: "filter.render.pictureFrame",
            label: "Picture Frame…",
            menu: &["Filter", "Render"],
            shortcut: None,
            params: r##"{"frame":"vineWithFlowers|vineWithLeaves|ivy|roses|daisies|berries|bamboo|waves|zigzag|dots|rope|scallops|doubleLine|snowflakes|stars|hearts","margin":0..30=4,"size":1..100=50,"arrangement":1..100=50,"lines":1..5=1,"thickness":1..100=30,"fade":0..100=0,"vineColor":color,"flowerColor":color,"leafColor":color,"seed":u32=0,"newLayer":bool} → {layer,newLayer,bounds,primitives,frame}"##,
            enabled: has_doc,
            run: run_frame,
            journal: true,
        },
        CommandSpec {
            id: "filter.render.tree",
            label: "Tree…",
            menu: &["Filter", "Render"],
            shortcut: None,
            params: r##"{"baseTreeType":1..34=1,"lightDirection":1..5=3,"leavesAmount":0..100=50,"leavesSize":0..200=100,"branchesHeight":50..300=100,"branchesThickness":50..200=100,"defaultLeaves":bool=true,"leavesColor":color,"customBranchColor":bool,"branchesColor":color,"flatShading":bool,"seed":u32=0,"x":0..1=0.5,"y":0..1=0.95,"size":0.05..2=0.8,"newLayer":bool} → {layer,newLayer,bounds,primitives,treeType}"##,
            enabled: has_doc,
            run: run_tree,
            journal: true,
        },
        CommandSpec {
            id: "filter.render.starfield",
            label: "Starfield…",
            menu: &["Filter", "Render"],
            shortcut: None,
            params: r##"{"density":0..20000=600,"sizeRange":[min,max]=[0.4,2.2],"brightness":0..2=1,"color":color,"glow":0..1=0,"glowColor":color,"avoidBright":0..1=0,"falloff":{"from":[x,y],"to":[x,y]}?,"seed":u32=0,"region":{"x","y","width","height"}?,"newLayer":bool=true} → {layer,newLayer,bounds,primitives,stars,drawn,seed} (density: stars per megapixel; sizeRange: star radius in px, 0.1..50; color: default white with a few blue and warm stars; glow: a soft halo around every star, in glowColor (default the star's colour), e.g. 0.6 with "#d080ff" for a violet glow; avoidBright: dims and then skips stars where the picture below is bright (at 1, none over a sky brighter than mid-grey; Screen on a near-white sky shows nothing anyway); falloff: a linear fade in px, full at `from`, gone at `to` and beyond (stars fading out above a roofline: `from` on the roof, `to` higher); the same seed places the same stars with or without glow, avoidBright and falloff; draws on a new Screen layer unless newLayer is false, whatever layer is active; many faint small stars, few bright ones, the bigger ones with a glow; a Channels-panel `target` is ignored)"##,
            enabled: has_doc,
            run: run_starfield,
            journal: true,
        },
        CommandSpec {
            id: "filter.render.starburst",
            label: "Starburst…",
            menu: &["Filter", "Render"],
            shortcut: None,
            params: r##"{"points":[{"x":px,"y":px,"size":0.5..500=4,"rayLength":px?,"angle":deg?,"color":color?}]?,"size":0.5..500=4,"rays":"4|6|8"="4","rayLength":0..5000=0,"taper":0..1=0.85,"glow":0..1=0.5,"angle":-360..360=0,"color":color=#ffffff,"newLayer":bool=true} → {layer,newLayer,bounds,primitives,points,rays} (points: 1..1000 stars in px; without points, one star of `size` in the middle of the selection or canvas; rays: 4, 6 or 8; rayLength: px, 0 means 8 x each star's size; taper: how far the rays narrow; twinkle stars whose rays narrow and fade to nothing instead of ending in a hard plus sign; with 8 rays the diagonals are shorter; a new Screen layer unless newLayer is false, whatever layer is active; a Channels-panel `target` is ignored)"##,
            enabled: has_doc,
            run: run_starburst,
            journal: true,
        },
        CommandSpec {
            id: "filter.render.bokeh",
            label: "Bokeh…",
            menu: &["Filter", "Render"],
            shortcut: None,
            params: r##"{"count":0..5000=40,"sizeRange":[min,max]?,"softness":0..1=0.3,"colors":[color,…]?,"opacity":0..1=0.35,"falloff":{"from":[x,y],"to":[x,y]}?,"seed":u32=0,"region":{"x","y","width","height"}?,"newLayer":bool=true} → {layer,newLayer,bounds,primitives,discs,seed} (sizeRange: disc radius in px, 1..2000, default 1.5% to 6% of the short side; colors: 1..64, default warm, blue and pink; falloff: a linear fade in px, full at `from`, gone at `to` and beyond (bokeh only in the lower half: `from` at the bottom, `to` at the middle; or use `region`); soft out-of-focus discs with a slightly brighter rim, on a new Screen layer unless newLayer is false, whatever layer is active; a Channels-panel `target` is ignored)"##,
            enabled: has_doc,
            run: run_bokeh,
            journal: true,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(depth: u64) -> Session {
        let mut s = Session::new();
        s.execute("file.new", json!({"width": 160, "height": 120, "depth": depth})).unwrap();
        assert_eq!(Some(s.active().unwrap().doc.depth), crate::document_preset_cmds::sample_type(depth));
        s.execute("layer.new.layer", json!({})).unwrap();
        s
    }

    fn pixels(s: &Session) -> Vec<f32> {
        let d = s.active().unwrap();
        d.doc.layer(d.active_layer.unwrap()).unwrap().surface().unwrap().read_region(Rect::new(0, 0, 160, 120))
    }

    fn opaque(s: &Session) -> usize {
        pixels(s).as_chunks::<4>().0.iter().filter(|p| p[3] > 0.05).count()
    }

    #[test]
    fn each_renderer_draws_undoes_and_is_seeded_at_every_depth() {
        for depth in [8, 16, 32] {
            for (id, p) in [
                ("filter.render.flame", json!({})),
                ("filter.render.tree", json!({"baseTreeType": 7})),
                ("filter.render.pictureFrame", json!({"frame": "roses"})),
            ] {
                let mut s = session(depth);
                let r = s.execute(id, p.clone()).unwrap_or_else(|e| panic!("{id}@{depth}: {e}"));
                assert!(r["primitives"].as_u64().unwrap() > 0, "{id}");
                assert!(r["bounds"].is_array(), "{id}@{depth}: {r}");
                let n = opaque(&s);
                assert!(n > 50, "{id}@{depth} drew {n} px");
                let first = pixels(&s);
                s.execute("edit.undo", json!({})).unwrap();
                assert_eq!(opaque(&s), 0, "{id} undo");
                s.execute(id, p.clone()).unwrap();
                assert_eq!(pixels(&s), first, "{id} deterministic");
                s.execute("edit.undo", json!({})).unwrap();
                let mut q = p.clone();
                q["seed"] = json!(5);
                s.execute(id, q).unwrap();
                assert_ne!(pixels(&s), first, "{id} seed changes the result");
            }
        }
    }

    #[test]
    fn flame_follows_the_work_path() {
        let mut s = session(8);
        let r = s.execute("filter.render.flame", json!({})).unwrap();
        assert_eq!(r["usedPath"], json!(false));
        s.execute("edit.undo", json!({})).unwrap();
        // A vertical line path on the left edge: the flame stays near it.
        s.edit("path", |doc, _| {
            let mut sub = magicpic_doc::Subpath::default();
            for (x, y) in [(20.0, 110.0), (20.0, 20.0)] {
                sub.knots.push(magicpic_doc::Knot::corner(x, y));
            }
            doc.work_path = Some(magicpic_doc::Path { subpaths: vec![sub], ..Default::default() });
            Ok(())
        })
        .unwrap();
        let r = s.execute("filter.render.flame", json!({"width": 16, "length": 60})).unwrap();
        assert_eq!(r["usedPath"], json!(true));
        let b: Vec<i64> = r["bounds"].as_array().unwrap().iter().map(|v| v.as_i64().unwrap()).collect();
        assert!(b[0] < 20 && b[2] < 60, "flame bounds {b:?} hug the path at x=20");
    }

    #[test]
    fn selection_limits_and_new_layer() {
        let mut s = session(8);
        s.execute("select.rect", json!({"x": 0, "y": 0, "width": 80, "height": 120})).unwrap();
        let r = s.execute("filter.render.tree", json!({"newLayer": true, "baseTreeType": 1, "leavesAmount": 100})).unwrap();
        assert_eq!(r["newLayer"], json!(true));
        let px = pixels(&s);
        let right = px.as_chunks::<4>().0.iter().enumerate().filter(|(i, p)| i % 160 >= 81 && p[3] > 0.0).count();
        assert_eq!(right, 0, "nothing drawn outside the selection");
        assert!(opaque(&s) > 50);
    }

    #[test]
    fn works_in_cmyk_and_gray() {
        for mode in ["cmyk", "grayscale", "lab"] {
            let mut s = Session::new();
            s.execute("file.new", json!({"width": 96, "height": 96, "mode": mode})).unwrap();
            let r = s.execute("filter.render.pictureFrame", json!({"frame": 13, "newLayer": true})).unwrap_or_else(|e| panic!("{mode}: {e}"));
            assert!(r["bounds"].is_array(), "{mode}");
        }
    }

    /// #2501: the Tree and Picture Frame dialogs send every number as a JSON float, and their
    /// `u32` fields (`baseTreeType`, `lightDirection`, `frame`, `lines`, `seed`) refused `1.0`
    /// ("invalid type: floating point `1.0`, expected u32"). Whole floats now draw exactly what
    /// the integers draw, fractional ones (a dragged 1–5 slider) round, and hostile values fail.
    #[test]
    fn integer_params_accept_whole_floats_and_round_fractions() {
        let tree = json!({"baseTreeType": 1.0, "lightDirection": 3.0, "leavesAmount": 50.0, "leavesSize": 100.0, "branchesHeight": 100.0,
            "branchesThickness": 100.0, "defaultLeaves": true, "customBranchColor": false, "flatShading": false, "seed": 0, "x": 0.5, "y": 0.95, "size": 0.8});
        let frame =
            json!({"frame": "vineWithFlowers", "margin": 4.0, "size": 50.0, "arrangement": 50.0, "lines": 1.0, "thickness": 30.0, "fade": 0.0, "seed": 0});
        for (id, floats, ints) in [
            ("filter.render.tree", tree.clone(), json!({"baseTreeType": 1, "lightDirection": 3})),
            (
                "filter.render.tree",
                json!({"baseTreeType": 7.4, "lightDirection": 2.6, "seed": 3.0}),
                json!({"baseTreeType": 7, "lightDirection": 3, "seed": 3}),
            ),
            ("filter.render.pictureFrame", frame.clone(), json!({"frame": 1, "lines": 1})),
            ("filter.render.pictureFrame", json!({"frame": 13.0, "lines": 3.0, "seed": 2.0}), json!({"frame": 13, "lines": 3, "seed": 2})),
            ("filter.render.flame", json!({"seed": 4.0}), json!({"seed": 4})),
        ] {
            let mut s = session(8);
            let a = s.execute(id, floats.clone()).unwrap_or_else(|e| panic!("{id} {floats}: {e}"));
            let drawn = pixels(&s);
            s.execute("edit.undo", json!({})).unwrap();
            let b = s.execute(id, ints.clone()).unwrap();
            assert_eq!(a, b, "{id}: {floats} reports what {ints} does");
            assert_eq!(pixels(&s), drawn, "{id}: {floats} draws what {ints} draws");
        }
        // Negative, too large or non-numeric integer fields are refused, never a panic.
        let mut s = session(8);
        for (id, p) in [
            ("filter.render.tree", json!({"baseTreeType": -1.0})),
            ("filter.render.tree", json!({"lightDirection": 1e300})),
            ("filter.render.tree", json!({"seed": -0.6})),
            ("filter.render.pictureFrame", json!({"lines": -3.5})),
            ("filter.render.pictureFrame", json!({"seed": 5e9})),
            ("filter.render.pictureFrame", json!({"lines": "two"})),
            ("filter.render.flame", json!({"seed": f64::MAX})),
        ] {
            let e = s.execute(id, p.clone()).expect_err(&format!("{id} {p}"));
            assert!(e.to_string().contains("invalid parameters"), "{id} {p}: {e}");
        }
    }

    /// `cargo test --release -p magicpic-engine render_cmds::tests::bench_24mp -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_24mp() {
        let mut s = Session::new();
        s.execute("file.new", json!({"width": 6000, "height": 4000})).unwrap();
        s.execute("layer.new.layer", json!({})).unwrap();
        for (id, p) in [
            ("filter.render.flame", json!({"flameType": "multipleFlamesAlongPath", "length": 600, "width": 160, "interval": 120})),
            ("filter.render.flame", json!({"length": 1500, "width": 400, "flameLines": 100, "quality": "fine"})),
            ("filter.render.tree", json!({"baseTreeType": 1, "leavesAmount": 100})),
            ("filter.render.tree", json!({"baseTreeType": 6, "leavesAmount": 100})),
            ("filter.render.pictureFrame", json!({"frame": 1})),
        ] {
            let t = std::time::Instant::now();
            let r = s.execute(id, p).unwrap();
            println!("{id}: {:?} ({} prims)", t.elapsed(), r["primitives"]);
        }
    }

    /// Starfield, Starburst and Bokeh (agent setup report, P2): a new Screen layer by default, one
    /// undo step, the same picture for the same seed, and errors for bad params.
    #[test]
    fn fantasy_renderers_draw_on_a_new_screen_layer_seeded_and_undoable() {
        let lit = |s: &Session| {
            let d = s.active().unwrap();
            let l = d.doc.layer(d.active_layer.unwrap()).unwrap();
            let px = l.surface().unwrap().read_region(Rect::new(0, 0, 160, 120));
            (l.blend, l.name.clone(), px.as_chunks::<4>().0.iter().filter(|p| p[3] > 0.02).count(), px)
        };
        let calls = [
            ("filter.render.starfield", json!({"density": 3000, "seed": 7}), "Starfield"),
            ("filter.render.starburst", json!({"points": [{"x": 40, "y": 30, "size": 3}, {"x": 120, "y": 80, "size": 5}], "rays": 8, "seed": 1}), "Starburst"),
            ("filter.render.bokeh", json!({"count": 25, "seed": 3, "colors": ["#ffd0a0", [0.6, 0.7, 1.0]]}), "Bokeh"),
        ];
        for depth in [8, 16, 32] {
            for (id, params, name) in &calls {
                let params = if *id == "filter.render.starburst" { json!({"points": params["points"], "rays": 8}) } else { params.clone() };
                let mut s = session(depth);
                let layers = s.active().unwrap().doc.layers.len();
                let r = s.execute(id, params.clone()).unwrap();
                assert_eq!(r["newLayer"], true, "{id}");
                assert_eq!(s.active().unwrap().doc.layers.len(), layers + 1, "{id}: on a new layer");
                let (blend, layer_name, count, first) = lit(&s);
                assert_eq!((blend, layer_name.as_str()), (magicpic_color::BlendMode::Screen, *name), "{id}");
                assert!(count > 20, "{id} at {depth} bits drew only {count} pixels");
                // One undo step takes the layer away again.
                s.execute("edit.undo", json!({})).unwrap();
                assert_eq!(s.active().unwrap().doc.layers.len(), layers, "{id}: one undo step");
                // Same seed, same picture.
                s.execute(id, params).unwrap();
                assert_eq!(lit(&s).3, first, "{id} is reproducible");
            }
        }
        // Starfield density scales the count; a region keeps stars inside it.
        let mut s = session(8);
        let few = s.execute("filter.render.starfield", json!({"density": 500})).unwrap()["stars"].as_u64().unwrap();
        let many = s.execute("filter.render.starfield", json!({"density": 5000})).unwrap()["stars"].as_u64().unwrap();
        assert!(many > few * 5, "{few} vs {many}");
        let r = s.execute("filter.render.bokeh", json!({"region": {"x": 0, "y": 0, "width": 40, "height": 40}, "sizeRange": [2, 4]})).unwrap();
        let b = r["bounds"].as_array().unwrap();
        assert!(b[2].as_i64().unwrap() <= 40 + 4 + 3, "{r}");
        // Starburst without points (the Filter > Render dialog): one star in the middle of the
        // canvas, `rays` as the dialog's text, `rayLength` 0 for the default length.
        let r = s.execute("filter.render.starburst", json!({"size": 3, "rays": "6", "rayLength": 0})).unwrap();
        assert_eq!((r["points"].as_u64(), r["rays"].as_u64()), (Some(1), Some(6)), "{r}");
        let b: Vec<i64> = r["bounds"].as_array().unwrap().iter().map(|v| v.as_i64().unwrap()).collect();
        assert!(b[0] < 80 && b[2] > 80 && b[1] < 60 && b[3] > 60, "around the centre (80, 60): {r}");
        // On the active layer when asked.
        let before = s.active().unwrap().doc.layers.len();
        assert_eq!(s.execute("filter.render.starfield", json!({"newLayer": false})).unwrap()["newLayer"], false);
        assert_eq!(s.active().unwrap().doc.layers.len(), before);

        for (id, bad) in [
            ("filter.render.starfield", json!({"density": -1})),
            ("filter.render.starfield", json!({"density": "lots"})),
            ("filter.render.starfield", json!({"sizeRange": [1]})),
            ("filter.render.starfield", json!({"sizeRange": [1, 999]})),
            ("filter.render.starfield", json!({"color": "red"})),
            ("filter.render.starfield", json!({"seed": -3})),
            ("filter.render.starfield", json!({"densty": 5})),
            ("filter.render.starburst", json!({"points": "here"})),
            ("filter.render.starburst", json!({"points": []})),
            ("filter.render.starburst", json!({"rays": "five"})),
            ("filter.render.starburst", json!({"rayLength": -1})),
            ("filter.render.starburst", json!({"points": [{"x": 1}]})),
            ("filter.render.starburst", json!({"points": [{"x": 1, "y": 1}], "rays": 5})),
            ("filter.render.starburst", json!({"points": vec![json!({"x": 1, "y": 1}); 1001]})),
            ("filter.render.starburst", json!({"points": [{"x": 1e300, "y": 1}]})),
            ("filter.render.bokeh", json!({"colors": []})),
            ("filter.render.bokeh", json!({"colors": ["nope"]})),
            ("filter.render.bokeh", json!({"count": 1e9})),
            ("filter.render.bokeh", json!({"region": {"x": 500, "y": 500, "width": 10, "height": 10}})),
        ] {
            let layers = s.active().unwrap().doc.layers.len();
            assert!(s.execute(id, bad.clone()).is_err(), "{id} {bad}");
            assert_eq!(s.active().unwrap().doc.layers.len(), layers, "{id} {bad}: a refused call adds nothing");
        }
    }

    /// B1 (bridge mode): the shell and the engine add the Channels-panel `"target"` to filters.
    /// Starfield, Starburst and Bokeh draw on a layer of their own, so they take no target from
    /// either, accept and ignore one a caller passes, and run with any kind of layer active.
    #[test]
    fn own_layer_renderers_run_from_any_active_layer_and_ignore_a_target() {
        use crate::channel_cmds::ChannelTarget;
        let calls = [
            ("filter.render.starfield", json!({"density": 2000, "seed": 2})),
            ("filter.render.starburst", json!({"points": [{"x": 40, "y": 30, "size": 3}]})),
            ("filter.render.bokeh", json!({"count": 10, "seed": 1})),
        ];
        for id in OWN_LAYER_RENDERERS {
            assert!(!crate::channel_cmds::follows_target(id), "{id}: the shell adds no target");
            assert!(!crate::channel_cmds::follows_filter_mask(id), "{id}");
        }
        // How each kind of active layer is made.
        type Make = fn(&mut Session);
        let kinds: [(&str, Make); 7] = [
            ("pixel", |_s| {}),
            ("adjustment", |s| {
                s.execute("layer.newAdjustmentLayer.invert", json!({})).unwrap();
            }),
            ("fill", |s| {
                s.execute("layer.newFillLayer.solidColor", json!({"color": "#204080"})).unwrap();
            }),
            ("group", |s| {
                s.execute("layer.new.group", json!({})).unwrap();
            }),
            ("text", |s| {
                s.execute("type.create", json!({"x": 8, "y": 30, "text": "Hi", "size": 14})).unwrap();
            }),
            ("smart object", |s| {
                s.execute("edit.fill", json!({"contents": "color", "color": "#808080"})).unwrap();
                s.execute("layer.smartObjects.convertToSmartObject", json!({})).unwrap();
            }),
            ("adjustment, its mask targeted", |s| {
                s.execute("layer.newAdjustmentLayer.invert", json!({})).unwrap();
                s.active_mut().unwrap().channel_view.target = ChannelTarget::LayerMask;
            }),
        ];
        for (id, params) in &calls {
            for (kind, make) in &kinds {
                for target in [None, Some(json!("mask")), Some(json!("filterMask")), Some(json!({"channel": 0}))] {
                    let mut s = session(8);
                    make(&mut s);
                    let mut p = params.clone();
                    if let Some(t) = &target {
                        p["target"] = t.clone();
                    }
                    let before = s.active().unwrap().doc.layers.len();
                    let all_before = s.active().unwrap().doc.walk().len();
                    let r = s.execute(id, p.clone()).unwrap_or_else(|e| panic!("{id} on a {kind} layer with {p}: {e}"));
                    assert_eq!(r["newLayer"], true, "{id} on {kind}");
                    let st = s.active().unwrap();
                    assert_eq!(st.doc.walk().len(), all_before + 1, "{id} on {kind} {target:?}: exactly one new layer");
                    assert!(st.doc.layers.len() >= before, "{id} on {kind}");
                    let new = st.doc.layer(st.active_layer.unwrap()).unwrap();
                    assert_eq!(new.blend, magicpic_color::BlendMode::Screen, "{id} on {kind}");
                    assert!(matches!(new.content, LayerContent::Raster(_)), "{id} on {kind}");
                }
            }
        }
    }

    /// Lens Flare `ghosts: false` (agent report P2.16): the core only, no reflection rings across
    /// the frame. With ghosts the far side of the axis lights up; without, it stays dark.
    #[test]
    fn lens_flare_without_ghosts_lights_only_around_its_core() {
        let mut s = Session::new();
        s.execute("file.new", json!({"width": 400, "height": 300, "background": "black"})).unwrap();
        // The quarter of the canvas across the centre from the flare, where ghosts land:
        // (total light, brightest pixel).
        let far = |s: &Session| -> (f32, f32) {
            let px = magicpic_compose::flatten(&s.active().unwrap().doc).px.clone();
            let lit: Vec<f32> = px.iter().enumerate().filter(|(i, _)| (i % 400) > 240 && (i / 400) > 180).map(|(_, p)| p[0] + p[1] + p[2]).collect();
            (lit.iter().sum(), lit.iter().copied().fold(0.0, f32::max))
        };
        s.execute("filter.render.lensFlare", json!({"centerX": 0.2, "centerY": 0.2, "brightness": 150})).unwrap();
        let with = far(&s);
        s.execute("edit.undo", json!({})).unwrap();
        s.execute("filter.render.lensFlare", json!({"centerX": 0.2, "centerY": 0.2, "brightness": 150, "ghosts": false})).unwrap();
        let without = far(&s);
        // What remains there is the core's wide, faint glow: no rings or discs (bright peaks).
        assert!(with.0 > 1.0 && without.0 < with.0 * 0.4, "ghost light across the frame: with {with:?}, without {without:?}");
        // The core's one-pixel rays still reach this far; the bright ring and disc peaks do not.
        assert!(without.1 < with.1 * 0.5, "no ghost peaks: with {with:?}, without {without:?}");
        // The core is still there.
        let px = magicpic_compose::flatten(&s.active().unwrap().doc).px.clone();
        assert!(px[60 * 400 + 80][0] > 0.5, "the flare's core");
    }

    /// B2: Lens Flare `ghosts: false, halo: false` leaves the core and its streaks: on black,
    /// nothing is lit farther than the core radius (1.2 x brightness flare units, 1/800 of the
    /// width each) from the centre but along the 105 mm Prime's spike (its one streak, at 96.4
    /// degrees), for every lens with a single centre and several brightnesses. With the halo the
    /// thin ring lights pixels out there.
    #[test]
    fn lens_flare_without_ghosts_or_halo_lights_nothing_beyond_the_core() {
        let (w, h) = (400usize, 300usize);
        for lens in ["zoom", "prime35", "prime105"] {
            for brightness in [60.0f32, 100.0, 150.0] {
                let lit_beyond = |halo: bool| {
                    let mut s = Session::new();
                    s.execute("file.new", json!({"width": w, "height": h, "background": "black"})).unwrap();
                    s.execute(
                        "filter.render.lensFlare",
                        json!({"centerX": 0.5, "centerY": 0.5, "brightness": brightness, "lens": lens, "ghosts": false, "halo": halo}),
                    )
                    .unwrap();
                    let px = magicpic_compose::flatten(&s.active().unwrap().doc).px.clone();
                    let radius = magicpic_algo::lens_flare_core_radius(brightness) * w as f32 / 800.0;
                    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
                    let mut beyond = 0usize;
                    let mut centre = 0.0f32;
                    for (i, p) in px.iter().enumerate() {
                        let d = ((i % w) as f32 + 0.5 - cx).hypot((i / w) as f32 + 0.5 - cy);
                        // Distance across the 105 mm Prime's spike, through the centre.
                        let (sin, cos) = 96.391f32.to_radians().sin_cos();
                        let across = (-((i % w) as f32 + 0.5 - cx) * sin + ((i / w) as f32 + 0.5 - cy) * cos).abs();
                        let on_spike = lens == "prime105" && across < 8.0;
                        if d > radius + 1.5 && !on_spike && p[..3].iter().any(|c| *c > 1.0 / 255.0) {
                            beyond += 1;
                        }
                        if d < 2.0 {
                            centre = centre.max(p[0]);
                        }
                    }
                    (beyond, centre)
                };
                let (beyond, centre) = lit_beyond(false);
                assert_eq!(beyond, 0, "{lens} at {brightness}%: {beyond} pixels lit beyond the core without ghosts or halo");
                assert!(centre > 0.5, "{lens} at {brightness}%: the core is still drawn ({centre})");
                if lens == "zoom" && brightness >= 100.0 {
                    assert!(lit_beyond(true).0 > 500, "{lens} at {brightness}%: with the halo its ring lights the frame");
                }
            }
        }
        // The halo is on by default, and stored params without it keep it.
        let Some(magicpic_algo::FilterParams::LensFlare { halo, ghosts, .. }) = crate::filters::params_for("filter.render.lensFlare", &json!({})) else {
            panic!("Lens Flare params")
        };
        assert!(halo && ghosts);
    }

    /// The new layer's pixels (RGBA) over the canvas, and the sum of their alpha in two halves.
    fn new_layer_light(s: &Session, w: i32, h: i32) -> (Vec<f32>, f32, f32) {
        let d = s.active().unwrap();
        let px = d.doc.layer(d.active_layer.unwrap()).unwrap().surface().unwrap().read_region(Rect::new(0, 0, w, h));
        let (mut top, mut bottom) = (0.0, 0.0);
        for (i, p) in px.as_chunks::<4>().0.iter().enumerate() {
            if (i as i32 / w) < h / 2 {
                top += p[3];
            } else {
                bottom += p[3];
            }
        }
        (px, top, bottom)
    }

    /// D1: `falloff` fades Starfield and Bokeh linearly from `from` (full) to `to` (gone): stars
    /// that fade out above a roofline, bokeh only in the lower half. Bad values are refused.
    #[test]
    fn falloff_fades_starfield_and_bokeh_toward_its_end() {
        let (w, h) = (160, 120);
        for (id, params) in
            [("filter.render.starfield", json!({"density": 20000, "seed": 5})), ("filter.render.bokeh", json!({"count": 400, "seed": 5, "sizeRange": [2, 4]}))]
        {
            let mut s = session(8);
            s.execute(id, params.clone()).unwrap();
            let (_, top0, bottom0) = new_layer_light(&s, w, h);
            let mut faded = params.clone();
            // Full at the bottom edge, gone at the middle line.
            faded["falloff"] = json!({"from": [80, 120], "to": [80, 60]});
            s.execute(id, faded).unwrap();
            let (px, top, bottom) = new_layer_light(&s, w, h);
            assert!(top0 > 1.0 && bottom0 > 1.0, "{id}: unfaded light in both halves");
            // Discs and star glows reach a few pixels past the `to` line, nothing further.
            let above: f32 = px.as_chunks::<4>().0.iter().enumerate().filter(|(i, _)| (*i as i32 / w) < 50).map(|(_, p)| p[3]).sum();
            assert!(above < top0 * 0.02, "{id}: nothing well above the line `to` ({above} of {top0})");
            assert!(top < top0 * 0.2 && bottom > bottom0 * 0.3 && bottom < bottom0, "{id}: top {top0} -> {top}, bottom {bottom0} -> {bottom}");
            // Lighter toward `from`: the lowest quarter keeps more than the quarter above it.
            let band = |y0: i32, y1: i32| -> f32 {
                px.as_chunks::<4>().0.iter().enumerate().filter(|(i, _)| (y0..y1).contains(&(*i as i32 / w))).map(|(_, p)| p[3]).sum()
            };
            assert!(band(90, 120) > band(60, 90), "{id}: a gradient toward `from`");
            for bad in [
                json!({"from": [0, 0]}),
                json!({"from": [1, 1], "to": [1, 1]}),
                json!({"from": [0, "a"], "to": [1, 1]}),
                json!([0, 1]),
                json!({"from": [0, 0], "to": [1, 1], "x": 1}),
                json!({"from": [0, 1e300], "to": [1, 1]}),
            ] {
                let mut p = params.clone();
                p["falloff"] = bad.clone();
                assert!(s.execute(id, p).is_err(), "{id} falloff {bad}");
            }
        }
    }

    /// D2: `glow` puts a soft halo of `glowColor` around every star, as the hand-made glow layer
    /// did: more lit pixels, in the glow's colour, with the stars in the same places.
    #[test]
    fn starfield_glow_adds_a_coloured_halo_around_each_star() {
        let (w, h) = (160, 120);
        let mut s = session(8);
        let plain = s.execute("filter.render.starfield", json!({"density": 400, "seed": 9, "color": "#ffffff"})).unwrap();
        let (px0, ..) = new_layer_light(&s, w, h);
        let glowing = s.execute("filter.render.starfield", json!({"density": 400, "seed": 9, "color": "#ffffff", "glow": 1, "glowColor": "#c060ff"})).unwrap();
        let (px1, ..) = new_layer_light(&s, w, h);
        assert_eq!(plain["stars"], glowing["stars"], "the same stars");
        let lit = |px: &[f32]| px.as_chunks::<4>().0.iter().filter(|p| p[3] > 0.01).count();
        assert!(lit(&px1) > lit(&px0) * 2, "halos: {} -> {} lit pixels", lit(&px0), lit(&px1));
        // Where only the halo lights the layer it is violet: more blue than green, more red than green.
        let halo_only: Vec<&[f32; 4]> =
            px1.as_chunks::<4>().0.iter().zip(px0.as_chunks::<4>().0).filter(|(g, p)| g[3] > 0.02 && p[3] < 0.002).map(|(g, _)| g).collect();
        assert!(!halo_only.is_empty());
        let violet = halo_only.iter().filter(|p| p[2] > p[1] && p[0] > p[1]).count();
        assert!(violet * 10 > halo_only.len() * 9, "{violet} of {} halo pixels are violet", halo_only.len());
        for bad in [json!({"glow": 2}), json!({"glow": -0.1}), json!({"glowColor": "pink"})] {
            assert!(s.execute("filter.render.starfield", bad.clone()).is_err(), "{bad}");
        }
    }

    /// D3: `avoidBright` dims, then skips, stars where the picture below is bright: over a
    /// near-white sky (where Screen shows nothing anyway) there are none at 1, over the dark half
    /// they stay; at 0 both halves get stars.
    #[test]
    fn starfield_avoids_a_bright_sky() {
        let (w, h) = (160, 120);
        let mut s = session(8);
        // Left half near-white, right half dark.
        s.execute("select.rect", json!({"x": 0, "y": 0, "width": 80, "height": 120})).unwrap();
        s.execute("edit.fill", json!({"contents": "color", "color": "#f0f0f0"})).unwrap();
        s.execute("select.inverse", json!({})).unwrap();
        s.execute("edit.fill", json!({"contents": "color", "color": "#101020"})).unwrap();
        s.execute("select.deselect", json!({})).unwrap();
        let halves = |s: &Session| {
            let d = s.active().unwrap();
            let px = d.doc.layer(d.active_layer.unwrap()).unwrap().surface().unwrap().read_region(Rect::new(0, 0, w, h));
            let (mut left, mut right) = (0.0f32, 0.0f32);
            for (i, p) in px.as_chunks::<4>().0.iter().enumerate() {
                if (i as i32 % w) < 76 {
                    left += p[3];
                } else if (i as i32 % w) >= 84 {
                    right += p[3];
                }
            }
            (left, right)
        };
        let r = s.execute("filter.render.starfield", json!({"density": 6000, "seed": 2})).unwrap();
        let (left0, right0) = halves(&s);
        assert!(left0 > 1.0 && right0 > 1.0);
        // Without the first sky: its stars are bright spots right where the same seed puts these.
        s.execute("edit.undo", json!({})).unwrap();
        let r1 = s.execute("filter.render.starfield", json!({"density": 6000, "seed": 2, "avoidBright": 1})).unwrap();
        let (left, right) = halves(&s);
        assert!(left < left0 * 0.02, "no stars over the bright half: {left0} -> {left}");
        assert!(right > right0 * 0.9, "the dark half keeps its stars: {right0} -> {right}");
        assert_eq!(r["stars"], r1["stars"]);
        assert!(r1["drawn"].as_u64().unwrap() < r["drawn"].as_u64().unwrap(), "{r} {r1}");
        for bad in [json!({"avoidBright": 1.5}), json!({"avoidBright": "yes"})] {
            assert!(s.execute("filter.render.starfield", bad.clone()).is_err(), "{bad}");
        }
    }
}
