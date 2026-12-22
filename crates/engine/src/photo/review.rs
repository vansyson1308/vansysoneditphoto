//! Reviewing an edit: what changed, what happened to the things that were to be protected, which
//! operations carry their weight, and where a closer look is due.
//!
//! A finding is a reason to look, with its evidence and place. It is never a score, and there is
//! no total. What the brief calls deliberate is reported as accepted. The judgement itself, a
//! verdict, comes from whoever looked, and is refused when nobody did.

use magicpic_algo::photo::{self as measure, Change, Photo, round};
use magicpic_algo::seeing::Frame;
use magicpic_doc::{Document, LayerId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::look::{self, Shot, unmeasurable};
use super::plan::{live_layers, ours, state_word, without};
use super::record::{self, Accept, Brief, Element, Outcome, Protect, Realism, Record, Role, here, need};
use super::{bad, clip_text, known, mask, opt, spec};
use crate::commands::CommandSpec;
use crate::{EngineError, Result, Session};

/// Most looks remembered.
const MAX_LOOKS: usize = 200;
/// Size operations are weighed at.
const WEIGH_SIDE: u32 = 512;

// --- looks ---------------------------------------------------------------------------------

/// A picture that was delivered to the caller.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Look {
    pub picture: String,
    pub what: String,
    /// `None` for the whole frame.
    pub region: Option<Frame>,
}

pub(crate) fn note_look(s: &mut Session, picture: &str, what: &str, region: Option<Frame>) {
    let looks = &mut s.photo.looks;
    looks.push(Look { picture: picture.into(), what: what.into(), region });
    let extra = looks.len().saturating_sub(MAX_LOOKS);
    looks.drain(..extra);
}

/// Whether a picture of the state `picture` was delivered. That it was *looked at* is for the
/// caller to say truthfully; that it was not can be told here.
pub(crate) fn looked(s: &Session, picture: &str) -> bool {
    s.photo.looks.iter().any(|l| l.picture == picture)
}

/// Whether some look at `picture` came closer to `b` (left, top, right, bottom) than the whole
/// frame shows it.
fn looked_close(s: &Session, picture: &str, b: [f64; 4]) -> bool {
    s.photo.looks.iter().filter(|l| l.picture == picture).any(|l| {
        l.region.is_some_and(|f| {
            let (x0, y0) = (f64::from(f.x), f64::from(f.y));
            let (x1, y1) = (x0 + f64::from(f.width), y0 + f64::from(f.height));
            let cover = (x1.min(b[2]) - x0.max(b[0])).max(0.0) * (y1.min(b[3]) - y0.max(b[1])).max(0.0);
            let size = ((b[2] - b[0]) * (b[3] - b[1])).max(1.0);
            // Half of it, or a full-size window well inside a large one.
            cover >= size * 0.5
                || (cover > 0.0 && f64::from(f.width) * f64::from(f.height) <= 1600.0 * 1600.0 && cover >= f64::from(f.width) * f64::from(f.height) * 0.5)
        })
    })
}

// --- comparing -----------------------------------------------------------------------------

pub(crate) fn change_of(a: &Shot, b: &Shot, weight: Option<&[f32]>) -> Result<Change> {
    measure::change(&a.photo()?, &b.photo()?, weight).map_err(unmeasurable)
}

pub(crate) fn change_json(c: &Change) -> Value {
    let pc = |v: f32| round(v * 100.0, 2);
    let mut v = json!({
        "meanDeltaE": round(c.mean_delta_e, 2), "p95DeltaE": round(c.p95_delta_e, 1), "maxDeltaE": round(c.max_delta_e, 1), "changedPercent": pc(c.changed),
        "lightness": round(c.lightness, 1), "greenToMagenta": round(c.a, 1), "blueToYellow": round(c.b, 1),
        "chromaRatio": round(c.chroma, 2), "hueTurnDegrees": round(c.hue, 1), "contrastRatio": round(c.contrast, 2), "localContrastRatio": round(c.local_contrast, 2),
        "textureRatio": round(c.texture, 2), "newPureWhitePercent": pc(c.new_white), "newPureBlackPercent": pc(c.new_black), "halo": round(c.halo, 1),
        "hardEdgePercent": pc(c.hard_edge),
    });
    // What did not change is not worth reading.
    if let Some(o) = v.as_object_mut() {
        o.retain(|k, v| {
            let still = if k.ends_with("Ratio") { 1.0 } else { 0.0 };
            matches!(k.as_str(), "meanDeltaE" | "p95DeltaE" | "changedPercent" | "lightness") || v.as_f64() != Some(still)
        });
    }
    v
}

/// A reason to look.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Finding {
    /// What kind it is, the same word every time.
    pub id: &'static str,
    /// "check" (look at it), "conflict" (against what was asked for or protected), "accepted"
    /// (the brief wants it so).
    pub weight: &'static str,
    pub what: String,
    pub evidence: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub element: Option<String>,
    /// x, y, width, height in document pixels.
    #[serde(rename = "where", skip_serializing_if = "Option::is_none")]
    pub place: Option<[f64; 4]>,
    pub consider: String,
}

struct Findings<'a> {
    brief: &'a Brief,
    list: Vec<Finding>,
}

impl Findings<'_> {
    fn add(&mut self, id: &'static str, accept: &[Accept], what: impl Into<String>, evidence: impl Into<String>, consider: impl Into<String>) -> &mut Finding {
        let weight = if accept.iter().any(|a| self.brief.accepts(*a)) { "accepted" } else { "check" };
        self.push(Finding { id, weight, what: what.into(), evidence: evidence.into(), element: None, place: None, consider: consider.into() })
    }
    fn push(&mut self, f: Finding) -> &mut Finding {
        self.list.push(f);
        let last = self.list.len() - 1;
        &mut self.list[last]
    }
}

// The limits in the functions below are of two kinds. Differences in L*, a*b* and ΔE (CIE 1976) are
// published units: about 1 is just visible side by side. How much is too much, and every limit on
// a ratio (texture, contrast, chroma, share of the frame), was judged here: fourteen kinds of edit,
// from a mild lift to a crude one, applied to six photographs and compared by eye. They decide
// what is worth a look, not what is right.

/// Fine texture kept, against what a change of tone alone explains: a curve that is flat in the
/// highlights takes texture and local contrast down together, a blur takes only the texture.
fn kept_texture(c: &Change) -> f32 {
    c.texture / c.local_contrast.clamp(0.4, 1.0)
}

/// Things about the whole frame.
fn frame_findings(f: &mut Findings, c: &Change, before: &Photo, after: &Photo, size: [f64; 2], masked: bool) -> Result<()> {
    let pc = |v: f32| round(v * 100.0, 2);
    if c.mean_delta_e < 0.4 && c.p95_delta_e < 1.5 {
        f.add(
            "barely-visible",
            &[],
            "The edit can hardly be seen.",
            format!("mean ΔE {}, 95 % of the picture under {}", round(c.mean_delta_e, 2), round(c.p95_delta_e, 1)),
            "Either that is right and the picture needed nothing (photo.finish with noEdit), or the plan does not do what it is for.",
        );
    }
    if c.new_white > 0.002 {
        f.add("new-white", &[Accept::Highlights], "Tones that held detail became pure white.", format!("{} % of the picture", pc(c.new_white)), "Look at the brightest places at full size. If detail that matters is gone, hold back the operation that lifts them, or keep it off them with a mask.");
    }
    if c.new_black > 0.01 {
        f.add(
            "new-black",
            &[Accept::Darkness, Accept::Silhouette],
            "Dark tones became pure black.",
            format!("{} % of the picture", pc(c.new_black)),
            "Right for a silhouette or a deliberate black; otherwise ease the curve at its foot.",
        );
    }
    if c.contrast < 0.88 && c.local_contrast > c.contrast + 0.12 {
        f.add(
            "flattened",
            &[Accept::LowContrast],
            "The big differences of light were evened out while small ones were raised: the processed, “HDR” look.",
            format!("overall contrast x{}, local contrast x{}", round(c.contrast, 2), round(c.local_contrast, 2)),
            "Let the light keep its direction: open less of the shadows, or only the place that needs it.",
        );
    } else if c.contrast < 0.72 {
        f.add(
            "less-contrast",
            &[Accept::LowContrast],
            "The picture lost much of its contrast.",
            format!("x{}", round(c.contrast, 2)),
            "Ask whether the softness is wanted.",
        );
    }
    if c.contrast > 1.4 {
        f.add(
            "more-contrast",
            &[Accept::HighContrast],
            "Contrast rose strongly.",
            format!("x{}", round(c.contrast, 2)),
            "Look into the shadows and at skin: both suffer first.",
        );
    }
    let vivid = |p: &Photo| measure::color_stats(p).map_err(unmeasurable);
    let (v0, v1) = (vivid(before)?, vivid(after)?);
    if c.chroma > 1.3 && v1.mean_chroma > 12.0 || v1.vivid > v0.vivid + 0.08 {
        f.add(
            "more-saturated",
            &[],
            "Colours are clearly stronger.",
            format!("mean chroma x{}, strongly coloured share {} % → {} %", round(c.chroma, 2), pc(v0.vivid), pc(v1.vivid)),
            "Look at skin, sky and foliage. If only one colour should speak, quieten the others instead.",
        );
    }
    // Without a mask, only sharpening, clarity and the like can leave a border on calm ground.
    let glow = !masked && c.hard_edge > 0.01 && c.texture >= 0.7;
    if c.halo > 3.0 || glow {
        f.add(
            "halo",
            &[],
            "Light or dark borders along strong edges.",
            format!("about {} L* at strong edges; {} % of the picture is calm ground with a border on it", round(c.halo, 1), pc(c.hard_edge)),
            "Look along the skyline and outlines at full size; lower the radius or strength of sharpening, clarity or shadow recovery.",
        );
    }
    if masked && c.hard_edge > 0.001 {
        let side = size[0].max(size[1]) * 0.2;
        let at = [f64::from(c.hard_edge_at[0]) * size[0], f64::from(c.hard_edge_at[1]) * size[1]];
        f.add("mask-edge", &[], "The edge of an adjustment shows where the picture itself is calm.", format!("{} % of the picture", pc(c.hard_edge)), "Look there, then at the mask (photo.view {\"show\":\"mask\"}). Follow the subject's outline (a narrower shape, \"light\" or \"color\" inside \"all\", then \"refine\"), or feather it wide enough to disappear.").place =
            Some([(at[0] - side / 2.0).max(0.0), (at[1] - side / 2.0).max(0.0), side, side].map(f64::round));
    }
    if c.texture < 0.7 && kept_texture(c) < 0.8 {
        f.add(
            "less-texture",
            &[Accept::Blur],
            "Fine texture was smoothed away.",
            format!("x{}", round(c.texture, 2)),
            "Look at skin, hair and cloth at full size.",
        );
    } else if c.texture > 1.7 {
        f.add(
            "more-texture",
            &[Accept::Grain, Accept::Texture],
            "Fine texture is much stronger: sharpening, or noise brought up with the shadows.",
            format!("x{}", round(c.texture, 2)),
            "Look at smooth areas (sky, skin, walls) at full size.",
        );
    }
    let far = match f.brief.realism {
        Realism::Documentary => Some(5.0),
        Realism::Natural => Some(11.0),
        _ => None,
    };
    // Without its colours a picture is far from the original in every number but not in kind.
    let far_by = if v1.mean_chroma < 2.0 && v0.mean_chroma > 5.0 { c.lightness.abs() } else { c.mean_delta_e };
    if let Some(far) = far
        && far_by > far
    {
        f.add(
            "far-from-original",
            &[],
            "The picture moved a long way for the realism that was asked for.",
            format!("mean ΔE {}", round(c.mean_delta_e, 1)),
            "Compare side by side. photo.revise {\"overall\":0.7} takes everything down together.",
        );
    }
    Ok(())
}

/// A photo of the bounding box of `weight`, for measuring how light falls across it.
fn cut<'a>(shot: &Shot, weight: &[f32], rgb: &'a mut Vec<[f32; 4]>, lab: &'a mut Vec<[f32; 4]>) -> Option<Photo<'a>> {
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
    for (i, _) in weight.iter().enumerate().filter(|(_, v)| **v >= 0.5) {
        let (x, y) = (i % shot.w, i / shot.w);
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
    }
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    for y in y0..y1 {
        rgb.extend_from_slice(shot.rgb.get(y * shot.w + x0..y * shot.w + x1)?);
        lab.extend_from_slice(shot.lab.get(y * shot.w + x0..y * shot.w + x1)?);
    }
    Photo::new(x1 - x0, y1 - y0, rgb, lab).ok()
}

/// Brightness change across an element, before and after, along the direction it had before.
fn light_across(before: &Shot, after: &Shot, weight: &[f32]) -> Option<(f32, f32)> {
    let (mut a, mut b, mut c, mut d) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let l0 = measure::light(&cut(before, weight, &mut a, &mut b)?).ok()?;
    let l1 = measure::light(&cut(after, weight, &mut c, &mut d)?).ok()?;
    if l0.fall < 8.0 || l0.fit < 0.15 {
        return None;
    }
    let turn = (l1.brighter_towards - l0.brighter_towards).to_radians().cos();
    Some((l0.fall, l1.fall * turn))
}

fn mean_lab(shot: &Shot, weight: &[f32], inside: bool) -> Option<[f32; 3]> {
    let mut s = [0.0f64; 4];
    for (p, w) in shot.lab.iter().zip(weight) {
        if p[3] >= 0.5 && (*w >= 0.5) == inside {
            (0..3).for_each(|c| s[c] += f64::from(p[c]));
            s[3] += 1.0;
        }
    }
    (s[3] > 0.0).then(|| [0, 1, 2].map(|c| (s[c] / s[3]) as f32))
}

fn title(e: &Element) -> &str {
    if e.name.is_empty() { &e.id } else { &e.name }
}

/// What happened to one protected element.
fn element_findings(f: &mut Findings, e: &Element, before: &Shot, after: &Shot, weight: &[f32], place: Option<[f64; 4]>) -> Result<Option<Change>> {
    let Ok(c) = measure::change(&before.photo()?, &after.photo()?, Some(weight)) else { return Ok(None) };
    let (Some(m0), Some(m1)) = (mean_lab(before, weight, true), mean_lab(after, weight, true)) else { return Ok(None) };
    let name = title(e).to_string();
    let hit = |f: &mut Findings, id: &'static str, what: String, evidence: String, consider: &str| {
        f.push(Finding { id, weight: "conflict", what, evidence, element: Some(e.id.clone()), place, consider: consider.into() });
    };
    for p in &e.protect {
        match p {
            Protect::Light => {
                if let Some((was, is)) = light_across(before, after, weight)
                    && is < was * 0.78
                {
                    hit(
                        f,
                        "light-flattened",
                        format!("The light across “{name}” lost its direction."),
                        format!("fall-off {} → {} L*", round(was, 0), round(is, 0)),
                        "Take the shadow side back down, or keep the lift off it.",
                    );
                } else if let (Some(o0), Some(o1)) = (mean_lab(before, weight, false), mean_lab(after, weight, false)) {
                    let (d0, d1) = (m0[0] - o0[0], m1[0] - o1[0]);
                    if d0.abs() > 8.0 && d1 * d0.signum() < d0.abs() * 0.75 {
                        hit(
                            f,
                            "light-flattened",
                            format!("“{name}” stands out less in light than it did."),
                            format!("{} → {} L* against the rest", round(d0, 0), round(d1, 0)),
                            "Lift the rest less, or hold the element out of the change.",
                        );
                    }
                }
                if c.new_white > 0.02 {
                    hit(
                        f,
                        "light-burnt",
                        format!("Part of “{name}” became pure white."),
                        format!("{} % of it", round(c.new_white * 100.0, 1)),
                        "Hold back the highlights there.",
                    );
                }
            }
            Protect::Warmth => {
                if m1[2] - m0[2] < -3.0 {
                    hit(
                        f,
                        "warmth-lost",
                        format!("“{name}” is less warm than it was."),
                        format!("b* {} → {}", round(m0[2], 1), round(m1[2], 1)),
                        "The warmth was to be kept: leave the element out of the colour correction.",
                    );
                }
            }
            Protect::Color => {
                let shift = (m1[1] - m0[1]).hypot(m1[2] - m0[2]);
                if shift > 5.0 || c.hue.abs() > 6.0 {
                    hit(
                        f,
                        "color-changed",
                        format!("The colour of “{name}” changed."),
                        format!("a*b* moved by {}, hue by {}°", round(shift, 1), round(c.hue, 0)),
                        "Keep the element out of the operation that colours it.",
                    );
                }
            }
            Protect::Texture => {
                if c.texture > 1.6 || c.texture < 0.78 && kept_texture(&c) < 0.85 {
                    let how = if c.texture < 1.0 { "smoother" } else { "harsher" };
                    hit(
                        f,
                        "texture-changed",
                        format!("The surface of “{name}” is {how} than it was."),
                        format!("fine texture x{}", round(c.texture, 2)),
                        "Look at it at full size; lower the strength there.",
                    );
                }
            }
            Protect::Identity => {
                if c.texture < 0.75 && kept_texture(&c) < 0.85 {
                    hit(
                        f,
                        "identity-smoothed",
                        format!("“{name}” lost the texture that makes them themselves."),
                        format!("fine texture x{}", round(c.texture, 2)),
                        "Reduce the smoothing until skin reads as skin at full size.",
                    );
                }
                if m1[0] - m0[0] > 7.0 && m1[1] - m0[1] < -1.0 {
                    hit(
                        f,
                        "skin-lightened",
                        format!("The skin of “{name}” became lighter and paler."),
                        format!("L* {} → {}, a* {} → {}", round(m0[0], 0), round(m1[0], 0), round(m0[1], 1), round(m1[1], 1)),
                        "Lighter skin is not better skin. Bring light to the face without changing its colour, or less of it.",
                    );
                } else if c.hue.abs() > 7.0 {
                    hit(
                        f,
                        "skin-hue",
                        format!("The skin of “{name}” changed hue."),
                        format!("{}°", round(c.hue, 0)),
                        "Keep the face out of the colour operation.",
                    );
                }
            }
            Protect::Darkness => {
                if m1[0] - m0[0] > 4.0 {
                    hit(
                        f,
                        "darkness-opened",
                        format!("The darkness of “{name}” was opened up."),
                        format!("L* {} → {}", round(m0[0], 0), round(m1[0], 0)),
                        "It was dark on purpose: leave it out of the lift.",
                    );
                }
            }
            Protect::Highlights => {
                if c.new_white > 0.003 {
                    hit(
                        f,
                        "highlights-lost",
                        format!("Highlights of “{name}” became pure white."),
                        format!("{} % of it", round(c.new_white * 100.0, 1)),
                        "Hold back the operation that lifts them.",
                    );
                }
            }
            Protect::Content => {
                // Tone and colour keep small structure in place; retouching replaces it.
                if c.texture < 0.6 || c.max_delta_e > 45.0 && c.changed < 0.35 {
                    hit(
                        f,
                        "content-changed",
                        format!("Something in “{name}” may have been replaced or removed."),
                        format!("largest ΔE {} on {} % of it", round(c.max_delta_e, 0), round(c.changed * 100.0, 0)),
                        "Compare it at full size with the original.",
                    );
                }
            }
        }
    }
    Ok(Some(c))
}

/// An element's area on a shot of `doc`, or `None` when it can't be placed there.
fn element_weight(cmd: &str, s: &Session, doc: &Document, r: &Record, e: &Element, shot: &Shot) -> Option<Vec<f32>> {
    mask::element_on(cmd, s, doc, r, e, shot).ok().filter(|m| m.iter().any(|v| *v >= 0.5))
}

pub(crate) fn bounds_of(weight: &[f32], shot: &Shot, size: [f64; 2]) -> Option<[f64; 4]> {
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0usize, 0usize);
    for (i, _) in weight.iter().enumerate().filter(|(_, v)| **v >= 0.5) {
        let (x, y) = (i % shot.w, i / shot.w);
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
    }
    let (sx, sy) = (size[0] / shot.w as f64, size[1] / shot.h as f64);
    (x1 > x0).then(|| [x0 as f64 * sx, y0 as f64 * sy, (x1 - x0) as f64 * sx, (y1 - y0) as f64 * sy].map(f64::round))
}

/// Skin of faces the detector finds, when nobody marked them: the changes people mind most.
fn face_findings(f: &mut Findings, r: &Record, before: &Shot, after: &Shot, size: [f64; 2]) -> Result<()> {
    if r.elements.iter().any(|e| e.protect.contains(&Protect::Identity)) {
        return Ok(());
    }
    for (i, face) in look::faces_in_shot(before).iter().take(8).enumerate() {
        let [x, y, w, h] = face.rect;
        // The ellipse of a face within its box, without most of the hair.
        let weight: Vec<f32> = (0..before.w * before.h)
            .map(|k| {
                let (px, py) = ((k % before.w) as f32 + 0.5, (k / before.w) as f32 + 0.5);
                let d = ((px - x - w * 0.5) / (w * 0.38).max(0.5)).powi(2) + ((py - y - h * 0.58) / (h * 0.36).max(0.5)).powi(2);
                if d <= 1.0 { 1.0 } else { 0.0 }
            })
            .collect();
        let place = bounds_of(&weight, before, size);
        let e = Element {
            id: format!("face-{}", i + 1),
            role: Role::Unknown,
            name: format!("the face found at {}", place.map_or_else(|| "this place".to_string(), |p| format!("{}, {}", p[0], p[1]))),
            area: Vec::new(),
            protect: vec![Protect::Identity],
            meaning: String::new(),
            confidence: record::Certainty::Medium,
            picture: String::new(),
        };
        let from = f.list.len();
        element_findings(f, &e, before, after, &weight, place)?;
        for x in f.list.iter_mut().skip(from) {
            x.element = None;
            x.weight = "check";
        }
    }
    Ok(())
}

/// Every finding about `after` against `before`: same canvas. `made` is the document `after` shows.
fn compare(cmd: &str, s: &Session, r: &Record, doc: &Document, before: &Shot, after: &Shot, made: &Document) -> Result<(Vec<Finding>, Vec<Value>, Change)> {
    let size = [f64::from(doc.size.width), f64::from(doc.size.height)];
    let (p0, p1) = (before.photo()?, after.photo()?);
    let whole = measure::change(&p0, &p1, None).map_err(unmeasurable)?;
    let mut f = Findings { brief: &r.brief, list: Vec::new() };
    let masked = made.walk().iter().any(|(_, _, l)| l.visible && l.mask.as_ref().is_some_and(|m| m.enabled && m.surface.tile_count() > 0));
    frame_findings(&mut f, &whole, &p0, &p1, size, masked)?;
    let (a0, a1) = (measure::attention(&p0).map_err(unmeasurable)?, measure::attention(&p1).map_err(unmeasurable)?);
    let pull = |map: &[f32], w: &[f32]| {
        let all = map.iter().map(|v| f64::from(*v)).sum::<f64>() / map.len().max(1) as f64;
        let (sum, n) = map.iter().zip(w).filter(|(_, w)| **w >= 0.5).fold((0.0f64, 0u64), |(s, n), (v, _)| (s + f64::from(*v), n + 1));
        if n > 0 && all > 0.0 { (sum / n as f64 / all) as f32 } else { 0.0 }
    };
    let mut elements = Vec::new();
    for e in &r.elements {
        let Some(w) = element_weight(cmd, s, doc, r, e, before) else {
            elements.push(json!({"id": e.id, "note": "can't be placed on this canvas (cropped away, or its area is empty here)"}));
            continue;
        };
        let place = bounds_of(&w, before, size);
        let from = f.list.len();
        let c = element_findings(&mut f, e, before, after, &w, place)?;
        let (was, is) = (pull(&a0, &w), pull(&a1, &w));
        if e.role == Role::Distraction && whole.mean_delta_e > 0.4 && is > was * 1.08 {
            f.push(Finding {
                id: "distraction-louder",
                weight: "check",
                what: format!("“{}” stands out more than before.", title(e)),
                evidence: format!("local contrast against the picture's average: {} → {}", round(was, 1), round(is, 1)),
                element: Some(e.id.clone()),
                place,
                consider: "Quieten it locally, or let the subject be stronger.".into(),
            });
        }
        if e.role == Role::Subject && is < was * 0.85 {
            f.push(Finding {
                id: "subject-quieter",
                weight: "check",
                what: format!("“{}” stands out less than before.", title(e)),
                evidence: format!("local contrast against the picture's average: {} → {}", round(was, 1), round(is, 1)),
                element: Some(e.id.clone()),
                place,
                consider: "Check that the eye still goes there first.".into(),
            });
        }
        elements.push(json!({
            "id": e.id, "role": e.role, "protect": e.protect, "kept": !f.list.iter().skip(from).any(|x| x.weight == "conflict"),
            "standsOut": {"before": round(was, 2), "after": round(is, 2)},
            "change": c.as_ref().map(change_json), "box": place,
        }));
    }
    face_findings(&mut f, r, before, after, size)?;
    Ok((f.list, elements, whole))
}

/// Findings of a rehearsal, for `photo.plan` and `photo.explore`.
pub(crate) fn rehearsal_findings(cmd: &str, s: &Session, r: &Record, doc: &Document, before: &Shot, after: &Shot, made: &Document) -> Result<Vec<Finding>> {
    if before.w != after.w || before.h != after.h {
        return Ok(Vec::new());
    }
    Ok(compare(cmd, s, r, doc, before, after, made)?.0)
}

// --- verdicts ------------------------------------------------------------------------------

/// Whose eyes a verdict looks through.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Perspective {
    Photographer,
    ArtDirector,
    Retoucher,
    Colorist,
    OrdinaryViewer,
    TechnicalInspector,
}

const PERSPECTIVES: &[(Perspective, &str)] = &[
    (Perspective::Photographer, "Is this still the photograph that was taken: its moment, its light, its mood?"),
    (Perspective::ArtDirector, "Where does the eye go first, and is that what the picture is about? What still competes?"),
    (Perspective::Retoucher, "At full size: does skin read as skin, are there edges, smears or repeats, would the person recognise themselves?"),
    (Perspective::Colorist, "Do the colours belong together? Is skin believable? Was the colour of the light respected?"),
    (Perspective::OrdinaryViewer, "Without comparing: does it look like a good photograph, or like an edited one?"),
    (Perspective::TechnicalInspector, "Highlights, shadows, noise, halos and mask edges at full size: anything that would show in the final use?"),
];

/// What someone said after looking.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Verdict {
    pub by: Perspective,
    pub words: String,
    /// Whether they would leave it as it is.
    pub keep: bool,
    pub picture: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewVerdict {
    by: Perspective,
    words: String,
    keep: bool,
}

// --- photo.review --------------------------------------------------------------------------

const REVIEW: &str = "photo.review";

/// How much each operation does: the difference its absence makes.
fn weigh(cmd: &str, r: &Record, doc: &Document) -> Result<Vec<Value>> {
    let now = look::shot(cmd, doc, None, WEIGH_SIDE)?;
    let mut out = Vec::new();
    let order: Vec<LayerId> = doc.walk().into_iter().map(|(_, _, l)| l.id).collect();
    let copies: Vec<LayerId> = r
        .plans
        .iter()
        .flat_map(|p| p.applied.iter().filter(|a| p.operation(&a.operation).is_some_and(|o| o.kind == "filter")))
        .flat_map(|a| live_layers(doc, std::slice::from_ref(a)))
        .collect();
    for p in &r.plans {
        for a in p.applied.iter().filter(|a| !a.removed) {
            let ids = live_layers(doc, std::slice::from_ref(a));
            if ids.is_empty() {
                continue;
            }
            // A filter is a merged copy that covers what is below it. Weigh this work without the
            // copies above it, or everything under a filter would seem to do nothing.
            let over: Vec<LayerId> = order.iter().skip_while(|id| !ids.contains(id)).filter(|id| !ids.contains(id) && copies.contains(id)).copied().collect();
            let bare;
            let (doc, now) = if over.is_empty() {
                (doc, &now)
            } else {
                let d = without(doc, &over);
                bare = (look::shot(cmd, &d, None, WEIGH_SIDE)?, d);
                (&bare.1, &bare.0)
            };
            let less = look::shot(cmd, &without(doc, &ids), None, WEIGH_SIDE)?;
            let d: Vec<f32> = now.lab.iter().zip(&less.lab).map(|(a, b)| (a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2])).filter(|d| *d > 0.7).collect();
            let share = d.len() as f32 / now.lab.len().max(1) as f32;
            let mean = d.iter().sum::<f32>() / d.len().max(1) as f32;
            let slight = share < 0.001 || mean < 1.3;
            let purpose = p.operation(&a.operation).map(|o| o.purpose.as_str()).unwrap_or_default();
            out.push(json!({
                "plan": p.id, "operation": a.operation, "purpose": purpose, "changesPercent": round(share * 100.0, 1), "byDeltaE": round(mean, 1),
                "hardlyVisible": slight,
            }));
        }
    }
    Ok(out)
}

fn review(s: &mut Session, p: &Value) -> Result<Value> {
    known(REVIEW, p, &["verdicts", "against"])?;
    let mut r = need(s, REVIEW)?;
    let verdicts: Vec<NewVerdict> = opt(REVIEW, p, "verdicts")?.unwrap_or_default();
    let picture = look::fingerprint(s)?;
    if !verdicts.is_empty() {
        if !r.brief.vision {
            return Err(bad(
                REVIEW,
                "the brief says nobody can look at images (vision: false); a verdict needs eyes. Report the measured findings, and ask the person to look",
            ));
        }
        if !looked(s, &picture) {
            return Err(bad(
                REVIEW,
                "no picture of the present state was delivered since it last changed, so nothing can be said about how it looks: photo.view first, then the verdict",
            ));
        }
        if verdicts.len() > PERSPECTIVES.len() || verdicts.iter().any(|v| v.words.trim().is_empty()) {
            return Err(bad(REVIEW, "`verdicts` takes one per perspective, each with words"));
        }
        for v in verdicts {
            r.verdicts.retain(|x| x.by != v.by || x.picture != picture);
            r.verdicts.push(Verdict { by: v.by, words: clip_text(&v.words, 1000), keep: v.keep, picture: picture.clone() });
        }
        let extra = r.verdicts.len().saturating_sub(60);
        r.verdicts.drain(..extra);
    }
    let st = s.active().ok_or(EngineError::NoDocument)?;
    let doc = st.doc.clone();
    let mine = ours(&doc, &r);
    let base = match p.get("against") {
        None | Some(Value::Null) => (!mine.is_empty()).then(|| without(&doc, &mine)),
        Some(v) => {
            let i = v.as_u64().and_then(|i| usize::try_from(i).ok()).ok_or_else(|| bad(REVIEW, "`against` must be a document index"))?;
            let d = s.documents().get(i).ok_or_else(|| bad(REVIEW, format!("no document at index {i} ({} open)", s.documents().len())))?;
            if d.doc.size != doc.size {
                return Err(bad(REVIEW, "`against` has another canvas size; photo.check compares a delivered copy"));
            }
            Some((*d.doc).clone())
        }
    };
    let now = look::shot(REVIEW, &doc, None, look::MEASURE_SIDE)?;
    let mut out = serde_json::Map::new();
    match &base {
        None => {
            out.insert("compared".into(), Value::Null);
            out.insert("note".into(), json!("No plan is applied, so there is nothing to compare with. Leaving a good picture alone is a result: photo.finish {\"outcome\":\"noEdit\",\"summary\":\"why\"}."));
            out.insert("findings".into(), json!([]));
        }
        Some(base) => {
            let was = look::shot(REVIEW, base, None, look::MEASURE_SIDE)?;
            let (findings, elements, whole) = compare(REVIEW, s, &r, &doc, &was, &now, &doc)?;
            let work = weigh(REVIEW, &r, &doc)?;
            let idle: Vec<String> = work.iter().filter(|w| w["hardlyVisible"] == true).filter_map(|w| w["operation"].as_str().map(str::to_string)).collect();
            out.insert("compared".into(), change_json(&whole));
            out.insert("findings".into(), json!(findings));
            out.insert("elements".into(), json!(elements));
            out.insert("operations".into(), json!(work));
            out.insert("couldGo".into(), json!(idle));
            out.insert("tryWithout".into(), json!("For each operation: would anyone miss it? photo.revise with a lower strength, or remove, answers that."));
        }
    }
    // Which looks are still owed: the whole, and every protected or repaired place close up.
    let size = [f64::from(doc.size.width), f64::from(doc.size.height)];
    let mut close = Vec::new();
    for e in r.elements.iter().filter(|e| !e.protect.is_empty()) {
        if let Some(b) = element_weight(REVIEW, s, &doc, &r, e, &now).and_then(|w| bounds_of(&w, &now, size))
            && !looked_close(s, &picture, [b[0], b[1], b[0] + b[2], b[1] + b[3]])
        {
            close.push(json!({"element": e.id, "region": {"x": b[0], "y": b[1], "width": b[2].min(size[0] - b[0]), "height": b[3].min(size[1] - b[1])}}));
        }
    }
    let whole = s.photo.looks.iter().any(|l| l.picture == picture && l.region.is_none());
    out.insert("notYetLookedAt".into(), json!({"whole": !whole, "closeUp": close}));
    out.insert("ask".into(), json!(PERSPECTIVES.iter().map(|(p, q)| json!({"by": p, "question": q})).collect::<Vec<_>>()));
    out.insert("verdicts".into(), json!(r.verdicts.iter().filter(|v| v.picture == picture).collect::<Vec<_>>()));
    record::save(s, r)?;
    let st = s.active().ok_or(EngineError::NoDocument)?;
    out.insert("document".into(), here(st));
    Ok(Value::Object(out))
}

// --- photo.check ---------------------------------------------------------------------------

const CHECK: &str = "photo.check";

/// Compare a delivered copy, opened again, with the document it was made from.
fn check(s: &mut Session, p: &Value) -> Result<Value> {
    known(CHECK, p, &["master", "copy", "expect"])?;
    let index = |key: &str| -> Result<Option<usize>> {
        match p.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(v) => v
                .as_u64()
                .and_then(|i| usize::try_from(i).ok())
                .filter(|i| *i < s.documents().len())
                .map(Some)
                .ok_or_else(|| bad(CHECK, format!("`{key}` must be the index of an open document ({} open)", s.documents().len()))),
        }
    };
    let master = index("master")?
        .ok_or_else(|| bad(CHECK, "`master` is the index of the document the copy was made from; open the exported file first, and it is `copy`"))?;
    let copy = match index("copy")? {
        Some(i) => i,
        None => s.active_index().ok_or(EngineError::NoDocument)?,
    };
    if master == copy {
        return Err(bad(CHECK, "`master` and `copy` are the same document: open the exported file, then compare"));
    }
    #[derive(Deserialize, Default)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Expect {
        width: Option<u32>,
        height: Option<u32>,
        profile: Option<String>,
        /// Mean ΔE a lossy copy may differ by.
        delta_e: Option<f32>,
        #[serde(default)]
        no_location: bool,
        #[serde(default)]
        no_metadata: bool,
    }
    let want: Expect = opt(CHECK, p, "expect")?.unwrap_or_default();
    let of = |i: usize| s.documents().get(i).ok_or(EngineError::NoDocument);
    let (a, b) = (of(master)?, of(copy)?);
    let (da, db) = (&*a.doc, &*b.doc);
    let mut problems: Vec<String> = Vec::new();
    let (w, h) = (want.width.unwrap_or(da.size.width), want.height.unwrap_or(da.size.height));
    let resized = (db.size.width, db.size.height) != (da.size.width, da.size.height);
    if want.width.is_some_and(|x| x != db.size.width)
        || want.height.is_some_and(|x| x != db.size.height)
        || (want.width.is_none() && want.height.is_none() && resized)
    {
        problems.push(format!("the copy is {} x {}, not {w} x {h}", db.size.width, db.size.height));
    }
    let shape = |d: &Document| f64::from(d.size.width) / f64::from(d.size.height.max(1));
    // A resized copy may be off by the pixel its short side was rounded to.
    let slack = 1.5 / f64::from(db.size.width.min(db.size.height).max(1));
    let same_shape = (shape(da) / shape(db) - 1.0).abs() <= slack;
    let mut change = Value::Null;
    if same_shape {
        let long = db.size.width.max(db.size.height).min(da.size.width.max(da.size.height));
        // The copy has no transparency where the format holds none: compare on white paper.
        let at = |side: u32| -> Result<Change> {
            let (x, y) = fit(look::shot(CHECK, da, None, side)?, look::shot(CHECK, db, None, side)?);
            change_of(&on_white(x), &on_white(y), None)
        };
        // Compression changes single pixels, a wrong profile changes areas. Reduced to a quarter,
        // the first averages out and the second stays.
        let side = (long / 4).clamp(64, look::MEASURE_SIDE).min(long);
        let c = at(side)?;
        let fine = at(long.min(look::MEASURE_SIDE))?;
        let limit = want.delta_e.unwrap_or(2.0);
        if c.mean_delta_e.is_nan() || c.mean_delta_e > limit {
            problems.push(format!(
                "the copy differs from the master by a mean ΔE of {}, more than {limit}: look for a profile that was not embedded or not converted",
                round(c.mean_delta_e, 2)
            ));
        }
        if fine.mean_delta_e > 6.0 && fine.mean_delta_e > 2.0 * c.mean_delta_e {
            problems.push(format!(
                "the copy is strongly compressed (single pixels differ by a mean ΔE of {}): look at smooth areas and fine edges, or raise `quality`",
                round(fine.mean_delta_e, 1)
            ));
        }
        change = json!({"meanDeltaE": round(c.mean_delta_e, 2), "p95DeltaE": round(c.p95_delta_e, 2), "maxDeltaE": round(c.max_delta_e, 1), "allowedMean": limit, "comparedAtSide": side, "singlePixelsMeanDeltaE": round(fine.mean_delta_e, 2)});
    } else {
        problems.push("the copy has another shape than the master, so the pictures were not compared".into());
    }
    let profile = |d: &Document| crate::color_cmds::document_profile(d).description.clone();
    if let Some(x) = &want.profile
        && !profile(db).to_lowercase().contains(&x.to_lowercase())
    {
        problems.push(format!("the copy's profile is “{}”, not “{x}”", profile(db)));
    }
    let private = |d: &Document| crate::photo::private::private_data(d);
    let (location, metadata) = private(db);
    if want.no_location && location {
        problems.push("the copy still says where it was taken (GPS data)".into());
    }
    if want.no_metadata && metadata {
        problems.push("the copy still carries camera data".into());
    }
    let side = |d: &Document| {
        let (gps, any) = private(d);
        json!({"name": d.name, "width": d.size.width, "height": d.size.height, "mode": format!("{:?}", d.mode), "depth": format!("{:?}", d.depth), "profile": profile(d), "layers": d.walk().len(), "hasLocation": gps, "hasCameraData": any})
    };
    Ok(json!({"ok": problems.is_empty(), "problems": problems, "picture": change, "master": side(da), "copy": side(db)}))
}

/// Two shots of the same picture whose sides may differ by a pixel, cut to the same size.
fn fit(a: Shot, b: Shot) -> (Shot, Shot) {
    let (w, h) = (a.w.min(b.w), a.h.min(b.h));
    let cut = |s: Shot| {
        if (s.w, s.h) == (w, h) {
            return s;
        }
        let rows = |v: &[[f32; 4]]| v.chunks(s.w.max(1)).take(h).flat_map(|r| r.iter().take(w).copied()).collect::<Vec<_>>();
        Shot { w, h, rgb: rows(&s.rgb), lab: rows(&s.lab) }
    };
    (cut(a), cut(b))
}

fn on_white(mut s: Shot) -> Shot {
    for (p, l) in s.rgb.iter_mut().zip(s.lab.iter_mut()) {
        let a = p[3].clamp(0.0, 1.0);
        if a < 1.0 {
            *p = [p[0] * a + 1.0 - a, p[1] * a + 1.0 - a, p[2] * a + 1.0 - a, 1.0];
            *l = [l[0] * a + 100.0 * (1.0 - a), l[1] * a, l[2] * a, 1.0];
        }
    }
    s
}

// --- photo.finish --------------------------------------------------------------------------

const FINISH: &str = "photo.finish";

fn finish(s: &mut Session, p: &Value) -> Result<Value> {
    known(FINISH, p, &["outcome", "summary"])?;
    let mut r = need(s, FINISH)?;
    let result: String = opt(FINISH, p, "outcome")?.ok_or_else(|| bad(FINISH, "`outcome` is \"delivered\", \"noEdit\" or \"stopped\""))?;
    let summary: String = opt(FINISH, p, "summary")?.unwrap_or_default();
    if summary.trim().is_empty() {
        return Err(bad(FINISH, "say in `summary`, in the person's language and in ordinary words, what was done and why (or why nothing was)"));
    }
    let picture = look::fingerprint(s)?;
    let st = s.active().ok_or(EngineError::NoDocument)?;
    let applied: Vec<&super::plan::Plan> = r.plans.iter().filter(|p| matches!(state_word(p, &st.doc), "applied" | "partly")).collect();
    let seen = looked(s, &picture);
    match result.as_str() {
        "delivered" => {
            if !seen && r.brief.vision {
                return Err(bad(
                    FINISH,
                    "nobody has looked at the picture since it last changed: photo.view {\"show\":\"compare\"} first. Without vision, say so with photo.begin {\"vision\":false}",
                ));
            }
            if applied.is_empty() && r.source == picture {
                return Err(bad(FINISH, "nothing was changed: the outcome is \"noEdit\""));
            }
        }
        "noEdit" => {
            if !applied.is_empty() {
                return Err(bad(FINISH, "a plan is applied. edit.undo takes it back first, or the outcome is \"delivered\""));
            }
        }
        "stopped" => {}
        o => return Err(bad(FINISH, format!("`outcome` is \"delivered\", \"noEdit\" or \"stopped\", not `{o}`"))),
    }
    let changes: Vec<Value> = applied
        .iter()
        .flat_map(|p| p.applied.iter().filter(|a| !a.removed).filter_map(|a| p.operation(&a.operation)))
        .map(|o| json!({"operation": o.id, "why": o.purpose, "strength": round(o.opacity, 2)}))
        .collect();
    let taken_back: Vec<&str> = applied.iter().flat_map(|p| p.applied.iter().filter(|a| a.removed)).map(|a| a.operation.as_str()).collect();
    let summary = clip_text(&summary, 2000);
    r.outcome = Some(Outcome { result: result.clone(), summary: summary.clone(), seen, picture });
    let out = json!({
        "outcome": result, "language": r.brief.language, "summary": summary,
        "changes": changes, "takenBack": taken_back,
        "protected": r.elements.iter().filter(|e| !e.protect.is_empty()).map(|e| json!({"id": e.id, "name": title(e), "protect": e.protect})).collect::<Vec<_>>(),
        "seen": seen,
        "unseenNote": if seen { Value::Null } else { json!("Nobody looked at the final picture. Tell the person so, and ask them to.") },
        "next": if result == "noEdit" {
            json!(["Tell the person why the picture is good as it is, and what they could still ask for. There is nothing to save or export"])
        } else {
            json!([
                "Save the editable master as .pcraft or .psd under a new name; never over the original file",
                "Export the flat copy (JPEG in sRGB for screens and phones), open it again and compare: photo.check",
                "Tell the person what changed, what was kept and what they can ask for next",
            ])
        },
    });
    record::save(s, r)?;
    let mut out = out;
    let st = s.active().ok_or(EngineError::NoDocument)?;
    out["document"] = here(st);
    Ok(out)
}

pub(crate) fn specs() -> Vec<CommandSpec> {
    vec![
        spec(
            REVIEW,
            "Review Photographic Edit",
            r##"{"verdicts":[{"by":"photographer|artDirector|retoucher|colorist|ordinaryViewer|technicalInspector","words":str,"keep":bool}]? (your judgement after looking; refused when no picture of this state was delivered),"against":document index? (compare with that instead of the picture without the plans)} → {compared:{change},findings:[{id,weight:"check|conflict|accepted",what,evidence,where:[x,y,w,h],element,consider}],elements:[{id,kept,standsOut:{before,after},change}],operations:[{operation,changesPercent,byDeltaE,hardlyVisible}],couldGo:[operation],notYetLookedAt:{whole,closeUp:[{element,region}]},ask:[{by,question}],verdicts,document} (measured reasons to look, not a score; a finding can be wrong, and an empty list does not make a good picture; the picture is unchanged)"##,
            review,
        ),
        spec(
            CHECK,
            "Check Delivered Copy",
            r##"{"master":document index (what the copy was made from),"copy":document index?=the active document (the exported file, opened again),"expect":{"width":px?,"height":px?,"profile":str? (part of its name),"deltaE":number=2 (mean difference allowed),"noLocation":bool?,"noMetadata":bool?}?} → {ok,problems:[str],picture:{meanDeltaE,p95DeltaE,maxDeltaE},master,copy:{width,height,mode,depth,profile,layers,hasLocation,hasCameraData}} (compares through both colour profiles; a lossy copy is never exactly equal; changes nothing)"##,
            check,
        ),
        spec(
            FINISH,
            "Finish Photograph",
            r##"{"outcome":"delivered|noEdit|stopped","summary":str (ordinary words, in the person's language)} → {outcome,summary,changes:[{operation,why}],takenBack,protected,seen,next:[str],document} (closes the work: "delivered" is refused when nobody looked at the final state; "noEdit" is a valid result; the picture is unchanged)"##,
            finish,
        ),
    ]
}
