//! Contact sheets for choosing among many photographs.
//!
//! A sheet shows the pictures and states measured facts that help find near-duplicates and
//! technical trouble. It never rejects or ranks: a blurred picture may be the one that matters,
//! and only the viewer can say so. The document given to [`Thumb::of`] is not kept.

use magicpic_algo::photo::{self as measure, round};
use magicpic_doc::Document;
use serde_json::{Value, json};

use super::look::{self, unmeasurable};
use crate::{Result, Session};

/// Most pictures on one sheet.
pub const MOST: usize = 24;
const SHEET: &str = "contact sheet";
/// How many of the 64 pattern bits may differ between two frames of one moment.
const SAME: u32 = 7;
/// The same for frames taken within seconds of one another: the subject moved.
const BURST: u32 = 18;
const BURST_SECONDS: i64 = 3;

/// One picture reduced to what a sheet needs.
#[derive(Clone, Debug)]
pub struct Thumb {
    picture: (u32, u32, Vec<[f32; 4]>),
    size: [u32; 2],
    pattern: u64,
    middle: f32,
    /// The clearest part of the picture and where it is, as the 95th percentile of the edge
    /// response in a 6 × 6 grid of the reduced picture.
    focus: (f32, usize),
    overall: f32,
    direction: f32,
    white: f32,
    black: f32,
    taken: Option<String>,
}

const GRID: usize = 6;

impl Thumb {
    /// Memory it takes, for a cache.
    pub fn bytes(&self) -> usize {
        self.picture.2.len() * size_of::<[f32; 4]>()
    }

    /// Measured on a reduction of at most 1024 pixels, shown at `side`.
    pub fn of(s: &Session, doc: &Document, side: u32) -> Result<Thumb> {
        let shot = look::shot(SHEET, doc, None, 1024)?;
        let p = shot.photo()?;
        let t = measure::tones(&p).map_err(unmeasurable)?;
        let d = measure::detail(&p).map_err(unmeasurable)?;
        let grid = measure::focus_grid(&p, GRID, GRID);
        let focus = grid.iter().copied().enumerate().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap_or((0, 0.0));
        Ok(Thumb {
            picture: look::display(SHEET, s, doc, None, side.clamp(64, 640))?,
            size: [doc.size.width, doc.size.height],
            pattern: measure::pattern_hash(&p),
            middle: t.percentiles[3],
            focus: (focus.1, focus.0),
            overall: grid.iter().sum::<f32>() / grid.len().max(1) as f32,
            direction: d.direction,
            white: t.white.all,
            black: t.black.all,
            taken: doc.metadata.exif.as_ref().and_then(|e| magicpic_algo::exif::read(e).date_taken),
        })
    }

    /// Things worth a closer look, each with its number. Not reasons to reject.
    fn notes(&self) -> Vec<String> {
        let mut v = Vec::new();
        if self.focus.0 < 4.0 {
            v.push(format!("nothing in it is sharp at 1024 px (clearest part {}): blur, mist or a plain subject", round(self.focus.0, 1)));
        } else if !(0.45..=2.2).contains(&self.direction) {
            v.push(format!("detail runs mostly one way ({}): movement, or lines in the picture", round(self.direction, 2)));
        }
        if self.white > 0.05 {
            v.push(format!("{}% is pure white", round(self.white * 100.0, 1)));
        }
        if self.black > 0.08 {
            v.push(format!("{}% is pure black", round(self.black * 100.0, 1)));
        }
        v
    }

    fn json(&self) -> Value {
        const ROWS: [&str; 3] = ["top", "middle", "bottom"];
        const COLUMNS: [&str; 3] = ["left", "center", "right"];
        let (row, column) = (self.focus.1 / GRID * 3 / GRID, self.focus.1 % GRID * 3 / GRID);
        json!({
            "width": self.size[0], "height": self.size[1], "taken": self.taken,
            "middleLightness": round(self.middle, 0),
            "sharpest": {"response": round(self.focus.0, 1), "where": format!("{} {}", ROWS.get(row).unwrap_or(&""), COLUMNS.get(column).unwrap_or(&"")), "average": round(self.overall, 1)},
            "lookAt": self.notes(),
        })
    }
}

/// `YYYY:MM:DD HH:MM:SS` as seconds on some common scale.
fn seconds(taken: &str) -> Option<i64> {
    chrono::NaiveDateTime::parse_from_str(taken.trim_end_matches('\0').trim(), "%Y:%m:%d %H:%M:%S").ok().map(|t| t.and_utc().timestamp())
}

/// Pictures (by place in `all`) that belong together: `burst` when their times say so, else
/// `alike` when their patterns do.
fn groups(all: &[&Thumb]) -> Vec<(&'static str, Vec<usize>)> {
    let mut out: Vec<(&'static str, Vec<usize>)> = Vec::new();
    for (i, t) in all.iter().enumerate() {
        let joins = |j: usize| {
            let o = all.get(j)?;
            let far = measure::hash_distance(t.pattern, o.pattern);
            let near = t.taken.as_deref().and_then(seconds).zip(o.taken.as_deref().and_then(seconds)).is_some_and(|(a, b)| (a - b).abs() <= BURST_SECONDS);
            // A plain picture has no pattern to compare.
            let patterned = t.pattern.count_ones() > 3 || o.pattern.count_ones() > 3;
            if near && far <= BURST { Some("burst") } else { (patterned && far <= SAME && (t.middle - o.middle).abs() < 22.0).then_some("alike") }
        };
        // Compared with the last member too: a burst drifts.
        match out.iter_mut().find_map(|g| g.1.first().and_then(|j| joins(*j)).or_else(|| g.1.last().and_then(|j| joins(*j))).map(|k| (g, k))) {
            Some((g, kind)) => {
                g.0 = if g.1.len() == 1 || kind == "burst" { kind } else { g.0 };
                g.1.push(i);
            }
            None => out.push(("", vec![i])),
        }
    }
    out.retain(|g| g.1.len() > 1);
    out
}

/// One numbered sheet of `thumbs` (numbers from 1) with what was measured and which belong
/// together. `format` and `quality` as in `photo.view`.
pub fn sheet(thumbs: &[&Thumb], options: &Value) -> Result<Value> {
    let cells: Vec<_> = thumbs.iter().map(|t| t.picture.clone()).collect();
    let mut v = super::view::sheet_json(options, SHEET, &cells)?;
    if let Some(o) = v.as_object_mut() {
        o.insert(
            "pictures".into(),
            thumbs
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    let mut j = t.json();
                    j["number"] = json!(i + 1);
                    j
                })
                .collect(),
        );
        o.insert("belongTogether".into(), groups(thumbs).into_iter().map(|(kind, m)| {
            let clearest = m.iter().copied().max_by(|a, b| thumbs.get(*a).map(|t| t.focus.0).unwrap_or(0.0).total_cmp(&thumbs.get(*b).map(|t| t.focus.0).unwrap_or(0.0)));
            json!({"why": if kind == "burst" { "taken within seconds and alike" } else { "alike" }, "numbers": m.iter().map(|i| i + 1).collect::<Vec<_>>(), "sharpestDetail": clearest.map(|i| i + 1)})
        }).collect());
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(s: &Session, f: impl Fn(f32, f32) -> f32, taken: Option<&str>) -> Thumb {
        let mut t = Session::new();
        t.execute("file.new", json!({"width": 90, "height": 60})).unwrap();
        t.edit("x", |doc, _| {
            let fmt = doc.pixel_format();
            let v: Vec<_> = (0..60 * 90)
                .flat_map(|i| {
                    let v = f((i % 90) as f32, (i / 90) as f32);
                    magicpic_raster::from_rgba(&fmt, [v, v, v, 1.0])
                })
                .collect();
            let b = doc.bounds();
            crate::pixels_mut(&mut doc.layers[0])?.write_region(b, &v);
            doc.metadata.exif = taken.map(|d| {
                std::sync::Arc::new(magicpic_algo::exif::build(&magicpic_algo::exif::CameraInfo { date_taken: Some(d.into()), ..Default::default() }))
            });
            Ok(())
        })
        .unwrap();
        Thumb::of(s, &t.active().unwrap().doc.clone(), 128).unwrap()
    }

    #[test]
    fn like_pictures_are_found_and_nothing_is_ranked() {
        let s = Session::new();
        let scene = |shift: f32| move |x: f32, y: f32| 0.5 + 0.35 * ((x + shift) / 9.0).sin() * (y / 7.0).cos();
        let a = picture(&s, scene(0.0), Some("2026:05:01 10:00:00"));
        let b = picture(&s, scene(1.0), Some("2026:05:01 10:00:02"));
        let c = picture(&s, |x, y| 0.5 + 0.4 * (x / 30.0 + y / 11.0).cos(), Some("2026:05:01 11:00:00"));
        let d = picture(&s, scene(0.2), None);
        let v = sheet(&[&a, &b, &c, &d], &json!({"format": "jpeg"})).unwrap();
        assert_eq!(v["pictures"].as_array().unwrap().len(), 4);
        assert_eq!(v["pictures"][1]["taken"], "2026:05:01 10:00:02");
        assert_eq!(v["belongTogether"].as_array().unwrap().len(), 1, "{}", v["belongTogether"]);
        assert_eq!(v["belongTogether"][0]["numbers"], json!([1, 2, 4]));
        assert!(!v.to_string().contains("score") && !v.to_string().contains("reject"));
    }

    #[test]
    fn a_soft_picture_is_noted_not_rejected() {
        let s = Session::new();
        let soft = picture(&s, |x, _| 0.3 + x / 300.0, None);
        let v = sheet(&[&soft], &json!({})).unwrap();
        assert!(v["pictures"][0]["lookAt"][0].as_str().unwrap().contains("blur, mist"));
        assert_eq!(v["belongTogether"], json!([]));
    }
}
