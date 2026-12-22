//! Several photographs that belong together: how each one differs from the others, which were
//! taken in the same light, and what would bring one nearer to a reference.
//!
//! Numbers and groups, not a common preset: pictures taken in different light should stay so.

use magicpic_algo::photo::{self as measure, round};
use magicpic_doc::Document;
use serde_json::{Value, json};

use super::look::{self, unmeasurable};
use super::{bad, known, opt, spec};
use crate::commands::CommandSpec;
use crate::{Result, Session};

const SERIES: &str = "photo.series";
const MOST: usize = 24;

/// What a picture's treatment looks like in a few numbers.
#[derive(Clone, Copy, Debug, Default)]
struct Traits {
    middle: f32,
    dark_end: f32,
    light_end: f32,
    /// a and b of the near-greys, or of the whole when there are too few.
    tint: [f32; 2],
    chroma: f32,
}

impl Traits {
    fn of(doc: &Document) -> Result<(Traits, Vec<&'static str>)> {
        let shot = look::shot(SERIES, doc, None, 512)?;
        let p = shot.photo()?;
        let t = measure::tones(&p).map_err(unmeasurable)?;
        let c = measure::color_stats(&p).map_err(unmeasurable)?;
        let n = c.neutrals.iter().filter(|n| n.share > 0.01).fold((0.0, 0.0, 0.0), |s, n| (s.0 + n.a * n.share, s.1 + n.b * n.share, s.2 + n.share));
        let tint = if n.2 > 0.04 { [n.0 / n.2, n.1 / n.2] } else { [c.mean_a, c.mean_b] };
        let palette = measure::palette(&p, 4).map_err(unmeasurable)?.iter().map(|s| s.name).collect();
        Ok((Traits { middle: t.percentiles[3], dark_end: t.percentiles[1], light_end: t.percentiles[5], tint, chroma: c.mean_chroma }, palette))
    }
    fn list(&self) -> [f32; 6] {
        [self.middle, self.dark_end, self.light_end, self.tint[0] * 2.5, self.tint[1] * 2.5, self.chroma * 1.5]
    }
    fn apart(&self, o: &Traits) -> f32 {
        self.list().iter().zip(o.list()).map(|(a, b)| (a - b) * (a - b)).sum::<f32>().sqrt()
    }
    fn json(&self) -> Value {
        json!({"middle": round(self.middle, 1), "darkEnd": round(self.dark_end, 1), "lightEnd": round(self.light_end, 1), "greyTint": self.tint.map(|v| round(v, 1)), "chroma": round(self.chroma, 1)})
    }
}

/// How `a` differs from `b`, in words with numbers.
fn differences(a: &Traits, b: &Traits) -> Vec<String> {
    let mut v = Vec::new();
    let mut say = |d: f32, least: f32, more: &str, less: &str| {
        if d.abs() >= least {
            v.push(format!("{} by {}", if d > 0.0 { more } else { less }, round(d.abs(), 0)));
        }
    };
    say(a.middle - b.middle, 6.0, "lighter in the middle tones", "darker in the middle tones");
    say((a.light_end - a.dark_end) - (b.light_end - b.dark_end), 10.0, "more contrast", "less contrast");
    say(a.tint[1] - b.tint[1], 3.0, "warmer (yellower greys)", "cooler (bluer greys)");
    say(a.tint[0] - b.tint[0], 3.0, "more magenta", "greener");
    say(a.chroma - b.chroma, 6.0, "stronger colour", "calmer colour");
    v
}

fn median(mut v: Vec<f32>) -> f32 {
    v.sort_by(f32::total_cmp);
    v.get(v.len() / 2).copied().unwrap_or(0.0)
}

fn series(s: &mut Session, p: &Value) -> Result<Value> {
    known(SERIES, p, &["documents", "reference", "sheet", "maxSide", "format", "quality"])?;
    let open = s.documents().len();
    let index = |i: u64| usize::try_from(i).ok().filter(|i| *i < open).ok_or_else(|| bad(SERIES, format!("no document at index {i} ({open} open)")));
    let wanted: Vec<usize> = match opt::<Vec<u64>>(SERIES, p, "documents")? {
        Some(v) => v.into_iter().map(index).collect::<Result<_>>()?,
        None => (0..open).collect(),
    };
    let reference = opt::<u64>(SERIES, p, "reference")?.map(index).transpose()?;
    if wanted.is_empty() || wanted.len() > MOST {
        return Err(bad(SERIES, format!("1 to {MOST} documents at a time")));
    }
    let sheet = opt::<bool>(SERIES, p, "sheet")?.unwrap_or(true);
    let side = super::number(SERIES, p, "maxSide", 320.0, 64.0, 640.0)? as u32;
    let mut traits = Vec::new();
    let mut cells = Vec::new();
    for &i in &wanted {
        let Some(st) = s.documents().get(i) else { continue };
        traits.push((i, st.doc.name.clone(), Traits::of(&st.doc)?));
        if sheet {
            cells.push(look::display(SERIES, s, &st.doc, None, side)?);
        }
    }
    let anchor = match reference {
        Some(i) => Traits::of(&s.documents().get(i).ok_or(crate::EngineError::NoDocument)?.doc)?.0,
        None => {
            let m = |f: &dyn Fn(&Traits) -> f32| median(traits.iter().map(|t| f(&t.2.0)).collect());
            Traits {
                middle: m(&|t| t.middle),
                dark_end: m(&|t| t.dark_end),
                light_end: m(&|t| t.light_end),
                tint: [m(&|t| t.tint[0]), m(&|t| t.tint[1])],
                chroma: m(&|t| t.chroma),
            }
        }
    };
    // Pictures near one another count as one light: each joins the first group it is close to.
    let mut groups: Vec<(Traits, Vec<usize>)> = Vec::new();
    for (i, _, (t, _)) in &traits {
        match groups.iter_mut().find(|g| g.0.apart(t) < 24.0) {
            Some(g) => g.1.push(*i),
            None => groups.push((*t, vec![*i])),
        }
    }
    let pictures: Vec<Value> = traits
        .iter()
        .enumerate()
        .map(|(n, (i, name, (t, palette)))| {
            json!({
                "number": n + 1, "document": i, "name": name, "traits": t.json(), "mainColors": palette,
                "group": groups.iter().position(|g| g.1.contains(i)).map(|g| g + 1),
                "comparedWith": if reference.is_some() { "the reference" } else { "the middle of the series" },
                "differs": differences(t, &anchor), "standsApart": t.apart(&anchor) > 34.0,
            })
        })
        .collect();
    let mut v = json!({
        "pictures": pictures,
        "groups": groups.iter().enumerate().map(|(n, g)| json!({"group": n + 1, "documents": g.1})).collect::<Vec<_>>(),
        "reference": reference,
        "advice": [
            "Develop one picture of each group first, then give the others their own values: the same intention, not the same numbers",
            "A picture that stands apart may be the evening after the afternoon. Bring it nearer only if the difference is an accident",
            "Each document is its own edit and its own undo; there is no undo across a series",
        ],
    });
    if sheet {
        let image = super::view::sheet_json(p, SERIES, &cells)?;
        if let (Some(v), Some(i)) = (v.as_object_mut(), image.as_object()) {
            v.extend(i.clone());
        }
    }
    Ok(v)
}

pub(crate) fn specs() -> Vec<CommandSpec> {
    vec![spec(
        SERIES,
        "Compare Series",
        r##"{"documents":[index]?=all open (1..24),"reference":document index? (a picture whose look is wanted),"sheet":bool=true,"maxSide":64..640=320 (each picture),"format":"png|jpeg"="png","quality":1..100=85} → {mime,base64,width,height (one numbered sheet),pictures:[{number,document,name,traits,mainColors,group,differs:[str],standsApart}],groups:[{group,documents}],advice} (how pictures of a series differ in tone, contrast and colour from their middle or from a reference; groups share a light; changes nothing)"##,
        series,
    )]
}
