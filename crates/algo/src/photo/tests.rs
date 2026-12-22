use super::*;

/// A picture from a function of (x, y) giving Lab; the encoded values only matter at the ends.
struct Pic {
    w: usize,
    h: usize,
    rgb: Vec<[f32; 4]>,
    lab: Vec<[f32; 4]>,
}

impl Pic {
    fn new(w: usize, h: usize, f: impl Fn(usize, usize) -> [f32; 3]) -> Self {
        let lab: Vec<[f32; 4]> = (0..w * h).map(|i| f(i % w, i / w)).map(|[l, a, b]| [l, a, b, 1.0]).collect();
        let rgb = lab.iter().map(|q| [q[0] / 100.0, q[0] / 100.0, q[0] / 100.0, 1.0]).collect();
        Self { w, h, rgb, lab }
    }
    fn photo(&self) -> Photo<'_> {
        Photo::new(self.w, self.h, &self.rgb, &self.lab).unwrap()
    }
}

/// Repeatable noise, -1..1.
fn noise(x: usize, y: usize) -> f32 {
    let mut v = (x as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (y as u64).wrapping_mul(0xc2b2_ae3d_27d4_eb4f);
    v ^= v >> 31;
    v = v.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    v ^= v >> 29;
    (v % 20_001) as f32 / 10_000.0 - 1.0
}

#[test]
fn sizes_that_do_not_agree_and_empty_pictures_are_errors() {
    let px = [[0.0; 4]; 6];
    assert_eq!(Photo::new(4, 2, &px, &px).err(), Some(PhotoError::Size));
    assert_eq!(Photo::new(0, 0, &[], &[]).err(), Some(PhotoError::Size));
    assert_eq!(Photo::new(usize::MAX, 2, &px, &px).err(), Some(PhotoError::Size));
    let clear = Photo::new(3, 2, &px, &px).unwrap();
    assert_eq!(tones(&clear).err(), Some(PhotoError::Empty));
    assert_eq!(palette(&clear, 4).err(), Some(PhotoError::Empty));
    assert_eq!(light(&clear).err(), Some(PhotoError::Empty));
    assert_eq!(attention(&clear).err(), Some(PhotoError::Empty));
    assert_eq!(change(&clear, &clear, None).err(), Some(PhotoError::Empty));
    let one = Pic::new(1, 1, |_, _| [50.0, 0.0, 0.0]);
    assert!(tones(&one.photo()).is_ok() && light(&one.photo()).is_ok() && attention(&one.photo()).is_ok());
    assert_eq!(detail(&one.photo()).err(), Some(PhotoError::Size));
    assert_eq!(pattern_hash(&one.photo()), 0);
}

#[test]
fn non_finite_pixels_do_not_spoil_a_measurement() {
    let mut p = Pic::new(40, 30, |x, _| [x as f32 * 2.0, 5.0, 5.0]);
    p.lab[7] = [f32::NAN, f32::INFINITY, 0.0, 1.0];
    let t = tones(&p.photo()).unwrap();
    assert!(t.percentiles.iter().all(|v| v.is_finite()) && t.mean.is_finite());
    let m = attention(&p.photo()).unwrap();
    assert!(m.iter().all(|v| v.is_finite()));
    assert!(color_stats(&p.photo()).unwrap().mean_chroma.is_finite());
}

#[test]
fn a_flat_white_area_is_told_from_a_bright_one_that_holds_tone() {
    // Left third pure white, middle third very bright but not at the end, the rest mid-grey.
    let p = Pic::new(90, 30, |x, _| {
        [
            if x < 30 {
                100.0
            } else if x < 60 {
                96.0
            } else {
                50.0
            },
            0.0,
            0.0,
        ]
    });
    let t = tones(&p.photo()).unwrap();
    assert!((t.white.all - 1.0 / 3.0).abs() < 0.01);
    assert!(t.white.flat > 0.28 && t.white.flat < t.white.all);
    assert!((t.light_with_detail - 1.0 / 3.0).abs() < 0.01);
    assert_eq!(t.black.all, 0.0);
    // Single specks at the end of the scale are not a flat area.
    let q = Pic::new(60, 60, |x, y| [if x % 6 == 0 && y % 6 == 0 { 100.0 } else { 60.0 }, 0.0, 0.0]);
    let t = tones(&q.photo()).unwrap();
    assert!(t.white.all > 0.02 && t.white.flat == 0.0);
}

#[test]
fn the_palette_finds_the_colours_their_shares_and_their_places() {
    // Grey everywhere, a red patch in the upper right.
    let p = Pic::new(100, 100, |x, y| if x >= 80 && y < 20 { [45.0, 60.0, 40.0] } else { [60.0, 0.0, 0.0] });
    let c = palette(&p.photo(), 4).unwrap();
    assert_eq!(c.len(), 2, "{c:?}");
    assert_eq!((c[0].name, c[1].name), ("grey", "red"));
    assert!((c[1].share - 0.04).abs() < 0.01);
    assert!(c[1].center[0] > 0.85 && c[1].center[1] < 0.15 && c[1].spread < 0.1);
    assert_eq!(c, palette(&p.photo(), 4).unwrap());
}

#[test]
fn neutrals_report_a_tint_by_tonal_zone() {
    // Warm highlights over neutral shadows: the light is warm, the shadows are not.
    let p = Pic::new(60, 60, |x, _| if x < 30 { [20.0, 0.0, 0.0] } else { [80.0, 3.0, 9.0] });
    let c = color_stats(&p.photo()).unwrap();
    assert!(c.neutrals[0].b.abs() < 0.1 && (c.neutrals[2].b - 9.0).abs() < 0.1);
    assert_eq!(c.neutrals[1].share, 0.0);
}

#[test]
fn light_reports_the_brighter_side() {
    let at = |f: &dyn Fn(usize, usize) -> f32| light(&Pic::new(120, 80, |x, y| [f(x, y), 0.0, 0.0]).photo()).unwrap();
    let left = at(&|x, _| 80.0 - x as f32 * 0.5);
    assert!((left.brighter_towards - 180.0).abs() < 3.0 && left.fit > 0.95, "{left:?}");
    assert!((40.0..70.0).contains(&left.fall) && left.brightest_at[0] < 0.2);
    let top = at(&|_, y| 80.0 - y as f32 * 0.5);
    assert!((top.brighter_towards - 90.0).abs() < 3.0, "{top:?}");
    let even = at(&|_, _| 50.0);
    assert!(even.fall.abs() < 1e-3);
    // A pool of light in the middle has no side.
    let pool = at(&|x, y| 90.0 - ((x as f32 - 60.0).hypot(y as f32 - 40.0)));
    assert!(pool.fit < 0.2 && pool.center_minus_edge > 10.0, "{pool:?}");
}

#[test]
fn a_small_red_sign_pulls_more_than_a_quiet_scene_and_says_why() {
    let p = Pic::new(200, 140, |x, y| if (170..190).contains(&x) && (20..36).contains(&y) { [45.0, 62.0, 45.0] } else { [55.0 + noise(x, y), 2.0, 4.0] });
    let map = attention(&p.photo()).unwrap();
    let found = places(&p.photo(), &map, 5).unwrap();
    let first = &found[0];
    let [x, y, w, h] = first.rect;
    assert!(x < 0.9 && x + w > 0.9 && y < 0.2 && y + h > 0.2, "{first:?}");
    assert!(first.pull.color > 20.0 && first.pull.saturation > 20.0, "{first:?}");
    assert!(places(&p.photo(), &map[1..], 5).is_err());
}

#[test]
fn noise_and_blur_are_measured() {
    let edges = |x: usize| if (x / 20).is_multiple_of(2) { 30.0 } else { 70.0 };
    let clean = Pic::new(160, 160, |x, _| [edges(x), 0.0, 0.0]);
    let grainy = Pic::new(160, 160, |x, y| [edges(x) + 3.0 * noise(x, y), 0.0, 0.0]);
    let (c, g) = (detail(&clean.photo()).unwrap(), detail(&grainy.photo()).unwrap());
    // Uniform noise of ±3 has a deviation of 3/√3 = 1.73.
    assert!(c.noise < 0.05 && (1.2..2.2).contains(&g.noise), "{c:?} {g:?}");
    let soft = Pic::new(160, 160, |x, _| [50.0 + 20.0 * (x as f32 / 6.4).sin(), 0.0, 0.0]);
    assert!(detail(&soft.photo()).unwrap().sharpness < c.sharpness * 0.5);
    let blocky = Pic::new(160, 160, |x, y| [50.0 + 3.0 * noise(x / 8, y / 8) + 0.3 * noise(x, y), 0.0, 0.0]);
    assert!(detail(&blocky.photo()).unwrap().blocking > 1.8);
}

#[test]
fn an_unchanged_picture_reports_no_change() {
    let p = Pic::new(80, 60, |x, y| [40.0 + (x + y) as f32 * 0.2 + noise(x, y), 10.0, -8.0]);
    let c = change(&p.photo(), &p.photo(), None).unwrap();
    assert_eq!((c.mean_delta_e, c.max_delta_e, c.changed, c.halo, c.hard_edge), (0.0, 0.0, 0.0, 0.0, 0.0));
    assert!((c.contrast - 1.0).abs() < 1e-6 && (c.texture - 1.0).abs() < 1e-6 && (c.chroma - 1.0).abs() < 1e-6);
}

#[test]
fn smoothing_flattening_and_hard_masks_each_show_in_their_own_number() {
    let base = |x: usize, y: usize| 50.0 + 25.0 * (x as f32 / 30.0).sin() + 2.0 * noise(x, y);
    let before = Pic::new(200, 150, |x, y| [base(x, y), 12.0, 12.0]);
    // Texture smoothed away.
    let smooth = Pic::new(200, 150, |x, _| [50.0 + 25.0 * (x as f32 / 30.0).sin(), 12.0, 12.0]);
    let c = change(&before.photo(), &smooth.photo(), None).unwrap();
    assert!(c.texture < 0.4 && (c.contrast - 1.0).abs() < 0.1, "{c:?}");
    // Overall contrast halved, texture boosted: the flattened look.
    let hdr = Pic::new(200, 150, |x, y| [50.0 + 12.0 * (x as f32 / 30.0).sin() + 5.0 * noise(x, y), 12.0, 12.0]);
    let c = change(&before.photo(), &hdr.photo(), None).unwrap();
    assert!(c.contrast < 0.75 && c.local_contrast > 1.5, "{c:?}");
    // A hard rectangle of +12 L* on smooth ground.
    let boxed = Pic::new(200, 150, |x, y| [base(x, y) + if (60..140).contains(&x) && (40..110).contains(&y) { 12.0 } else { 0.0 }, 12.0, 12.0]);
    let hard = change(&before.photo(), &boxed.photo(), None).unwrap();
    // The same change, feathered.
    let soft = Pic::new(200, 150, |x, y| [base(x, y) + 12.0 * (1.0 - ((x as f32 - 100.0).hypot(y as f32 - 75.0) / 70.0)).clamp(0.0, 1.0), 12.0, 12.0]);
    let soft = change(&before.photo(), &soft.photo(), None).unwrap();
    assert!(hard.hard_edge > 0.005 && soft.hard_edge < hard.hard_edge / 10.0, "{hard:?} {soft:?}");
    assert!((c_at(&hard)[0] - 0.5).abs() < 0.25 && (c_at(&hard)[1] - 0.5).abs() < 0.3, "{hard:?}");
    // Warmer, more colourful.
    let warm = Pic::new(200, 150, |x, y| [base(x, y), 14.0, 22.0]);
    let c = change(&before.photo(), &warm.photo(), None).unwrap();
    assert!((c.b - 10.0).abs() < 0.01 && c.chroma > 1.4 && c.hue > 5.0, "{c:?}");
}

#[test]
fn a_change_can_be_measured_in_one_area() {
    let before = Pic::new(100, 100, |_, _| [50.0, 0.0, 0.0]);
    let after = Pic::new(100, 100, |x, _| [if x < 50 { 50.0 } else { 70.0 }, 0.0, 0.0]);
    let left: Vec<f32> = (0..10_000).map(|i| f32::from(u8::from(i % 100 < 50))).collect();
    assert_eq!(change(&before.photo(), &after.photo(), Some(&left)).unwrap().lightness, 0.0);
    assert!((change(&before.photo(), &after.photo(), None).unwrap().lightness - 10.0).abs() < 1e-3);
    assert_eq!(change(&before.photo(), &after.photo(), Some(&left[1..])).err(), Some(PhotoError::Size));
    assert_eq!(change(&before.photo(), &after.photo(), Some(&vec![0.0; 10_000])).err(), Some(PhotoError::Empty));
}

#[test]
fn a_halo_along_an_edge_is_not_mistaken_for_a_tone_change() {
    // Dark ground against a bright sky.
    let before = Pic::new(240, 200, |_, y| [if y < 100 { 80.0 } else { 25.0 }, 0.0, 0.0]);
    let tone = Pic::new(240, 200, |_, y| [if y < 100 { 78.0 } else { 45.0 }, 0.0, 0.0]);
    let glow = Pic::new(240, 200, |_, y| {
        let d = (y as f32 - 100.0).abs();
        [if y < 100 { 80.0 + 14.0 * (-d / 6.0).exp() } else { 25.0 }, 0.0, 0.0]
    });
    let (t, g) = (change(&before.photo(), &tone.photo(), None).unwrap(), change(&before.photo(), &glow.photo(), None).unwrap());
    assert!(t.halo < 0.3 && g.halo > 1.0, "{} {}", t.halo, g.halo);
}

#[test]
fn a_mask_is_described_against_the_picture_under_it() {
    let p = Pic::new(100, 80, |x, _| [if x < 50 { 30.0 } else { 70.0 }, 0.0, 0.0]);
    let on_edge: Vec<f32> = (0..8000).map(|i| f32::from(u8::from(i % 100 < 50))).collect();
    let off_edge: Vec<f32> = (0..8000).map(|i| f32::from(u8::from(i % 100 < 20))).collect();
    let (a, b) = (mask_stats(&p.photo(), &on_edge).unwrap(), mask_stats(&p.photo(), &off_edge).unwrap());
    assert!((a.coverage - 0.5).abs() < 1e-6 && a.soft == 0.0 && a.pieces == 1);
    assert!(a.follows_edges > 0.95 && b.follows_edges < 0.05);
    let none = mask_stats(&p.photo(), &vec![0.0; 8000]).unwrap();
    assert_eq!((none.coverage, none.pieces, none.bounds), (0.0, 0, [0.0; 4]));
}

#[test]
fn near_duplicates_have_close_hashes_and_other_pictures_do_not() {
    let scene = |x: usize, y: usize| 50.0 + 30.0 * ((x as f32 / 17.0).sin() * (y as f32 / 11.0).cos());
    let a = Pic::new(160, 120, |x, y| [scene(x, y), 0.0, 0.0]);
    let b = Pic::new(160, 120, |x, y| [scene(x + 1, y) + 4.0 + noise(x, y), 0.0, 0.0]);
    let other = Pic::new(160, 120, |x, y| [50.0 + 30.0 * ((x as f32 / 40.0 + y as f32 / 9.0).sin()), 0.0, 0.0]);
    let h = |p: &Pic| pattern_hash(&p.photo());
    assert!(hash_distance(h(&a), h(&b)) <= 6, "{}", hash_distance(h(&a), h(&b)));
    assert!(hash_distance(h(&a), h(&other)) > 14, "{}", hash_distance(h(&a), h(&other)));
}

#[test]
fn the_focus_grid_shows_where_detail_is() {
    let p = Pic::new(120, 90, |x, y| [50.0 + if x < 40 { 20.0 * noise(x, y) } else { 0.0 }, 0.0, 0.0]);
    let g = focus_grid(&p.photo(), 3, 3);
    assert_eq!(g.len(), 9);
    assert!(g[0] > 10.0 && g[1] < 1.0 && g[5] < 1.0);
}

#[test]
fn aspects_are_read_as_people_write_them() {
    assert_eq!(Aspect::parse("4:5"), Some(Aspect(0.8)));
    assert_eq!(Aspect::parse(" 16 / 9 ").map(|a| (a.0 * 1000.0).round()), Some(1778.0));
    assert_eq!(Aspect::parse("square"), Some(Aspect(1.0)));
    for bad in ["", "4:0", "0:4", "abc", "nan", "1:-2", "1e9"] {
        assert_eq!(Aspect::parse(bad), None, "{bad}");
    }
}

fn c_at(c: &Change) -> [f32; 2] {
    c.hard_edge_at
}

/// Found on a photograph: a rectangle lifted by 4 L* with a soft border of ten pixels glowed
/// around a rocket on a plain evening sky, and no pixel-to-pixel step gave it away.
#[test]
fn a_softly_edged_box_on_a_plain_sky_is_seen_and_a_change_of_the_whole_is_not() {
    let sky = |x: usize, y: usize| 18.0 + y as f32 * 0.03 + 0.8 * noise(x, y);
    let tower = |x: usize| (300..330).contains(&x);
    let before = Pic::new(640, 420, |x, y| if tower(x) { [80.0, 2.0, 8.0] } else { [sky(x, y), 0.0, -24.0] });
    let ramp = |d: f32| (d / 10.0).clamp(0.0, 1.0);
    let glow = |x: usize, y: usize| {
        let (x, y) = (x as f32, y as f32);
        ramp(x - 270.0).min(ramp(360.0 - x)).min(ramp(y - 100.0))
    };
    let boxed = Pic::new(640, 420, |x, y| if tower(x) { [84.0, 2.0, 8.0] } else { [sky(x, y) + 4.0 * glow(x, y), 0.0, -24.0] });
    let c = change(&before.photo(), &boxed.photo(), None).unwrap();
    assert!(c.hard_edge > 0.003, "{c:?}");
    // The same lift kept to the tower ends where the picture has its own edge.
    let fitted = Pic::new(640, 420, |x, y| if tower(x) { [84.0, 2.0, 8.0] } else { [sky(x, y), 0.0, -24.0] });
    assert_eq!(change(&before.photo(), &fitted.photo(), None).unwrap().hard_edge, 0.0);
    // So does a strong change of everything, and a wide, slow darkening shows no edge.
    let vivid = Pic::new(640, 420, |x, y| if tower(x) { [92.0, 3.0, 13.0] } else { [sky(x, y) * 1.8 + 8.0, 0.0, -40.0] });
    assert_eq!(change(&before.photo(), &vivid.photo(), None).unwrap().hard_edge, 0.0);
    let vignette = Pic::new(640, 420, |x, y| if tower(x) { [80.0, 2.0, 8.0] } else { [sky(x, y) - 10.0 * (x as f32 / 640.0), 0.0, -24.0] });
    assert_eq!(change(&before.photo(), &vignette.photo(), None).unwrap().hard_edge, 0.0);
}
