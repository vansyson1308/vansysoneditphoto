//! MyPaint brushes (`.myb` files) as MagicPic brushes.
//!
//! The dabs come from [`hokusai_core`], a Rust port of libmypaint's stroke engine: it turns the
//! pointer's position, pressure, tilt and speed into dabs through the response curves of the
//! `.myb` file. Everything after the dabs is MagicPic's own: [`MyPaintStroke`] adds them to the
//! stroke's coverage map, so Opacity, Flow, the blend mode, selections, masks, painting symmetry,
//! the live preview and every colour mode and bit depth work as with any other brush.
//!
//! What a coverage map cannot hold is left out: a smudging brush carries colour, but does not make
//! opaque pixels more transparent, and Colorize, Posterize, Lock Alpha and spectral mixing
//! (`paint_mode`) are ignored.

use std::sync::Arc;

use hokusai_core::color::{RgbaF32, rgb_to_hsv};
use hokusai_core::{Brush, BrushSetting, BrushState, SettingValue, TILE_SIZE, TilePixels, TiledSurface};
use magicpic_color::PixelFormat;
use magicpic_geom::Rect;
use magicpic_raster::{Surface, from_rgba_into, to_rgba};
use serde::{Deserialize, Serialize};

use crate::dynamics::Smoother;
use crate::render::CoverageMap;
use crate::{BrushSettings, MAX_BRUSH_SIZE, StrokePoint};

/// Largest `.myb` text accepted. MyPaint's own brushes are 2 to 12 KB.
pub const MAX_TEXT_BYTES: usize = 256 << 10;
/// Most points one response curve may have (libmypaint's own limit).
const MAX_CURVE_POINTS: usize = 64;
/// Ceiling of `dabs_per_*_radius` and of each curve on them, about a spacing of 1 %. The densest
/// brush of MyPaint's own pack asks for 49.
const MAX_DABS_PER_RADIUS: f32 = 64.0;
/// Ceiling of `dabs_per_second` and of each curve on it (libmypaint's editor stops at 80).
const MAX_DABS_PER_SECOND: f32 = 200.0;
/// Ceiling of the settings that lengthen the path the dabs are counted along (elliptical dabs,
/// Tracking Noise, Slow Tracking) and of their curves. MyPaint's sliders stop at 10 to 12.
const MAX_PATH_FACTOR: f32 = 100.0;
/// Most dabs of one stroke; the rest of a longer stroke is not painted.
const MAX_DABS: u64 = 1 << 20;
/// Most steps of the stroke engine in one stroke: one per dab, also for dabs that paint nothing.
const MAX_STEPS: f64 = if cfg!(test) { 20_000.0 } else { 4_000_000.0 };
/// Long segments are fed in pieces, so [`MAX_DABS`] is checked often enough to matter.
const MAX_EVENT_PX: f64 = 128.0;
/// Most pieces of one segment (8 million pixels; documents end at 300 000).
const MAX_PIECES: f64 = 65_536.0;
/// Dabs further out than this are dropped (documents end at 300 000 px).
const MAX_DAB_COORD: f32 = 2_000_000.0;
/// Speed assumed for strokes without timestamps, in pixels per second: an unhurried hand.
const UNTIMED_SPEED: f64 = 800.0;

/// A MyPaint brush, kept as the text of its `.myb` file so presets, actions and the journal hold
/// exactly what was imported.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MyPaintBrush(Arc<str>);

impl MyPaintBrush {
    /// Check the text of a `.myb` file and turn it into a brush, with its size and hardness as the
    /// options bar shows them.
    pub fn import(text: &str) -> Result<BrushSettings, String> {
        let brush = parse(text)?;
        let radius = brush.get(BrushSetting::Radius).base_value.exp();
        let size = if radius.is_finite() { (2.0 * radius).clamp(1.0, MAX_BRUSH_SIZE) } else { 1.0 };
        let hardness = brush.get(BrushSetting::Hardness).base_value.clamp(0.0, 1.0);
        Ok(BrushSettings { size, hardness, mypaint: Some(Self(text.into())), ..BrushSettings::default() })
    }

    /// The `.myb` text.
    pub fn text(&self) -> &str {
        &self.0
    }

    /// Whether this is an eraser (`eraser` is set, and not only through a curve).
    pub fn erases(&self) -> bool {
        parse(&self.0).is_ok_and(|b| b.get(BrushSetting::Eraser).base_value >= 0.5)
    }
}

/// Parse and bound a `.myb` file: presets and actions come from other people.
fn parse(text: &str) -> Result<Brush, String> {
    if text.len() > MAX_TEXT_BYTES {
        return Err(format!("the brush file is larger than {} KB", MAX_TEXT_BYTES >> 10));
    }
    if !text.trim_start().starts_with('{') {
        return Err("not a MyPaint version 3 brush (older MyPaint brushes are not supported)".into());
    }
    // hokusai fills in what is missing, so any JSON object would pass for a brush of all defaults.
    #[derive(serde::Deserialize)]
    struct Parts {
        settings: Option<serde::de::IgnoredAny>,
    }
    if serde_json::from_str::<Parts>(text).map_err(|e| e.to_string())?.settings.is_none() {
        return Err("it holds no brush settings".into());
    }
    let mut brush = hokusai_brush::from_str(text).map_err(|e| e.to_string())?;
    if brush.version != 3 {
        return Err(format!("MyPaint brush version {} is not supported (version 3 is)", brush.version));
    }
    for &setting in BrushSetting::ALL {
        let value = brush.get(setting);
        let points = || value.inputs.iter().flat_map(|m| &m.points);
        if !value.base_value.is_finite() || points().any(|p| !(p.0.is_finite() && p.1.is_finite())) {
            return Err(format!("`{setting}` holds a value that is not a finite number"));
        }
        if value.inputs.iter().any(|m| m.points.len() > MAX_CURVE_POINTS) {
            return Err(format!("`{setting}` has a curve of more than {MAX_CURVE_POINTS} points"));
        }
    }
    for (setting, max) in [
        (BrushSetting::DabsPerActualRadius, MAX_DABS_PER_RADIUS),
        (BrushSetting::DabsPerBasicRadius, MAX_DABS_PER_RADIUS),
        (BrushSetting::DabsPerSecond, MAX_DABS_PER_SECOND),
        (BrushSetting::EllipticalDabRatio, MAX_PATH_FACTOR),
        (BrushSetting::TrackingNoise, MAX_PATH_FACTOR),
        (BrushSetting::SlowTracking, MAX_PATH_FACTOR),
    ] {
        bound(brush.get_mut(setting), max);
    }
    Ok(brush)
}

/// Keep a setting and each of its curves within `±max`, also past the curve's end points, where
/// libmypaint goes on along the last segment.
fn bound(value: &mut SettingValue, max: f32) {
    value.base_value = value.base_value.clamp(0.0, max);
    for curve in &mut value.inputs {
        for p in &mut curve.points {
            p.1 = p.1.clamp(-max, max);
        }
        if let (Some(&first), Some(&last)) = (curve.points.first(), curve.points.last())
            && curve.points.len() > 1
        {
            curve.points.insert(0, (first.0 - 1.0, first.1));
            curve.points.push((last.0 + 1.0, last.1));
        }
    }
}

/// One MyPaint stroke being painted into a [`CoverageMap`].
#[derive(Clone, Debug)]
pub(crate) struct MyPaintStroke {
    brush: Brush,
    state: BrushState,
    smoother: Smoother,
    smoothed: Vec<StrokePoint>,
    last: Option<StrokePoint>,
    dabs: u64,
    /// Estimate of the engine's steps so far, against [`MAX_STEPS`].
    steps: f64,
    paint: Paint,
}

/// Where dabs go and colours come from, besides the coverage map.
#[derive(Clone, Debug)]
struct Paint {
    fmt: PixelFormat,
    /// Dabs differ in colour (smudging or colour dynamics); otherwise the stroke has one colour.
    colored: bool,
    flow: f32,
    /// The layer before the stroke, which a smudging brush picks colour up from.
    canvas: Option<Surface>,
    vals: Vec<f32>,
}

impl MyPaintStroke {
    /// `None` when `brush` is not a MyPaint brush (or its text can't be read).
    pub(crate) fn new(brush: &BrushSettings, fmt: PixelFormat, zoom: f32) -> Option<Self> {
        let mut b = parse(brush.mypaint.as_ref()?.text()).ok()?;
        let settings = brush.bounded_for_render();
        b.get_mut(BrushSetting::Radius).base_value = (settings.size * 0.5).max(0.2).ln();
        b.get_mut(BrushSetting::Hardness).base_value = settings.hardness.clamp(0.0, 1.0);
        // The stroke's composite erases, so the dabs only say how much.
        b.set(BrushSetting::Eraser, SettingValue::constant(0.0));
        let [red, green, blue, _] = settings.color.map(|c| if c.is_finite() { c.clamp(0.0, 1.0) } else { 0.0 });
        let hsv = rgb_to_hsv(red, green, blue);
        for (setting, v) in [(BrushSetting::ColorH, hsv.h), (BrushSetting::ColorS, hsv.s), (BrushSetting::ColorV, hsv.v)] {
            b.set(setting, SettingValue::constant(v));
        }
        let varies = |s: BrushSetting| b.get(s).base_value != 0.0 || !b.get(s).inputs.is_empty();
        let colored = !brush.erase
            && [
                BrushSetting::Smudge,
                BrushSetting::ChangeColorH,
                BrushSetting::ChangeColorL,
                BrushSetting::ChangeColorV,
                BrushSetting::ChangeColorHslS,
                BrushSetting::ChangeColorHsvS,
            ]
            .into_iter()
            .any(varies);
        if brush.erase {
            b.set(BrushSetting::Smudge, SettingValue::constant(0.0));
        }
        Some(Self {
            brush: b,
            state: BrushState::new((settings.seed ^ (settings.seed >> 32)) as u32),
            smoother: Smoother::new(&settings.smoothing, zoom),
            smoothed: Vec::new(),
            last: None,
            dabs: 0,
            steps: 0.0,
            paint: Paint { fmt, colored, flow: settings.flow.clamp(0.0, 1.0), canvas: None, vals: Vec::new() },
        })
    }

    /// See [`Paint::colored`].
    pub(crate) fn colored(&self) -> bool {
        self.paint.colored
    }

    /// The pixels under the stroke, for brushes that smudge.
    pub(crate) fn set_canvas(&mut self, canvas: &Surface) {
        if self.paint.colored {
            self.paint.canvas = Some(canvas.clone());
        }
    }

    pub(crate) fn dab_count(&self) -> u64 {
        self.dabs
    }

    /// Does the brush paint while the pointer is held still?
    pub(crate) fn wants_time(&self) -> bool {
        let v = self.brush.get(BrushSetting::DabsPerSecond);
        v.base_value > 0.0 || !v.inputs.is_empty() || self.smoother.lagging()
    }

    pub(crate) fn smoothing_string(&self) -> Option<([f64; 2], [f64; 2])> {
        self.smoother.string()
    }

    pub(crate) fn push(&mut self, points: &[StrokePoint], cov: &mut CoverageMap) {
        let mut smoothed = std::mem::take(&mut self.smoothed);
        for p in points {
            self.smoother.push(*p, &mut smoothed);
        }
        for p in smoothed.drain(..) {
            self.segment(p, cov);
        }
        self.smoothed = smoothed;
    }

    /// End of the stroke. A click, or a stroke too short for the brush's spacing, leaves one dab at
    /// its last point; any other stroke is complete already.
    pub(crate) fn finish(&mut self, cov: &mut CoverageMap) {
        if self.dabs > 0 {
            return;
        }
        let Some(p) = self.last else { return };
        let step = f64::from((self.brush.get(BrushSetting::Radius).base_value.exp() * 0.25).max(0.5));
        let start = self.fresh_state();
        // How far the brush travels before its first dab; then that far, ending at the point.
        let mut probe = Self { state: start.clone(), ..self.clone() };
        let mut scratch = CoverageMap::new(cov.color_channels());
        probe.event(p, 0.01, &mut scratch);
        let steps = (1..=64).find(|i| {
            probe.event(StrokePoint { x: p.x + step * f64::from(*i), ..p }, step / UNTIMED_SPEED, &mut scratch);
            probe.dabs > 0
        });
        let Some(steps) = steps else { return };
        self.state = start;
        for i in 0..=steps {
            self.event(StrokePoint { x: p.x - step * f64::from(steps - i), ..p }, step / UNTIMED_SPEED, cov);
        }
    }

    /// The state of a new stroke that keeps this one's random numbers.
    fn fresh_state(&self) -> BrushState {
        let mut s = self.state.clone();
        s.reset();
        s
    }

    fn segment(&mut self, p: StrokePoint, cov: &mut CoverageMap) {
        let Some(a) = self.last.replace(p) else {
            self.event(p, 0.01, cov);
            return;
        };
        let len = (p.x - a.x).hypot(p.y - a.y);
        let dt = (p.time - a.time) / 1000.0;
        // The stroke engine starts over after five seconds without input: a pause does not.
        let dt = if dt > 0.0 && dt.is_finite() { dt.min(1.0) } else { len / UNTIMED_SPEED };
        let pieces = (len / MAX_EVENT_PX).ceil().clamp(1.0, MAX_PIECES) as u32;
        for i in 1..=pieces {
            if self.dabs >= MAX_DABS || self.steps >= MAX_STEPS {
                return;
            }
            let f = f64::from(i) / f64::from(pieces);
            let mix = |a: f32, b: f32| a + (b - a) * f as f32;
            let q = StrokePoint {
                x: a.x + (p.x - a.x) * f,
                y: a.y + (p.y - a.y) * f,
                pressure: mix(a.pressure, p.pressure),
                tilt_x: mix(a.tilt_x, p.tilt_x),
                tilt_y: mix(a.tilt_y, p.tilt_y),
                ..p
            };
            let dt = dt / f64::from(pieces);
            self.steps += self.steps_for(len / f64::from(pieces), dt);
            self.event(q, dt, cov);
        }
    }

    /// The steps the engine takes for `len` pixels in `dt` seconds, counted as it does.
    fn steps_for(&self, len: f64, dt: f64) -> f64 {
        let s = &self.state;
        let radius = f64::from(self.brush.get(BrushSetting::Radius).base_value.exp().max(0.2));
        let actual = if s.actual_radius > 0.0 { f64::from(s.actual_radius) } else { radius };
        let len = len * f64::from(s.actual_elliptical_ratio.max(1.0));
        let steps = len / actual * f64::from(s.dabs_per_actual_radius) + len / radius * f64::from(s.dabs_per_basic_radius) + dt * f64::from(s.dabs_per_second);
        if steps.is_finite() { steps.max(0.0) } else { MAX_STEPS }
    }

    fn event(&mut self, p: StrokePoint, dt: f64, cov: &mut CoverageMap) {
        let unit = |v: f32, lo: f32| if v.is_finite() { v.clamp(lo, 1.0) } else { 0.0 };
        // libmypaint's tilt is -1..1 for ±60°.
        let (tx, ty) = (unit(p.tilt_x / 60.0, -1.0), unit(p.tilt_y / 60.0, -1.0));
        let mut out = DabSink { cov, paint: &mut self.paint, dabs: &mut self.dabs, tile: None };
        self.brush.stroke_to(&mut self.state, &mut out, p.x as f32, p.y as f32, unit(p.pressure, 0.0), tx, ty, dt);
    }
}

/// The surface the stroke engine draws on: dabs become coverage, colours come from the canvas with
/// the stroke so far over it.
struct DabSink<'a> {
    cov: &'a mut CoverageMap,
    paint: &'a mut Paint,
    dabs: &'a mut u64,
    /// The trait lends pixel tiles for its default `draw_dab`, which is not used here.
    tile: Option<Box<TilePixels>>,
}

impl TiledSurface for DabSink<'_> {
    fn tile_request_start(&mut self, _: i32, _: i32) -> &mut TilePixels {
        self.tile.get_or_insert_with(|| Box::new([[[0; 4]; TILE_SIZE]; TILE_SIZE]))
    }
    fn tile_request_end(&mut self, _: i32, _: i32) {}

    fn draw_dab(&mut self, d: &hokusai_core::Dab) -> bool {
        let alpha = d.opaque.clamp(0.0, 1.0) * d.alpha_eraser.clamp(0.0, 1.0) * self.paint.flow;
        let Some(tip) = DabTip::new(d) else { return false };
        // Dabs of an empty smudge (nothing picked up) count too, or the click dab would look for one.
        *self.dabs += 1;
        if alpha.is_nan() || alpha <= 0.0 || *self.dabs > MAX_DABS {
            return false;
        }
        let rect = tip.rect();
        tip.rasterize(rect, alpha, &mut self.paint.vals);
        let mut native = [0.0f32; 8];
        from_rgba_into(&self.paint.fmt, [d.color.r, d.color.g, d.color.b, 1.0], &mut native);
        let color = self.paint.colored.then(|| native.get(..self.paint.fmt.mode.color_channels())).flatten();
        self.cov.accumulate(rect, &self.paint.vals, 1.0, color, None);
        true
    }

    fn get_color(&self, x: f32, y: f32, radius: f32) -> RgbaF32 {
        self.average(x, y, radius)
    }
    fn get_color_pigment(&self, x: f32, y: f32, radius: f32, _: f32) -> RgbaF32 {
        self.average(x, y, radius)
    }
}

impl DabSink<'_> {
    /// Average colour under a soft round tip. Sampled on a fixed grid (at most 17 × 17), unlike
    /// libmypaint's random pixels: a stroke must replay to the same pixels.
    fn average(&self, x: f32, y: f32, radius: f32) -> RgbaF32 {
        let r = if radius.is_finite() { radius.clamp(1.0, 1000.0) } else { 1.0 };
        if !(x.abs() <= MAX_DAB_COORD && y.abs() <= MAX_DAB_COORD) {
            return RgbaF32::TRANSPARENT;
        }
        let half = (r.ceil() as i32).min(8);
        let (mut sum, mut weight) = ([0.0f32; 4], 0.0f32);
        for j in -half..=half {
            for i in -half..=half {
                let (u, v) = (i as f32 / half as f32, j as f32 / half as f32);
                let w = falloff(u * u + v * v, 0.5);
                if w <= 0.0 {
                    continue;
                }
                let [cr, cg, cb, a] = self.pixel((x + u * r).floor() as i32, (y + v * r).floor() as i32);
                weight += w;
                for (s, c) in sum.iter_mut().zip([cr * a, cg * a, cb * a, a]) {
                    *s += c * w;
                }
            }
        }
        let [r, g, b, a] = sum;
        if a <= 0.0 || weight <= 0.0 {
            return RgbaF32::TRANSPARENT;
        }
        RgbaF32::new((r / a).clamp(0.0, 1.0), (g / a).clamp(0.0, 1.0), (b / a).clamp(0.0, 1.0), (a / weight).clamp(0.0, 1.0))
    }

    /// Straight RGBA of the canvas with the stroke so far over it.
    fn pixel(&self, x: i32, y: i32) -> [f32; 4] {
        let under = self.paint.canvas.as_ref().map_or([0.0; 4], |c| c.rgba(x, y));
        let cov = self.cov.get(x, y);
        let Some(col) = self.cov.color(x, y).filter(|_| cov > 0.0) else { return under };
        let fmt = &self.paint.fmt;
        let mut native = [0.0f32; 8];
        let opaque = fmt.channels().min(native.len());
        for (n, c) in native.iter_mut().zip(col) {
            *n = c / cov;
        }
        for n in native.iter_mut().take(opaque).skip(col.len()) {
            *n = 1.0;
        }
        let over = to_rgba(fmt, native.get(..opaque).unwrap_or(&native));
        let a = cov + under[3] * (1.0 - cov);
        let mix = |o: f32, u: f32| (o * cov + u * under[3] * (1.0 - cov)) / a;
        [mix(over[0], under[0]), mix(over[1], under[1]), mix(over[2], under[2]), a]
    }
}

/// libmypaint's dab profile over the squared distance `rr` (1 at the rim): two straight segments
/// that meet at (`hardness`, `hardness`).
#[inline]
fn falloff(rr: f32, hardness: f32) -> f32 {
    if rr > 1.0 {
        0.0
    } else if hardness >= 1.0 {
        1.0
    } else if rr <= hardness {
        1.0 + rr * (1.0 - 1.0 / hardness)
    } else {
        hardness / (1.0 - hardness) * (1.0 - rr)
    }
}

/// The elliptical tip of one dab.
struct DabTip {
    x: f32,
    y: f32,
    radius: f32,
    hardness: f32,
    aspect: f32,
    sin: f32,
    cos: f32,
}

impl DabTip {
    /// `None` for a dab that paints nothing or lies outside any document.
    fn new(d: &hokusai_core::Dab) -> Option<Self> {
        let sane = d.x.abs() <= MAX_DAB_COORD && d.y.abs() <= MAX_DAB_COORD && d.radius.is_finite() && d.angle.is_finite() && d.aspect_ratio.is_finite();
        // Positive tests, so a NaN is refused too. The limits are libmypaint's.
        if !(sane && d.radius >= 0.1 && d.hardness > 0.0 && d.opaque > 0.0) {
            return None;
        }
        let (sin, cos) = d.angle.to_radians().sin_cos();
        Some(Self { x: d.x, y: d.y, radius: d.radius.min(MAX_BRUSH_SIZE), hardness: d.hardness.min(1.0), aspect: d.aspect_ratio.max(1.0), sin, cos })
    }

    fn rect(&self) -> Rect {
        let reach = self.radius + 1.0;
        Rect::new((self.x - reach).floor() as i32, (self.y - reach).floor() as i32, (self.x + reach).floor() as i32 + 1, (self.y + reach).floor() as i32 + 1)
    }

    #[inline]
    fn at(&self, x: f32, y: f32) -> f32 {
        let (dx, dy) = (x - self.x, y - self.y);
        let across = (dy * self.cos - dx * self.sin) * self.aspect;
        let along = dy * self.sin + dx * self.cos;
        falloff((across * across + along * along) / (self.radius * self.radius), self.hardness)
    }

    fn rasterize(&self, rect: Rect, alpha: f32, out: &mut Vec<f32>) {
        // Narrow tips would alias when sampled once per pixel.
        let n = if self.radius / self.aspect < 3.0 { 4 } else { 1 };
        let scale = alpha / (n * n) as f32;
        out.clear();
        out.reserve(rect.width() as usize * rect.height() as usize);
        for y in rect.y0..rect.y1 {
            for x in rect.x0..rect.x1 {
                let mut sum = 0.0;
                for j in 0..n {
                    for i in 0..n {
                        sum += self.at(x as f32 + (i as f32 + 0.5) / n as f32, y as f32 + (j as f32 + 0.5) / n as f32);
                    }
                }
                out.push(sum * scale);
            }
        }
    }
}

#[cfg(test)]
#[path = "mypaint_tests.rs"]
mod tests;
