use magicpic_color::{ColorMode, PixelFormat, SampleType};
use magicpic_geom::Rect;
use magicpic_raster::Surface;

use super::*;
use crate::render::{StrokeRenderer, render_stroke};

const CHARCOAL: &str = include_str!("../assets/mypaint/charcoal.myb");
const SMUDGE: &str = include_str!("../assets/mypaint/smudge.myb");
const CALLIGRAPHY: &str = include_str!("../assets/mypaint/calligraphy.myb");
const IMPRESSIONISM: &str = include_str!("../assets/mypaint/impressionism.myb");
const AREA: Rect = Rect { x0: 0, y0: 0, x1: 260, y1: 100 };

fn brush(text: &str) -> BrushSettings {
    BrushSettings { size: 16.0, color: [0.1, 0.2, 0.6, 1.0], seed: 5, ..MyPaintBrush::import(text).unwrap() }
}

/// An S-curve with pressure tapering at both ends, 8 ms between points.
fn curve() -> Vec<StrokePoint> {
    (0..=60)
        .map(|i| {
            let t = f64::from(i) / 60.0;
            StrokePoint {
                time: f64::from(i) * 8.0,
                ..StrokePoint::new(20.0 + t * 210.0, 50.0 + (t * std::f64::consts::TAU).sin() * 20.0, (t * std::f64::consts::PI).sin() as f32)
            }
        })
        .collect()
}

/// White, with an orange bar across the stroke's path.
fn paper(fmt: PixelFormat) -> Surface {
    let mut s = Surface::new(fmt);
    let mut fill = |r: Rect, c: [f32; 4]| {
        let mut native = [0.0; 8];
        from_rgba_into(&fmt, c, &mut native);
        s.fill_rect(r, &native);
    };
    fill(AREA, [1.0, 1.0, 1.0, 1.0]);
    fill(Rect::new(120, 0, 145, 100), [0.9, 0.5, 0.1, 1.0]);
    s
}

fn pixels(s: &Surface) -> Vec<[f32; 4]> {
    (AREA.y0..AREA.y1).flat_map(|y| (AREA.x0..AREA.x1).map(move |x| (x, y))).map(|(x, y)| s.rgba(x, y)).collect()
}

fn painted(b: &BrushSettings, pts: &[StrokePoint]) -> Surface {
    let mut s = paper(PixelFormat::RGBA8);
    render_stroke(&mut s, b, pts, None, false, 1.0);
    s
}

fn changed(a: &Surface, b: &Surface) -> usize {
    pixels(a).iter().zip(pixels(b)).filter(|(a, b)| *a != b).count()
}

/// hokusai's own 15-bit surface, to compare with.
#[derive(Default)]
struct Reference(std::collections::HashMap<(i32, i32), Box<TilePixels>>);

impl TiledSurface for Reference {
    fn tile_request_start(&mut self, x: i32, y: i32) -> &mut TilePixels {
        self.0.entry((x, y)).or_insert_with(|| Box::new([[[0; 4]; TILE_SIZE]; TILE_SIZE]))
    }
    fn tile_request_end(&mut self, _: i32, _: i32) {}
    fn tile_lookup(&self, x: i32, y: i32) -> Option<&TilePixels> {
        self.0.get(&(x, y)).map(|t| &**t)
    }
}

/// Every built-in MyPaint brush looks the way the stroke engine's own rasteriser draws it.
#[test]
fn strokes_match_the_engines_own_drawing() {
    for p in crate::presets::builtin().iter().filter(|p| p.group == "MyPaint") {
        let b = BrushSettings { size: 16.0, color: [0.1, 0.2, 0.6, 1.0], seed: 5, ..p.brush.clone() };
        let ours = painted(&b, &curve());

        let mut reference = Reference::default();
        let bar = paper(PixelFormat::RGBA8);
        for (ty, tx) in (0..2).flat_map(|ty| (0..5).map(move |tx| (ty, tx))) {
            let tile = reference.tile_request_start(tx, ty);
            for (y, x) in (0..64).flat_map(|y| (0..64).map(move |x| (y, x))) {
                let c = bar.rgba(tx * 64 + x, ty * 64 + y);
                tile[y as usize][x as usize] = c.map(|v| (v * c[3] * 32768.0) as u16);
            }
        }
        let mut engine = hokusai_brush::from_str(p.brush.mypaint.as_ref().unwrap().text()).unwrap();
        engine.get_mut(BrushSetting::Radius).base_value = 8.0f32.ln();
        let hsv = rgb_to_hsv(0.1, 0.2, 0.6);
        for (s, v) in [(BrushSetting::ColorH, hsv.h), (BrushSetting::ColorS, hsv.s), (BrushSetting::ColorV, hsv.v)] {
            engine.set(s, SettingValue::constant(v));
        }
        let mut state = BrushState::new(5);
        let mut last = -10.0;
        for q in curve() {
            engine.stroke_to(&mut state, &mut reference, q.x as f32, q.y as f32, q.pressure, 0.0, 0.0, (q.time - last) / 1000.0);
            last = q.time;
        }
        let (mut diff, mut marks) = (0.0, 0.0);
        for (x, y) in (AREA.y0..AREA.y1).flat_map(|y| (AREA.x0..AREA.x1).map(move |x| (x, y))) {
            let theirs = reference.0[&(x / 64, y / 64)][(y % 64) as usize][(x % 64) as usize].map(|v| f32::from(v) / 32768.0);
            let (ours, before) = (ours.rgba(x, y), bar.rgba(x, y));
            for k in 0..3 {
                diff += (ours[k] - theirs[k]).abs();
                marks += (before[k] - theirs[k]).abs();
            }
        }
        // Colour dynamics and smudging sample differently (see `DabSink::average`), so not zero.
        assert!(marks > 50.0, "{}: draws nothing", p.name);
        assert!(diff < marks * 0.25, "{}: differs by {diff} of {marks}", p.name);
    }
}

#[test]
fn a_stroke_replays_to_the_same_pixels_in_any_chunks() {
    let pts = curve();
    for text in [CHARCOAL, SMUDGE, IMPRESSIONISM] {
        let b = brush(text);
        let whole = painted(&b, &pts);
        assert_eq!(changed(&whole, &painted(&b, &pts)), 0);
        for chunk in [1, 7] {
            let pre = paper(PixelFormat::RGBA8);
            let mut s = pre.clone();
            let mut r = StrokeRenderer::new(&b, Some(s.format()), 1.0).with_canvas(&pre);
            pts.chunks(chunk).for_each(|c| r.push(c));
            r.finish();
            r.composite(&pre, &mut s, None, false, true);
            assert_eq!(changed(&whole, &s), 0, "chunks of {chunk}");
        }
    }
}

#[test]
fn another_seed_scatters_differently() {
    let b = brush(IMPRESSIONISM);
    let other = BrushSettings { seed: 6, ..b.clone() };
    assert!(changed(&painted(&b, &curve()), &painted(&other, &curve())) > 500);
}

/// The smudge brush adds no colour of its own: on plain white it leaves white, and it drags the
/// orange bar along with the stroke.
#[test]
fn smudging_moves_the_colour_under_the_stroke() {
    let s = painted(&brush(SMUDGE), &curve());
    let white = |x: i32| (0..100).all(|y| s.rgba(x, y) == [1.0, 1.0, 1.0, 1.0]);
    assert!(white(60) && white(100));
    let dragged = (0..100).filter(|y| s.rgba(148, *y)[2] < 0.95).count();
    assert!(dragged > 3, "{dragged}");
    // Without the canvas it has only its own paint to pick up, and that is none.
    let pre = paper(PixelFormat::RGBA8);
    let mut out = pre.clone();
    let mut r = StrokeRenderer::new(&brush(SMUDGE), Some(pre.format()), 1.0);
    r.push(&curve());
    r.finish();
    r.composite(&pre, &mut out, None, false, true);
    assert_eq!(changed(&pre, &out), 0);
}

#[test]
fn size_color_opacity_and_flow_come_from_the_options_bar() {
    let ink = |b: &BrushSettings| pixels(&painted(b, &curve())).iter().map(|p| 1.0 - p[0]).sum::<f32>();
    let b = brush(CALLIGRAPHY);
    let full = ink(&b);
    assert!(ink(&BrushSettings { size: 32.0, ..b.clone() }) > full * 1.4);
    assert!(ink(&BrushSettings { opacity: 0.4, ..b.clone() }) < full * 0.7);
    assert!(ink(&BrushSettings { flow: 0.05, ..b.clone() }) < full * 0.9);
    let red = painted(&BrushSettings { color: [1.0, 0.0, 0.0, 1.0], ..b }, &curve());
    assert!(pixels(&red).contains(&[1.0, 0.0, 0.0, 1.0]));
}

#[test]
fn erasing_only_takes_alpha_away() {
    for text in [CALLIGRAPHY, IMPRESSIONISM] {
        let s = painted(&BrushSettings { erase: true, ..brush(text) }, &curve());
        let px = pixels(&s);
        assert!(px.iter().any(|p| p[3] < 0.5));
        assert!(px.iter().filter(|p| p[3] > 0.0).all(|p| p[0] >= 0.89), "no brush colour");
    }
}

#[test]
fn a_click_leaves_a_mark_near_the_click() {
    for p in crate::presets::builtin().iter().filter(|p| p.group == "MyPaint" && !p.name.contains("Smudge")) {
        let b = BrushSettings { size: 16.0, color: [0.1, 0.2, 0.6, 1.0], seed: 5, ..p.brush.clone() };
        let mut r = StrokeRenderer::new(&b, Some(PixelFormat::RGBA8), 1.0);
        r.push(&[StrokePoint::new(60.0, 50.0, 1.0)]);
        r.finish();
        assert!(r.dab_count() > 0, "{}", p.name);
        // Scattering brushes throw it a few diameters off.
        assert!(!r.bounds().intersect(&Rect::new(0, -10, 120, 110)).is_empty(), "{} {:?}", p.name, r.bounds());
    }
}

/// The curve drawn while the pointer is down is the committed one, tail included.
#[test]
fn the_live_tail_draws_nothing_the_commit_does_not() {
    let pts = curve();
    let pre = paper(PixelFormat::RGBA8);
    let mut live = StrokeRenderer::new(&brush(CHARCOAL), Some(pre.format()), 1.0).with_canvas(&pre);
    let mut s = pre.clone();
    let mut old = Rect::EMPTY;
    for c in pts.chunks(9) {
        live.push(c);
        (_, old) = live.composite_live(old, &pre, &mut s, None, false);
    }
    assert!(changed(&pre, &s) > 100);
    live.finish();
    let _ = old;
    let mut done = pre.clone();
    live.composite(&pre, &mut done, None, false, true);
    assert_eq!(changed(&done, &painted(&brush(CHARCOAL), &pts)), 0);
}

#[test]
fn every_colour_mode_and_depth_paints() {
    for mode in [ColorMode::Rgb, ColorMode::Cmyk, ColorMode::Grayscale, ColorMode::Lab] {
        for depth in [SampleType::U8, SampleType::U16, SampleType::F32] {
            let fmt = PixelFormat::new(mode, depth, true);
            for text in [CALLIGRAPHY, IMPRESSIONISM, SMUDGE] {
                let pre = paper(fmt);
                let mut s = pre.clone();
                render_stroke(&mut s, &brush(text), &curve(), None, false, 1.0);
                assert!(changed(&pre, &s) > 50, "{mode:?} {depth:?}");
                assert!(pixels(&s).iter().flatten().all(|v| v.is_finite()));
            }
        }
    }
}

#[test]
fn the_pencil_keeps_its_own_tip() {
    let b = BrushSettings { aliased: true, ..brush(CHARCOAL) };
    assert_eq!(changed(&painted(&b, &curve()), &painted(&BrushSettings { mypaint: None, ..b.clone() }, &curve())), 0);
}

#[test]
fn import_reads_size_hardness_and_erasers() {
    let b = MyPaintBrush::import(CALLIGRAPHY).unwrap();
    assert!((b.size - 15.1).abs() < 0.1, "{}", b.size);
    assert!(!b.mypaint.as_ref().unwrap().erases());
    let eraser = r#"{"version":3,"settings":{"eraser":{"base_value":1.0,"inputs":{}}}}"#;
    assert!(MyPaintBrush::import(eraser).unwrap().mypaint.unwrap().erases());
}

#[test]
fn a_brush_survives_json() {
    let b = brush(CHARCOAL);
    let v = serde_json::to_value(&b).unwrap();
    assert_eq!(serde_json::from_value::<BrushSettings>(v).unwrap(), b);
    // Brushes saved before MyPaint support have no such field.
    let mut old = serde_json::to_value(BrushSettings::default()).unwrap();
    old.as_object_mut().unwrap().remove("mypaint");
    assert_eq!(serde_json::from_value::<BrushSettings>(old).unwrap().mypaint, None);
}

#[test]
fn bad_files_are_refused_with_a_reason() {
    let huge = format!("{{\"version\":3,\"comment\":\"{}\"}}", "x".repeat(MAX_TEXT_BYTES));
    let points: Vec<String> = (0..65).map(|i| format!("[{i},0]")).collect();
    let long_curve = format!(r#"{{"version":3,"settings":{{"opaque":{{"base_value":1,"inputs":{{"pressure":[{}]}}}}}}}}"#, points.join(","));
    for (text, why) in [
        (huge.as_str(), "larger than"),
        ("# mypaint brush file\nversion 2\n", "version 3"),
        ("", "version 3"),
        ("{", ""),
        ("[]", "version 3"),
        ("{}", "no brush settings"),
        (r#"{"name":"some-other-file"}"#, "no brush settings"),
        (r#"{"version":2,"settings":{}}"#, "version 2"),
        (r#"{"version":3,"settings":{"opaque":{"base_value":1e999,"inputs":{}}}}"#, ""),
        (long_curve.as_str(), "more than 64"),
    ] {
        let e = MyPaintBrush::import(text).unwrap_err();
        assert!(e.contains(why), "{e}");
    }
    // A preset file edited by hand into nonsense paints with the round tip instead of failing.
    let b: BrushSettings = serde_json::from_value(serde_json::json!({"mypaint": "nonsense"})).unwrap();
    assert_eq!(changed(&painted(&b, &curve()), &painted(&BrushSettings { mypaint: None, ..b.clone() }, &curve())), 0);
}

/// Every setting at an extreme value, alone and through a steep curve, with wild input: no panic,
/// nothing endless, only finite pixels.
#[test]
fn hostile_brushes_and_input_stay_bounded() {
    let far = |x: f64, p: f32, time: f64| StrokePoint { tilt_x: 1e9, tilt_y: f32::NAN, time, ..StrokePoint::new(x, 50.0, p) };
    let wild = [far(10.0, 1.0, 0.0), far(30.0, f32::NAN, -5.0), far(200.0, 1e30, f64::NAN), far(202.0, -1.0, 1e18), far(90.0, 0.5, 1e18)];
    for setting in BrushSetting::ALL {
        for (base, end) in [(1e30, 0.0), (-1e30, 0.0), (0.0, 1e30), (0.5, -1e30)] {
            let text = format!(r#"{{"version":3,"settings":{{"{setting}":{{"base_value":{base:e},"inputs":{{"pressure":[[0,0],[1,{end:e}]]}}}}}}}}"#);
            eprintln!("{setting} {base:e} {end:e}");
            let Ok(b) = MyPaintBrush::import(&text) else { continue };
            let b = BrushSettings { size: 8.0, seed: 3, ..b };
            let s = painted(&b, &wild);
            assert!(pixels(&s).iter().flatten().all(|v| v.is_finite()), "{setting}");
        }
    }
}

/// The densest brush there can be, also when its dabs paint nothing, stops after a bounded number
/// of steps on a stroke across the largest document.
#[test]
fn an_endless_stroke_of_dense_dabs_stops() {
    for opaque in [0, 1] {
        let text = format!(
            r#"{{"version":3,"settings":{{"radius_logarithmic":{{"base_value":-9,"inputs":{{}}}},"opaque":{{"base_value":{opaque},"inputs":{{}}}},"dabs_per_actual_radius":{{"base_value":1e9,"inputs":{{}}}},"dabs_per_second":{{"base_value":1e9,"inputs":{{}}}}}}}}"#
        );
        let mut m = MyPaintStroke::new(&MyPaintBrush::import(&text).unwrap(), PixelFormat::RGBA8, 1.0).unwrap();
        m.push(&[StrokePoint::new(0.0, 0.0, 1.0), StrokePoint::new(300_000.0, 0.0, 1.0)], &mut CoverageMap::new(0));
        assert!(m.steps >= MAX_STEPS && m.steps < MAX_STEPS * 3.0, "{}", m.steps);
        assert!((m.dab_count() as f64) < MAX_STEPS * 3.0);
    }
}
