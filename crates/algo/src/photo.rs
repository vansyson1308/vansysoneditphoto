//! Photographic measurements: numbers about a picture's tones, colour, light, detail and local
//! contrast, and about what an edit changed.
//!
//! Every function here is a deterministic measurement of pixels, nothing more. None of them says
//! what the picture shows, whether it is good, or what should be done to it: a face, a mood and
//! an intention are for whoever is looking (a person, or a vision model) to name. The words used
//! in results are chosen to stay inside what was measured: [`light`] reports the side on which the
//! picture is brighter, not where a lamp stood, and [`attention`] reports where local contrast is
//! concentrated, not where eyes went.
//!
//! Input is a [`Photo`]: a composite already reduced to a working size (a long side of about a
//! thousand pixels is plenty for all but [`detail`], which wants pixels at full size), as encoded
//! RGB with straight alpha and as CIE Lab D50. The caller converts with the document's own
//! profile, so nothing here assumes sRGB. Pixels that are mostly transparent are left out.

use serde::{Deserialize, Serialize};

use crate::matting::box_mean;
use crate::par;

/// Largest picture a measurement accepts.
pub const MAX_PIXELS: usize = 4096 * 4096;
/// A pixel counts when it is at least this opaque.
const OPAQUE: f32 = 0.5;
/// Encoded channel value treated as the end of the scale (half an 8-bit step).
const END: f32 = 0.5 / 255.0;

/// Why a picture could not be measured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhotoError {
    /// The width, height and buffers do not describe the same picture.
    Size,
    /// Nothing opaque to measure.
    Empty,
}

impl std::fmt::Display for PhotoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            PhotoError::Size => "the picture's size and its pixels do not agree",
            PhotoError::Empty => "there are no opaque pixels to measure",
        })
    }
}

impl std::error::Error for PhotoError {}

/// A picture to measure: encoded RGBA and Lab (L 0..100, a and b about -128..127; the fourth value
/// is alpha), row by row.
#[derive(Clone, Copy, Debug)]
pub struct Photo<'a> {
    width: usize,
    height: usize,
    rgb: &'a [[f32; 4]],
    lab: &'a [[f32; 4]],
}

impl<'a> Photo<'a> {
    pub fn new(width: usize, height: usize, rgb: &'a [[f32; 4]], lab: &'a [[f32; 4]]) -> Result<Self, PhotoError> {
        let n = width.checked_mul(height).filter(|n| *n > 0 && *n <= MAX_PIXELS).ok_or(PhotoError::Size)?;
        if rgb.len() != n || lab.len() != n {
            return Err(PhotoError::Size);
        }
        Ok(Self { width, height, rgb, lab })
    }
    pub fn width(&self) -> usize {
        self.width
    }
    pub fn height(&self) -> usize {
        self.height
    }
    /// Every pixel's lightness; a transparent or non-finite one reads as 0.
    fn lightness(&self) -> Vec<f32> {
        self.lab.iter().map(|p| if p[3] >= OPAQUE && p[0].is_finite() { p[0].clamp(0.0, 100.0) } else { 0.0 }).collect()
    }
    fn opaque(&self) -> impl Iterator<Item = (usize, &'a [f32; 4])> + '_ {
        self.lab.iter().enumerate().filter(|(_, p)| p[3] >= OPAQUE && p[0].is_finite() && p[1].is_finite() && p[2].is_finite())
    }
}

/// `v` rounded to `places` decimals, for readable results. A value that is not a number is 0.
/// Rounded for a reply, as an `f64`: an `f32` 0.55 would be written as 0.550000011920929.
pub fn round(v: impl Into<f64>, places: i32) -> f64 {
    let (v, k) = (v.into(), 10f64.powi(places));
    if v.is_finite() { (v * k).round() / k } else { 0.0 }
}

fn share(n: usize, of: usize) -> f32 {
    if of == 0 { 0.0 } else { n as f32 / of as f32 }
}

/// Lab chroma.
fn chroma(p: &[f32; 4]) -> f32 {
    p[1].hypot(p[2])
}

/// Lab hue in degrees, 0..360.
fn hue(a: f32, b: f32) -> f32 {
    b.atan2(a).to_degrees().rem_euclid(360.0)
}

/// Euclidean distance in Lab (ΔE*ab 1976).
fn delta_e(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// The value below which `q` (0..1) of `sorted` lies.
fn quantile(sorted: &[f32], q: f32) -> f32 {
    let last = sorted.len().saturating_sub(1);
    sorted.get(((last as f32) * q.clamp(0.0, 1.0)).round() as usize).copied().unwrap_or(0.0)
}

fn sorted(mut v: Vec<f32>) -> Vec<f32> {
    v.sort_by(f32::total_cmp);
    v
}

// --- tone ----------------------------------------------------------------------------------

/// How much of the picture sits at one end of the scale.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Clip {
    /// Share of pixels with every channel at the end: pure white or pure black.
    pub all: f32,
    /// Share of pixels with at least one channel at the end: colour has shifted there although
    /// the area may still show tone.
    pub any: f32,
    /// Share of pixels at the end whose neighbours are at the end too: flat areas with nothing
    /// recorded, as opposed to glints and grain that only touch the end.
    pub flat: f32,
}

/// The distribution of lightness.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tones {
    /// L* below which 1, 5, 25, 50, 75, 95 and 99 % of the picture lies.
    pub percentiles: [f32; 7],
    pub mean: f32,
    /// Shares of dark (L* < 25), middle and light (L* > 75) pixels.
    pub dark: f32,
    pub middle: f32,
    pub light: f32,
    pub white: Clip,
    pub black: Clip,
    /// Share of very light pixels (L* > 92) that are not at the end of the scale: bright areas
    /// that still hold tone.
    pub light_with_detail: f32,
    /// Share of very dark pixels (L* < 8) that are not at the end of the scale.
    pub dark_with_detail: f32,
}

/// Measure tones.
pub fn tones(p: &Photo) -> Result<Tones, PhotoError> {
    let (w, h) = (p.width, p.height);
    let l: Vec<f32> = p.opaque().map(|(_, q)| q[0]).collect();
    let n = l.len();
    if n == 0 {
        return Err(PhotoError::Empty);
    }
    let at = |i: usize, white: bool| -> (bool, bool) {
        let c = &p.rgb[i];
        let end = |v: f32| if white { v >= 1.0 - END } else { v <= END };
        let e = [end(c[0]), end(c[1]), end(c[2])];
        (e == [true; 3], e.contains(&true))
    };
    let clip = |white: bool| -> Clip {
        let solid = |x: usize, y: usize| p.rgb[y * w + x][3] >= OPAQUE && at(y * w + x, white).0;
        let (mut all, mut any, mut flat) = (0, 0, 0);
        for y in 0..h {
            for x in 0..w {
                if p.rgb[y * w + x][3] < OPAQUE {
                    continue;
                }
                let (a, o) = at(y * w + x, white);
                all += usize::from(a);
                any += usize::from(o);
                let inside = x > 0 && y > 0 && x + 1 < w && y + 1 < h;
                flat += usize::from(a && inside && solid(x - 1, y) && solid(x + 1, y) && solid(x, y - 1) && solid(x, y + 1));
            }
        }
        Clip { all: share(all, n), any: share(any, n), flat: share(flat, n) }
    };
    let count = |f: &dyn Fn(f32) -> bool| share(l.iter().filter(|v| f(**v)).count(), n);
    let (dark, light) = (count(&|v| v < 25.0), count(&|v| v > 75.0));
    let mut near = (0, 0);
    for (i, q) in p.opaque() {
        near.0 += usize::from(q[0] > 92.0 && !at(i, true).0);
        near.1 += usize::from(q[0] < 8.0 && !at(i, false).0);
    }
    let (white, black) = (clip(true), clip(false));
    let mean = l.iter().map(|v| f64::from(*v)).sum::<f64>() / n as f64;
    let s = sorted(l);
    Ok(Tones {
        percentiles: [0.01, 0.05, 0.25, 0.5, 0.75, 0.95, 0.99].map(|q| quantile(&s, q)),
        mean: mean as f32,
        dark,
        middle: (1.0 - dark - light).max(0.0),
        light,
        white,
        black,
        light_with_detail: share(near.0, n),
        dark_with_detail: share(near.1, n),
    })
}

// --- colour --------------------------------------------------------------------------------

/// A plain name for a Lab colour, for reading; the numbers beside it are the measurement.
pub fn color_name(l: f32, a: f32, b: f32) -> &'static str {
    let c = a.hypot(b);
    if c < 7.0 {
        return match l {
            l if l < 12.0 => "black",
            l if l < 35.0 => "dark grey",
            l if l < 70.0 => "grey",
            l if l < 92.0 => "light grey",
            _ => "white",
        };
    }
    let dark = l < 38.0;
    let soft = c < 22.0;
    match hue(a, b) {
        h if !(12.0..342.0).contains(&h) => {
            if l > 65.0 {
                "pink"
            } else {
                "crimson"
            }
        }
        h if h < 45.0 => {
            if dark {
                "dark red"
            } else if soft {
                "dusty rose"
            } else if l > 68.0 {
                "salmon"
            } else {
                "red"
            }
        }
        h if h < 72.0 => {
            if dark {
                "brown"
            } else if soft {
                "beige"
            } else if l > 72.0 {
                "peach"
            } else {
                "orange"
            }
        }
        h if h < 100.0 => {
            if dark {
                "olive brown"
            } else if soft {
                "cream"
            } else if l < 58.0 {
                "ochre"
            } else {
                "yellow"
            }
        }
        h if h < 128.0 => {
            if dark {
                "olive"
            } else if soft {
                "sage"
            } else {
                "yellow-green"
            }
        }
        h if h < 175.0 => {
            if dark {
                "dark green"
            } else if soft {
                "grey-green"
            } else {
                "green"
            }
        }
        h if h < 215.0 => {
            if dark {
                "dark teal"
            } else if soft {
                "grey-teal"
            } else {
                "teal"
            }
        }
        h if h < 255.0 => {
            if dark {
                "slate"
            } else if soft {
                "blue-grey"
            } else {
                "sky blue"
            }
        }
        h if h < 300.0 => {
            if dark {
                "navy"
            } else if soft {
                "blue-grey"
            } else {
                "blue"
            }
        }
        _ => {
            if dark {
                "dark purple"
            } else if soft {
                "mauve"
            } else {
                "violet"
            }
        }
    }
}

/// One colour of a [`palette`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Swatch {
    pub name: &'static str,
    /// Mean L*, a*, b* of its pixels.
    pub lab: [f32; 3],
    /// Mean encoded colour, in the document's own numbers.
    pub rgb: [f32; 3],
    pub chroma: f32,
    /// Share of the picture.
    pub share: f32,
    /// Centre of its pixels, as fractions of the width and height.
    pub center: [f32; 2],
    /// How far its pixels scatter from that centre (0 a point, about 0.4 all over the frame).
    pub spread: f32,
}

/// The main colours of the picture: k-means in Lab, `k` clusters (2..=12), largest first. Starts
/// from the farthest-point spread of a fixed sample, so the same picture gives the same palette.
pub fn palette(p: &Photo, k: usize) -> Result<Vec<Swatch>, PhotoError> {
    let k = k.clamp(2, 12);
    let total = p.opaque().count();
    if total == 0 {
        return Err(PhotoError::Empty);
    }
    let step = (total / 40_000).max(1);
    let sample: Vec<usize> = p.opaque().map(|(i, _)| i).step_by(step).collect();
    // Tone counts for less than colour, or a grey picture's shading takes every cluster.
    let feat = |i: usize| -> [f32; 3] {
        let q = &p.lab[i];
        [q[0] * 0.6, q[1], q[2]]
    };
    let d2 = |a: [f32; 3], b: [f32; 3]| (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2);
    let mean = {
        let mut m = [0.0f64; 3];
        for &i in &sample {
            let f = feat(i);
            (0..3).for_each(|c| m[c] += f64::from(f[c]));
        }
        m.map(|v| (v / sample.len().max(1) as f64) as f32)
    };
    let mut centers = vec![mean];
    let mut near: Vec<f32> = sample.iter().map(|&i| d2(feat(i), mean)).collect();
    while centers.len() < k {
        // The farthest point that is not an outlier: the 99.5th percentile of the distances.
        let cut = quantile(&sorted(near.clone()), 0.995);
        let Some((at, _)) = near.iter().enumerate().filter(|(_, d)| **d <= cut).max_by(|a, b| a.1.total_cmp(b.1)) else { break };
        if near.get(at).is_none_or(|d| *d < 9.0) {
            break;
        }
        let c = feat(sample[at]);
        centers.push(c);
        for (n, &i) in near.iter_mut().zip(&sample) {
            *n = n.min(d2(feat(i), c));
        }
    }
    let nearest = |f: [f32; 3], centers: &[[f32; 3]]| centers.iter().enumerate().min_by(|a, b| d2(f, *a.1).total_cmp(&d2(f, *b.1))).map_or(0, |(i, _)| i);
    for _ in 0..12 {
        let mut sum = vec![[0.0f64; 4]; centers.len()];
        for &i in &sample {
            let f = feat(i);
            let s = &mut sum[nearest(f, &centers)];
            (0..3).for_each(|c| s[c] += f64::from(f[c]));
            s[3] += 1.0;
        }
        for (c, s) in centers.iter_mut().zip(&sum) {
            if s[3] > 0.0 {
                *c = [s[0] / s[3], s[1] / s[3], s[2] / s[3]].map(|v| v as f32);
            }
        }
    }
    // [L, a, b, r, g, b, x, y, n] per cluster, then the scatter about its centre.
    let mut acc = vec![[0.0f64; 9]; centers.len()];
    let place = |i: usize| ((i % p.width) as f64 + 0.5) / p.width as f64;
    let placey = |i: usize| ((i / p.width) as f64 + 0.5) / p.height as f64;
    let owner: Vec<usize> = sample.iter().map(|&i| nearest(feat(i), &centers)).collect();
    for (&i, &o) in sample.iter().zip(&owner) {
        let (q, c) = (&p.lab[i], &p.rgb[i]);
        let a = &mut acc[o];
        for (slot, v) in a.iter_mut().zip([q[0], q[1], q[2], c[0], c[1], c[2]]) {
            *slot += f64::from(v);
        }
        a[6] += place(i);
        a[7] += placey(i);
        a[8] += 1.0;
    }
    let mut scatter = vec![0.0f64; centers.len()];
    for (&i, &o) in sample.iter().zip(&owner) {
        let a = &acc[o];
        scatter[o] += (place(i) - a[6] / a[8]).powi(2) + (placey(i) - a[7] / a[8]).powi(2);
    }
    let mut out: Vec<Swatch> = acc
        .iter()
        .zip(&scatter)
        .filter(|(a, _)| a[8] > 0.0)
        .map(|(a, s)| {
            let m = |i: usize| (a[i] / a[8]) as f32;
            let lab = [m(0), m(1), m(2)];
            Swatch {
                name: color_name(lab[0], lab[1], lab[2]),
                lab,
                rgb: [m(3), m(4), m(5)],
                chroma: lab[1].hypot(lab[2]),
                share: (a[8] / sample.len() as f64) as f32,
                center: [m(6), m(7)],
                spread: (s / a[8]).sqrt() as f32,
            }
        })
        .collect();
    out.sort_by(|a, b| b.share.total_cmp(&a.share));
    Ok(out)
}

/// Mean colour of the near-neutral pixels of one tonal zone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Neutral {
    pub a: f32,
    pub b: f32,
    /// Share of the picture these pixels are. Below about 0.02 they say little.
    pub share: f32,
}

/// Colour as a whole.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColorStats {
    pub mean_a: f32,
    pub mean_b: f32,
    pub mean_chroma: f32,
    pub p95_chroma: f32,
    /// Share of pixels with chroma above 60: strongly saturated.
    pub vivid: f32,
    /// Share of pixels with chroma below 5: practically grey.
    pub neutral: f32,
    /// Near-neutral pixels (chroma below 14) in the shadows, middle tones and highlights. A tint
    /// all three share may be a cast; it may as well be the colour of the light. The numbers
    /// cannot tell which.
    pub neutrals: [Neutral; 3],
}

pub fn color_stats(p: &Photo) -> Result<ColorStats, PhotoError> {
    let mut c = Vec::new();
    let mut sum = [0.0f64; 3];
    let mut zones = [[0.0f64; 3]; 3];
    for (_, q) in p.opaque() {
        let ch = chroma(q);
        c.push(ch);
        sum[0] += f64::from(q[1]);
        sum[1] += f64::from(q[2]);
        sum[2] += f64::from(ch);
        if ch < 14.0 && (4.0..=97.0).contains(&q[0]) {
            let z = &mut zones[if q[0] < 33.0 {
                0
            } else if q[0] < 67.0 {
                1
            } else {
                2
            }];
            z[0] += f64::from(q[1]);
            z[1] += f64::from(q[2]);
            z[2] += 1.0;
        }
    }
    let n = c.len();
    if n == 0 {
        return Err(PhotoError::Empty);
    }
    let c = sorted(c);
    let m = sum.map(|v| (v / n as f64) as f32);
    let over = c.partition_point(|v| *v <= 60.0);
    let under = c.partition_point(|v| *v < 5.0);
    Ok(ColorStats {
        mean_a: m[0],
        mean_b: m[1],
        mean_chroma: m[2],
        p95_chroma: quantile(&c, 0.95),
        vivid: share(n - over, n),
        neutral: share(under, n),
        neutrals: zones.map(|z| {
            if z[2] > 0.0 { Neutral { a: (z[0] / z[2]) as f32, b: (z[1] / z[2]) as f32, share: (z[2] / n as f64) as f32 } } else { Neutral::default() }
        }),
    })
}

// --- light ---------------------------------------------------------------------------------

/// How brightness falls across the picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Light {
    /// The side towards which the picture gets brighter, in degrees: 0 right, 90 up, 180 left,
    /// 270 down.
    pub brighter_towards: f32,
    /// L* difference across the frame along that direction, from a straight-line fit.
    pub fall: f32,
    /// How much of the large-scale brightness that straight line explains (0..1). Low: the light
    /// is not simply from one side.
    pub fit: f32,
    /// Centre of the brightest 5 % after smoothing, as fractions of the frame.
    pub brightest_at: [f32; 2],
    /// Mean L* of the middle of the frame minus the mean of its border.
    pub center_minus_edge: f32,
}

pub fn light(p: &Photo) -> Result<Light, PhotoError> {
    let (w, h) = (p.width, p.height);
    if p.opaque().next().is_none() {
        return Err(PhotoError::Empty);
    }
    let l = p.lightness();
    let smooth = box_mean(&l, w, h, (w.max(h) / 24).max(1));
    // Least squares of L = c + gx·x + gy·y with x, y centred, so the terms separate.
    let (cx, cy) = ((w as f64 - 1.0) / 2.0, (h as f64 - 1.0) / 2.0);
    let n = (w * h) as f64;
    let mean = smooth.iter().map(|v| f64::from(*v)).sum::<f64>() / n;
    let (mut sx, mut sy, mut xx, mut yy, mut total) = (0.0f64, 0.0f64, 0.0f64, 0.0f64, 0.0f64);
    let (mut inner, mut outer) = ((0.0f64, 0u64), (0.0f64, 0u64));
    for (i, v) in smooth.iter().enumerate() {
        let (px, py) = (i % w, i / w);
        let (x, y, d) = (px as f64 - cx, py as f64 - cy, f64::from(*v) - mean);
        sx += x * d;
        sy += y * d;
        xx += x * x;
        yy += y * y;
        total += d * d;
        let edge = px * 8 < w || (w - 1 - px) * 8 < w || py * 8 < h || (h - 1 - py) * 8 < h;
        let middle = px * 4 >= w && (w - 1 - px) * 4 >= w && py * 4 >= h && (h - 1 - py) * 4 >= h;
        let z = if edge {
            &mut outer
        } else if middle {
            &mut inner
        } else {
            continue;
        };
        z.0 += f64::from(*v);
        z.1 += 1;
    }
    let (gx, gy) = (if xx > 0.0 { sx / xx } else { 0.0 }, if yy > 0.0 { sy / yy } else { 0.0 });
    let explained = gx * gx * xx + gy * gy * yy;
    // The length of the frame along the gradient, so `fall` is the change from edge to edge.
    let g = gx.hypot(gy);
    let span = if g > 0.0 { (gx.abs() * w as f64 + gy.abs() * h as f64) / g } else { 0.0 };
    let cut = quantile(&sorted(smooth.clone()), 0.95);
    let mut at = [0.0f64; 3];
    for (i, _) in smooth.iter().enumerate().filter(|(_, v)| **v >= cut) {
        at[0] += (i % w) as f64 + 0.5;
        at[1] += (i / w) as f64 + 0.5;
        at[2] += 1.0;
    }
    let avg = |z: (f64, u64)| if z.1 > 0 { z.0 / z.1 as f64 } else { mean };
    Ok(Light {
        brighter_towards: (-gy).atan2(gx).to_degrees().rem_euclid(360.0) as f32,
        fall: (g * span) as f32,
        fit: if total > 0.0 { (explained / total).clamp(0.0, 1.0) as f32 } else { 0.0 },
        brightest_at: if at[2] > 0.0 { [(at[0] / at[2] / w as f64) as f32, (at[1] / at[2] / h as f64) as f32] } else { [0.5, 0.5] },
        center_minus_edge: (avg(inner) - avg(outer)) as f32,
    })
}

// --- attention -----------------------------------------------------------------------------

/// What makes a place stand out from its surroundings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pull {
    /// Mean lightness minus the surroundings' (positive: lighter).
    pub lightness: f32,
    /// Distance in a*b* from the surroundings' colour.
    pub color: f32,
    /// Mean chroma minus the surroundings' (positive: more saturated).
    pub saturation: f32,
    /// Fine detail relative to the picture's average (1 is average).
    pub detail: f32,
}

/// A place where local contrast is concentrated.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Place {
    /// x, y, width and height, as fractions of the frame.
    pub rect: [f32; 4],
    /// Its strongest value on the map, against the picture's strongest (0..1).
    pub strength: f32,
    pub pull: Pull,
    /// It reaches the border of the frame.
    pub touches_edge: bool,
}

/// The map [`places`] reads: for every pixel, how different it is from its neighbourhood in
/// lightness, colour and detail, 0..1. A model of contrast, not of looking: it knows nothing of
/// faces, text or meaning, which draw people strongly.
pub fn attention(p: &Photo) -> Result<Vec<f32>, PhotoError> {
    let (w, h) = (p.width, p.height);
    if p.opaque().next().is_none() {
        return Err(PhotoError::Empty);
    }
    let l = p.lightness();
    let plane = |c: usize| -> Vec<f32> { p.lab.iter().map(|q| if q[3] >= OPAQUE && q[c].is_finite() { q[c] } else { 0.0 }).collect() };
    let (a, b) = (plane(1), plane(2));
    let long = w.max(h);
    let edges = {
        let mut e = vec![0.0f32; w * h];
        par::chunks_mut(&mut e, w, true, |y, row| {
            for (x, o) in row.iter_mut().enumerate() {
                let at = |xx: usize, yy: usize| l[yy.min(h - 1) * w + xx.min(w - 1)];
                *o = ((at(x + 1, y) - at(x.saturating_sub(1), y)).abs() + (at(x, y + 1) - at(x, y.saturating_sub(1))).abs()).min(40.0);
            }
        });
        box_mean(&e, w, h, (long / 60).max(1))
    };
    let mut map = vec![0.0f32; w * h];
    // Two sizes of neighbourhood: small accents and larger masses.
    for (inner, outer) in [(long / 100, long / 14), (long / 30, long / 5)] {
        let (inner, outer) = (inner.max(1), outer.max(2));
        let parts: Vec<Vec<f32>> = par::map(3, true, |i| {
            let src = [&l, &a, &b][i];
            let (s, m) = (box_mean(src, w, h, inner), box_mean(src, w, h, outer));
            s.iter().zip(&m).map(|(s, m)| s - m).collect()
        });
        for (i, o) in map.iter_mut().enumerate() {
            // Colour differences are weighted up a little: a b* step of 20 stands out more than
            // an L* step of 20 in most pictures.
            *o += parts[0][i].abs() / 50.0 + parts[1][i].hypot(parts[2][i]) / 40.0;
        }
    }
    let mean_edge = edges.iter().map(|v| f64::from(*v)).sum::<f64>() / edges.len() as f64;
    for (o, e) in map.iter_mut().zip(&edges) {
        *o += 0.35 * (*e / (mean_edge as f32 * 3.0).max(0.5)).min(1.0);
    }
    let map = box_mean(&map, w, h, (long / 100).max(1));
    let top = quantile(&sorted(map.clone()), 0.998).max(1e-6);
    Ok(map.iter().map(|v| (v / top).clamp(0.0, 1.0)).collect())
}

/// The strongest separate places on an [`attention`] map, at most `count` (1..=12), strongest
/// first, each with the contrasts that put it there.
pub fn places(p: &Photo, map: &[f32], count: usize) -> Result<Vec<Place>, PhotoError> {
    let (w, h) = (p.width, p.height);
    if map.len() != w * h {
        return Err(PhotoError::Size);
    }
    let l = p.lightness();
    let detail = {
        let hi: Vec<f32> = {
            let m = box_mean(&l, w, h, 1);
            l.iter().zip(&m).map(|(v, m)| (v - m).abs()).collect()
        };
        hi
    };
    let detail_mean = (detail.iter().map(|v| f64::from(*v)).sum::<f64>() / detail.len() as f64).max(1e-3) as f32;
    let mut free = vec![true; w * h];
    let mut out = Vec::new();
    let mut stack = Vec::new();
    for _ in 0..count.clamp(1, 12) {
        let Some((seed, peak)) = map.iter().copied().enumerate().filter(|(i, _)| free[*i]).max_by(|a, b| a.1.total_cmp(&b.1)) else { break };
        if peak < 0.25 {
            break;
        }
        // Everything connected to the peak above 60 % of it is one place.
        let cut = peak * 0.6;
        let mut own = Vec::new();
        stack.push(seed);
        free[seed] = false;
        while let Some(i) = stack.pop() {
            own.push(i);
            let (x, y) = (i % w, i / w);
            let next = [(x > 0).then(|| i - 1), (x + 1 < w).then_some(i + 1), (y > 0).then(|| i - w), (y + 1 < h).then_some(i + w)];
            for j in next.into_iter().flatten() {
                if free[j] && map[j] >= cut {
                    free[j] = false;
                    stack.push(j);
                }
            }
        }
        let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
        for &i in &own {
            let (x, y) = (i % w, i / w);
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
        }
        // Keep a halo of the place itself from being found again as another one.
        let pad = (w.max(h) / 40).max(1);
        for y in y0.saturating_sub(pad)..(y1 + pad).min(h) {
            for x in x0.saturating_sub(pad)..(x1 + pad).min(w) {
                free[y * w + x] = false;
            }
        }
        if own.len() * 5000 < w * h {
            continue;
        }
        let around = {
            let (gx, gy) = (((x1 - x0) / 2).max(4), ((y1 - y0) / 2).max(4));
            (x0.saturating_sub(gx), y0.saturating_sub(gy), (x1 + gx).min(w), (y1 + gy).min(h))
        };
        let mean_of = |it: &mut dyn Iterator<Item = usize>| -> [f32; 5] {
            let mut s = [0.0f64; 6];
            for i in it {
                let q = &p.lab[i];
                if q[3] < OPAQUE {
                    continue;
                }
                for (slot, v) in s.iter_mut().zip([q[0], q[1], q[2], chroma(q), detail[i]]) {
                    *slot += f64::from(v);
                }
                s[5] += 1.0;
            }
            [0, 1, 2, 3, 4].map(|i| if s[5] > 0.0 { (s[i] / s[5]) as f32 } else { 0.0 })
        };
        let mine = mean_of(&mut own.iter().copied());
        let ring = mean_of(
            &mut (around.1..around.3)
                .flat_map(|y| (around.0..around.2).map(move |x| (x, y)))
                .filter(|(x, y)| !(x0..x1).contains(x) || !(y0..y1).contains(y))
                .map(|(x, y)| y * w + x),
        );
        out.push(Place {
            rect: [x0 as f32 / w as f32, y0 as f32 / h as f32, (x1 - x0) as f32 / w as f32, (y1 - y0) as f32 / h as f32],
            strength: peak,
            pull: Pull {
                lightness: mine[0] - ring[0],
                color: (mine[1] - ring[1]).hypot(mine[2] - ring[2]),
                saturation: mine[3] - ring[3],
                detail: mine[4] / detail_mean,
            },
            touches_edge: x0 == 0 || y0 == 0 || x1 == w || y1 == h,
        });
    }
    Ok(out)
}

// --- detail --------------------------------------------------------------------------------

/// Fine detail, noise and compression traces. Meaningful on pixels at full size only: reducing a
/// picture hides all three.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Detail {
    /// Noise estimate: the standard deviation of L* in the flattest parts.
    pub noise: f32,
    /// The same for colour (a*, b*).
    pub color_noise: f32,
    /// 95th percentile of the local edge response: how crisp the crispest edges are.
    pub sharpness: f32,
    /// Edge response across vertical over horizontal edges. Far from 1: detail is lost in one
    /// direction, as camera movement does; so do pictures of railings.
    pub direction: f32,
    /// How much stronger steps are on the 8-pixel JPEG grid than elsewhere (1: no trace).
    pub blocking: f32,
}

pub fn detail(p: &Photo) -> Result<Detail, PhotoError> {
    let (w, h) = (p.width, p.height);
    if w < 16 || h < 16 {
        return Err(PhotoError::Size);
    }
    if p.opaque().next().is_none() {
        return Err(PhotoError::Empty);
    }
    let l = p.lightness();
    // Noise: per 8×8 block, the deviation left after removing a plane-like trend with the
    // second-difference kernel (1 -2 1)ᵀ(1 -2 1), whose response to white noise is 6σ
    // (Immerkaer 1996). The flattest tenth of the blocks speaks for the noise.
    let block = |src: &dyn Fn(usize) -> f32| -> Vec<f32> {
        let mut v = Vec::new();
        for by in (1..h.saturating_sub(9)).step_by(8) {
            for bx in (1..w.saturating_sub(9)).step_by(8) {
                let mut s = 0.0f32;
                for y in by..by + 8 {
                    for x in bx..bx + 8 {
                        let at = |dx: usize, dy: usize| src((y + dy - 1) * w + x + dx - 1);
                        let r = at(0, 0) - 2.0 * at(1, 0) + at(2, 0) - 2.0 * at(0, 1) + 4.0 * at(1, 1) - 2.0 * at(2, 1) + at(0, 2) - 2.0 * at(1, 2) + at(2, 2);
                        s += r.abs();
                    }
                }
                // E|r| of a normal variable is σ·√(2/π).
                v.push(s / 64.0 / 6.0 * std::f32::consts::FRAC_PI_2.sqrt());
            }
        }
        sorted(v)
    };
    // Blocks at the ends of the scale have no noise to show; drop the exact zeros.
    let flat = |v: Vec<f32>| {
        let from = v.partition_point(|x| *x <= 1e-4);
        quantile(v.get(from..).unwrap_or(&[]), 0.1)
    };
    let noise = flat(block(&|i| l[i]));
    let color_noise = flat(block(&|i| p.lab[i][1])).max(flat(block(&|i| p.lab[i][2])));
    let (mut gx, mut gy) = (Vec::with_capacity(w * h), Vec::with_capacity(w * h));
    let (mut on, mut off) = ((0.0f64, 0u64), (0.0f64, 0u64));
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let i = y * w + x;
            gx.push((l[i + 1] - l[i - 1]).abs());
            gy.push((l[i + w] - l[i - w]).abs());
            // A step between columns 8k-1 and 8k that is not part of a slope.
            if x + 2 < w {
                let step = ((l[i + 1] - l[i]).abs() - ((l[i] - l[i - 1]).abs() + (l[i + 2] - l[i + 1]).abs()) / 2.0).max(0.0);
                let z = if (x + 1) % 8 == 0 { &mut on } else { &mut off };
                z.0 += f64::from(step.min(12.0));
                z.1 += 1;
            }
        }
    }
    let avg = |z: (f64, u64)| if z.1 > 0 { z.0 / z.1 as f64 } else { 0.0 };
    let (px, py) = (quantile(&sorted(gx), 0.95), quantile(&sorted(gy), 0.95));
    Ok(Detail {
        noise,
        color_noise,
        sharpness: px.max(py),
        direction: if py > 0.05 { px / py } else { 1.0 },
        blocking: if avg(off) > 0.02 { (avg(on) / avg(off)) as f32 } else { 1.0 },
    })
}

// --- comparing -----------------------------------------------------------------------------

/// Colour difference across which the edge of an adjustment begins to show on a plain ground.
const EDGE_STEP: f32 = 1.8;

/// What changed between two versions of a picture (or of one area of it).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    /// Mean, 95th percentile and largest colour difference (ΔE*ab 1976; about 2 is just visible
    /// side by side).
    pub mean_delta_e: f32,
    pub p95_delta_e: f32,
    pub max_delta_e: f32,
    /// Share of pixels that changed by more than ΔE 1.
    pub changed: f32,
    /// Mean L* after minus before.
    pub lightness: f32,
    /// Mean a* and b* after minus before (b* up: yellower, warmer).
    pub a: f32,
    pub b: f32,
    /// Mean chroma after over before.
    pub chroma: f32,
    /// Mean hue turn in degrees of pixels colourful in both (chroma above 12).
    pub hue: f32,
    /// Spread of L* (95th minus 5th percentile) after over before: overall contrast.
    pub contrast: f32,
    /// The same for differences from the neighbourhood: local contrast. Up while `contrast` goes
    /// down is the flattened, over-processed "HDR" look.
    pub local_contrast: f32,
    /// Fine detail (differences from the next pixels) after over before. Well below 1: texture
    /// was smoothed away. Well above: it was sharpened.
    pub texture: f32,
    /// Share of pixels that became pure white, and pure black.
    pub new_white: f32,
    pub new_black: f32,
    /// Light or dark borders along strong edges that the overall tone change does not explain,
    /// in L* (above about 3 they show).
    pub halo: f32,
    /// Share of pixels where the change itself has a hard edge although the picture has none
    /// there: a mask that shows.
    pub hard_edge: f32,
    /// Where `hard_edge` is strongest, as fractions of the frame.
    pub hard_edge_at: [f32; 2],
}

/// Compare `after` with `before`: same size, same framing. `weight` (0..1 per pixel) limits the
/// comparison to part of the picture.
pub fn change(before: &Photo, after: &Photo, weight: Option<&[f32]>) -> Result<Change, PhotoError> {
    let (w, h) = (before.width, before.height);
    if after.width != w || after.height != h || weight.is_some_and(|m| m.len() != w * h) {
        return Err(PhotoError::Size);
    }
    let mine = |i: usize| before.lab[i][3] >= OPAQUE && after.lab[i][3] >= OPAQUE && weight.is_none_or(|m| m[i] >= 0.5);
    let picked: Vec<usize> = (0..w * h).filter(|&i| mine(i)).collect();
    let n = picked.len();
    if n == 0 {
        return Err(PhotoError::Empty);
    }
    let de = sorted(picked.iter().map(|&i| delta_e(&before.lab[i], &after.lab[i])).collect());
    let nf = n as f64;
    let mean_of = |f: &dyn Fn(usize) -> f32| (picked.iter().map(|&i| f64::from(f(i))).sum::<f64>() / nf) as f32;
    let (c0, c1) = (mean_of(&|i| chroma(&before.lab[i])), mean_of(&|i| chroma(&after.lab[i])));
    let mut turn = (0.0f64, 0.0f64);
    for &i in &picked {
        let (p, q) = (&before.lab[i], &after.lab[i]);
        let (cp, cq) = (chroma(p), chroma(q));
        if cp > 12.0 && cq > 12.0 {
            let d = (hue(q[1], q[2]) - hue(p[1], p[2]) + 540.0).rem_euclid(360.0) - 180.0;
            turn.0 += f64::from(d * cp);
            turn.1 += f64::from(cp);
        }
    }
    let (l0, l1) = (before.lightness(), after.lightness());
    let spread = |l: &[f32]| {
        let s = sorted(picked.iter().map(|&i| l[i]).collect());
        quantile(&s, 0.95) - quantile(&s, 0.05)
    };
    let ratio = |a: f32, b: f32, floor: f32| if b > floor { a / b } else { 1.0 };
    let near = (w.max(h) / 50).max(2);
    let around = |l: &[f32]| box_mean(l, w, h, near);
    let (m0, m1) = (around(&l0), around(&l1));
    let fine = |l: &[f32]| {
        let m = box_mean(l, w, h, 1);
        // The median ignores the few strong edges and reads the texture between them.
        quantile(&sorted(picked.iter().map(|&i| (l[i] - m[i]).abs()).collect()), 0.6)
    };
    let end = |p: &Photo, i: usize, white: bool| p.rgb[i][..3].iter().all(|v| if white { *v >= 1.0 - END } else { *v <= END });
    let newly = |white: bool| share(picked.iter().filter(|&&i| end(after, i, white) && !end(before, i, white)).count(), n);
    let halo = halo(&l0, &l1, &m0, w, h, &mine);
    let (hard_edge, hard_edge_at) = shown_edges(before, after, &mine);
    Ok(Change {
        mean_delta_e: (de.iter().map(|v| f64::from(*v)).sum::<f64>() / nf) as f32,
        p95_delta_e: quantile(&de, 0.95),
        max_delta_e: de.last().copied().unwrap_or(0.0),
        changed: share(n - de.partition_point(|v| *v <= 1.0), n),
        lightness: mean_of(&|i| l1[i] - l0[i]),
        a: mean_of(&|i| after.lab[i][1] - before.lab[i][1]),
        b: mean_of(&|i| after.lab[i][2] - before.lab[i][2]),
        chroma: ratio(c1, c0, 0.5),
        hue: if turn.1 > 0.0 { (turn.0 / turn.1) as f32 } else { 0.0 },
        contrast: ratio(spread(&l1), spread(&l0), 1.0),
        local_contrast: ratio(mean_of(&|i| (l1[i] - m1[i]).abs()), mean_of(&|i| (l0[i] - m0[i]).abs()), 0.05),
        texture: ratio(fine(&l1), fine(&l0), 0.02),
        new_white: newly(true),
        new_black: newly(false),
        halo,
        hard_edge,
        hard_edge_at,
    })
}

/// Halo strength (see [`Change`]).
fn halo(l0: &[f32], l1: &[f32], m0: &[f32], w: usize, h: usize, mine: &dyn Fn(usize) -> bool) -> f32 {
    // What a tone curve alone would have done: the mean change at each lightness.
    let mut bins = [(0.0f64, 0u32); 51];
    let bin = |l: f32| ((l / 2.0) as usize).min(50);
    for i in 0..l0.len() {
        if mine(i) {
            let b = &mut bins[bin(l0[i])];
            b.0 += f64::from(l1[i] - l0[i]);
            b.1 += 1;
        }
    }
    let curve = bins.map(|(s, n)| if n > 0 { (s / f64::from(n)) as f32 } else { 0.0 });
    let left: Vec<f32> = (0..l0.len()).map(|i| l1[i] - l0[i] - curve[bin(l0[i])]).collect();
    let r = (w.max(h) / 200).max(1);
    let local = box_mean(&left, w, h, r);
    let wide = box_mean(&left, w, h, r * 8);
    // Strong edges of the picture: places far from their neighbourhood's mean.
    let (mut near, mut far) = ((0.0f64, 0u64), (0.0f64, 0u64));
    for i in 0..l0.len() {
        if !mine(i) {
            continue;
        }
        let d = f64::from((local[i] - wide[i]).abs());
        let z = if (l0[i] - m0[i]).abs() > 12.0 { &mut near } else { &mut far };
        z.0 += d;
        z.1 += 1;
    }
    let avg = |z: (f64, u64)| if z.1 > 0 { z.0 / z.1 as f64 } else { 0.0 };
    if near.1 * 500 > l0.len() as u64 { (avg(near) - avg(far)).max(0.0) as f32 } else { 0.0 }
}

/// Where an adjustment shows as a shape of its own: its strength steps by more than
/// [`EDGE_STEP`] across 1.5 % of the longer side, at a place where the picture itself is calm.
/// Returns the share of such pixels and the place of the strongest.
///
/// A tone curve or a stronger colour over the whole frame steps only where the picture does, and
/// a wide feather steps too little; a box laid on a plain sky does both.
fn shown_edges(before: &Photo, after: &Photo, mine: &dyn Fn(usize) -> bool) -> (f32, [f32; 2]) {
    let (w, h) = (before.width, before.height);
    let reach = ((w.max(h) as f32 * 0.015).round() as usize).max(3);
    let nothing = (0.0, [0.5, 0.5]);
    if w <= reach || h <= reach {
        return nothing;
    }
    let r = (reach / 4).max(1);
    let soft = |v: &dyn Fn(usize) -> f32| box_mean(&(0..w * h).map(v).collect::<Vec<_>>(), w, h, r);
    let change = [0, 1, 2].map(|c| soft(&|i| after.lab[i][c] - before.lab[i][c]));
    let base = [0, 1, 2].map(|c| soft(&|i| before.lab[i][c]));
    // Grain and leaves hide an edge: how far pixels lie from their surroundings.
    let busy = {
        let l = before.lightness();
        let m = box_mean(&l, w, h, r);
        box_mean(&l.iter().zip(&m).map(|(a, b)| (a - b).abs()).collect::<Vec<_>>(), w, h, reach)
    };
    let step = |v: &[Vec<f32>; 3], i: usize, j: usize| v.iter().map(|c| (c[j] - c[i]).powi(2)).sum::<f32>().sqrt();
    let (mut hits, mut seen, mut most) = (0u64, 0u64, (0.0f32, 0usize));
    for y in 0..h - reach {
        for x in 0..w - reach {
            let i = y * w + x;
            if !mine(i) {
                continue;
            }
            seen += 1;
            let shows = [i + reach, i + reach * w]
                .into_iter()
                .filter(|j| mine(*j))
                .filter_map(|j| {
                    let d = step(&change, i, j);
                    (d > EDGE_STEP && step(&base, i, j) < d * 0.5 && busy[i].max(busy[j]) < d * 0.6).then_some(d)
                })
                .fold(0.0f32, f32::max);
            if shows > 0.0 {
                hits += 1;
                if shows > most.0 {
                    most = (shows, i);
                }
            }
        }
    }
    if hits == 0 {
        return nothing;
    }
    let half = reach as f32 / 2.0;
    (hits as f32 / seen.max(1) as f32, [((most.1 % w) as f32 + half) / w as f32, ((most.1 / w) as f32 + half) / h as f32])
}

// --- masks ---------------------------------------------------------------------------------

/// What a mask covers, measured against the picture it lies on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MaskStats {
    /// Mean value: the share of the picture affected, counting half-selected pixels as half.
    pub coverage: f32,
    /// Share of pixels selected at all (above 2 %).
    pub touched: f32,
    /// Share of the touched pixels that are partly selected.
    pub soft: f32,
    /// x, y, width and height of the touched pixels, as fractions of the frame.
    pub bounds: [f32; 4],
    /// Share of the mask's edge that falls where the picture has an edge of its own. A hard mask
    /// with a low value here will show.
    pub follows_edges: f32,
    /// Separate touched areas larger than 0.05 % of the frame.
    pub pieces: usize,
}

pub fn mask_stats(p: &Photo, mask: &[f32]) -> Result<MaskStats, PhotoError> {
    let (w, h) = (p.width, p.height);
    if mask.len() != w * h {
        return Err(PhotoError::Size);
    }
    let l = p.lightness();
    let (mut sum, mut touched, mut soft) = (0.0f64, 0usize, 0usize);
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    let (mut edge, mut on) = (0u64, 0u64);
    for (i, m) in mask.iter().enumerate() {
        let (x, y) = (i % w, i / w);
        sum += f64::from(*m);
        if *m > 0.02 {
            touched += 1;
            soft += usize::from(*m < 0.98);
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
        }
        if x + 1 < w && y + 1 < h {
            let step = (mask[i + 1] - m).abs().max((mask[i + w] - m).abs());
            if step > 0.15 {
                edge += 1;
                // Within two pixels, so a mask edge beside a picture edge counts as on it.
                let (a, b) = (x.saturating_sub(2), (x + 2).min(w - 1));
                let (c, d) = (y.saturating_sub(2), (y + 2).min(h - 1));
                let v = [l[y * w + a], l[y * w + b], l[c * w + x], l[d * w + x]];
                on += u64::from((v[0] - v[1]).abs().max((v[2] - v[3]).abs()) > 5.0);
            }
        }
    }
    let n = w * h;
    let mut free: Vec<bool> = mask.iter().map(|m| *m > 0.25).collect();
    let (mut pieces, mut stack) = (0, Vec::new());
    for i in 0..n {
        if !free[i] {
            continue;
        }
        free[i] = false;
        stack.push(i);
        let mut size = 0usize;
        while let Some(j) = stack.pop() {
            size += 1;
            let (x, y) = (j % w, j / w);
            for k in [(x > 0).then(|| j - 1), (x + 1 < w).then_some(j + 1), (y > 0).then(|| j - w), (y + 1 < h).then_some(j + w)].into_iter().flatten() {
                if free[k] {
                    free[k] = false;
                    stack.push(k);
                }
            }
        }
        pieces += usize::from(size * 2000 > n);
    }
    let (wf, hf) = (w as f32, h as f32);
    Ok(MaskStats {
        coverage: (sum / n as f64) as f32,
        touched: share(touched, n),
        soft: share(soft, touched),
        bounds: if touched > 0 { [x0 as f32 / wf, y0 as f32 / hf, (x1 - x0) as f32 / wf, (y1 - y0) as f32 / hf] } else { [0.0; 4] },
        follows_edges: if edge > 0 { on as f32 / edge as f32 } else { 1.0 },
        pieces,
    })
}

// --- many pictures -------------------------------------------------------------------------

/// A 64-bit difference hash of the picture's coarse light and dark pattern. Two frames of one
/// scene differ in few bits ([`hash_distance`]); it says nothing about who or what is in them.
pub fn pattern_hash(p: &Photo) -> u64 {
    let (w, h) = (p.width, p.height);
    let l = p.lightness();
    let cell = |gx: usize, gy: usize| -> f32 {
        let (x0, y0) = (gx * w / 9, gy * h / 8);
        let (x1, y1) = (((gx + 1) * w / 9).max(x0 + 1).min(w), ((gy + 1) * h / 8).max(y0 + 1).min(h));
        let (mut s, mut n) = (0.0f64, 0u32);
        for y in y0.min(h - 1)..y1 {
            for x in x0.min(w - 1)..x1 {
                s += f64::from(l[y * w + x]);
                n += 1;
            }
        }
        if n > 0 { (s / f64::from(n)) as f32 } else { 0.0 }
    };
    let mut bits = 0u64;
    for gy in 0..8 {
        let row: Vec<f32> = (0..9).map(|gx| cell(gx, gy)).collect();
        for pair in row.windows(2) {
            bits = (bits << 1) | u64::from(pair[0] > pair[1] + 0.25);
        }
    }
    bits
}

/// In how many of the 64 bits two [`pattern_hash`]es differ.
pub fn hash_distance(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

/// How much detail each part of a picture holds, as a `cols` × `rows` grid of the local edge
/// response (row by row): shows which part is in focus.
pub fn focus_grid(p: &Photo, cols: usize, rows: usize) -> Vec<f32> {
    let (w, h) = (p.width, p.height);
    let (cols, rows) = (cols.clamp(1, 16), rows.clamp(1, 16));
    let l = p.lightness();
    par::map(cols * rows, true, |c| {
        let (gx, gy) = (c % cols, c / cols);
        let (x0, x1) = ((gx * w / cols).max(1), ((gx + 1) * w / cols).min(w.saturating_sub(1)));
        let (y0, y1) = ((gy * h / rows).max(1), ((gy + 1) * h / rows).min(h.saturating_sub(1)));
        let mut v = Vec::new();
        for y in y0..y1 {
            for x in x0..x1 {
                let i = y * w + x;
                v.push((4.0 * l[i] - l[i - 1] - l[i + 1] - l[i - w] - l[i + w]).abs());
            }
        }
        quantile(&sorted(v), 0.95)
    })
}

/// How far apart two hues are, in degrees (0..180), as [`Change::hue`] and the palette use hue.
pub fn hue_distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    let d = (hue(a[1], a[2]) - hue(b[1], b[2])).abs();
    d.min(360.0 - d)
}

/// Aspect ratios people ask for by name, as width over height.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Aspect(pub f32);

impl Aspect {
    /// `"4:5"`, `"16:9"`, `"1.5"` or `"square"`.
    pub fn parse(text: &str) -> Option<Self> {
        let t = text.trim();
        if t.eq_ignore_ascii_case("square") {
            return Some(Self(1.0));
        }
        let v = match t.split_once([':', '/', 'x']) {
            Some((a, b)) => a.trim().parse::<f32>().ok()? / b.trim().parse::<f32>().ok()?,
            None => t.parse::<f32>().ok()?,
        };
        (v.is_finite() && (0.05..=20.0).contains(&v)).then_some(Self(v))
    }
}

#[cfg(test)]
mod tests;
