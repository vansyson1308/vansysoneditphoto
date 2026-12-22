//! What is known and decided about a photograph: the brief, observations, elements to protect or
//! quieten, plans and decisions. Stored in the document as one note.
//!
//! The record is about the picture, not part of it. Writing it is not a history step, and undo,
//! redo and stepping back keep it ([`carry_record`]): what a person said yesterday is not undone
//! with a curve. Whether a plan is applied is therefore never read from the record alone but from
//! the layers that are there ([`super::plan`]).
//!
//! Places are stored in *source* pixels, the canvas the record was begun on, with a map for each
//! canvas a planned crop made since. A canvas the record does not know (cropped by hand) makes
//! places unreliable, and they are then reported as such instead of being used.

use std::sync::Arc;

use magicpic_doc::{Document, Note};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};

use super::{bad, clip_text, known, opt, spec};
use crate::commands::CommandSpec;
use crate::{DocState, EngineError, Result, Session};

/// Format version of the stored record.
pub const RECORD_VERSION: u32 = 1;
/// Author of the note that holds it.
pub const NOTE_AUTHOR: &str = "MagicPic Photo";
const MARK: &str = "\nrecord: ";
/// Largest stored record. Beyond it, old plans, then old observations go.
const MAX_RECORD: usize = 512 * 1024;
const MAX_ITEMS: usize = 200;
const MAX_TEXT: usize = 2000;
const MAX_POINTS: usize = 512;

// --- places --------------------------------------------------------------------------------

/// A place in the picture. Each kind says what it is: a box is a region that contains
/// something, not its outline.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Area {
    Point([f64; 2]),
    /// x, y, width, height.
    Box([f64; 4]),
    /// The bounding box of an ellipse: x, y, width, height.
    Ellipse([f64; 4]),
    Polygon(Vec<[f64; 2]>),
    /// A mask expression (see [`super::mask`]), worked out on the picture when it is used.
    Mask(Value),
}

/// x' = m0·x + m1·y + m2, y' = m3·x + m4·y + m5.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Map(pub [f64; 6]);

impl Map {
    pub const IDENTITY: Map = Map([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    pub fn apply(&self, [x, y]: [f64; 2]) -> [f64; 2] {
        let m = &self.0;
        [m[0] * x + m[1] * y + m[2], m[3] * x + m[4] * y + m[5]]
    }
    /// `self` after `first`.
    pub fn after(&self, first: &Map) -> Map {
        let (a, b) = (&self.0, &first.0);
        let origin = self.apply([b[2], b[5]]);
        Map([a[0] * b[0] + a[1] * b[3], a[0] * b[1] + a[1] * b[4], origin[0], a[3] * b[0] + a[4] * b[3], a[3] * b[1] + a[4] * b[4], origin[1]])
    }
    pub fn inverse(&self) -> Option<Map> {
        let m = &self.0;
        let det = m[0] * m[4] - m[1] * m[3];
        if !det.is_finite() || det.abs() < 1e-12 {
            return None;
        }
        let (a, b, c, d) = (m[4] / det, -m[1] / det, -m[3] / det, m[0] / det);
        Some(Map([a, b, -(a * m[2] + b * m[5]), c, d, -(c * m[2] + d * m[5])]))
    }
    /// Equal but for rounding.
    pub fn same(&self, o: &Map) -> bool {
        self.0.iter().zip(&o.0).all(|(a, b)| (a - b).abs() < 1e-6 * (1.0 + a.abs()))
    }
    fn only_shifts(&self) -> bool {
        let m = &self.0;
        (m[0] - 1.0).abs() < 1e-9 && m[1].abs() < 1e-9 && m[3].abs() < 1e-9 && (m[4] - 1.0).abs() < 1e-9
    }
}

impl Area {
    /// The area on another canvas. A turned box becomes the polygon it now is.
    pub fn mapped(&self, m: &Map) -> Area {
        let corners = |[x, y, w, h]: [f64; 4]| [[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
        match self {
            Area::Point(p) => Area::Point(m.apply(*p)),
            Area::Polygon(pts) => Area::Polygon(pts.iter().map(|p| m.apply(*p)).collect()),
            Area::Box(r) | Area::Ellipse(r) if m.only_shifts() => {
                let [x, y] = m.apply([r[0], r[1]]);
                let r = [x, y, r[2], r[3]];
                if matches!(self, Area::Box(_)) { Area::Box(r) } else { Area::Ellipse(r) }
            }
            Area::Box(r) => Area::Polygon(corners(*r).iter().map(|p| m.apply(*p)).collect()),
            Area::Ellipse([x, y, w, h]) => Area::Polygon(
                (0..48)
                    .map(|i| {
                        let t = f64::from(i) * std::f64::consts::TAU / 48.0;
                        m.apply([x + w / 2.0 * (1.0 + t.cos()), y + h / 2.0 * (1.0 + t.sin())])
                    })
                    .collect(),
            ),
            // A mask expression is stored on the source canvas and mapped by whoever evaluates it.
            Area::Mask(v) => Area::Mask(v.clone()),
        }
    }

    /// Left, top, right and bottom; `None` for a mask expression.
    pub fn bounds(&self) -> Option<[f64; 4]> {
        match self {
            Area::Point([x, y]) => Some([*x, *y, *x, *y]),
            Area::Box([x, y, w, h]) | Area::Ellipse([x, y, w, h]) => Some([*x, *y, x + w, y + h]),
            Area::Polygon(pts) => {
                let first = pts.first()?;
                Some(pts.iter().fold([first[0], first[1], first[0], first[1]], |b, p| [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])]))
            }
            Area::Mask(_) => None,
        }
    }

    /// Scale fractions of the canvas to pixels.
    fn scaled(&self, w: f64, h: f64) -> Area {
        self.mapped_box(&|[x, y]| [x * w, y * h])
    }

    fn mapped_box(&self, f: &dyn Fn([f64; 2]) -> [f64; 2]) -> Area {
        let rect = |[x, y, w, h]: [f64; 4]| {
            let (a, b) = (f([x, y]), f([x + w, y + h]));
            [a[0], a[1], b[0] - a[0], b[1] - a[1]]
        };
        match self {
            Area::Point(p) => Area::Point(f(*p)),
            Area::Box(r) => Area::Box(rect(*r)),
            Area::Ellipse(r) => Area::Ellipse(rect(*r)),
            Area::Polygon(p) => Area::Polygon(p.iter().map(|q| f(*q)).collect()),
            Area::Mask(v) => Area::Mask(v.clone()),
        }
    }

    fn check(&self, cmd: &str, what: &str, w: f64, h: f64) -> Result<()> {
        let finite = |v: &[f64]| v.iter().all(|x| x.is_finite() && x.abs() < 1e7);
        let ok = match self {
            Area::Point(p) => finite(p),
            Area::Box(r) | Area::Ellipse(r) => finite(r) && r[2] > 0.0 && r[3] > 0.0,
            Area::Polygon(p) => (3..=MAX_POINTS).contains(&p.len()) && p.iter().all(|q| finite(q)),
            Area::Mask(v) => return super::mask::check(cmd, v),
        };
        if !ok {
            return Err(bad(cmd, format!("{what}: an area needs finite coordinates, a positive width and height, and 3 to {MAX_POINTS} points for a polygon")));
        }
        match self.bounds() {
            Some([x0, y0, x1, y1]) if x1 < 0.0 || y1 < 0.0 || x0 > w || y0 > h => Err(bad(
                cmd,
                format!("{what}: the area lies outside the {w} x {h} canvas (positions are document pixels; pass \"coords\":\"fraction\" for 0..1)"),
            )),
            _ => Ok(()),
        }
    }
}

/// One area, or a list of them that count as one place.
fn one_or_many<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Vec<Area>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Either {
        Many(Vec<Area>),
        One(Area),
    }
    let v = Value::deserialize(d)?;
    match serde_json::from_value::<Either>(v) {
        Ok(Either::Many(v)) => Ok(v),
        Ok(Either::One(a)) => Ok(vec![a]),
        Err(_) => Err(serde::de::Error::custom(
            r#"an area is {"box":[x,y,w,h]}, {"ellipse":[x,y,w,h]}, {"point":[x,y]}, {"polygon":[[x,y],…]} or {"mask":{…}}, or a list of these"#,
        )),
    }
}

/// A canvas the record knows, with the map from its pixels to source pixels.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub to_source: Map,
    /// The picture under the plans on this canvas, in a few places: two canvases of one size are
    /// told apart by it, and a flip or move made by hand is noticed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub look: Vec<u8>,
}

/// Places along each side where a canvas is sampled.
const LOOK_SIDE: i64 = 12;
/// Below this likeness (a correlation, 1 is the same) it is another canvas. Tone and colour edits
/// and retouching stay far above it, a flip or a turn below.
const SAME_CANVAS: f32 = 0.8;

impl Canvas {
    /// The canvas of `doc`; `ours` are the layers the plans made.
    pub fn of(doc: &Document, ours: &[magicpic_doc::LayerId], to_source: Map) -> Self {
        Canvas { width: doc.size.width, height: doc.size.height, to_source, look: canvas_look(doc, ours) }
    }
}

fn canvas_look(doc: &Document, ours: &[magicpic_doc::LayerId]) -> Vec<u8> {
    // Tone and colour say nothing about where things are: leave out adjustments of any origin.
    let tone = doc.walk().into_iter().map(|(_, _, l)| l).filter(|l| matches!(l.content, magicpic_doc::LayerContent::Adjustment(_))).map(|l| l.id);
    let hidden: Vec<magicpic_doc::LayerId> = tone.chain(ours.iter().copied()).collect();
    let d = super::plan::without(doc, &hidden);
    let at = |i: i64, n: u32| ((2 * i + 1) * i64::from(n) / (2 * LOOK_SIDE)) as i32;
    (0..LOOK_SIDE * LOOK_SIDE)
        .map(|i| {
            let (x, y) = (at(i % LOOK_SIDE, d.size.width), at(i / LOOK_SIDE, d.size.height));
            let px = magicpic_compose::render(&d, magicpic_geom::Rect::new(x, y, x + 1, y + 1)).into_px();
            px.first().map_or(0, |p| ((p[0] + p[1] + p[2]) / 3.0 * p[3] * 255.0).clamp(0.0, 255.0) as u8)
        })
        .collect()
}

/// How alike two samplings are, 1 for the same. An even picture says nothing and is not doubted.
fn alike(a: &[u8], b: &[u8]) -> f32 {
    if a.is_empty() || a.len() != b.len() || a == b {
        return 1.0;
    }
    let n = a.len() as f32;
    let mean = |v: &[u8]| v.iter().map(|x| f32::from(*x)).sum::<f32>() / n;
    let (ma, mb) = (mean(a), mean(b));
    let (mut ab, mut aa, mut bb) = (0.0f32, 0.0f32, 0.0f32);
    for (x, y) in a.iter().zip(b) {
        let (x, y) = (f32::from(*x) - ma, f32::from(*y) - mb);
        (ab, aa, bb) = (ab + x * y, aa + x * x, bb + y * y);
    }
    // Less than about two steps of 255 of variation.
    if aa.min(bb) < 4.0 * n { 1.0 } else { (ab / (aa * bb).sqrt()).min(0.999) }
}

// --- the brief -----------------------------------------------------------------------------

macro_rules! words {
    ($(#[$doc:meta])* $name:ident { $($(#[$d:meta])* $variant:ident),+ $(,)? }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(rename_all = "camelCase")]
        pub enum $name { $($(#[$d])* $variant),+ }
    };
}

words!(
    /// How the person wants to work.
    Experience {
        /// Do it and say what changed.
        JustDoIt,
        /// Offer directions to choose from.
        ShowMe,
        /// Explain while working.
        TeachMe,
    }
);

words!(
    /// How far the picture may move from what the camera recorded.
    Realism { Documentary, Natural, Polished, Editorial, Stylized }
);

words!(
    /// Something the picture does on purpose. A review reports it as accepted.
    Accept { Darkness, Highlights, Silhouette, Blur, Grain, ColorCast, Tilt, LowContrast, HighContrast, Vignette, Texture, CloseFrame, Empty }
);

words!(Certainty { Low, Medium, High });

/// Something taken for granted because nobody said it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Assumption {
    pub what: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    #[serde(default = "medium")]
    pub confidence: Certainty,
}

fn medium() -> Certainty {
    Certainty::Medium
}

/// The person's answer to a result, and what it was taken to mean.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Said {
    pub words: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub understood: String,
}

/// What the picture is for and what the person wants, stated apart from what was assumed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Brief {
    /// Grows by one with every change, so a plan can say which brief it answers.
    pub version: u32,
    /// The person's own words.
    pub request: String,
    /// Language to answer in (BCP 47: "en", "vi").
    pub language: String,
    pub experience: Experience,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub genre: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audience: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feeling: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    pub realism: Realism,
    /// Level of retouching allowed on people.
    pub retouching: Realism,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// What must stay as it is, and what must not happen, in words.
    pub keep: Vec<String>,
    pub avoid: Vec<String>,
    /// Deliberate choices a review must not call faults.
    pub accept: Vec<Accept>,
    /// Which of the fields above the person said themselves; the others were inferred.
    pub stated: Vec<String>,
    pub assumed: Vec<Assumption>,
    pub questions: Vec<String>,
    /// What the person said afterwards, in order.
    pub said: Vec<Said>,
    /// Whether whoever edits can look at images. Without it nothing may be claimed as seen.
    pub vision: bool,
}

impl Default for Brief {
    fn default() -> Self {
        Brief {
            version: 0,
            request: String::new(),
            language: "en".into(),
            experience: Experience::JustDoIt,
            genre: None,
            purpose: None,
            audience: None,
            feeling: None,
            style: None,
            realism: Realism::Natural,
            retouching: Realism::Natural,
            output: None,
            keep: Vec::new(),
            avoid: Vec::new(),
            accept: Vec::new(),
            stated: Vec::new(),
            assumed: Vec::new(),
            questions: Vec::new(),
            said: Vec::new(),
            vision: true,
        }
    }
}

/// Fields of the brief a caller may set.
const BRIEF_KEYS: &[&str] = &[
    "request",
    "language",
    "experience",
    "genre",
    "purpose",
    "audience",
    "feeling",
    "style",
    "realism",
    "retouching",
    "output",
    "keep",
    "avoid",
    "accept",
    "stated",
    "assumed",
    "questions",
    "vision",
];

/// Whether `text` uses letters only Vietnamese has (or its tone marks): enough to answer in it.
pub(crate) fn looks_vietnamese(text: &str) -> bool {
    text.chars().any(|c| matches!(c, 'ă' | 'đ' | 'ơ' | 'ư' | 'Ă' | 'Đ' | 'Ơ' | 'Ư' | '\u{1ea0}'..='\u{1ef9}'))
}

impl Brief {
    /// Take the given fields, keep the others. `true` when something changed.
    fn update(&mut self, cmd: &str, p: &Value) -> Result<bool> {
        let before = self.clone();
        let mut v = serde_json::to_value(&*self).map_err(|e| bad(cmd, e.to_string()))?;
        if let (Some(v), Some(p)) = (v.as_object_mut(), p.as_object()) {
            for (k, x) in p.iter().filter(|(k, _)| BRIEF_KEYS.contains(&k.as_str())) {
                if x.is_null() {
                    v.remove(k);
                } else {
                    v.insert(k.clone(), x.clone());
                }
            }
        }
        let mut new: Brief = serde_json::from_value(v).map_err(|e| bad(cmd, format!("brief: {e}")))?;
        new.request = clip_text(&new.request, MAX_TEXT);
        if p.get("language").is_none_or(Value::is_null) && new.language == "en" && looks_vietnamese(&new.request) {
            new.language = "vi".into();
        }
        for (what, list) in [("keep", &new.keep), ("avoid", &new.avoid), ("stated", &new.stated), ("questions", &new.questions)] {
            check_texts(cmd, what, list)?;
        }
        if let Some(k) = new.stated.iter().find(|k| !BRIEF_KEYS.contains(&k.as_str())) {
            return Err(bad(cmd, format!("`stated` names fields of the brief ({}), not `{k}`", BRIEF_KEYS.join(", "))));
        }
        if new.assumed.len() > MAX_ITEMS {
            return Err(bad(cmd, format!("at most {MAX_ITEMS} assumptions")));
        }
        if let Some(g) = &new.genre
            && super::guide::genre(g).is_none()
        {
            return Err(bad(cmd, format!("unknown genre `{g}`; photo.guide lists them ({}), or leave it out", super::guide::genre_ids().join(", "))));
        }
        *self = new;
        let changed = *self != before;
        if changed {
            self.version += 1;
        }
        Ok(changed)
    }

    pub fn accepts(&self, a: Accept) -> bool {
        self.accept.contains(&a)
    }
}

fn check_texts(cmd: &str, what: &str, list: &[String]) -> Result<()> {
    if list.len() > MAX_ITEMS || list.iter().any(|t| t.trim().is_empty() || t.chars().count() > MAX_TEXT) {
        return Err(bad(cmd, format!("`{what}` takes at most {MAX_ITEMS} texts of 1 to {MAX_TEXT} characters")));
    }
    Ok(())
}

// --- observations and elements -------------------------------------------------------------

words!(
    /// Seeing something and reading something into it are different claims.
    Kind { Observed, Interpretation }
);

/// One statement about the picture by whoever looked at it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Observation {
    pub id: String,
    pub kind: Kind,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub area: Vec<Area>,
    /// What it rests on: the view it was seen in, or a measurement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub basis: Option<String>,
    #[serde(default = "medium")]
    pub confidence: Certainty,
    /// Fingerprint of the picture it was made on.
    pub picture: String,
}

words!(
    /// What an element does in the picture.
    Role { Subject, Secondary, Supporting, Background, Light, NegativeSpace, Distraction, Unknown }
);

words!(
    /// What must not be lost about an element.
    Protect { Light, Warmth, Color, Texture, Identity, Darkness, Content, Highlights }
);

/// A part of the picture with a role, and what about it must survive the edit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Element {
    /// A short name used to refer to it ("face", "window-light").
    pub id: String,
    pub role: Role,
    #[serde(default)]
    pub name: String,
    pub area: Vec<Area>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub protect: Vec<Protect>,
    /// What it means to the picture.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub meaning: String,
    #[serde(default = "medium")]
    pub confidence: Certainty,
    pub picture: String,
}

/// A decision and its reason, for the person to read later. Not a log of thoughts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Decision {
    pub what: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
}

/// How the work ended.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    /// "delivered", "noEdit" or "stopped".
    pub result: String,
    pub summary: String,
    /// Whether the final state was looked at before saying so.
    pub seen: bool,
    pub picture: String,
}

/// Everything remembered about a photograph.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub magicpic_photo: u32,
    /// Fingerprint of the picture when the record was begun.
    pub source: String,
    pub canvases: Vec<Canvas>,
    pub brief: Brief,
    #[serde(default)]
    pub observations: Vec<Observation>,
    #[serde(default)]
    pub elements: Vec<Element>,
    #[serde(default)]
    pub directions: Vec<super::plan::Direction>,
    #[serde(default)]
    pub plans: Vec<super::plan::Plan>,
    #[serde(default)]
    pub decisions: Vec<Decision>,
    #[serde(default)]
    pub verdicts: Vec<super::review::Verdict>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Outcome>,
}

impl Record {
    fn new(doc: &Document, picture: String) -> Self {
        Record {
            magicpic_photo: RECORD_VERSION,
            source: picture,
            canvases: vec![Canvas::of(doc, &[], Map::IDENTITY)],
            brief: Brief::default(),
            observations: Vec::new(),
            elements: Vec::new(),
            directions: Vec::new(),
            plans: Vec::new(),
            decisions: Vec::new(),
            verdicts: Vec::new(),
            outcome: None,
        }
    }

    /// The map from `doc`'s canvas to source pixels, if the record knows that canvas.
    pub fn to_source(&self, doc: &Document) -> Option<Map> {
        let sized = |c: &&Canvas| (c.width, c.height) == (doc.size.width, doc.size.height);
        let mut known = self.canvases.iter().rev().filter(sized).peekable();
        known.peek()?;
        let look = canvas_look(doc, &super::plan::ours(doc, self));
        // The most alike, the newest among equals.
        let mut best: Option<(f32, Map)> = None;
        for c in known {
            let k = alike(&c.look, &look);
            if k >= SAME_CANVAS && best.is_none_or(|(b, _)| k > b) {
                best = Some((k, c.to_source));
            }
        }
        best.map(|(_, m)| m)
    }

    /// The map from source pixels to `doc`'s canvas.
    pub fn from_source(&self, doc: &Document) -> Option<Map> {
        self.to_source(doc)?.inverse()
    }

    pub fn element(&self, id: &str) -> Option<&Element> {
        self.elements.iter().find(|e| e.id == id)
    }

    pub fn decide(&mut self, what: impl Into<String>, why: impl Into<String>) {
        self.decisions.push(Decision { what: clip_text(&what.into(), MAX_TEXT), why: clip_text(&why.into(), MAX_TEXT) });
        let extra = self.decisions.len().saturating_sub(MAX_ITEMS);
        self.decisions.drain(..extra);
    }

    /// The part a person reads in the Notes panel.
    fn summary(&self) -> String {
        let mut t = String::from("Notes on this photograph (kept by MagicPic; delete the note to forget them).");
        if !self.brief.request.is_empty() {
            t.push_str(&format!("\nAsked for: {}", self.brief.request));
        }
        for s in self.brief.said.iter().rev().take(3).rev() {
            t.push_str(&format!("\nThen: {}", s.words));
        }
        let protected: Vec<&str> =
            self.elements.iter().filter(|e| !e.protect.is_empty()).map(|e| if e.name.is_empty() { e.id.as_str() } else { e.name.as_str() }).collect();
        if !protected.is_empty() {
            t.push_str(&format!("\nProtected: {}", protected.join(", ")));
        }
        for d in self.decisions.iter().rev().take(8).rev() {
            t.push_str(&format!("\n- {}{}", d.what, if d.why.is_empty() { String::new() } else { format!(" ({})", d.why) }));
        }
        t
    }

    fn to_text(&self) -> Result<String> {
        let json = serde_json::to_string(self).map_err(|e| EngineError::Other(e.to_string()))?;
        Ok(format!("{}{MARK}{json}", self.summary()))
    }
}

/// Whether `n` is the note that holds a record.
pub(crate) fn is_record(n: &Note) -> bool {
    n.author == NOTE_AUTHOR && n.text.contains(MARK)
}

/// The readable part of a record note, without its data.
pub(crate) fn readable(n: &Note) -> Option<&str> {
    is_record(n).then(|| n.text.rsplit_once(MARK).map_or(n.text.as_str(), |(t, _)| t))
}

/// The record stored in `doc`, if it has one. One that cannot be read is an error, never a
/// silent blank: writing over it would lose it.
pub(crate) fn load(doc: &Document) -> Result<Option<Record>> {
    let Some(n) = doc.notes.iter().find(|n| is_record(n)) else { return Ok(None) };
    // The last mark: the readable part above it holds the person's own words, the data no line breaks.
    let text = n.text.rsplit_once(MARK).map_or("", |(_, t)| t);
    let hint = "`photo.begin` with \"restart\": true starts a new one";
    let v: Value = serde_json::from_str(text).map_err(|e| EngineError::Other(format!("the photo record in this document can't be read ({e}); {hint}")))?;
    match v.get("magicpicPhoto").and_then(Value::as_u64) {
        Some(n) if n > u64::from(RECORD_VERSION) => {
            return Err(EngineError::Other(format!("the photo record in this document was written by a newer MagicPic (format {n}); update, or {hint}")));
        }
        Some(_) => {}
        None => return Err(EngineError::Other(format!("the photo record in this document can't be read (no version); {hint}"))),
    }
    let r: Record = serde_json::from_value(v).map_err(|e| EngineError::Other(format!("the photo record in this document can't be read ({e}); {hint}")))?;
    let sound = |m: &Map| m.0.iter().all(|v| v.is_finite()) && m.inverse().is_some();
    if r.canvases.is_empty() || !r.canvases.iter().all(|c| sound(&c.to_source)) {
        return Err(EngineError::Other(format!("the photo record in this document has no usable canvas; {hint}")));
    }
    let near = |a: &Area| a.bounds().is_none_or(|b| b.iter().all(|v| v.is_finite() && v.abs() < 1e7));
    let areas = r.elements.iter().flat_map(|e| &e.area).chain(r.observations.iter().flat_map(|o| &o.area));
    if !{ areas }.all(near) || r.elements.len() > MAX_ITEMS || r.observations.len() > MAX_ITEMS {
        return Err(EngineError::Other(format!("the photo record in this document names places no picture has; {hint}")));
    }
    Ok(Some(r))
}

/// The active document's record, or an error that says how to begin one.
pub(crate) fn need(s: &Session, cmd: &str) -> Result<Record> {
    let st = s.active().ok_or(EngineError::NoDocument)?;
    let mut r = load(&st.doc)?.ok_or_else(|| bad(cmd, "nothing is recorded about this photograph yet: call photo.begin first"))?;
    super::plan::reconcile(&mut r, &st.doc);
    Ok(r)
}

/// Store `r` in the active document. Not a history step; the picture is unchanged, so its
/// revision moves as a view-only change does and nothing is redrawn.
pub(crate) fn save(s: &mut Session, mut r: Record) -> Result<()> {
    let mut text = r.to_text()?;
    while text.len() > MAX_RECORD {
        // The newest plan and everything applied stay; undoing far back finds fewer old states.
        if let Some(p) = r.plans.iter_mut().filter(|p| p.versions.len() > 2).max_by_key(|p| p.versions.len()) {
            p.versions.remove(0);
        } else if let Some(i) = r.plans.iter().enumerate().position(|(i, p)| i + 1 < r.plans.len() && p.applied.is_empty()) {
            r.plans.remove(i);
        } else if r.directions.len() > 1 {
            r.directions.remove(0);
        } else if r.observations.len() > 1 {
            r.observations.remove(0);
        } else {
            return Err(EngineError::Other(format!("the photo record would be larger than {} KB; use fewer or shorter entries", MAX_RECORD / 1024)));
        }
        text = r.to_text()?;
    }
    let st = s.active_mut().ok_or(EngineError::NoDocument)?;
    put(st, Some(text));
    Ok(())
}

fn put(st: &mut DocState, text: Option<String>) {
    let doc = Arc::make_mut(&mut st.doc);
    let position = doc.notes.iter().find(|n| is_record(n)).map_or([0.0, 0.0], |n| n.position);
    let at = doc.notes.iter().position(|n| n.author == NOTE_AUTHOR);
    match (at, text) {
        (Some(i), Some(text)) => {
            if let Some(n) = doc.notes.get_mut(i) {
                n.text = text;
            }
        }
        (None, Some(text)) => doc.notes.push(Note { author: NOTE_AUTHOR.into(), text, position, ..Default::default() }),
        (Some(i), None) => {
            doc.notes.remove(i);
        }
        (None, None) => return,
    }
    st.revision += 1;
    st.view_revision += 1;
    st.last_damage = Some(magicpic_geom::Rect::EMPTY);
}

/// Stepping through history: the record stays as it is in `from`. History states hold whole
/// documents, and the record is not part of the picture a step changed. A step that took the
/// record out (deleting the note, removing private data) is the exception: undoing it brings the
/// record back, and redoing it takes it out again. Call this before anything else changes `to`.
pub(crate) fn carry_record(forgotten: &mut std::sync::Weak<Document>, from: &Arc<Document>, to: &mut Arc<Document>) {
    let now = from.notes.iter().find(|n| is_record(n));
    let then = to.notes.iter().find(|n| is_record(n));
    if now.map(|n| &n.text) == then.map(|n| &n.text) {
        return;
    }
    if now.is_none() {
        *forgotten = Arc::downgrade(from);
        return;
    }
    if then.is_none() && std::ptr::eq(forgotten.as_ptr(), Arc::as_ptr(to)) {
        return;
    }
    let now = now.cloned();
    let doc = Arc::make_mut(to);
    doc.notes.retain(|n| !is_record(n));
    doc.notes.extend(now);
}

// --- commands ------------------------------------------------------------------------------

/// The state every reply carries, so a caller can guard its next step.
pub(crate) fn here(st: &DocState) -> Value {
    json!({
        "id": st.doc.id.0, "name": st.doc.name, "revision": st.revision,
        "width": st.doc.size.width, "height": st.doc.size.height,
    })
}

const BEGIN: &str = "photo.begin";

/// Start (or update) the brief.
fn begin(s: &mut Session, p: &Value) -> Result<Value> {
    let mut keys = BRIEF_KEYS.to_vec();
    keys.extend(["restart", "said"]);
    known(BEGIN, p, &keys)?;
    let restart = opt::<bool>(BEGIN, p, "restart")?.unwrap_or(false);
    let said: Option<Said> = opt(BEGIN, p, "said")?;
    let picture = super::look::fingerprint(s)?;
    let st = s.active().ok_or(EngineError::NoDocument)?;
    let stored = if restart { None } else { load(&st.doc)? };
    let resumed = stored.is_some();
    let mut r = stored.unwrap_or_else(|| Record::new(&st.doc, picture.clone()));
    let mut changed = r.brief.update(BEGIN, p)?;
    if let Some(said) = said {
        r.brief.said.push(Said { words: clip_text(&said.words, MAX_TEXT), understood: clip_text(&said.understood, MAX_TEXT) });
        let extra = r.brief.said.len().saturating_sub(MAX_ITEMS);
        r.brief.said.drain(..extra);
        r.brief.version += 1;
        changed = true;
    }
    if !resumed || changed {
        r.outcome = None;
    }
    let brief = r.brief.clone();
    let taste = s.photo.taste.as_ref().map(|t| t.hints(brief.genre.as_deref()));
    let facts = super::look::facts(s)?;
    let next = super::guide::next_steps(&r, s);
    save(s, r)?;
    let st = s.active().ok_or(EngineError::NoDocument)?;
    Ok(json!({
        "resumed": resumed,
        "brief": brief,
        "picture": facts,
        "genre": brief.genre.as_deref().and_then(super::guide::genre).map(super::guide::genre_json),
        "taste": taste,
        "next": next,
        "document": here(st),
    }))
}

const ANNOTATE: &str = "photo.annotate";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewObservation {
    #[serde(default)]
    id: Option<String>,
    #[serde(default = "observed")]
    kind: Kind,
    text: String,
    #[serde(default, deserialize_with = "one_or_many")]
    area: Vec<Area>,
    #[serde(default)]
    basis: Option<String>,
    #[serde(default = "medium")]
    confidence: Certainty,
}

fn observed() -> Kind {
    Kind::Observed
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewElement {
    id: String,
    #[serde(default)]
    role: Option<Role>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default, deserialize_with = "one_or_many")]
    area: Vec<Area>,
    #[serde(default)]
    protect: Option<Vec<Protect>>,
    #[serde(default)]
    meaning: Option<String>,
    #[serde(default)]
    confidence: Option<Certainty>,
}

pub(crate) fn check_id(cmd: &str, id: &str) -> Result<()> {
    let ok = (1..=60).contains(&id.chars().count()) && id.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if ok { Ok(()) } else { Err(bad(cmd, format!("`{}` is not a usable id: 1 to 60 letters, digits, `-`, `_` or `.`", clip_text(id, 60)))) }
}

/// `areas` checked and turned into source pixels.
fn to_source_areas(cmd: &str, what: &str, areas: Vec<Area>, fraction: bool, r: &Record, doc: &Document) -> Result<Vec<Area>> {
    let map = r.to_source(doc).ok_or_else(|| {
        bad(cmd, "the canvas was changed outside the plan since the record began, so places can't be related to earlier ones: `photo.begin` with \"restart\": true starts again from this picture")
    })?;
    if areas.len() > 32 {
        return Err(bad(cmd, format!("{what}: at most 32 areas")));
    }
    let (w, h) = (f64::from(doc.size.width), f64::from(doc.size.height));
    areas
        .into_iter()
        .map(|a| {
            if let Area::Mask(v) = &a {
                super::mask::check(cmd, v)?;
                let v = if fraction { super::mask::from_fractions(v, w, h) } else { v.clone() };
                return Ok(Area::Mask(super::mask::mapped(&v, &map)));
            }
            let a = if fraction { a.scaled(w, h) } else { a };
            a.check(cmd, what, w, h)?;
            Ok(a.mapped(&map))
        })
        .collect()
}

pub(crate) fn fraction_param(cmd: &str, p: &Value) -> Result<bool> {
    match p.get("coords") {
        None | Some(Value::Null) => Ok(false),
        Some(Value::String(c)) if c == "pixels" => Ok(false),
        Some(Value::String(c)) if c == "fraction" => Ok(true),
        Some(_) => Err(bad(cmd, "`coords` must be \"pixels\" (document pixels) or \"fraction\" (0..1 of the canvas)")),
    }
}

/// Record what was seen, what plays which part, and what must be protected.
fn annotate(s: &mut Session, p: &Value) -> Result<Value> {
    known(ANNOTATE, p, &["observations", "elements", "remove", "coords"])?;
    let fraction = fraction_param(ANNOTATE, p)?;
    let observations: Vec<NewObservation> = opt(ANNOTATE, p, "observations")?.unwrap_or_default();
    let elements: Vec<NewElement> = opt(ANNOTATE, p, "elements")?.unwrap_or_default();
    let remove: Vec<String> = opt(ANNOTATE, p, "remove")?.unwrap_or_default();
    if observations.is_empty() && elements.is_empty() && remove.is_empty() {
        return Err(bad(ANNOTATE, "pass `observations`, `elements` or `remove`"));
    }
    let many = || bad(ANNOTATE, format!("at most {MAX_ITEMS} observations and {MAX_ITEMS} elements"));
    if observations.len() > MAX_ITEMS || elements.len() > MAX_ITEMS || remove.len() > 2 * MAX_ITEMS {
        return Err(many());
    }
    let mut r = need(s, ANNOTATE)?;
    let picture = super::look::fingerprint(s)?;
    let st = s.active().ok_or(EngineError::NoDocument)?;
    if !r.brief.vision && observations.iter().any(|o| o.kind == Kind::Observed && o.basis.as_deref().is_none_or(|b| !b.starts_with("measure"))) {
        return Err(bad(
            ANNOTATE,
            "the brief says nobody can look at images (vision: false), so nothing can be recorded as observed. Record what a measurement shows with \"basis\":\"measured: …\", or what the person told you as an interpretation",
        ));
    }
    for id in &remove {
        let n = r.observations.len() + r.elements.len();
        r.observations.retain(|o| o.id != *id);
        r.elements.retain(|e| e.id != *id);
        if r.observations.len() + r.elements.len() == n {
            return Err(bad(ANNOTATE, format!("nothing recorded has the id `{id}`")));
        }
    }
    let mut ids = Vec::new();
    for o in observations {
        check_texts(ANNOTATE, "observations", std::slice::from_ref(&o.text))?;
        let id = match o.id {
            Some(id) => id,
            None => (1..).map(|n| format!("o{n}")).find(|id| !r.observations.iter().any(|x| x.id == *id)).unwrap_or_default(),
        };
        check_id(ANNOTATE, &id)?;
        let area = to_source_areas(ANNOTATE, &format!("observation `{id}`"), o.area, fraction, &r, &st.doc)?;
        let new = Observation {
            id: id.clone(),
            kind: o.kind,
            text: o.text.trim().into(),
            area,
            basis: o.basis.map(|b| clip_text(&b, 200)),
            confidence: o.confidence,
            picture: picture.clone(),
        };
        match r.observations.iter_mut().find(|x| x.id == id) {
            Some(x) => *x = new,
            None => r.observations.push(new),
        }
        ids.push(id);
    }
    for e in elements {
        check_id(ANNOTATE, &e.id)?;
        let area = to_source_areas(ANNOTATE, &format!("element `{}`", e.id), e.area, fraction, &r, &st.doc)?;
        match r.elements.iter_mut().find(|x| x.id == e.id) {
            // Only what is given changes: a later look can sharpen one thing.
            Some(x) => {
                if !area.is_empty() {
                    x.area = area;
                    x.picture = picture.clone();
                }
                x.role = e.role.unwrap_or(x.role);
                if let Some(v) = e.name {
                    x.name = clip_text(&v, 200);
                }
                if let Some(v) = e.protect {
                    x.protect = v;
                }
                if let Some(v) = e.meaning {
                    x.meaning = clip_text(&v, MAX_TEXT);
                }
                x.confidence = e.confidence.unwrap_or(x.confidence);
            }
            None => {
                if area.is_empty() {
                    return Err(bad(ANNOTATE, format!("element `{}` needs an `area`", e.id)));
                }
                r.elements.push(Element {
                    id: e.id.clone(),
                    role: e.role.unwrap_or(Role::Unknown),
                    name: clip_text(&e.name.unwrap_or_default(), 200),
                    area,
                    protect: e.protect.unwrap_or_default(),
                    meaning: clip_text(&e.meaning.unwrap_or_default(), MAX_TEXT),
                    confidence: e.confidence.unwrap_or(Certainty::Medium),
                    picture: picture.clone(),
                });
            }
        }
        ids.push(e.id);
    }
    if r.observations.len() > MAX_ITEMS || r.elements.len() > MAX_ITEMS {
        return Err(many());
    }
    let counts = json!({"observations": r.observations.len(), "elements": r.elements.len()});
    let protected: Vec<Value> = r.elements.iter().filter(|e| !e.protect.is_empty()).map(|e| json!({"id": e.id, "protect": e.protect})).collect();
    save(s, r)?;
    let st = s.active().ok_or(EngineError::NoDocument)?;
    Ok(json!({"recorded": ids, "total": counts, "protected": protected, "document": here(st)}))
}

const STATUS: &str = "photo.status";

/// Where the work stands: enough for another client to go on with it.
fn status(s: &mut Session, p: &Value) -> Result<Value> {
    known(STATUS, p, &["full"])?;
    let full = opt::<bool>(STATUS, p, "full")?.unwrap_or(false);
    let picture = super::look::fingerprint(s)?;
    let st = s.active().ok_or(EngineError::NoDocument)?;
    let Some(mut r) = load(&st.doc)? else {
        return Ok(json!({"begun": false, "next": super::guide::first_steps(), "document": here(st)}));
    };
    super::plan::reconcile(&mut r, &st.doc);
    let map = r.from_source(&st.doc);
    let place = |areas: &[Area]| {
        map.map(|m| {
            areas
                .iter()
                .map(|a| match a {
                    Area::Mask(v) => Area::Mask(super::mask::mapped(v, &m)),
                    a => a.mapped(&m),
                })
                .collect::<Vec<_>>()
        })
    };
    let elements: Vec<Value> = r
        .elements
        .iter()
        .map(|e| json!({"id": e.id, "role": e.role, "name": e.name, "area": place(&e.area), "protect": e.protect, "meaning": e.meaning, "confidence": e.confidence}))
        .collect();
    let observations: Vec<Value> = r
        .observations
        .iter()
        .map(|o| json!({"id": o.id, "kind": o.kind, "text": o.text, "area": place(&o.area), "basis": o.basis, "confidence": o.confidence, "onThisPicture": o.picture == picture}))
        .collect();
    let plans: Vec<Value> = r.plans.iter().map(|plan| super::plan::status_json(plan, &st.doc, full)).collect();
    let mut out = json!({
        "begun": true,
        "brief": r.brief,
        "elements": elements,
        "observations": observations,
        "directions": r.directions.iter().map(|d| json!({"id": d.id, "name": d.name, "intention": d.intention, "operations": d.operations.len()})).collect::<Vec<_>>(),
        "plans": plans,
        "decisions": r.decisions,
        "outcome": r.outcome.as_ref().map(|o| json!({"result": o.result, "summary": o.summary, "seen": o.seen, "stillCurrent": o.picture == picture})),
        "pictureChangedSinceBegin": r.source != picture,
        "lookedAtCurrentState": super::review::looked(s, &picture),
        "next": super::guide::next_steps(&r, s),
        "document": here(st),
    });
    if map.is_none()
        && let Some(o) = out.as_object_mut()
    {
        o.insert(
            "warning".into(),
            json!("The canvas was changed outside a plan, so recorded places can't be shown on it (area: null). photo.begin with \"restart\": true starts again from this picture."),
        );
    }
    Ok(out)
}

pub(crate) fn specs() -> Vec<CommandSpec> {
    vec![
        spec(
            BEGIN,
            "Begin Photograph",
            r##"{"request":str (the person's own words),"language":str? (found for Vietnamese),"experience":"justDoIt|showMe|teachMe"="justDoIt","genre":id? (photo.guide),"purpose":str?,"audience":str?,"feeling":str?,"style":str?,"realism":"documentary|natural|polished|editorial|stylized"="natural","retouching":same="natural","output":str?,"keep":[str],"avoid":[str],"accept":["darkness|highlights|silhouette|blur|grain|colorCast|tilt|lowContrast|highContrast|vignette|texture|closeFrame|empty"] (deliberate choices a review must not call faults),"stated":[field names the person said themselves],"assumed":[{"what":str,"why":str?,"confidence":"low|medium|high"}],"questions":[str],"said":{"words":str,"understood":str}? (what the person answered to a result),"vision":bool=true (false: whoever edits cannot look at images),"restart":bool=false (drop the old record)} → {resumed,brief,picture:{measured facts},genre,taste,next:[str],document} (start here: keeps what the person asked for apart from what was assumed, in the document's record, a note saved with .pcraft and PSD; fields left out keep their value, null clears one; not a history step; the picture is unchanged)"##,
            begin,
        ),
        spec(
            ANNOTATE,
            "Annotate Photograph",
            r##"{"observations":[{"text":str,"kind":"observed|interpretation"="observed","area":area?,"basis":str? (the view or measurement it rests on),"confidence":"low|medium|high"="medium","id":str?}],"elements":[{"id":str ("face","window-light"),"role":"subject|secondary|supporting|background|light|negativeSpace|distraction|unknown","area":area,"name":str?,"protect":["light|warmth|color|texture|identity|darkness|content|highlights"]?,"meaning":str?,"confidence"?}] (an id already used updates that element: only given fields change),"remove":[id]?,"coords":"pixels|fraction"="pixels"} (area: {"box":[x,y,w,h]} | {"ellipse":[x,y,w,h]} | {"point":[x,y]} | {"polygon":[[x,y],…]} | {"mask":mask expression, see photo.mask}, or a list; document pixels, or 0..1 of the canvas) → {recorded:[id],total,protected,document} (stores what the VIEWER saw: MagicPic itself does not recognise content; record as observed only what was looked at; a review checks what is protected; needs photo.begin; not a history step)"##,
            annotate,
        ),
        spec(
            STATUS,
            "Photograph Status",
            r##"{"full":bool=false (plans with every parameter)} → {begun,brief,elements,observations,directions,plans:[{id,state:"planned|applied|partly|gone",operations}],decisions,outcome,pictureChangedSinceBegin,lookedAtCurrentState,next:[str],document} (where the work stands, with places on the present canvas; another client can go on from here; changes nothing)"##,
            status,
        ),
    ]
}
