//! Edit plans: a list of named operations, each with a purpose, turned into ordinary commands on
//! ordinary editable layers.
//!
//! A plan is made for one picture (its fingerprint) and rehearsed on a copy before it is stored,
//! so one that cannot run is refused with the operation at fault. Applying runs every operation
//! as one all-or-nothing edit and one undo step, and only on the picture it was made for.
//! Revising changes the named operations and nothing else, and refuses to write over a layer a
//! person has changed by hand since.

use std::sync::Arc;

use magicpic_algo::{photo as measure, selection as sel};
use magicpic_doc::{Document, Layer, LayerContent, LayerId, LayerMask};
use serde::{Deserialize, Serialize};
use serde_json::{Map as Object, Value, json};

use super::look::{self, Shot};
use super::mask::{self, Ground};
use super::record::{self, Canvas, Map, Record, here, need};
use super::{bad, clip_text, known, opt, spec};
use crate::commands::CommandSpec;
use crate::seeing_cmds::Step;
use crate::transaction_cmds::{Checkpoint, stays_on_document};
use crate::{EngineError, Result, Session};

/// Most operations in a plan, and commands in one operation. A photograph that needs more is
/// better developed in rounds, with a look in between.
const MAX_OPERATIONS: usize = 24;
const MAX_STEPS: usize = 24;
const MAX_DIRECTIONS: usize = 6;
const MAX_PLANS: usize = 12;

/// The adjustments an operation can be, with every parameter each takes.
pub(crate) const ADJUSTMENTS: &[(&str, &[&str])] = &[
    ("exposure", &["exposure", "offset", "gamma"]),
    ("brightnessContrast", &["brightness", "contrast", "legacy"]),
    (
        "levels",
        &["inBlack", "gamma", "inWhite", "outBlack", "outWhite", "red", "green", "blue", "gray", "cyan", "magenta", "yellow", "black", "lightness", "a", "b"],
    ),
    ("curves", &["points", "red", "green", "blue", "gray", "cyan", "magenta", "yellow", "black", "lightness", "a", "b"]),
    ("vibrance", &["vibrance", "saturation"]),
    ("hueSaturation", &["hue", "saturation", "lightness", "colorize", "reds", "yellows", "greens", "cyans", "blues", "magentas"]),
    ("colorBalance", &["shadows", "midtones", "highlights", "preserveLuminosity"]),
    ("photoFilter", &["filter", "color", "density", "preserveLuminosity"]),
    (
        "selectiveColor",
        &["method", "colors", "cyan", "magenta", "yellow", "black", "reds", "yellows", "greens", "cyans", "blues", "magentas", "whites", "neutrals", "blacks"],
    ),
    ("channelMixer", &["red", "green", "blue", "gray", "monochrome"]),
    ("blackWhite", &["reds", "yellows", "greens", "cyans", "blues", "magentas", "tint", "tintColor"]),
    ("gradientMap", &["stops", "reverse", "dither"]),
    ("colorLookup", &["lut", "interpolation", "dither"]),
];

/// One change with one purpose, kept as its own layer or layers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Operation {
    /// Short name used to refer to it ("soften-highlight").
    pub id: String,
    /// The layer's name; the purpose when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Why it is there, in words the person would understand.
    pub purpose: String,
    /// An adjustment of [`ADJUSTMENTS`], "filter", "cleanup", "commands" or "crop".
    pub kind: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub params: Value,
    /// For "commands": engine commands that make layers of their own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<Step>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask: Option<Value>,
    #[serde(default = "one")]
    pub opacity: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blend: Option<String>,
    /// The recorded element it is for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// Layers of one group are kept together ("Skin and Texture").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// What should be visible afterwards.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect: Option<String>,
}

fn one() -> f32 {
    1.0
}

impl Operation {
    fn is_adjustment(&self) -> bool {
        ADJUSTMENTS.iter().any(|(k, _)| *k == self.kind)
    }
    fn layer_name(&self) -> String {
        clip_text(self.name.as_deref().filter(|n| !n.trim().is_empty()).unwrap_or(&self.purpose), 80)
    }
    fn on(&self, m: &Map) -> Operation {
        let mut op = self.clone();
        op.mask = self.mask.as_ref().map(|v| mask::mapped(v, m));
        op
    }
}

/// A way the photograph could go, tried out before choosing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Direction {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub intention: String,
    #[serde(default)]
    pub operations: Vec<Operation>,
}

/// A layer an operation made, and the state it was left in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MadeLayer {
    pub id: u64,
    pub name: String,
    /// Hash of its settings and mask, to notice changes made by hand.
    pub state: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Applied {
    pub operation: String,
    pub layers: Vec<MadeLayer>,
    /// Taken out by a revision; it can be restored.
    #[serde(default)]
    pub removed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub id: String,
    pub name: String,
    pub intention: String,
    /// The brief's version it answers.
    pub brief: u32,
    /// Fingerprint of the picture it was made for.
    pub picture: String,
    /// Masks are in source pixels; a crop frame is in pixels of the canvas it was planned on.
    pub operations: Vec<Operation>,
    #[serde(default)]
    pub applied: Vec<Applied>,
    /// The canvas the last apply or revise left.
    #[serde(default)]
    pub canvas: [u32; 2],
    /// What the plan was before each revision, so undo and redo find the state that fits.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub versions: Vec<Version>,
}

/// One applied state of a plan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    pub operations: Vec<Operation>,
    pub applied: Vec<Applied>,
    pub canvas: [u32; 2],
}

/// Most states of a plan that are kept.
const MAX_VERSIONS: usize = 12;

impl Plan {
    pub fn operation(&self, id: &str) -> Option<&Operation> {
        self.operations.iter().find(|o| o.id == id)
    }
}

impl Version {
    /// How many layers of `doc` this state accounts for; `None` when `doc` is another state.
    fn fits(&self, doc: &Document) -> Option<usize> {
        if self.canvas != [doc.size.width, doc.size.height] {
            return None;
        }
        let mut n = 0;
        for a in &self.applied {
            for m in &a.layers {
                match (a.removed, layer_of(doc, m)) {
                    (false, Some(l)) if state_of(l) == m.state => n += 1,
                    (true, None) => {}
                    _ => return None,
                }
            }
        }
        Some(n)
    }
}

impl Plan {
    fn now(&self) -> Version {
        Version { operations: self.operations.clone(), applied: self.applied.clone(), canvas: self.canvas }
    }

    /// Keep the present state among the versions.
    fn keep(&mut self) {
        let now = self.now();
        self.versions.retain(|v| *v != now);
        self.versions.push(now);
        let extra = self.versions.len().saturating_sub(MAX_VERSIONS);
        self.versions.drain(..extra);
    }
}

/// History steps change the layers but not the record: bring each plan back to the version of it
/// that is in the document. One changed by hand fits none and stays as recorded.
pub(crate) fn reconcile(r: &mut Record, doc: &Document) {
    for p in r.plans.iter_mut().filter(|p| !p.applied.is_empty()) {
        // The version that explains most layers, the newest among equals.
        let best = p.versions.iter().filter_map(|v| v.fits(doc).map(|n| (n, v))).max_by_key(|(n, _)| *n);
        if let Some((n, v)) = best
            && p.now().fits(doc).is_none_or(|now| now < n)
        {
            let v = v.clone();
            (p.operations, p.applied, p.canvas) = (v.operations, v.applied, v.canvas);
        }
    }
}

// --- layers of a plan ----------------------------------------------------------------------

/// The layer `m` stands for: by id, or by its name when only one layer has it (a copy of the
/// document gets new ids).
pub(crate) fn layer_of<'a>(doc: &'a Document, m: &MadeLayer) -> Option<&'a Layer> {
    if let Some(l) = doc.layer(LayerId(m.id)) {
        return Some(l);
    }
    let mut named = doc.walk().into_iter().map(|(_, _, l)| l).filter(|l| l.name == m.name);
    named.next().filter(|_| named.next().is_none())
}

/// Ids of the layers operation results still have in `doc`.
pub(crate) fn live_layers(doc: &Document, applied: &[Applied]) -> Vec<LayerId> {
    applied.iter().filter(|a| !a.removed).flat_map(|a| &a.layers).filter_map(|m| layer_of(doc, m)).map(|l| l.id).collect()
}

/// `doc` with `ids` hidden: the picture without a plan's work, on the same canvas.
pub(crate) fn without(doc: &Document, ids: &[LayerId]) -> Document {
    let mut d = doc.clone();
    for id in ids {
        if let Some(l) = d.layer_mut(*id) {
            l.visible = false;
        }
    }
    d
}

/// Every layer in `doc` made by any plan of `r`.
pub(crate) fn ours(doc: &Document, r: &Record) -> Vec<LayerId> {
    r.plans.iter().flat_map(|p| live_layers(doc, &p.applied)).collect()
}

/// A hash of everything about a layer an operation sets: settings, strength, blending and mask.
/// Not its visibility: switching it off to compare is not an edit.
fn state_of(l: &Layer) -> String {
    let mut h = blake3::Hasher::new();
    let content = match &l.content {
        LayerContent::Adjustment(a) => serde_json::to_string(a).unwrap_or_default(),
        LayerContent::Smart(o) => format!("smart{}{}", o.filters_enabled, serde_json::to_string(&o.smart_filters).unwrap_or_default()),
        c => c.kind_name().to_string(),
    };
    h.update(content.as_bytes());
    if let LayerContent::Raster(s) = &l.content {
        hash_surface(&mut h, s);
    }
    h.update(&l.opacity.to_le_bytes());
    h.update(&l.fill_opacity.to_le_bytes());
    h.update(format!("{:?}{}", l.blend, l.clipped).as_bytes());
    if let Some(m) = &l.mask {
        h.update(format!("{}{}{}", m.enabled, m.density, m.feather).as_bytes());
        hash_surface(&mut h, &m.surface);
    }
    h.finalize().to_hex().chars().take(16).collect()
}

/// Whether nothing about a layer changed. What lies in a group is compared layer by layer.
fn same_layer(a: &Layer, b: &Layer) -> bool {
    match (&a.content, &b.content) {
        (LayerContent::Group(_), LayerContent::Group(_)) => {
            let bare = |l: &Layer| {
                let mut l = l.clone();
                if let Some(c) = l.children_mut() {
                    c.clear();
                }
                l
            };
            bare(a) == bare(b)
        }
        _ => a == b,
    }
}

fn hash_surface(h: &mut blake3::Hasher, s: &magicpic_raster::Surface) {
    h.update(s.default_bytes());
    for (c, t) in s.tiles() {
        // A tile of nothing but the default is the same as none.
        if t.content_bounds(s.default_bytes()).is_none() {
            continue;
        }
        h.update(&c.tx.to_le_bytes());
        h.update(&c.ty.to_le_bytes());
        h.update(&t.bytes());
    }
}

/// Where a plan stands, read from the layers that are there.
pub(crate) fn state_word(p: &Plan, doc: &Document) -> &'static str {
    let expected: Vec<&MadeLayer> = p.applied.iter().filter(|a| !a.removed).flat_map(|a| &a.layers).collect();
    let there = expected.iter().filter(|m| layer_of(doc, m).is_some()).count();
    match (p.applied.is_empty(), there) {
        (true, _) => "planned",
        // Nothing but a crop: the canvas tells.
        (false, _) if expected.is_empty() && p.applied.iter().any(|a| !a.removed) && p.canvas != [doc.size.width, doc.size.height] => "gone",
        (false, n) if n == expected.len() => "applied",
        (false, 0) => "gone",
        _ => "partly",
    }
}

pub(crate) fn status_json(p: &Plan, doc: &Document, full: bool) -> Value {
    let ops: Vec<Value> = p
        .operations
        .iter()
        .map(|o| {
            let a = p.applied.iter().find(|a| a.operation == o.id);
            let layers: Vec<Value> = a
                .map(|a| a.layers.as_slice())
                .unwrap_or_default()
                .iter()
                .map(|m| match layer_of(doc, m) {
                    Some(l) => json!({"id": l.id.0, "name": l.name, "visible": l.visible, "opacity": measure::round(l.opacity, 2), "changedByHand": state_of(l) != m.state}),
                    None => json!({"id": m.id, "name": m.name, "missing": true}),
                })
                .collect();
            let mut v = json!({"id": o.id, "kind": o.kind, "purpose": o.purpose, "target": o.target, "removed": a.is_some_and(|a| a.removed), "layers": layers});
            if full && let Some(v) = v.as_object_mut() {
                v.insert("operation".into(), json!(o));
            }
            v
        })
        .collect();
    json!({"id": p.id, "name": p.name, "intention": p.intention, "state": state_word(p, doc), "answersBrief": p.brief, "operations": ops})
}

// --- validating ----------------------------------------------------------------------------

fn at(op: &Operation, msg: impl std::fmt::Display) -> String {
    format!("operation `{}`: {msg}", op.id)
}

/// What can be told without the picture. Masks here are in pixels of the present canvas.
fn check_operations(cmd: &str, ops: &[Operation], r: &Record) -> Result<()> {
    if ops.len() > MAX_OPERATIONS {
        return Err(bad(cmd, format!("a plan has at most {MAX_OPERATIONS} operations; develop in rounds and look in between")));
    }
    let mut painted = false;
    for (i, op) in ops.iter().enumerate() {
        record::check_id(cmd, &op.id)?;
        let fail = |m: String| Err(bad(cmd, at(op, m)));
        if ops.iter().take(i).any(|o| o.id == op.id) {
            return fail("used twice: every operation needs its own id".into());
        }
        if op.purpose.trim().is_empty() || op.purpose.chars().count() > 500 {
            return fail("needs a `purpose` of at most 500 characters: an edit nobody can give a reason for should not be made".into());
        }
        if !(op.opacity.is_finite() && (0.0..=1.0).contains(&op.opacity)) {
            return fail("`opacity` must be from 0 to 1".into());
        }
        if !(op.params.is_object() || op.params.is_null()) {
            return fail("`params` must be an object".into());
        }
        if let Some(b) = &op.blend
            && crate::commands::blend_from_str(b).is_none()
        {
            return fail(format!("unknown blend mode `{b}`"));
        }
        if let Some(m) = &op.mask {
            mask::check(cmd, m).map_err(|e| bad(cmd, at(op, e)))?;
        }
        if let Some(t) = &op.target
            && r.element(t).is_none()
        {
            return fail(format!("`target` names no recorded element (`{t}`); record it with photo.annotate"));
        }
        if op.kind != "commands" && !op.steps.is_empty() {
            return fail("`steps` belong to kind \"commands\"".into());
        }
        if let Some(m) = wrong_scale(&op.kind, &op.params) {
            return fail(m);
        }
        let keys = || op.params.as_object().into_iter().flat_map(|o| o.keys());
        match op.kind.as_str() {
            "crop" => {
                if i + 1 != ops.len() {
                    return fail("a crop comes last: everything before it is placed on the uncropped picture".into());
                }
                if op.mask.is_some() || op.blend.is_some() || op.opacity < 1.0 {
                    return fail("a crop has no mask, blend or opacity".into());
                }
                if let Some(k) = keys().find(|k| !["x", "y", "width", "height", "angle"].contains(&k.as_str())) {
                    return fail(format!("a crop takes x, y, width, height and angle, not `{k}`"));
                }
            }
            "cleanup" => {
                if painted {
                    return fail("cleanup comes before tone and colour, so later adjustments also apply to the repaired place".into());
                }
                if let Some(k) = keys().find(|k| !["points", "strokes", "size", "hardness", "closeLoops"].contains(&k.as_str())) {
                    return fail(format!("cleanup takes points or strokes, size, hardness and closeLoops, not `{k}`"));
                }
            }
            "filter" => {
                painted = true;
                let id = op.params.get("filter").and_then(Value::as_str).unwrap_or_default();
                if !id.starts_with("filter.") || crate::commands::find(id).is_none() || !stays_on_document(id) || id == "filter.convertForSmartFilters" {
                    return fail("`params.filter` must be the id of a filter command (\"filter.sharpen.unsharpMask\", \"filter.noise.reduceNoise\", …)".into());
                }
            }
            "commands" => {
                painted = true;
                if op.steps.is_empty() || op.steps.len() > MAX_STEPS {
                    return fail(format!("kind \"commands\" needs 1 to {MAX_STEPS} `steps`"));
                }
                if let Some(s) = op
                    .steps
                    .iter()
                    .find(|s| !stays_on_document(&s.id) || s.id.starts_with("photo.") || s.id == "image.crop" || crate::commands::find(&s.id).is_none())
                {
                    return fail(format!("`{}` can't be a step: steps are existing commands that edit this document only", s.id));
                }
                if let Some(s) = op.steps.iter().find(|s| !(s.params.is_object() || s.params.is_null())) {
                    return fail(format!("step `{}`: `params` must be an object", s.id));
                }
            }
            kind => {
                painted = true;
                let Some((_, takes)) = ADJUSTMENTS.iter().find(|(k, _)| *k == kind) else {
                    return fail(format!(
                        "unknown kind `{kind}`: use {}, filter, cleanup, commands or crop",
                        ADJUSTMENTS.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(", ")
                    ));
                };
                if let Some(k) = keys().find(|k| !takes.contains(&k.as_str())) {
                    return fail(format!("{kind} does not take `{k}`; it takes {}", takes.join(", ")));
                }
                if op.params.as_object().is_none_or(Object::is_empty) {
                    return fail(format!("{kind} without `params` changes nothing; it takes {}", takes.join(", ")));
                }
            }
        }
    }
    Ok(())
}

// --- running -------------------------------------------------------------------------------

/// A session that holds only a copy of `doc`, under the same policy as `s`: somewhere to try
/// things that nobody sees.
pub(crate) fn scratch(s: &Session, doc: &Document) -> Session {
    let mut t = Session::new();
    t.authorize = s.authorize;
    t.automation_gate = s.automation_gate;
    let mut d = doc.clone();
    d.selection = None;
    d.quick_mask = None;
    t.add_document(d, None);
    t
}

/// Run `f` as part of the history step `key`.
fn joined<R>(s: &mut Session, key: &str, f: impl FnOnce(&mut Document, &mut Option<LayerId>) -> Result<R>) -> Result<R> {
    s.coalesce_request = Some(key.to_string());
    let r = s.edit("Photographic Edit", f);
    s.coalesce_request = None;
    r
}

fn run_step(s: &mut Session, key: &str, id: &str, params: &Value) -> Result<Value> {
    let mut p = params.as_object().cloned().unwrap_or_default();
    p.insert("coalesce".into(), json!(key));
    s.execute(id, Value::Object(p))
}

/// Take layer `id` out of wherever it is.
fn take_layer(layers: &mut Vec<Layer>, id: LayerId) -> Option<Layer> {
    if let Some(i) = layers.iter().position(|l| l.id == id) {
        return Some(layers.remove(i));
    }
    layers.iter_mut().find_map(|l| l.children_mut().and_then(|c| take_layer(c, id)))
}

fn layer_ids(doc: &Document) -> Vec<LayerId> {
    doc.walk().into_iter().map(|(_, _, l)| l.id).collect()
}

fn doc_of(s: &Session) -> Result<Arc<Document>> {
    s.active().map(|d| d.doc.clone()).ok_or(EngineError::NoDocument)
}

/// The pixel layer a cleanup repairs: the topmost visible one that is not ours.
fn picture_layer(doc: &Document, ours: &[LayerId]) -> (Option<LayerId>, usize) {
    let layers: Vec<LayerId> = doc
        .walk()
        .into_iter()
        .filter(|(_, _, l)| l.visible && matches!(l.content, LayerContent::Raster(_)) && !ours.contains(&l.id))
        .map(|(_, _, l)| l.id)
        .collect();
    (layers.last().copied(), layers.len())
}

/// Where an operation's layers go.
enum Place {
    /// On top of the stack.
    Top,
    /// At a position a layer it replaces had.
    At(Vec<usize>),
}

/// Run one operation on the active document and return the layers it made. `base` is the picture
/// its mask reads, `m` the mask already worked out from it.
fn run_operation(s: &mut Session, cmd: &str, op: &Operation, m: Option<&[f32]>, ours: &[LayerId], key: &str, place: Place) -> Result<Vec<MadeLayer>> {
    let hidden = match &place {
        Place::At(p) => hide_above(s, key, p)?,
        Place::Top => Vec::new(),
    };
    let before = doc_of(s)?;
    let known_ids = layer_ids(&before);
    let fail = |e: EngineError| bad(cmd, at(op, e));
    match op.kind.as_str() {
        "crop" => {
            let mut p = op.params.as_object().cloned().unwrap_or_default();
            p.insert("deleteCroppedPixels".into(), json!(false));
            run_step(s, key, "image.crop", &Value::Object(p)).map_err(fail)?;
            return Ok(Vec::new());
        }
        "cleanup" => {
            let (source, count) = picture_layer(&before, ours);
            let source = source.ok_or_else(|| fail(EngineError::Other("there is no visible pixel layer to repair".into())))?;
            let mut p = op.params.as_object().cloned().unwrap_or_default();
            p.insert("layer".into(), json!(source.0));
            p.insert("newLayer".into(), json!(true));
            p.insert("sampleAllLayers".into(), json!(count > 1 && ours.is_empty()));
            p.insert("target".into(), json!("pixels"));
            run_step(s, key, "paint.remove", &Value::Object(p)).map_err(fail)?;
        }
        "filter" => {
            filtered_copy(s, key, op).map_err(fail)?;
        }
        "commands" => {
            for step in &op.steps {
                run_step(s, key, &step.id, &step.params).map_err(|e| fail(EngineError::Other(format!("step `{}`: {e}", step.id))))?;
            }
            // The picture's own layers must come out as they went in.
            let after = doc_of(s)?;
            if (after.size, after.mode, after.depth) != (before.size, before.mode, before.depth) || after.icc_profile != before.icc_profile {
                return Err(fail(EngineError::Other(
                    "it changed the canvas, the mode or the colour profile of the whole document. Its steps may only add layers".into(),
                )));
            }
            let order: Vec<LayerId> = layer_ids(&after).into_iter().filter(|id| known_ids.contains(id)).collect();
            if order.len() == known_ids.len() && order != known_ids {
                return Err(fail(EngineError::Other("it moved layers it did not make. Its steps may only add layers".into())));
            }
            for (_, _, l) in before.walk() {
                if !after.layer(l.id).is_some_and(|n| same_layer(l, n)) {
                    return Err(fail(EngineError::Other(format!(
                        "it changed the layer “{}”, which it did not make. Work on a new layer, so the original stays as it was",
                        l.name
                    ))));
                }
            }
        }
        kind => {
            run_step(s, key, &format!("layer.newAdjustmentLayer.{kind}"), &op.params).map_err(fail)?;
        }
    }
    let now = doc_of(s)?;
    let path_free = |id: &LayerId| {
        now.path_of(*id)
            .is_some_and(|p| !p.split_last().is_some_and(|(_, up)| (1..=up.len()).any(|n| now.layer_at(&up[..n]).is_some_and(|g| !known_ids.contains(&g.id)))))
    };
    // New layers, leaving out what lies inside a new group.
    let made: Vec<LayerId> = layer_ids(&now).into_iter().filter(|id| !known_ids.contains(id)).filter(path_free).collect();
    if made.is_empty() {
        return Err(fail(EngineError::Other("it made no layer of its own, so it could not be revised or removed later".into())));
    }
    let surface = m.map(|m| sel::mask_to_surface(m, now.bounds()));
    let blend = op.blend.as_deref().and_then(crate::commands::blend_from_str);
    let keep_place = op.kind == "cleanup" && matches!(place, Place::Top);
    let layers = joined(s, key, |doc, active| {
        let mut out = Vec::new();
        let mut index = match &place {
            Place::At(p) => Some(p.clone()),
            Place::Top => None,
        };
        for (i, id) in made.iter().enumerate() {
            let l = doc.layer_mut(*id).ok_or(EngineError::NoLayer(*id))?;
            l.name = if made.len() == 1 { op.layer_name() } else { format!("{} {}", op.layer_name(), i + 1) };
            l.opacity = if op.kind == "commands" { (l.opacity * op.opacity).clamp(0.0, 1.0) } else { op.opacity };
            if let Some(b) = blend {
                l.blend = b;
            }
            if let Some(surface) = &surface {
                l.mask = Some(LayerMask { surface: surface.clone(), ..LayerMask::hide_all() });
            }
            if !keep_place && let Some(l) = take_layer(&mut doc.layers, *id) {
                insert_at(doc, index.as_deref().unwrap_or_default(), l);
                if let Some(last) = index.as_mut().and_then(|p| p.last_mut()) {
                    *last += 1;
                }
            }
            *active = Some(*id);
            let l = doc.layer(*id).ok_or(EngineError::NoLayer(*id))?;
            out.push(MadeLayer { id: id.0, name: l.name.clone(), state: state_of(l) });
        }
        show_again(doc, &hidden);
        // Making a filter layer or a repair uses the selection; the plan does not leave one.
        doc.selection = None;
        Ok(out)
    })?;
    Ok(layers)
}

/// Hide what is drawn over the position `place`, so a merged copy made there holds only what lies
/// below it. Returns the layers that were visible.
fn hide_above(s: &mut Session, key: &str, place: &[usize]) -> Result<Vec<LayerId>> {
    joined(s, key, |doc, _| {
        let mut hidden = Vec::new();
        for depth in 0..place.len() {
            let Some((up, from)) = place.get(..depth).zip(place.get(depth).copied()) else { break };
            // The last step is the position itself; above it, the group the position is in.
            let from = if depth + 1 == place.len() { from } else { from + 1 };
            let list = if up.is_empty() { Some(&mut doc.layers) } else { doc.layer_at_mut(up).and_then(Layer::children_mut) };
            for l in list.into_iter().flatten().skip(from).filter(|l| l.visible) {
                l.visible = false;
                hidden.push(l.id);
            }
        }
        Ok(hidden)
    })
}

fn show_again(doc: &mut Document, hidden: &[LayerId]) {
    for id in hidden {
        if let Some(l) = doc.layer_mut(*id) {
            l.visible = true;
        }
    }
}

/// Make the layer of a filter operation: the visible picture merged, with the filter on it as a
/// smart filter. It is the active layer afterwards.
fn filtered_copy(s: &mut Session, key: &str, op: &Operation) -> Result<LayerId> {
    // Not `layer.stampVisible`: that fills an empty layer of the person's if one is active.
    let id = joined(s, key, |doc, active| {
        let l = crate::stamp_cmds::stamp_layer(doc, op.layer_name())?;
        let id = l.id;
        doc.layers.push(l);
        *active = Some(id);
        Ok(id)
    })?;
    crate::stamp_cmds::select_only(s, id);
    run_step(s, key, "filter.convertForSmartFilters", &json!({}))?;
    let name = op.params.get("filter").and_then(Value::as_str).unwrap_or_default().to_string();
    let mut p = op.params.as_object().cloned().unwrap_or_default();
    p.remove("filter");
    run_step(s, key, &name, &Value::Object(p))?;
    s.active().and_then(|d| d.active_layer).ok_or_else(|| EngineError::Other("the filter left no layer".into()))
}

/// What lies below a layer, bottom to top.
fn below(doc: &Document, id: LayerId) -> Vec<&Layer> {
    doc.walk().into_iter().map(|(_, _, l)| l).take_while(|l| l.id != id).collect()
}

/// Filter operations are merged copies of what lies below them, so a change further down does not
/// show through one: make those above a change again, with the mask, strength and place they have.
/// `was` is the document before the change, `None` when everything changed; `again` are operations
/// of plan `own` whose own settings changed. Returns the layers made again.
#[allow(clippy::too_many_arguments)]
fn renew_filters(
    s: &mut Session,
    key: &str,
    r: &mut Record,
    was: Option<&Document>,
    own: &str,
    again: &[String],
    overwrite: bool,
    warnings: &mut Vec<String>,
) -> Result<Vec<LayerId>> {
    let start = doc_of(s)?;
    let mut dirty = was.is_none();
    let mut made = Vec::new();
    for (_, _, l) in start.walk() {
        let found = r.plans.iter().enumerate().find_map(|(i, p)| {
            let a = p.applied.iter().position(|a| !a.removed && a.layers.iter().any(|m| m.id == l.id.0))?;
            Some((i, a, p.operation(&p.applied.get(a)?.operation)?.clone()))
        });
        let Some((i, a, op)) = found else { continue };
        let copies = op.kind == "filter" || (op.kind == "commands" && op.steps.iter().any(|x| x.id == "layer.stampVisible"));
        if !copies {
            continue;
        }
        let asked = r.plans.get(i).is_some_and(|p| p.id == own) && again.contains(&op.id);
        if !dirty
            && !asked
            && let Some(was) = was
        {
            // A layer this call made has nothing older below it.
            if was.layer(l.id).is_none() {
                continue;
            }
            let (then, now) = (below(was, l.id), below(&start, l.id));
            if then.len() == now.len() && then.iter().zip(&now).all(|(a, b)| a.id == b.id && same_layer(a, b)) {
                continue;
            }
        }
        dirty = true;
        let Some(m) = r.plans.get_mut(i).and_then(|p| p.applied.get_mut(a)).and_then(|a| a.layers.iter_mut().find(|m| m.id == l.id.0)) else { continue };
        if op.kind != "filter" || (state_of(l) != m.state && !overwrite) {
            let why = if op.kind == "filter" { "was changed by hand and stays as it is" } else { "is made of commands that merge layers" };
            warnings.push(at(&op, format!("its layer “{}” {why}, so it still shows the picture below it from before this change", l.name)));
            continue;
        }
        let Some(place) = doc_of(s)?.path_of(l.id) else { continue };
        joined(s, key, |doc, active| {
            take_layer(&mut doc.layers, l.id);
            *active = None;
            Ok(())
        })?;
        let hidden = hide_above(s, key, &place)?;
        let id = filtered_copy(s, key, &op).map_err(|e| EngineError::Other(at(&op, e)))?;
        m.state = joined(s, key, |doc, active| {
            show_again(doc, &hidden);
            let mut n = take_layer(&mut doc.layers, id).ok_or(EngineError::NoLayer(id))?;
            // The same layer with new pixels: whoever refers to it still finds it.
            (n.id, n.visible, n.opacity, n.fill_opacity, n.blend, n.clipped) = (l.id, l.visible, l.opacity, l.fill_opacity, l.blend, l.clipped);
            (n.name, n.mask) = (l.name.clone(), l.mask.clone());
            let state = state_of(&n);
            insert_at(doc, &place, n);
            doc.selection = None;
            *active = Some(l.id);
            Ok(state)
        })?;
        made.push(l.id);
    }
    Ok(made)
}

/// Put `l` at `place`, or on top when there is no such place any more.
fn insert_at(doc: &mut Document, place: &[usize], l: Layer) {
    let Some((last, up)) = place.split_last() else { return doc.layers.push(l) };
    let list = if up.is_empty() { Some(&mut doc.layers) } else { doc.layer_at_mut(up).and_then(Layer::children_mut) };
    match list {
        Some(list) => list.insert((*last).min(list.len()), l),
        None => doc.layers.push(l),
    }
}

/// What running operations gave.
pub(crate) struct Ran {
    pub applied: Vec<Applied>,
    /// Per operation: its mask described, and warnings.
    pub notes: Vec<Value>,
    pub warnings: Vec<String>,
    /// The document before the crop, if one was made: same canvas as before the plan.
    pub uncropped: Option<Arc<Document>>,
}

/// Run `ops` on the active document of `s`. Their masks are in pixels of its canvas and read from
/// `base` without the layers of earlier plans, as photo.mask and photo.revise read them, so a mask
/// that was looked at is the mask that is used. On an error the document is part-way: the caller restores it.
fn run_operations(s: &mut Session, cmd: &str, ops: &[Operation], base: &Document, base_shot: &Shot, r: &Record, key: &str) -> Result<Ran> {
    let mut ran = Ran { applied: Vec::new(), notes: Vec::new(), warnings: Vec::new(), uncropped: None };
    let mut mine = ours(base, r);
    let clean = (!mine.is_empty() && ops.iter().any(|o| o.mask.is_some())).then(|| without(base, &mine));
    let clean_shot = clean.as_ref().map(|d| look::shot(cmd, d, None, look::MEASURE_SIDE)).transpose()?;
    let (base, base_shot) = (clean.as_ref().unwrap_or(base), clean_shot.as_ref().unwrap_or(base_shot));
    let live = doc_of(s)?;
    // New adjustments would take the selection as their mask; ours come from the plan.
    let selection = live.selection.clone();
    if selection.is_some() {
        joined(s, key, |doc, _| {
            doc.selection = None;
            Ok(())
        })?;
    }
    for op in ops {
        let m = match &op.mask {
            None => None,
            Some(v) => {
                let g = Ground::new(cmd, s, base, &live, Some(r))?;
                let m = g.eval(cmd, &mask::parse(cmd, v)?, 0).map_err(|e| bad(cmd, at(op, e)))?;
                let (stats, warnings) = mask::describe(cmd, &g, &m, base_shot, op.target.as_deref())?;
                if stats["touchedPercent"].as_f64() == Some(0.0) && !m.iter().any(|v| *v > 0.02) {
                    return Err(bad(cmd, at(op, "its mask selects nothing in this picture")));
                }
                ran.warnings.extend(warnings.into_iter().map(|w| at(op, w)));
                ran.notes.push(json!({"operation": op.id, "mask": stats}));
                Some(m)
            }
        };
        if op.kind == "crop" {
            ran.uncropped = Some(doc_of(s)?);
        }
        let layers = run_operation(s, cmd, op, m.as_deref(), &mine, key, Place::Top)?;
        mine.extend(layers.iter().map(|l| LayerId(l.id)));
        if let Some(before) = &ran.uncropped {
            moved_with_canvas(&mut ran.applied, before, &*doc_of(s)?);
        }
        ran.applied.push(Applied { operation: op.id.clone(), layers, removed: false });
    }
    group_layers(s, ops, &ran.applied, key)?;
    if let Some(sel) = selection
        && ran.uncropped.is_none()
    {
        joined(s, key, |doc, _| {
            doc.selection = Some(sel);
            Ok(())
        })?;
    }
    Ok(ran)
}

/// Values given in 0..1 where the command counts to 100 or 255: a curve like that turns the
/// picture black, and a density of 0.3 does nothing.
fn wrong_scale(kind: &str, params: &Value) -> Option<String> {
    fn numbers(v: &Value, out: &mut Vec<f64>) {
        match v {
            Value::Number(n) => out.extend(n.as_f64()),
            Value::Array(a) => a.iter().for_each(|v| numbers(v, out)),
            Value::Object(o) => o.values().for_each(|v| numbers(v, out)),
            _ => {}
        }
    }
    let object = params.as_object()?;
    match kind {
        "curves" => object.iter().filter(|(k, _)| !matches!(k.as_str(), "smooth" | "eyedropper")).find_map(|(k, v)| {
            let mut n = Vec::new();
            numbers(v, &mut n);
            (n.len() >= 4 && n.iter().all(|v| v.abs() <= 1.0)).then(|| format!("the curve `{k}` is given in 0..1; its points are [in, out] in 0..255"))
        }),
        "brightnessContrast" | "vibrance" | "hueSaturation" | "colorBalance" | "blackWhite" | "photoFilter" | "channelMixer" | "selectiveColor" => {
            object.iter().find_map(|(k, v)| {
                let mut n = Vec::new();
                numbers(v, &mut n);
                n.iter().find(|v| **v != 0.0 && v.abs() < 1.0).map(|x| format!("`{k}` is {x}; it counts to 100, not to 1"))
            })
        }
        _ => None,
    }
}

/// A crop moves the mask of every layer. That is not a change made by hand: layers that were as
/// the plan left them in `before` still are in `after`.
fn moved_with_canvas(applied: &mut [Applied], before: &Document, after: &Document) {
    for m in applied.iter_mut().flat_map(|a| &mut a.layers) {
        if before.layer(LayerId(m.id)).is_some_and(|l| state_of(l) == m.state)
            && let Some(l) = after.layer(LayerId(m.id))
        {
            m.state = state_of(l);
        }
    }
}

/// The canvas changed from `before` to `after`: every plan follows, not only the one that cropped.
fn follow_canvas(r: &mut Record, before: &Document, after: &Document) {
    for p in r.plans.iter_mut().filter(|p| !p.applied.is_empty()) {
        let there = matches!(state_word(p, before), "applied" | "partly");
        moved_with_canvas(&mut p.applied, before, after);
        if there {
            p.canvas = [after.size.width, after.size.height];
        }
    }
}

/// Keep the present state of every plan that is in `doc`, so history finds its way back to it.
fn keep_all(r: &mut Record, doc: &Document) {
    for p in r.plans.iter_mut().filter(|p| !p.applied.is_empty()) {
        if p.now().fits(doc).is_some() {
            p.keep();
        }
    }
}

/// Remember the canvas `doc` is on now.
fn add_canvas(r: &mut Record, doc: &Document, to_source: Map) {
    let c = Canvas::of(doc, &ours(doc, r), to_source);
    r.canvases.retain(|k| !((k.width, k.height) == (c.width, c.height) && k.to_source.same(&c.to_source)));
    r.canvases.push(c);
    // The first is the picture as it came.
    while r.canvases.len() > MAX_CANVASES {
        r.canvases.remove(1);
    }
}

/// Most canvases that are remembered.
const MAX_CANVASES: usize = 24;

/// Put the layers of operations that share a `group` into one, when it holds at least two.
fn group_layers(s: &mut Session, ops: &[Operation], applied: &[Applied], key: &str) -> Result<()> {
    let mut names: Vec<&str> = Vec::new();
    for g in ops.iter().filter_map(|o| o.group.as_deref()).filter(|g| !g.trim().is_empty()) {
        if !names.contains(&g) {
            names.push(g);
        }
    }
    for name in names {
        let ids: Vec<LayerId> = ops
            .iter()
            .filter(|o| o.group.as_deref() == Some(name) && o.kind != "cleanup")
            .filter_map(|o| applied.iter().find(|a| a.operation == o.id))
            .flat_map(|a| a.layers.iter().map(|l| LayerId(l.id)))
            .collect();
        if ids.len() < 2 {
            continue;
        }
        joined(s, key, |doc, active| {
            // The group goes where its lowest member was; the others join it in order.
            let at = ids.iter().filter_map(|id| doc.layers.iter().position(|l| l.id == *id)).min();
            let Some(at) = at else { return Ok(()) };
            let children: Vec<Layer> = {
                let (inside, rest) = std::mem::take(&mut doc.layers).into_iter().partition(|l| ids.contains(&l.id));
                doc.layers = rest;
                inside
            };
            let mut g = Layer::group(clip_text(name, 80), children);
            g.blend = magicpic_doc::BlendMode::PassThrough;
            *active = Some(g.id);
            doc.layers.insert(at.min(doc.layers.len()), g);
            Ok(())
        })?;
    }
    Ok(())
}

/// The map from the canvas a crop leaves to the one it was made on (`w` × `h`), as `image.crop`
/// places it.
fn crop_map(params: &Value, w: u32, h: u32) -> Map {
    let n = |k: &str| params.get(k).and_then(Value::as_f64).unwrap_or(0.0);
    let (x, y, cw, ch, angle) = (n("x"), n("y"), n("width"), n("height"), n("angle"));
    if angle.rem_euclid(360.0).abs() < 1e-9 {
        return Map([1.0, 0.0, x.round(), 0.0, 1.0, y.round()]);
    }
    let (w, h) = (f64::from(w), f64::from(h));
    let (sn, cs) = (-angle).to_radians().sin_cos();
    let (cx, cy) = (x.round() + cw.round() / 2.0, y.round() + ch.round() / 2.0);
    // A turned frame keeps its size and its centre.
    let (hx, hy) = (cw.round() / 2.0, ch.round() / 2.0);
    let _ = (w, h);
    Map([cs, sn, cx - cs * hx - sn * hy, -sn, cs, cy + sn * hx - cs * hy])
}

// --- rehearsing ----------------------------------------------------------------------------

/// A rehearsal: what operations would do to a document, tried on a copy.
pub(crate) struct Rehearsal {
    /// Before the plan's crop, if it has one: the same canvas as the original.
    pub after: Arc<Document>,
    pub finished: Arc<Document>,
    pub ran: Ran,
}

/// Try `ops` (masks in pixels of `doc`'s canvas) on a copy of `doc`.
pub(crate) fn rehearse(s: &Session, cmd: &str, doc: &Document, ops: &[Operation], shot: &Shot, r: &Record) -> Result<Rehearsal> {
    let mut t = scratch(s, doc);
    // A copy keeps the original's selection for masks that ask for it.
    if let Some(d) = t.active_mut() {
        Arc::make_mut(&mut d.doc).selection.clone_from(&doc.selection);
    }
    let mut ran = run_operations(&mut t, cmd, ops, doc, shot, r, "photo:rehearsal")?;
    let finished = doc_of(&t)?;
    let after = ran.uncropped.take().unwrap_or_else(|| finished.clone());
    Ok(Rehearsal { after, finished, ran })
}

/// The base picture for planning: the document as it is. Plans stack: a second one is made for
/// the picture the first one left.
fn target_doc(s: &Session) -> Result<Arc<Document>> {
    if s.active_job().is_some() {
        return Err(EngineError::Other("a background job is running on this document; wait for it or cancel it first".into()));
    }
    doc_of(s)
}

const NOT_KNOWN: &str = "the canvas was changed outside a plan since the record began, so recorded places can't be used on it: photo.begin with \"restart\": true starts again from this picture";

/// Operations as a caller gives them: masks in pixels (or fractions) of the present canvas.
fn parse_operations(cmd: &str, p: &Value, key: &str, doc: &Document) -> Result<Option<Vec<Operation>>> {
    let Some(mut ops) = opt::<Vec<Operation>>(cmd, p, key)? else { return Ok(None) };
    if record::fraction_param(cmd, p)? {
        fractions(cmd, &mut ops, doc)?;
    }
    Ok(Some(ops))
}

fn fractions(cmd: &str, ops: &mut [Operation], doc: &Document) -> Result<()> {
    let (w, h) = (f64::from(doc.size.width), f64::from(doc.size.height));
    for op in ops {
        if let Some(m) = &op.mask {
            mask::check(cmd, m).map_err(|e| bad(cmd, at(op, e)))?;
            op.mask = Some(mask::from_fractions(m, w, h));
        }
        if op.kind == "crop"
            && let Some(o) = op.params.as_object_mut()
        {
            for (k, by) in [("x", w), ("width", w), ("y", h), ("height", h)] {
                if let Some(v) = o.get(k).and_then(Value::as_f64) {
                    o.insert(k.into(), json!((v * by).round()));
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn on_canvas(ops: &[Operation], m: &Map) -> Vec<Operation> {
    ops.iter().map(|o| o.on(m)).collect()
}

// --- photo.plan ----------------------------------------------------------------------------

const PLAN: &str = "photo.plan";

fn plan(s: &mut Session, p: &Value) -> Result<Value> {
    known(PLAN, p, &["name", "intention", "operations", "direction", "from", "drop", "coords"])?;
    let mut r = need(s, PLAN)?;
    let doc = target_doc(s)?;
    let map = r.to_source(&doc).ok_or_else(|| bad(PLAN, NOT_KNOWN))?;
    let back = map.inverse().ok_or_else(|| bad(PLAN, NOT_KNOWN))?;
    let given = parse_operations(PLAN, p, "operations", &doc)?;
    let drop: Vec<String> = opt(PLAN, p, "drop")?.unwrap_or_default();
    let (mut ops, mut name, mut intention) = match (opt::<String>(PLAN, p, "direction")?, opt::<String>(PLAN, p, "from")?) {
        (Some(_), Some(_)) => return Err(bad(PLAN, "pass `direction` or `from`, not both")),
        (Some(d), None) => {
            let d = r.directions.iter().find(|x| x.id == d || x.name == d).ok_or_else(|| bad(PLAN, format!("no direction `{d}` was explored")))?;
            (on_canvas(&d.operations, &back), d.name.clone(), d.intention.clone())
        }
        (None, Some(f)) => {
            let f = r.plans.iter().find(|x| x.id == f).ok_or_else(|| bad(PLAN, format!("there is no plan `{f}`")))?;
            (on_canvas(&f.operations, &back), f.name.clone(), f.intention.clone())
        }
        (None, None) => (Vec::new(), String::new(), String::new()),
    };
    for id in &drop {
        let n = ops.len();
        ops.retain(|o| o.id != *id);
        if ops.len() == n {
            return Err(bad(PLAN, format!("`drop`: there is no operation `{id}`")));
        }
    }
    for op in given.unwrap_or_default() {
        match ops.iter_mut().find(|o| o.id == op.id) {
            // A repeated id within one call is an error, found below; here it replaces one taken
            // over from `from` or `direction`.
            Some(o) if p.get("from").is_some() || p.get("direction").is_some() => *o = op,
            _ => ops.push(op),
        }
    }
    if let Some(n) = opt::<String>(PLAN, p, "name")? {
        name = clip_text(&n, 120);
    }
    if let Some(i) = opt::<String>(PLAN, p, "intention")? {
        intention = clip_text(&i, 1000);
    }
    if ops.is_empty() {
        return Err(bad(
            PLAN,
            "a plan needs at least one operation. If the picture is better left alone, that is a result too: photo.finish {\"outcome\":\"noEdit\",\"summary\":\"why\"}",
        ));
    }
    if intention.is_empty() {
        return Err(bad(PLAN, "say the `intention` in a sentence: what the picture should do for its viewer that it does not do yet"));
    }
    check_operations(PLAN, &ops, &r)?;
    let shot = look::shot(PLAN, &doc, None, look::MEASURE_SIDE)?;
    let tried = rehearse(s, PLAN, &doc, &ops, &shot, &r)?;
    let after = look::shot(PLAN, &tried.after, None, look::MEASURE_SIDE)?;
    let findings = super::review::rehearsal_findings(PLAN, s, &r, &doc, &shot, &after, &tried.after)?;
    let change = super::review::change_json(&super::review::change_of(&shot, &after, None)?);
    let id = (1..).map(|n| format!("plan-{n}")).find(|id| !r.plans.iter().any(|x| x.id == *id)).unwrap_or_default();
    let made = Plan {
        id: id.clone(),
        name: if name.is_empty() { id.clone() } else { name },
        intention,
        brief: r.brief.version,
        picture: look::fingerprint(s)?,
        operations: on_canvas(&ops, &map),
        applied: Vec::new(),
        canvas: [0, 0],
        versions: Vec::new(),
    };
    r.plans.push(made.clone());
    // Forget the oldest plans that never became layers.
    while r.plans.len() > MAX_PLANS {
        match r.plans.iter().position(|x| x.applied.is_empty() && x.id != id) {
            Some(i) => r.plans.remove(i),
            None => break,
        };
    }
    r.outcome = None;
    record::save(s, r)?;
    let st = s.active().ok_or(EngineError::NoDocument)?;
    Ok(json!({
        "plan": id, "name": made.name, "operations": ops.iter().map(|o| json!({"id": o.id, "kind": o.kind, "purpose": o.purpose})).collect::<Vec<_>>(),
        "rehearsal": {"change": change, "masks": tried.ran.notes, "findings": findings, "canvasAfter": [tried.finished.size.width, tried.finished.size.height]},
        "warnings": tried.ran.warnings,
        "next": [format!("Look at it before applying: photo.view {{\"show\":\"plan\",\"plan\":\"{id}\"}}"), format!("photo.apply {{\"plan\":\"{id}\",\"expectRevision\":{}}}", st.revision)],
        "document": here(st),
    }))
}

// --- photo.apply ---------------------------------------------------------------------------

const APPLY: &str = "photo.apply";

/// The plan a command is about: the one named, else the newest that `fits`.
fn pick<'a>(cmd: &str, r: &'a Record, p: &Value, fits: impl Fn(&Plan) -> bool, none: &str) -> Result<&'a Plan> {
    match opt::<String>(cmd, p, "plan")? {
        Some(id) => {
            r.plans.iter().find(|x| x.id == id).ok_or_else(|| {
                bad(cmd, format!("there is no plan `{id}`; there are: {}", r.plans.iter().map(|x| x.id.as_str()).collect::<Vec<_>>().join(", ")))
            })
        }
        None => r.plans.iter().rev().find(|x| fits(x)).ok_or_else(|| bad(cmd, none)),
    }
}

/// Refuse to act on a document that is not in the state the caller last saw.
pub(crate) fn guard(s: &Session, cmd: &str, p: &Value) -> Result<()> {
    let st = s.active().ok_or(EngineError::NoDocument)?;
    if let Some(id) = opt::<u64>(cmd, p, "expectDocument")?
        && id != st.doc.id.0
    {
        return Err(bad(cmd, format!("another document is active now: “{}” (id {}), not id {id}. Nothing was changed", st.doc.name, st.doc.id.0)));
    }
    if let Some(n) = opt::<u64>(cmd, p, "expectRevision")?
        && n != st.revision
    {
        return Err(bad(
            cmd,
            format!(
                "the document changed since you last looked: it is at revision {}, not {n}. Nothing was changed. See photo.status and look again",
                st.revision
            ),
        ));
    }
    if s.active_job().is_some() {
        return Err(bad(cmd, "a background job is running on this document; wait for it or cancel it first. Nothing was changed"));
    }
    Ok(())
}

/// Run `f` all or nothing: on an error every document is put back as it was.
fn whole<R>(s: &mut Session, f: impl FnOnce(&mut Session) -> Result<R>) -> Result<R> {
    let own = s.active().ok_or(EngineError::NoDocument)?.doc.id;
    let checkpoint = Checkpoint::take(s);
    if let Some(st) = s.active_mut() {
        st.coalesce = None;
    }
    let r = f(s).and_then(|v| match checkpoint.strayed(s, &[own], &[], own) {
        Some(why) => Err(EngineError::Other(why)),
        None => Ok(v),
    });
    if let Some(st) = s.active_mut() {
        st.coalesce = None;
    }
    match r {
        Ok(v) => Ok(v),
        Err(e) => {
            checkpoint.restore(s);
            Err(EngineError::Other(format!("{e}. Nothing was changed: every step was rolled back")))
        }
    }
}

fn name_step(s: &mut Session, label: &str) {
    if let Some(st) = s.active_mut() {
        st.history.set_current_label(label);
    }
}

fn apply(s: &mut Session, p: &Value) -> Result<Value> {
    known(APPLY, p, &["plan", "expectRevision", "expectDocument"])?;
    guard(s, APPLY, p)?;
    let mut r = need(s, APPLY)?;
    let doc = target_doc(s)?;
    let plan = pick(APPLY, &r, p, |x| x.applied.is_empty(), "there is no plan waiting to be applied: make one with photo.plan")?.clone();
    match state_word(&plan, &doc) {
        "planned" | "gone" => {}
        _ => return Err(bad(APPLY, format!("`{}` is applied already: change it with photo.revise, or take it back with edit.undo", plan.id))),
    }
    let picture = look::fingerprint(s)?;
    if picture != plan.picture {
        return Err(bad(
            APPLY,
            format!(
                "the picture is no longer the one `{0}` was made for (someone edited it, or another plan was applied). Nothing was changed. Look again, then photo.plan {{\"from\":\"{0}\"}} checks the same operations against the picture as it is now",
                plan.id
            ),
        ));
    }
    let map = r.to_source(&doc).ok_or_else(|| bad(APPLY, NOT_KNOWN))?;
    let back = map.inverse().ok_or_else(|| bad(APPLY, NOT_KNOWN))?;
    let ops = on_canvas(&plan.operations, &back);
    let shot = look::shot(APPLY, &doc, None, look::MEASURE_SIDE)?;
    let key = format!("photo:{}:{}", plan.id, s.active().map_or(0, |d| d.revision));
    // Keeping the record is part of the step: an edit nobody can revise is no edit of a plan.
    let ran = whole(s, |s| {
        let ran = run_operations(s, APPLY, &ops, &doc, &shot, &r, &key)?;
        name_step(s, &format!("Photographic Edit: {}", clip_text(&plan.name, 60)));
        let now = doc_of(s)?;
        if let Some(before) = &ran.uncropped {
            follow_canvas(&mut r, before, &now);
        }
        if let Some(x) = r.plans.iter_mut().find(|x| x.id == plan.id) {
            x.applied = ran.applied.clone();
            x.canvas = [now.size.width, now.size.height];
            x.versions.clear();
        }
        keep_all(&mut r, &now);
        if let Some(crop) = ops.iter().find(|o| o.kind == "crop") {
            add_canvas(&mut r, &now, map.after(&crop_map(&crop.params, doc.size.width, doc.size.height)));
        }
        r.outcome = None;
        r.decide(
            format!("Applied “{}”: {}", plan.name, plan.operations.iter().map(|o| o.purpose.as_str()).collect::<Vec<_>>().join("; ")),
            plan.intention.clone(),
        );
        record::save(s, r)?;
        Ok(ran)
    })?;
    let st = s.active().ok_or(EngineError::NoDocument)?;
    Ok(json!({
        "applied": plan.id,
        "layers": ran.applied.iter().map(|a| json!({"operation": a.operation, "layers": a.layers.iter().map(|l| json!({"id": l.id, "name": l.name})).collect::<Vec<_>>()})).collect::<Vec<_>>(),
        "warnings": ran.warnings,
        "undo": "edit.undo takes the whole plan back in one step",
        "next": ["Look at the result: photo.view {\"show\":\"compare\"}, then close up on every protected element", "photo.review"],
        "document": here(st),
    }))
}

// --- photo.revise --------------------------------------------------------------------------

const REVISE: &str = "photo.revise";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Revision {
    operation: String,
    /// 0..1 of the operation's own opacity.
    #[serde(default)]
    strength: Option<f32>,
    #[serde(default)]
    params: Option<Value>,
    #[serde(default)]
    mask: Option<Value>,
    #[serde(default)]
    remove: bool,
    #[serde(default)]
    restore: bool,
    #[serde(default)]
    purpose: Option<String>,
}

/// Merge `new` over `old`, one level at a time.
fn merge(old: &mut Value, new: &Value) {
    match (old, new) {
        (Value::Object(o), Value::Object(n)) => {
            for (k, v) in n {
                match o.get_mut(k) {
                    Some(x) if x.is_object() && v.is_object() => merge(x, v),
                    _ => {
                        o.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (o, n) => *o = n.clone(),
    }
}

/// Bring back the pixels a plan's crop hid, and with them the canvas it was made on. Returns the
/// map of that canvas.
fn uncrop(s: &mut Session, key: &str, params: &Value, r: &Record) -> Result<Map> {
    let unknown = || bad(REVISE, "the crop can't be taken back here; use edit.undo, or image.revealAll and a new plan");
    if params.get("angle").and_then(Value::as_f64).unwrap_or(0.0).rem_euclid(360.0) != 0.0 {
        return Err(unknown());
    }
    let here = r.to_source(&*doc_of(s)?).ok_or_else(unknown)?;
    // The canvas from which this crop leads to the present one.
    let was = r.canvases.iter().find(|k| k.to_source.after(&crop_map(params, k.width, k.height)).same(&here)).ok_or_else(unknown)?;
    run_step(s, key, "image.revealAll", &json!({}))?;
    let now = doc_of(s)?.size;
    if (now.width, now.height) == (was.width, was.height) { Ok(was.to_source) } else { Err(unknown()) }
}

/// Masks made while the picture was cropped end at the crop: work them out again on the whole
/// canvas, for every plan. `to_source` is the map of the present canvas.
fn remask(s: &mut Session, key: &str, r: &mut Record, to_source: Map, warnings: &mut Vec<String>) -> Result<()> {
    let back = to_source.inverse().ok_or_else(|| bad(REVISE, NOT_KNOWN))?;
    let doc = doc_of(s)?;
    let base = without(&doc, &ours(&doc, r));
    let mut fresh: Vec<(LayerId, magicpic_raster::Surface)> = Vec::new();
    for p in &r.plans {
        for a in p.applied.iter().filter(|a| !a.removed) {
            let Some(op) = p.operation(&a.operation).filter(|o| o.mask.is_some()) else { continue };
            let op = op.on(&back);
            let Some(v) = &op.mask else { continue };
            for m in &a.layers {
                let Some(l) = layer_of(&doc, m) else { continue };
                if state_of(l) != m.state {
                    warnings.push(at(&op, format!("its layer “{}” was changed by hand, so its mask still ends where the crop was", l.name)));
                    continue;
                }
                let g = Ground::new(REVISE, s, &base, &doc, Some(r))?;
                let w = g.eval(REVISE, &mask::parse(REVISE, v)?, 0).map_err(|e| bad(REVISE, at(&op, e)))?;
                fresh.push((l.id, sel::mask_to_surface(&w, doc.bounds())));
            }
        }
    }
    joined(s, key, |d, _| {
        for (id, surface) in fresh.drain(..) {
            if let Some(m) = d.layer_mut(id).and_then(|l| l.mask.as_mut()) {
                m.surface = surface;
            }
        }
        Ok(())
    })?;
    moved_with_plans(r, &doc, &*doc_of(s)?);
    Ok(())
}

/// Layers that were as the plans left them in `before` are so in `after`.
fn moved_with_plans(r: &mut Record, before: &Document, after: &Document) {
    for p in &mut r.plans {
        moved_with_canvas(&mut p.applied, before, after);
    }
}

/// Where a layer that comes back belongs: under the next operation of its plan that is there.
fn place_back(doc: &Document, ops: &[Operation], applied: &[Applied], op: &Operation) -> Place {
    if op.kind == "cleanup" {
        return Place::Top;
    }
    let after = applied.iter().skip_while(|a| a.operation != op.id).skip(1).filter(|a| !a.removed);
    for a in after {
        let Some(next) = ops.iter().find(|o| o.id == a.operation && o.kind != "cleanup") else { continue };
        let Some(path) = a.layers.iter().find_map(|m| doc.path_of(layer_of(doc, m)?.id)) else { continue };
        return match path.first() {
            Some(first) if next.group.is_none() || next.group != op.group => Place::At(vec![*first]),
            _ => Place::At(path),
        };
    }
    Place::Top
}

fn revise(s: &mut Session, p: &Value) -> Result<Value> {
    known(REVISE, p, &["plan", "changes", "add", "overall", "said", "because", "overwrite", "coords", "expectRevision", "expectDocument"])?;
    guard(s, REVISE, p)?;
    let mut r = need(s, REVISE)?;
    let doc = target_doc(s)?;
    let plan = pick(REVISE, &r, p, |x| !x.applied.is_empty(), "no plan is applied yet: photo.apply one first")?.clone();
    match state_word(&plan, &doc) {
        "planned" => return Err(bad(REVISE, format!("`{0}` is not applied. Change it with photo.plan {{\"from\":\"{0}\",\"operations\":[…]}}", plan.id))),
        "gone" => {
            return Err(bad(
                REVISE,
                format!("the layers of `{0}` are gone (undone or deleted). photo.plan {{\"from\":\"{0}\"}} starts from it again", plan.id),
            ));
        }
        _ => {}
    }
    let mut changes: Vec<Revision> = opt(REVISE, p, "changes")?.unwrap_or_default();
    let mut added = parse_operations(REVISE, p, "add", &doc)?.unwrap_or_default();
    // A repair goes under everything and a crop comes last, in whatever order they were given.
    added.sort_by_key(|o| match o.kind.as_str() {
        "cleanup" => 0,
        "crop" => 2,
        _ => 1,
    });
    let (said, because) = (opt::<String>(REVISE, p, "said")?, opt::<String>(REVISE, p, "because")?.unwrap_or_default());
    let overwrite = opt::<bool>(REVISE, p, "overwrite")?.unwrap_or(false);
    if let Some(k) = opt::<f32>(REVISE, p, "overall")? {
        if !(0.0..=1.0).contains(&k) {
            return Err(bad(REVISE, "`overall` must be from 0 to 1"));
        }
        // Everything is taken down together, except what this call sets on its own.
        for op in plan.operations.iter().filter(|o| !matches!(o.kind.as_str(), "crop" | "cleanup")) {
            let there = plan.applied.iter().any(|a| a.operation == op.id && !a.removed);
            if there && !changes.iter().any(|c| c.operation == op.id) {
                changes.push(Revision { operation: op.id.clone(), strength: Some(k), params: None, mask: None, remove: false, restore: false, purpose: None });
            }
        }
    }
    if changes.is_empty() && added.is_empty() {
        return Err(bad(REVISE, "pass `changes`, `overall` or `add`"));
    }
    let map = r.to_source(&doc).ok_or_else(|| bad(REVISE, NOT_KNOWN))?;
    let back = map.inverse().ok_or_else(|| bad(REVISE, NOT_KNOWN))?;
    let fraction = record::fraction_param(REVISE, p)?;
    // The operations as they will be, in pixels of the present canvas.
    let mut ops = on_canvas(&plan.operations, &back);
    for c in &changes {
        let op = ops.iter_mut().find(|o| o.id == c.operation).ok_or_else(|| {
            bad(
                REVISE,
                format!(
                    "`{}` has no operation `{}`; it has: {}",
                    plan.id,
                    c.operation,
                    plan.operations.iter().map(|o| o.id.as_str()).collect::<Vec<_>>().join(", ")
                ),
            )
        })?;
        let applied = plan.applied.iter().find(|a| a.operation == c.operation);
        let fail = |m: &str| Err(bad(REVISE, format!("`{}`: {m}", c.operation)));
        let edits = c.strength.is_some() || c.params.is_some() || c.mask.is_some();
        if !(edits || c.remove || c.restore || c.purpose.is_some()) {
            return fail("say what to change: strength, params, mask, remove or restore");
        }
        if c.remove && (edits || c.restore) {
            return fail("`remove` stands alone");
        }
        match applied {
            Some(a) if a.removed && !c.restore => return fail("was removed; pass \"restore\": true to bring it back"),
            Some(a) if !a.removed && c.restore => return fail("is there already"),
            None => return fail("was never applied"),
            _ => {}
        }
        if let Some(k) = c.strength {
            if op.kind == "crop" || !(k.is_finite() && (0.0..=1.0).contains(&k)) {
                return fail("`strength` is from 0 to 1 of what it was, and not for a crop; to go further, change `params`");
            }
            op.opacity = (op.opacity * k * 1000.0).round() / 1000.0;
        }
        if let Some(v) = &c.params {
            if op.params.is_null() {
                op.params = json!({});
            }
            merge(&mut op.params, v);
        }
        if let Some(m) = &c.mask {
            mask::check(REVISE, m).map_err(|e| bad(REVISE, format!("`{}`: {e}", c.operation)))?;
            op.mask = Some(if fraction { mask::from_fractions(m, f64::from(doc.size.width), f64::from(doc.size.height)) } else { m.clone() });
        }
        if let Some(t) = &c.purpose {
            op.purpose = clip_text(t, 500);
        }
        if !overwrite && let Some(a) = applied {
            for m in a.layers.iter().filter(|_| !a.removed) {
                if layer_of(&doc, m).is_some_and(|l| state_of(l) != m.state) {
                    return fail(&format!(
                        "its layer “{}” was changed by hand after the plan, and this would undo that. Leave it and add a new operation, or pass \"overwrite\": true if the person agrees",
                        m.name
                    ));
                }
            }
        }
    }
    let recrop = changes.iter().any(|c| ops.iter().any(|o| o.id == c.operation && o.kind == "crop"));
    if recrop && (changes.len() > 1 || !added.is_empty()) {
        return Err(bad(REVISE, "change the crop in a call of its own: places and masks in the other changes are on the canvas it is about to replace"));
    }
    if ops.iter().any(|o| o.kind == "crop") && added.iter().any(|o| o.kind == "crop") {
        return Err(bad(REVISE, "the plan has a crop already: change its params"));
    }
    // Check the whole as a plan, with any crop last.
    let mut all: Vec<Operation> = ops.iter().filter(|o| o.kind == "cleanup").chain(added.iter().filter(|o| o.kind == "cleanup")).cloned().collect();
    all.extend(ops.iter().chain(&added).filter(|o| !matches!(o.kind.as_str(), "cleanup" | "crop")).cloned());
    all.extend(ops.iter().chain(&added).filter(|o| o.kind == "crop").cloned());
    check_operations(REVISE, &all, &r)?;

    let mine = ours(&doc, &r);
    let base = without(&doc, &mine);
    let before_shot = look::shot(REVISE, &doc, None, look::MEASURE_SIDE)?;
    let base_shot = look::shot(REVISE, &base, None, look::MEASURE_SIDE)?;
    let key = format!("photo:{}:{}", plan.id, s.active().map_or(0, |d| d.revision));
    let mut touched: Vec<LayerId> = changes
        .iter()
        .filter_map(|c| plan.applied.iter().find(|a| a.operation == c.operation))
        .flat_map(|a| &a.layers)
        .filter_map(|m| layer_of(&doc, m))
        .map(|l| l.id)
        .collect();
    let mut applied = plan.applied.clone();
    let mut done: Vec<Value> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let which = r.plans.iter().position(|x| x.id == plan.id).ok_or_else(|| bad(REVISE, "internal: plan lost"))?;
    let change = whole(s, |s| {
        let mut again: Vec<String> = Vec::new();
        let selection = doc.selection.clone();
        if selection.is_some() {
            joined(s, &key, |d, _| {
                d.selection = None;
                Ok(())
            })?;
        }
        for c in &changes {
            let op = ops.iter().find(|o| o.id == c.operation).ok_or_else(|| bad(REVISE, "internal: operation lost"))?;
            let a = applied.iter_mut().find(|a| a.operation == c.operation).ok_or_else(|| bad(REVISE, "internal: operation lost"))?;
            if op.kind == "crop" {
                let was = plan.operation(&c.operation).ok_or_else(|| bad(REVISE, "internal: operation lost"))?;
                let there = !a.removed;
                a.removed = c.remove;
                if let Some(x) = r.plans.get_mut(which) {
                    (x.applied, x.operations) = (applied.clone(), on_canvas(&ops, &map));
                }
                let mut from = map;
                if there {
                    let before = doc_of(s)?;
                    from = uncrop(s, &key, &was.params, &r)?;
                    follow_canvas(&mut r, &before, &*doc_of(s)?);
                    remask(s, &key, &mut r, from, &mut warnings)?;
                    renew_filters(s, &key, &mut r, None, &plan.id, &[], overwrite, &mut warnings)?;
                }
                if !c.remove {
                    let on = doc_of(s)?;
                    run_operation(s, REVISE, op, None, &mine, &key, Place::Top)?;
                    let now = doc_of(s)?;
                    follow_canvas(&mut r, &on, &now);
                    add_canvas(&mut r, &now, from.after(&crop_map(&op.params, on.size.width, on.size.height)));
                }
                applied = r.plans.get(which).map(|x| x.applied.clone()).unwrap_or_default();
                done.push(json!({"operation": op.id, "now": if c.remove { "removed" } else if there { "changed" } else { "restored" }}));
                // The only change of this call.
                break;
            }
            let work = |s: &mut Session, warnings: &mut Vec<String>| -> Result<Option<Vec<f32>>> {
                let Some(v) = &op.mask else { return Ok(None) };
                let g = Ground::new(REVISE, s, &base, &doc, Some(&r))?;
                let m = g.eval(REVISE, &mask::parse(REVISE, v)?, 0).map_err(|e| bad(REVISE, at(op, e)))?;
                let (_, w) = mask::describe(REVISE, &g, &m, &base_shot, op.target.as_deref())?;
                if !m.iter().any(|v| *v > 0.02) {
                    return Err(bad(REVISE, at(op, "its mask selects nothing in this picture")));
                }
                warnings.extend(w.into_iter().map(|w| at(op, w)));
                Ok(Some(m))
            };
            if a.removed {
                let m = work(s, &mut warnings)?;
                let place = place_back(&*doc_of(s)?, &ops, &plan.applied, op);
                a.layers = run_operation(s, REVISE, op, m.as_deref(), &mine, &key, place)?;
                a.removed = false;
                done.push(json!({"operation": op.id, "now": "restored"}));
                continue;
            }
            let ids: Vec<LayerId> = {
                let d = doc_of(s)?;
                a.layers.iter().filter_map(|m| layer_of(&d, m)).map(|l| l.id).collect()
            };
            if c.remove {
                joined(s, &key, |d, active| {
                    for id in &ids {
                        take_layer(&mut d.layers, *id);
                    }
                    // A group this left empty held nothing else.
                    d.layers.retain(|l| {
                        l.children().is_none_or(|c| !c.is_empty()) || doc.layer(l.id).is_some_and(|b| b.children().is_some_and(<[Layer]>::is_empty))
                    });
                    *active = d.layers.last().map(|l| l.id);
                    Ok(())
                })?;
                a.removed = true;
                done.push(json!({"operation": op.id, "now": "removed"}));
                continue;
            }
            let Some(first) = ids.first().copied() else {
                return Err(bad(REVISE, format!("`{}`: its layer is gone; add the change as a new operation", op.id)));
            };
            if c.params.is_some() && op.kind == "filter" {
                // Made again below, once everything under it is in place.
                again.push(op.id.clone());
            }
            let rebuild = c.params.is_some() && !op.is_adjustment() && op.kind != "filter";
            if rebuild {
                // A repair or a layer of commands is made again in the same place.
                let place = doc_of(s)?.path_of(first).unwrap_or_default();
                joined(s, &key, |d, _| {
                    for id in &ids {
                        take_layer(&mut d.layers, *id);
                    }
                    Ok(())
                })?;
                let m = work(s, &mut warnings)?;
                a.layers = run_operation(s, REVISE, op, m.as_deref(), &mine, &key, Place::At(place))?;
            } else {
                if c.params.is_some() && op.is_adjustment() {
                    let mut v = op.params.clone();
                    v["layer"] = json!(first.0);
                    run_step(s, &key, "layer.setAdjustment", &v).map_err(|e| bad(REVISE, at(op, e)))?;
                }
                let m = if c.mask.is_some() { work(s, &mut warnings)? } else { None };
                let surface = m.map(|m| sel::mask_to_surface(&m, doc.bounds()));
                let commands = op.kind == "commands";
                joined(s, &key, |d, _| {
                    for id in &ids {
                        let l = d.layer_mut(*id).ok_or(EngineError::NoLayer(*id))?;
                        if let Some(k) = c.strength {
                            l.opacity = if commands { (l.opacity * k).clamp(0.0, 1.0) } else { op.opacity };
                        }
                        if let Some(x) = &surface {
                            l.mask = Some(LayerMask { surface: x.clone(), ..LayerMask::hide_all() });
                        }
                    }
                    Ok(())
                })?;
                let d = doc_of(s)?;
                a.layers = ids.iter().filter_map(|id| d.layer(*id)).map(|l| MadeLayer { id: l.id.0, name: l.name.clone(), state: state_of(l) }).collect();
            }
            done.push(json!({"operation": op.id, "now": "changed", "opacity": measure::round(op.opacity, 2)}));
        }
        let crops = added.iter().any(|o| o.kind == "crop");
        if !recrop {
            let all: Vec<Operation> = ops.iter().chain(&added).cloned().collect();
            if let Some(x) = r.plans.get_mut(which) {
                (x.applied, x.operations) = (applied, on_canvas(&all, &map));
            }
            // Repairs go below everything, so the filters above are made again between the two.
            let (under, over) = added.split_at(added.partition_point(|o| o.kind == "cleanup"));
            for op in under.iter().map(Some).chain([None]).chain(over.iter().map(Some)) {
                let Some(op) = op else {
                    touched.extend(renew_filters(s, &key, &mut r, Some(&doc), &plan.id, &again, overwrite, &mut warnings)?);
                    continue;
                };
                let m = match &op.mask {
                    None => None,
                    Some(v) => {
                        let g = Ground::new(REVISE, s, &base, &doc, Some(&r))?;
                        let m = g.eval(REVISE, &mask::parse(REVISE, v)?, 0).map_err(|e| bad(REVISE, at(op, e)))?;
                        let (_, w) = mask::describe(REVISE, &g, &m, &base_shot, op.target.as_deref())?;
                        warnings.extend(w.into_iter().map(|w| at(op, w)));
                        Some(m)
                    }
                };
                let before = doc_of(s)?;
                let layers = run_operation(s, REVISE, op, m.as_deref(), &mine, &key, Place::Top)?;
                if let Some(x) = r.plans.get_mut(which) {
                    x.applied.push(Applied { operation: op.id.clone(), layers, removed: false });
                }
                if op.kind == "crop" {
                    let now = doc_of(s)?;
                    follow_canvas(&mut r, &before, &now);
                    add_canvas(&mut r, &now, map.after(&crop_map(&op.params, before.size.width, before.size.height)));
                }
                done.push(json!({"operation": op.id, "now": "added"}));
            }
            if let Some(x) = selection
                && !crops
            {
                joined(s, &key, |d, _| {
                    d.selection = Some(x);
                    Ok(())
                })?;
            }
            // The promise of a revision: nothing else moved.
            let now = doc_of(s)?;
            let kept = |l: &Layer| l.children().is_some() || touched.contains(&l.id) || now.layer(l.id).is_some_and(|n| same_layer(l, n));
            if !crops && let Some((_, _, l)) = doc.walk().into_iter().find(|(_, _, l)| !kept(l)) {
                return Err(bad(REVISE, format!("the layer “{}”, which was not to be changed, did change", l.name)));
            }
        }
        name_step(s, "Revise Photographic Edit");
        let after = doc_of(s)?;
        let change = if after.size == doc.size {
            Some(super::review::change_json(&super::review::change_of(&before_shot, &look::shot(REVISE, &after, None, look::MEASURE_SIDE)?, None)?))
        } else {
            None
        };
        if let Some(w) = &said {
            r.brief.said.push(record::Said { words: clip_text(w, 2000), understood: clip_text(&because, 2000) });
            r.brief.version += 1;
        }
        let version = r.brief.version;
        if let Some(x) = r.plans.get_mut(which) {
            x.brief = version;
            x.canvas = [after.size.width, after.size.height];
        }
        keep_all(&mut r, &after);
        let words: Vec<String> =
            done.iter().map(|d| format!("{} {}", d["now"].as_str().unwrap_or("changed"), d["operation"].as_str().unwrap_or_default())).collect();
        r.decide(format!("Revised “{}”: {}", plan.name, words.join(", ")), because);
        r.outcome = None;
        record::save(s, r)?;
        Ok(change)
    })?;
    let ids: Vec<String> = changes.iter().map(|c| c.operation.clone()).chain(added.iter().map(|o| o.id.clone())).collect();
    let untouched: Vec<String> = plan.operations.iter().map(|o| o.id.clone()).filter(|id| !ids.contains(id)).collect();
    let st = s.active().ok_or(EngineError::NoDocument)?;
    Ok(json!({
        "revised": plan.id, "changes": done, "untouched": untouched, "change": change, "warnings": warnings,
        "undo": "edit.undo takes this revision back in one step",
        "next": ["Look again: photo.view {\"show\":\"compare\"} and close up where it changed", "photo.review"],
        "document": here(st),
    }))
}

// --- photo.explore -------------------------------------------------------------------------

const EXPLORE: &str = "photo.explore";

/// Try several directions on copies and show them side by side.
fn explore(s: &mut Session, p: &Value) -> Result<Value> {
    known(EXPLORE, p, &["directions", "maxSide", "coords", "format", "quality", "region"])?;
    let mut r = need(s, EXPLORE)?;
    let doc = target_doc(s)?;
    let map = r.to_source(&doc).ok_or_else(|| bad(EXPLORE, NOT_KNOWN))?;
    let mut given: Vec<Direction> =
        opt(EXPLORE, p, "directions")?.ok_or_else(|| bad(EXPLORE, "pass `directions`: [{\"name\",\"intention\",\"operations\"}]"))?;
    if given.is_empty() || given.len() > MAX_DIRECTIONS {
        return Err(bad(EXPLORE, format!("pass 1 to {MAX_DIRECTIONS} directions")));
    }
    let region = look::region_param(EXPLORE, p, &doc)?;
    let cell = super::number(EXPLORE, p, "maxSide", 640.0, 64.0, 1024.0)? as u32;
    let fraction = record::fraction_param(EXPLORE, p)?;
    for (i, d) in given.iter_mut().enumerate() {
        if d.name.trim().is_empty() || d.intention.trim().is_empty() {
            return Err(bad(EXPLORE, "every direction needs a `name` and an `intention` of its own"));
        }
        if d.id.is_empty() {
            d.id = format!("d{}", i + 1);
        }
        record::check_id(EXPLORE, &d.id)?;
        if fraction {
            fractions(EXPLORE, &mut d.operations, &doc)?;
        }
        check_operations(EXPLORE, &d.operations, &r).map_err(|e| bad(EXPLORE, format!("direction `{}`: {e}", d.id)))?;
        if d.operations.iter().any(|o| o.kind == "crop") {
            return Err(bad(EXPLORE, format!("direction `{}`: compare crops with photo.frames, and directions on one frame", d.id)));
        }
    }
    if given.iter().enumerate().any(|(i, d)| given.iter().take(i).any(|x| x.id == d.id)) {
        return Err(bad(EXPLORE, "two directions have the same id"));
    }
    let shot = look::shot(EXPLORE, &doc, None, look::MEASURE_SIDE)?;
    let mut cells = vec![look::display(EXPLORE, s, &doc, region, cell)?];
    let mut shots: Vec<Shot> = Vec::new();
    let mut out = Vec::new();
    for (i, d) in given.iter().enumerate() {
        let tried = rehearse(s, EXPLORE, &doc, &d.operations, &shot, &r).map_err(|e| bad(EXPLORE, format!("direction `{}`: {e}", d.id)))?;
        cells.push(look::display(EXPLORE, s, &tried.after, region, cell)?);
        let after = look::shot(EXPLORE, &tried.after, None, look::MEASURE_SIDE)?;
        // An empty direction is the picture as it is: nothing to look for.
        let findings = if d.operations.is_empty() { Vec::new() } else { super::review::rehearsal_findings(EXPLORE, s, &r, &doc, &shot, &after, &tried.after)? };
        out.push(json!({
            "number": i + 2, "id": d.id, "name": d.name, "intention": d.intention,
            "change": super::review::change_json(&super::review::change_of(&shot, &after, None)?), "findings": findings, "warnings": tried.ran.warnings,
        }));
        shots.push(after);
    }
    // Directions that come out the same are one direction with two names.
    let mut alike = Vec::new();
    for (i, a) in shots.iter().enumerate() {
        for (j, b) in shots.iter().enumerate().skip(i + 1) {
            let de = super::review::change_of(a, b, None)?.mean_delta_e;
            if de < 1.5 {
                alike.push(json!({"between": [given[i].id, given[j].id], "meanDeltaE": magicpic_algo::photo::round(de, 2)}));
            }
        }
    }
    let image = super::view::sheet_json(p, EXPLORE, &cells)?;
    for d in &mut given {
        d.operations = on_canvas(&d.operations, &map);
        d.name = clip_text(&d.name, 120);
        d.intention = clip_text(&d.intention, 1000);
    }
    r.directions = given;
    record::save(s, r)?;
    let picture = look::fingerprint(s)?;
    super::review::note_look(s, &picture, "directions", region);
    let st = s.active().ok_or(EngineError::NoDocument)?;
    let mut v = json!({
        "shows": "1 is the picture as it is; the directions follow in order, numbered",
        "directions": out,
        "tooAlike": alike,
        "next": ["Say what each direction does for the picture, not which has the higher numbers; there is no best one here", "photo.plan {\"direction\":id} takes one over, where operations can still be changed"],
        "document": here(st),
    });
    if let (Some(v), Some(i)) = (v.as_object_mut(), image.as_object()) {
        v.extend(i.clone());
    }
    Ok(v)
}

pub(crate) fn specs() -> Vec<CommandSpec> {
    vec![
        spec(
            EXPLORE,
            "Explore Directions",
            r##"{"directions":[{"name":str,"intention":str,"operations":[operation],"id":str?}] (1..6),"region":{x,y,width,height}?,"maxSide":64..1024=640 (each picture),"coords":"pixels|fraction"="pixels","format":"png|jpeg"="png","quality":1..100=85} (operation: see photo.plan; an empty list shows the picture unchanged) → {mime,base64,width,height (one sheet: 1 the picture as it is, then the directions, numbered),directions:[{id,change,findings,warnings}],tooAlike:[{between,meanDeltaE}],next,document} (tries different readings of the photograph on copies, side by side; the document is unchanged and nothing is ranked; the directions are kept in the record for photo.plan)"##,
            explore,
        ),
        spec(
            PLAN,
            "Plan Photographic Edit",
            r##"{"intention":str (what the picture should do for its viewer that it does not yet),"name":str?,"operations":[{"id":str,"purpose":str (a reason the person would understand),"kind":"exposure|brightnessContrast|levels|curves|vibrance|hueSaturation|colorBalance|photoFilter|selectiveColor|channelMixer|blackWhite|gradientMap|colorLookup" with "params" as of layer.newAdjustmentLayer.<kind> | "filter" with "params":{"filter":"filter.…",…its params} (a smart filter on a merged copy) | "cleanup" with "params":{"strokes"|"points","size"} as of paint.remove (fills on a new layer; first) | "commands" with "steps":[{"id","params"}] that make their own layers | "crop" with "params":{"x","y","width","height","angle"} (pixels are kept; last),"mask":mask? (photo.mask),"opacity":0..1=1,"blend":mode?,"target":element id?,"group":str? (kept together in one group),"name":layer name?,"expect":str?}] (1..24),"direction":id? (take over an explored direction),"from":plan id? (start from another plan: given operations replace those with the same id),"drop":[operation id]?,"coords":"pixels|fraction"="pixels"} → {plan,operations,rehearsal:{change,masks,findings,canvasAfter},warnings,next,document} (checks the plan by running it on a copy and keeps it for photo.apply; the picture is unchanged; needs photo.begin)"##,
            plan,
        ),
        spec(
            APPLY,
            "Apply Photographic Plan",
            r##"{"plan":id?=the newest not applied,"expectRevision":int?,"expectDocument":id?} → {applied,layers:[{operation,layers:[{id,name}]}],warnings,undo,next,document} (makes the plan's layers as one all-or-nothing edit and one undo step; the picture's own layers stay as they are; refused when the picture is no longer the one the plan was made for)"##,
            apply,
        ),
        spec(
            REVISE,
            "Revise Photographic Edit",
            r##"{"changes":[{"operation":id,"strength":0..1? (of what it is now),"params":json? (merged over its params),"mask":mask?,"remove":bool?,"restore":bool?,"purpose":str?}],"overall":0..1? (every tone and colour operation not named in changes),"add":[operation]?,"said":str? (the person's words),"because":str? (what they were taken to mean),"plan":id?=the applied one,"overwrite":bool=false (also change layers a person edited by hand),"coords":"pixels|fraction"="pixels","expectRevision":int?,"expectDocument":id?} → {revised,changes,untouched:[operation id],change,warnings,next,document} (changes only the named operations of an applied plan, checked, as one undo step)"##,
            revise,
        ),
    ]
}
