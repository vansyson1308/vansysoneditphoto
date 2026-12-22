use base64::Engine as _;
use serde_json::{Value, json};

use super::*;

const W: u32 = 240;
const H: u32 = 160;

/// Repeatable fine texture around 0.
fn grain(x: u32, y: u32) -> f32 {
    let h = (x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263)).wrapping_mul(1_274_126_177);
    ((h >> 16) & 0xff) as f32 / 255.0 - 0.5
}

/// A session with one picture painted by `f` (0..1 in document values).
fn paint(depth: u32, f: impl Fn(u32, u32) -> [f32; 3]) -> Session {
    let mut s = Session::new();
    add(&mut s, "photo", depth, f);
    s
}

fn add(s: &mut Session, name: &str, depth: u32, f: impl Fn(u32, u32) -> [f32; 3]) {
    s.execute("file.new", json!({"width": W, "height": H, "depth": depth, "name": name})).unwrap();
    s.edit("Photograph", |doc, _| {
        let fmt = doc.pixel_format();
        let b = doc.bounds();
        let mut v = Vec::new();
        for y in 0..H {
            for x in 0..W {
                let [r, g, b] = f(x, y);
                v.extend(magicpic_raster::from_rgba(&fmt, [r, g, b, 1.0]));
            }
        }
        crate::pixels_mut(doc.layers.first_mut().ok_or(EngineError::NoDocument)?)?.write_region(b, &v);
        Ok(())
    })
    .unwrap();
}

fn in_ellipse(x: u32, y: u32, [ex, ey, w, h]: [f32; 4]) -> bool {
    let (dx, dy) = ((x as f32 + 0.5 - ex - w / 2.0) / (w / 2.0), (y as f32 + 0.5 - ey - h / 2.0) / (h / 2.0));
    dx * dx + dy * dy <= 1.0
}

const FACE: [f32; 4] = [90.0, 40.0, 60.0, 80.0];

/// A face lit from a window on the left, in a dim room: warm light side, dark right side.
fn window(x: u32, y: u32) -> [f32; 3] {
    let g = grain(x, y) * 0.03;
    if in_ellipse(x, y, FACE) {
        let l = 0.86 - (x as f32 - FACE[0]) / FACE[2] * 0.55 + g;
        [l, l * 0.76, l * 0.6]
    } else if x < 40 {
        [0.95 + g * 0.3, 0.9 + g * 0.3, 0.78 + g * 0.3]
    } else {
        let l = 0.24 - x as f32 / W as f32 * 0.12 + g;
        [l, l * 0.92, l * 0.82]
    }
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, p.clone()).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn fails(s: &mut Session, id: &str, p: Value) -> String {
    match s.execute(id, p.clone()) {
        Ok(v) => panic!("{id} {p} should fail, gave {v}"),
        Err(e) => e.to_string(),
    }
}

fn pixels(s: &Session) -> Vec<[f32; 4]> {
    magicpic_compose::flatten(&s.active().unwrap().doc).px.clone()
}

/// Mean colour of a box.
fn mean(px: &[[f32; 4]], [x, y, w, h]: [u32; 4]) -> [f32; 3] {
    let mut m = [0.0; 3];
    for j in y..y + h {
        for i in x..x + w {
            (0..3).for_each(|c| m[c] += px[(j * W + i) as usize][c] / (w * h) as f32);
        }
    }
    m
}

fn light(c: [f32; 3]) -> f32 {
    c[0] * 0.3 + c[1] * 0.59 + c[2] * 0.11
}

fn original(s: &Session) -> magicpic_doc::LayerContent {
    s.active().unwrap().doc.layers[0].content.clone()
}

fn ids(v: &Value) -> Vec<&str> {
    v.as_array().unwrap().iter().map(|f| f["id"].as_str().unwrap()).collect()
}

fn begin(s: &mut Session, p: Value) -> Value {
    run(s, "photo.begin", p)
}

fn face_marked(s: &mut Session, protect: Value) {
    run(s, "photo.annotate", json!({"elements": [{"id": "face", "role": "subject", "area": {"ellipse": FACE}, "protect": protect}]}));
}

fn decode(v: &Value) -> magicpic_codecs::Image {
    magicpic_codecs::decode(&base64::engine::general_purpose::STANDARD.decode(v["base64"].as_str().unwrap()).unwrap()).unwrap()
}

/// The whole way, as a client goes it.
#[test]
fn a_photograph_is_developed_reviewed_revised_and_finished() {
    let mut s = paint(8, window);
    let raw = original(&s);
    let before = pixels(&s);
    let v =
        begin(&mut s, json!({"request": "Làm ảnh này đẹp lên giúp mình", "genre": "portraits", "assumed": [{"what": "for the family", "confidence": "low"}]}));
    assert_eq!(v["brief"]["language"], "vi", "Vietnamese is recognised");
    assert_eq!(v["picture"]["light"]["brighterTowards"], "left");
    let v = run(&mut s, "photo.view", json!({}));
    assert_eq!(decode(&v).dimensions(), (240, 160));
    run(
        &mut s,
        "photo.annotate",
        json!({
            "observations": [{"text": "The window lights the left of the face", "area": {"box": [90, 40, 30, 80]}, "basis": "view"}, {"text": "It feels quiet", "kind": "interpretation"}],
            "elements": [{"id": "face", "role": "subject", "area": {"ellipse": FACE}, "protect": ["light", "warmth", "texture", "identity"]},
                         {"id": "window", "role": "light", "area": {"box": [0, 0, 40, 160]}, "protect": ["highlights"]}],
        }),
    );
    let past = s.active().unwrap().history.past_len();
    let v = run(
        &mut s,
        "photo.plan",
        json!({"name": "Kinder light", "intention": "Bring the eyes out of the dark without losing the window", "operations": [
            {"id": "calm-room", "purpose": "The room steps back", "kind": "exposure", "params": {"exposure": -0.4}, "mask": {"subtract": [{"whole": true}, {"element": "face", "feather": 12}, {"element": "window", "feather": 10}]}},
            {"id": "face-light", "purpose": "A little more light on the face", "kind": "curves", "params": {"points": [[0, 0], [128, 158], [255, 255]]}, "mask": {"element": "face", "feather": 8}, "target": "face"},
            {"id": "warm", "purpose": "The warmth of the lamp", "kind": "photoFilter", "params": {"density": 30}},
        ]}),
    );
    assert_eq!(v["plan"], "plan-1");
    assert_eq!(pixels(&s), before, "a plan changes nothing");
    let v = run(&mut s, "photo.view", json!({"show": "plan"}));
    assert!(v["width"].as_u64().unwrap() > 240);
    let revision = s.active().unwrap().revision;
    let v = run(&mut s, "photo.apply", json!({"plan": "plan-1", "expectRevision": revision}));
    assert_eq!(v["layers"].as_array().unwrap().len(), 3);
    let after = pixels(&s);
    assert_ne!(after, before);
    assert_eq!(original(&s), raw, "the photograph's own layer is untouched");
    assert_eq!(s.active().unwrap().history.past_len(), past + 1, "one undo step");
    let (dark, lifted) = (mean(&before, [125, 60, 15, 40]), mean(&after, [125, 60, 15, 40]));
    assert!(light(lifted) > light(dark), "the face is lighter: {dark:?} {lifted:?}");
    assert!(light(mean(&after, [180, 60, 40, 40])) < light(mean(&before, [180, 60, 40, 40])), "the room is darker");
    // Not before looking.
    assert!(fails(&mut s, "photo.review", json!({"verdicts": [{"by": "retoucher", "words": "fine", "keep": true}]})).contains("photo.view first"));
    assert!(fails(&mut s, "photo.finish", json!({"outcome": "delivered", "summary": "x"})).contains("looked"));
    run(&mut s, "photo.view", json!({"show": "compare"}));
    run(&mut s, "photo.view", json!({"element": "face"}));
    let v = run(&mut s, "photo.review", json!({"verdicts": [{"by": "colorist", "words": "The warmth is a touch much", "keep": false}]}));
    assert_eq!(v["operations"].as_array().unwrap().len(), 3);
    assert_eq!(v["notYetLookedAt"]["whole"], false);
    let close: Vec<&str> = v["notYetLookedAt"]["closeUp"].as_array().unwrap().iter().map(|c| c["element"].as_str().unwrap()).collect();
    assert_eq!(close, ["window"], "the face was looked at closely, the window was not");
    let v = run(&mut s, "photo.revise", json!({"changes": [{"operation": "warm", "remove": true}], "because": "it hid the colour of the window"}));
    assert_eq!(v["untouched"], json!(["calm-room", "face-light"]));
    assert_eq!(s.active().unwrap().doc.layers.len(), 3);
    run(&mut s, "photo.view", json!({"show": "compare"}));
    let v = run(&mut s, "photo.finish", json!({"outcome": "delivered", "summary": "Mặt sáng hơn một chút, căn phòng lùi lại."}));
    assert_eq!(v["takenBack"], json!(["warm"]));
    assert_eq!(v["changes"].as_array().unwrap().len(), 2);
    // Undo and redo find the plan's right version.
    s.execute("edit.undo", json!({})).unwrap();
    let v = run(&mut s, "photo.status", json!({}));
    assert_eq!(v["plans"][0]["state"], "applied");
    assert_eq!(v["plans"][0]["operations"][2]["removed"], false, "the undone removal is not there");
    assert!(v["plans"][0]["operations"].as_array().unwrap().iter().all(|o| o["layers"][0]["changedByHand"] == false), "{v}");
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(pixels(&s), before);
    let v = run(&mut s, "photo.status", json!({}));
    assert_eq!(v["plans"][0]["state"], "gone");
    assert_eq!(v["elements"].as_array().unwrap().len(), 2, "what was recorded outlives the undo");
    s.execute("edit.redo", json!({})).unwrap();
    s.execute("edit.redo", json!({})).unwrap();
    let v = run(&mut s, "photo.status", json!({}));
    assert_eq!(v["plans"][0]["operations"][2]["removed"], true);
}

/// 1. Portrait by a window.
#[test]
fn window_light_that_is_flattened_is_reported_and_kept_when_the_lift_is_held_off() {
    let mut s = paint(16, window);
    begin(&mut s, json!({"request": "brighter", "vision": true}));
    face_marked(&mut s, json!(["light", "warmth"]));
    let lift = |mask: Value| json!({"intention": "see the face", "operations": [{"id": "lift", "purpose": "open the face", "kind": "curves", "params": {"points": [[0, 76], [128, 191], [255, 217]]}, "mask": mask}]});
    let v = run(&mut s, "photo.plan", lift(json!({"whole": true})));
    assert!(ids(&v["rehearsal"]["findings"]).contains(&"light-flattened"), "{}", v["rehearsal"]);
    // Selective: a region of the face, gently.
    let v = run(
        &mut s,
        "photo.plan",
        json!({"intention": "see the eyes", "operations": [{"id": "eyes", "purpose": "a little light on the eyes", "kind": "exposure", "params": {"exposure": 0.3}, "mask": {"ellipse": [95, 60, 50, 24], "feather": 10}, "target": "face"}]}),
    );
    let found = v["rehearsal"]["findings"].as_array().unwrap();
    assert!(!found.iter().any(|f| f["weight"] == "conflict"), "{found:?}");
    assert!(v["rehearsal"]["masks"][0]["mask"]["coveragePercent"].as_f64().unwrap() < 10.0, "a region, not the frame");
    // Cooling the face takes its warmth.
    let v = run(
        &mut s,
        "photo.plan",
        json!({"intention": "neutral", "operations": [{"id": "cool", "purpose": "neutral", "kind": "colorBalance", "params": {"midtones": [-60, 0, 80]}}]}),
    );
    assert!(ids(&v["rehearsal"]["findings"]).contains(&"warmth-lost"));
}

/// A figure against a sunset.
fn silhouette(x: u32, y: u32) -> [f32; 3] {
    if (100..140).contains(&x) && y > 50 || y > 130 {
        let g = 0.03 + grain(x, y) * 0.02;
        [g, g, g]
    } else {
        let t = y as f32 / 130.0;
        [0.75 + 0.2 * t, 0.42 + 0.25 * t, 0.35 - 0.1 * t]
    }
}

/// 2. Silhouette, and 7. sunset warmth.
#[test]
fn a_silhouette_and_a_sunset_are_not_faults() {
    let mut s = paint(8, silhouette);
    let v = begin(&mut s, json!({"request": "keep the mood", "accept": ["silhouette", "darkness"]}));
    assert!(v["next"].as_array().unwrap().iter().all(|n| !n.as_str().unwrap().to_lowercase().contains("shadow")), "nothing proposes to open the shadows");
    assert!(
        v.to_string().contains("silhouette is for a viewer to say")
            || v["picture"]["readings"].as_array().unwrap().iter().all(|r| !r.as_str().unwrap().contains("underexposed and"))
    );
    run(
        &mut s,
        "photo.annotate",
        json!({"elements": [
        {"id": "figure", "role": "subject", "area": {"box": [100, 50, 40, 80]}, "protect": ["darkness"]},
        {"id": "sky", "role": "light", "area": {"box": [0, 0, 240, 50]}, "protect": ["warmth"]}]}),
    );
    let v = run(
        &mut s,
        "photo.plan",
        json!({"intention": "x", "operations": [{"id": "open", "purpose": "open shadows", "kind": "levels", "params": {"outBlack": 60}}]}),
    );
    let f = v["rehearsal"]["findings"].as_array().unwrap().clone();
    assert!(f.iter().any(|f| f["id"] == "darkness-opened" && f["weight"] == "conflict"), "{f:?}");
    let v = run(
        &mut s,
        "photo.plan",
        json!({"intention": "x", "operations": [{"id": "neutral", "purpose": "neutral white", "kind": "colorBalance", "params": {"midtones": [-70, 0, 90], "highlights": [-40, 0, 60]}}]}),
    );
    assert!(ids(&v["rehearsal"]["findings"]).contains(&"warmth-lost"));
    // Deepening the black is what was accepted, and is reported so.
    let v = run(
        &mut s,
        "photo.plan",
        json!({"intention": "x", "operations": [{"id": "deep", "purpose": "a clear shape", "kind": "levels", "params": {"inBlack": 20}}]}),
    );
    let f = v["rehearsal"]["findings"].as_array().unwrap().iter().find(|f| f["id"] == "new-black").cloned().unwrap();
    assert_eq!(f["weight"], "accepted");
}

/// 3. A blurred picture that means something.
#[test]
fn a_blurred_memory_is_kept_as_it_is() {
    let mut s = paint(8, |x, y| {
        let v = 0.45 + 0.3 * ((x as f32 / 40.0).sin() * (y as f32 / 35.0).cos());
        [v, v * 0.9, v * 0.8]
    });
    let before = pixels(&s);
    let v = begin(&mut s, json!({"request": "my grandmother laughing", "accept": ["blur"]}));
    assert!(!v.to_string().to_lowercase().contains("reject"));
    run(&mut s, "photo.view", json!({}));
    let v = run(&mut s, "photo.finish", json!({"outcome": "noEdit", "summary": "The blur is part of the laugh."}));
    assert_eq!(v["outcome"], "noEdit");
    assert_eq!(pixels(&s), before);
    let v = run(&mut s, "photo.status", json!({}));
    assert_eq!(v["outcome"]["stillCurrent"], true);
}

fn umbrella(x: u32, y: u32) -> [f32; 3] {
    let g = grain(x, y) * 0.04;
    if in_ellipse(x, y, [100.0, 50.0, 50.0, 30.0]) {
        [0.8 + g, 0.12 + g, 0.12 + g]
    } else if x > 180 {
        [0.2 + g, 0.5 + g, 0.75 + g]
    } else {
        [0.45 + g, 0.5 + g, 0.42 + g]
    }
}

/// 4. One colour speaks: the others are quietened, it is left alone.
#[test]
fn a_dominant_colour_is_protected_while_others_step_back() {
    let mut s = paint(8, umbrella);
    let before = pixels(&s);
    begin(&mut s, json!({"request": "the red umbrella should speak"}));
    run(&mut s, "photo.annotate", json!({"elements": [{"id": "umbrella", "role": "subject", "area": {"ellipse": [100, 50, 50, 30]}, "protect": ["color"]}]}));
    let rest = json!({"whole": true});
    let quiet = |mask: Value| json!({"intention": "only the umbrella speaks", "operations": [{"id": "quiet", "purpose": "the other colours step back", "kind": "hueSaturation", "params": {"saturation": -60}, "mask": mask}]});
    let v = run(&mut s, "photo.plan", quiet(rest));
    assert!(ids(&v["rehearsal"]["findings"]).contains(&"color-changed"), "over the umbrella too: told");
    let v = run(&mut s, "photo.plan", quiet(json!({"color": {"at": [125, 65]}, "range": 45, "invert": true})));
    assert!(!ids(&v["rehearsal"]["findings"]).contains(&"color-changed"), "{}", v["rehearsal"]);
    run(&mut s, "photo.apply", json!({}));
    let after = pixels(&s);
    let (r0, r1) = (mean(&before, [115, 58, 20, 14]), mean(&after, [115, 58, 20, 14]));
    assert!((0..3).all(|c| (r0[c] - r1[c]).abs() < 0.02), "{r0:?} {r1:?}");
    let spread = |c: [f32; 3]| c[2] - c[0];
    assert!(spread(mean(&after, [190, 40, 40, 80])) < spread(mean(&before, [190, 40, 40, 80])) * 0.7, "the blue is quieter");
}

/// 5. A red sign behind a person with a red scarf: only the sign is quietened.
#[test]
fn a_distraction_is_quietened_without_harming_the_same_colour_elsewhere() {
    let scene = |x: u32, y: u32| {
        let g = grain(x, y) * 0.03;
        if (185..225).contains(&x) && (20..50).contains(&y) {
            [0.9 + g, 0.1 + g, 0.1 + g]
        } else if (90..130).contains(&x) && (90..110).contains(&y) {
            [0.75 + g, 0.12 + g, 0.12 + g]
        } else if in_ellipse(x, y, [90.0, 40.0, 40.0, 50.0]) {
            [0.78 + g, 0.58 + g, 0.47 + g]
        } else {
            [0.35 + g, 0.36 + g, 0.34 + g]
        }
    };
    let mut s = paint(8, scene);
    let before = pixels(&s);
    begin(&mut s, json!({"request": "the sign distracts"}));
    run(
        &mut s,
        "photo.annotate",
        json!({"elements": [
        {"id": "sign", "role": "distraction", "area": {"box": [185, 20, 40, 30]}},
        {"id": "person", "role": "subject", "area": [{"ellipse": [90, 40, 40, 50]}, {"box": [90, 90, 40, 20]}], "protect": ["color", "identity"]}]}),
    );
    let v = run(
        &mut s,
        "photo.plan",
        json!({"intention": "eyes stay with the person", "operations": [
        {"id": "sign-quiet", "purpose": "the sign stops shouting", "kind": "hueSaturation", "params": {"saturation": -80, "lightness": -25}, "target": "sign",
         "mask": {"all": [{"element": "sign", "grow": 4}, {"color": {"at": [205, 35]}, "range": 50}], "feather": 1}}]}),
    );
    assert!(v["warnings"].as_array().unwrap().is_empty(), "{}", v["warnings"]);
    run(&mut s, "photo.apply", json!({}));
    let after = pixels(&s);
    let red = |c: [f32; 3]| c[0] - c[1];
    assert!(red(mean(&after, [192, 26, 26, 18])) < red(mean(&before, [192, 26, 26, 18])) * 0.5);
    assert_eq!(mean(&after, [95, 50, 30, 58]), mean(&before, [95, 50, 30, 58]), "skin and scarf are exactly as they were");
    run(&mut s, "photo.view", json!({}));
    let v = run(&mut s, "photo.review", json!({}));
    let sign = v["elements"].as_array().unwrap().iter().find(|e| e["id"] == "sign").cloned().unwrap();
    assert!(sign["standsOut"]["after"].as_f64() < sign["standsOut"]["before"].as_f64(), "{sign}");
}

/// Smoothing a face and lightening its skin.
fn smooth_plan() -> Value {
    json!({"intention": "a calm professional portrait", "operations": [
        {"id": "warm-tone", "purpose": "a warmer room", "kind": "photoFilter", "params": {"density": 15}},
        {"id": "smooth-skin", "purpose": "calmer skin", "kind": "filter", "params": {"filter": "filter.blur.gaussianBlur", "radius": 3}, "mask": {"element": "face", "feather": 2}, "target": "face"}]})
}

/// 6. A professional portrait keeps the person, and 11. "the skin looks fake".
#[test]
fn a_correction_about_skin_revises_only_the_skin_treatment() {
    let mut s = paint(8, window);
    begin(&mut s, json!({"request": "ảnh hồ sơ chuyên nghiệp", "genre": "professional-headshots", "retouching": "polished"}));
    face_marked(&mut s, json!(["identity", "texture"]));
    let v = run(&mut s, "photo.plan", smooth_plan());
    let found = ids(&v["rehearsal"]["findings"]).iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert!(found.iter().any(|f| f == "identity-smoothed") && found.iter().any(|f| f == "texture-changed"), "{found:?}");
    run(&mut s, "photo.apply", json!({}));
    let doc = s.active().unwrap().doc.clone();
    let warm = doc.layers[1].clone();
    let raw = original(&s);
    let v = run(
        &mut s,
        "photo.revise",
        json!({
        "said": "Ảnh đẹp nhưng da hơi giả, giữ màu như vậy và trả lại texture da tự nhiên.", "because": "keep the colour, give the skin its texture back",
        "changes": [{"operation": "smooth-skin", "strength": 0.15}]}),
    );
    assert_eq!(v["untouched"], json!(["warm-tone"]));
    let doc = s.active().unwrap().doc.clone();
    assert_eq!(doc.layers[1], warm, "the colour is exactly as it was");
    assert_eq!(original(&s), raw);
    assert!((doc.layers[2].opacity - 0.15).abs() < 1e-3);
    run(&mut s, "photo.view", json!({"element": "face"}));
    let v = run(&mut s, "photo.review", json!({}));
    assert!(!ids(&v["findings"]).contains(&"identity-smoothed"), "{}", v["findings"]);
    let v = run(&mut s, "photo.status", json!({}));
    assert_eq!(v["brief"]["said"][0]["understood"], "keep the colour, give the skin its texture back");
    // Whitening is told, whoever asks for it.
    let v = run(
        &mut s,
        "photo.plan",
        json!({"intention": "x", "operations": [{"id": "white", "purpose": "whiter skin", "kind": "hueSaturation", "params": {"saturation": -35, "lightness": 25}, "mask": {"element": "face"}}]}),
    );
    assert!(ids(&v["rehearsal"]["findings"]).contains(&"skin-lightened"), "{}", v["rehearsal"]["findings"]);
}

/// 8. A product's colour stays within a tolerance that is named.
#[test]
fn product_colour_is_held_within_its_tolerance() {
    let mut s = paint(8, |x, y| if in_ellipse(x, y, [80.0, 40.0, 80.0, 80.0]) { [0.1, 0.45, 0.4] } else { [0.8 - x as f32 / 1200.0, 0.8, 0.82] });
    begin(&mut s, json!({"request": "clean shop picture", "genre": "product"}));
    run(&mut s, "photo.annotate", json!({"elements": [{"id": "cup", "role": "subject", "area": {"ellipse": [80, 40, 80, 80]}, "protect": ["color"]}]}));
    let v = run(
        &mut s,
        "photo.plan",
        json!({"intention": "a calm white ground", "operations": [
        {"id": "ground", "purpose": "a lighter ground", "kind": "curves", "params": {"points": [[0, 0], [178, 217], [255, 255]]}, "mask": {"element": "cup", "grow": 3, "invert": true, "feather": 1}}]}),
    );
    assert!(!ids(&v["rehearsal"]["findings"]).contains(&"color-changed"));
    run(&mut s, "photo.apply", json!({}));
    run(&mut s, "photo.view", json!({}));
    let v = run(&mut s, "photo.review", json!({}));
    let de = v["elements"][0]["change"]["meanDeltaE"].as_f64().unwrap();
    assert!(de < 1.0, "the cup moved by ΔE {de}; the tolerance of this test is 1");
}

/// 9. One picture, three intentions.
#[test]
fn three_intentions_give_three_different_pictures() {
    let mut s = paint(8, window);
    let before = pixels(&s);
    begin(&mut s, json!({"request": "show me", "experience": "showMe"}));
    let v = run(
        &mut s,
        "photo.explore",
        json!({"directions": [
            {"name": "Quiet", "intention": "the room falls silent", "operations": [{"id": "dark", "purpose": "less room", "kind": "exposure", "params": {"exposure": -0.8}, "mask": {"ellipse": FACE, "feather": 20, "invert": true}}]},
            {"name": "Form", "intention": "only light and shape", "operations": [{"id": "bw", "purpose": "without colour", "kind": "blackWhite", "params": {"reds": 60, "yellows": 80}}]},
            {"name": "Morning", "intention": "a light day", "operations": [{"id": "open", "purpose": "more air", "kind": "curves", "params": {"points": [[0, 13], [102, 140], [255, 255]]}}]},
        ]}),
    );
    assert_eq!(v["directions"].as_array().unwrap().len(), 3);
    assert_eq!(v["tooAlike"], json!([]));
    assert_eq!(pixels(&s), before, "exploring changes nothing");
    assert!(!v.to_string().contains("score") && !v.to_string().contains("\"best\""));
    assert!(decode(&v).dimensions().0 > 480);
    let v = run(
        &mut s,
        "photo.plan",
        json!({"direction": "d2", "operations": [{"id": "deep", "purpose": "a firm black", "kind": "levels", "params": {"inBlack": 12}}]}),
    );
    assert_eq!(v["operations"].as_array().unwrap().len(), 2, "a direction can be taken over and added to");
    // Two names for one thing are noticed.
    let same = |n: &str| json!({"name": n, "intention": n, "operations": [{"id": "a", "purpose": "x", "kind": "exposure", "params": {"exposure": 0.5}}]});
    let v = run(&mut s, "photo.explore", json!({"directions": [same("Fresh"), same("Bright")]}));
    assert_eq!(v["tooAlike"].as_array().unwrap().len(), 1);
}

/// 10. A picture that needs nothing.
#[test]
fn a_good_original_may_stay_as_it_is() {
    let mut s = paint(8, window);
    begin(&mut s, json!({"request": "Make this beautiful"}));
    let v = run(&mut s, "photo.review", json!({}));
    assert_eq!(v["compared"], Value::Null);
    assert_eq!(v["findings"], json!([]));
    // An edit nobody can see is called that.
    let v = run(
        &mut s,
        "photo.plan",
        json!({"intention": "x", "operations": [{"id": "tiny", "purpose": "a breath more light", "kind": "exposure", "params": {"exposure": 0.005}}]}),
    );
    assert!(ids(&v["rehearsal"]["findings"]).contains(&"barely-visible"));
    assert!(fails(&mut s, "photo.finish", json!({"outcome": "delivered", "summary": "x"})).contains("photo.view"));
    run(&mut s, "photo.view", json!({}));
    assert!(fails(&mut s, "photo.finish", json!({"outcome": "delivered", "summary": "x"})).contains("noEdit"));
    run(&mut s, "photo.finish", json!({"outcome": "noEdit", "summary": "It was good."}));
}

/// 12. A series under different light.
#[test]
fn a_series_is_grouped_by_light_and_not_levelled() {
    let mut s = Session::new();
    let room = |k: f32, warm: f32| {
        move |x: u32, y: u32| {
            let v = (0.3 + 0.4 * (x as f32 / W as f32) + grain(x, y) * 0.05) * k;
            [v * (1.0 + warm), v, v * (1.0 - warm)]
        }
    };
    add(&mut s, "noon 1", 8, room(1.2, 0.0));
    add(&mut s, "noon 2", 8, room(1.15, 0.01));
    add(&mut s, "candle", 8, room(0.5, 0.35));
    let v = run(&mut s, "photo.series", json!({}));
    let p = v["pictures"].as_array().unwrap();
    assert_eq!(p[0]["group"], p[1]["group"]);
    assert_ne!(p[0]["group"], p[2]["group"]);
    assert_eq!(p[2]["standsApart"], true);
    assert!(p[2]["differs"].to_string().contains("warmer"), "{}", p[2]);
    assert!(s.documents().iter().all(|d| d.doc.layers.len() == 1));
    let v = run(&mut s, "photo.series", json!({"documents": [0], "reference": 2, "sheet": false}));
    assert_eq!(v["reference"], 2);
    assert!(v.get("base64").is_none());
}

/// 13. Someone else edited the picture meanwhile.
#[test]
fn a_plan_for_another_state_of_the_picture_is_refused_and_can_be_brought_up_to_date() {
    let mut s = paint(8, window);
    begin(&mut s, json!({"request": "x"}));
    let plan = json!({"intention": "x", "operations": [{"id": "lift", "purpose": "light", "kind": "exposure", "params": {"exposure": 0.4}}]});
    run(&mut s, "photo.plan", plan);
    let seen = s.active().unwrap().revision;
    run(&mut s, "layer.newAdjustmentLayer.invert", json!({}));
    let now = pixels(&s);
    let revision = s.active().unwrap().revision;
    assert!(fails(&mut s, "photo.apply", json!({"expectRevision": seen})).contains("changed since"));
    assert!(fails(&mut s, "photo.apply", json!({})).contains("no longer the one"));
    assert!(fails(&mut s, "photo.apply", json!({"expectDocument": 987_654_321u64})).contains("another document"));
    assert_eq!((pixels(&s), s.active().unwrap().revision), (now, revision));
    run(&mut s, "photo.plan", json!({"from": "plan-1"}));
    run(&mut s, "photo.apply", json!({}));
    assert_eq!(s.active().unwrap().doc.layers.len(), 3, "their layer is still there, ours is above it");
    // A layer changed by hand is not written over.
    let id = s.active().unwrap().doc.layers[2].id.0;
    run(&mut s, "layer.setAdjustment", json!({"layer": id, "exposure": 0.1}));
    let change = json!({"changes": [{"operation": "lift", "strength": 0.5}]});
    assert!(fails(&mut s, "photo.revise", change.clone()).contains("by hand"));
    let v = run(&mut s, "photo.status", json!({}));
    assert_eq!(v["plans"][1]["operations"][0]["layers"][0]["changedByHand"], true);
    let mut change = change;
    change["overwrite"] = json!(true);
    run(&mut s, "photo.revise", change);
}

/// 14. Spill is found, revised, and gone.
#[test]
fn mask_spill_is_shown_and_tightened() {
    let mut s = paint(8, window);
    begin(&mut s, json!({"request": "x"}));
    face_marked(&mut s, json!(["light"]));
    let v = run(
        &mut s,
        "photo.plan",
        json!({"intention": "x", "operations": [
        {"id": "lift", "purpose": "light on the face", "kind": "exposure", "params": {"exposure": 0.5}, "mask": {"box": [60, 10, 130, 140]}, "target": "face"}]}),
    );
    let w = v["warnings"].to_string();
    assert!(w.contains("outside `face`") && w.contains("hard edge"), "{w}");
    assert!(ids(&v["rehearsal"]["findings"]).contains(&"mask-edge"));
    run(&mut s, "photo.apply", json!({}));
    let v = run(&mut s, "photo.view", json!({"show": "mask", "operation": "lift"}));
    assert_eq!(v["mask"]["expression"], json!({"box": [60, 10, 130, 140]}));
    let v = run(&mut s, "photo.revise", json!({"changes": [{"operation": "lift", "mask": {"element": "face", "feather": 6}}]}));
    assert_eq!(v["warnings"], json!([]));
    run(&mut s, "photo.view", json!({}));
    let v = run(&mut s, "photo.review", json!({}));
    assert!(!ids(&v["findings"]).contains(&"mask-edge"), "{}", v["findings"]);
}

/// 15. No eyes, no claims.
#[test]
fn without_vision_nothing_is_said_to_be_seen() {
    let mut s = paint(8, window);
    let v = begin(&mut s, json!({"request": "x", "vision": false}));
    assert!(v["next"][0].as_str().unwrap().contains("withoutVision"));
    assert!(fails(&mut s, "photo.annotate", json!({"observations": [{"text": "a smiling woman"}]})).contains("vision"));
    run(
        &mut s,
        "photo.annotate",
        json!({"observations": [{"text": "brighter towards the left", "basis": "measured: light"}, {"text": "the person says it is their aunt", "kind": "interpretation"}]}),
    );
    run(&mut s, "photo.plan", json!({"intention": "x", "operations": [{"id": "a", "purpose": "b", "kind": "exposure", "params": {"exposure": 0.3}}]}));
    run(&mut s, "photo.apply", json!({}));
    assert!(fails(&mut s, "photo.review", json!({"verdicts": [{"by": "colorist", "words": "lovely", "keep": true}]})).contains("eyes"));
    let v = run(&mut s, "photo.finish", json!({"outcome": "delivered", "summary": "x"}));
    assert_eq!(v["seen"], false);
    assert!(v["unseenNote"].as_str().unwrap().contains("Nobody looked"));
}

/// 16. A plan that fails half-way leaves nothing.
#[test]
fn a_failing_step_takes_everything_back() {
    let mut s = paint(8, window);
    begin(&mut s, json!({"request": "x"}));
    let bad_step = json!([{"id": "a", "purpose": "b", "kind": "exposure", "params": {"exposure": 0.3}},
        {"id": "c", "purpose": "d", "kind": "commands", "steps": [{"id": "image.adjustments.invert", "params": {}}]}]);
    let e = fails(&mut s, "photo.plan", json!({"intention": "x", "operations": bad_step}));
    assert!(e.contains("operation `c`"), "{e}");
    // Force the failure at apply: the record is changed so that a checked plan no longer runs.
    run(
        &mut s,
        "photo.plan",
        json!({"intention": "x", "operations": [{"id": "a", "purpose": "b", "kind": "exposure", "params": {"exposure": 0.3}}, {"id": "c", "purpose": "d", "kind": "exposure", "params": {"exposure": 0.1}}]}),
    );
    let mut r = record::need(&s, "test").unwrap();
    r.plans[0].operations[1].kind = "filter".into();
    r.plans[0].operations[1].params = json!({"filter": "filter.blur.gaussianBlur", "radius": "wide"});
    record::save(&mut s, r).unwrap();
    let st = s.active().unwrap();
    let (doc, past) = (st.doc.clone(), st.history.past_len());
    let e = fails(&mut s, "photo.apply", json!({}));
    assert!(e.contains("rolled back"), "{e}");
    let st = s.active().unwrap();
    assert!(st.doc == doc && st.history.past_len() == past);
    assert_eq!(run(&mut s, "photo.status", json!({}))["plans"][0]["state"], "planned");
}

/// 17. Depths and profiles.
#[test]
fn deep_and_wide_gamut_documents_are_developed_in_their_own_numbers() {
    for depth in [8, 16, 32] {
        let mut s = paint(depth, window);
        s.execute("edit.assignProfile", json!({"profile": "Display P3"})).ok();
        let format = s.active().unwrap().doc.pixel_format();
        let raw = original(&s);
        begin(&mut s, json!({"request": "x"}));
        face_marked(&mut s, json!(["light"]));
        run(
            &mut s,
            "photo.plan",
            json!({"intention": "x", "operations": [
            {"id": "a", "purpose": "b", "kind": "exposure", "params": {"exposure": 0.3}, "mask": {"all": [{"element": "face", "feather": 5}, {"light": [20, 80]}]}}]}),
        );
        run(&mut s, "photo.apply", json!({}));
        assert_eq!(s.active().unwrap().doc.pixel_format(), format);
        assert_eq!(original(&s), raw, "{depth} bit");
        run(&mut s, "photo.view", json!({"show": "difference"}));
    }
}

/// 18. A delivered copy is opened again and compared.
#[test]
fn a_delivered_copy_is_checked_against_its_master() {
    let mut s = paint(8, window);
    add(&mut s, "copy", 8, |x, y| window(x, y).map(|v| (v * 80.0).round() / 80.0));
    let v = run(&mut s, "photo.check", json!({"master": 0, "expect": {"width": 240, "height": 160}}));
    assert_eq!(v["ok"], true, "{v}");
    assert!(v["picture"]["meanDeltaE"].as_f64().unwrap() > 0.0, "a lossy copy is close, not equal");
    add(&mut s, "wrong", 8, |x, y| window(x, y).map(|v| v * 0.7));
    let v = run(&mut s, "photo.check", json!({"master": 0}));
    assert_eq!(v["ok"], false);
    assert!(v["problems"][0].as_str().unwrap().contains("ΔE"));
    let v = run(&mut s, "photo.check", json!({"master": 0, "expect": {"width": 1000}}));
    assert!(v["problems"][0].as_str().unwrap().contains("1000"));
    assert!(fails(&mut s, "photo.check", json!({"master": 2})).contains("same document"));
}

#[test]
fn a_crop_moves_every_recorded_place_and_can_be_taken_back() {
    for angle in [0.0, 6.0] {
        let mut s = paint(8, window);
        begin(&mut s, json!({"request": "x"}));
        face_marked(&mut s, json!(["light"]));
        let v = run(&mut s, "photo.frames", json!({"aspect": "4:5", "looking": "left"}));
        assert!(v["frames"].as_array().unwrap().len() > 2, "{v}");
        assert!(v["frames"].as_array().unwrap().iter().skip(1).all(|f| f["keeps"] == json!(["face"])));
        let before = pixels(&s);
        run(
            &mut s,
            "photo.plan",
            json!({"intention": "x", "operations": [
            {"id": "lift", "purpose": "b", "kind": "exposure", "params": {"exposure": 0.5}, "mask": {"element": "face"}},
            {"id": "crop", "purpose": "closer", "kind": "crop", "params": {"x": 60, "y": 20, "width": 120, "height": 120, "angle": angle}}]}),
        );
        run(&mut s, "photo.apply", json!({}));
        assert_eq!(s.active().unwrap().doc.size.width, 120);
        // The place of the face, on the new canvas, is where the face is.
        let shot = look::shot("test", &s.active().unwrap().doc, None, 1024).unwrap();
        let r = record::need(&s, "test").unwrap();
        let m = mask::element_on("test", &s, &s.active().unwrap().doc, &r, r.element("face").unwrap(), &shot).unwrap();
        let bright = |inside: bool| {
            let v: Vec<f32> =
                shot.lab.iter().zip(&m).enumerate().filter(|(i, (_, m))| (**m > 0.5) == inside && i % 120 < 118).map(|(_, (l, _))| l[1].hypot(l[2])).collect();
            v.iter().sum::<f32>() / v.len() as f32
        };
        assert!(bright(true) > bright(false) * 2.5, "angle {angle}: {} {}", bright(true), bright(false));
        run(&mut s, "photo.revise", json!({"changes": [{"operation": "lift", "strength": 0.5}]}));
        if angle == 0.0 {
            run(&mut s, "photo.revise", json!({"changes": [{"operation": "crop", "params": {"x": 40, "width": 160}}]}));
            assert_eq!(s.active().unwrap().doc.size.width, 160);
            let both = json!({"changes": [{"operation": "crop", "remove": true}, {"operation": "lift", "remove": true}]});
            assert!(fails(&mut s, "photo.revise", both).contains("call of its own"));
            run(&mut s, "photo.revise", json!({"changes": [{"operation": "crop", "remove": true}]}));
            run(&mut s, "photo.revise", json!({"changes": [{"operation": "lift", "remove": true}]}));
            assert_eq!(pixels(&s), before, "nothing was cut away");
        } else {
            assert!(fails(&mut s, "photo.revise", json!({"changes": [{"operation": "crop", "remove": true}]})).contains("edit.undo"));
        }
    }
}

#[test]
fn cleanup_works_on_its_own_layer_below_the_adjustments() {
    let mut s = paint(8, |x, y| if in_ellipse(x, y, [40.0, 40.0, 10.0, 10.0]) { [0.1, 0.1, 0.1] } else { [0.6, 0.62 + grain(x, y) * 0.02, 0.7] });
    let raw = original(&s);
    begin(&mut s, json!({"request": "remove the spot"}));
    run(
        &mut s,
        "photo.plan",
        json!({"intention": "a clean sky", "operations": [
        {"id": "spot", "purpose": "the spot goes", "kind": "cleanup", "params": {"points": [[45, 45]], "size": 18}},
        {"id": "deeper", "purpose": "a deeper sky", "kind": "exposure", "params": {"exposure": -0.3}}]}),
    );
    run(&mut s, "photo.apply", json!({}));
    assert_eq!(original(&s), raw);
    let px = pixels(&s);
    let (spot, sky) = (light(mean(&px, [42, 42, 6, 6])), light(mean(&px, [100, 42, 20, 20])));
    assert!((spot - sky).abs() < 0.03, "{spot} {sky}");
    run(&mut s, "photo.revise", json!({"changes": [{"operation": "spot", "remove": true}]}));
    assert!(light(mean(&pixels(&s), [42, 42, 6, 6])) < 0.2, "the spot is back: nothing was destroyed");
    let e = fails(
        &mut s,
        "photo.plan",
        json!({"intention": "x", "operations": [
        {"id": "a", "purpose": "b", "kind": "exposure", "params": {"exposure": 1}}, {"id": "b", "purpose": "b", "kind": "cleanup", "params": {"points": [[1, 1]]}}]}),
    );
    assert!(e.contains("before tone"));
}

#[test]
fn a_revision_can_add_restore_group_and_take_everything_down() {
    let mut s = paint(8, window);
    begin(&mut s, json!({"request": "x"}));
    let op = |id: &str, ev: f64| json!({"id": id, "purpose": id, "kind": "exposure", "params": {"exposure": ev}, "group": "Light"});
    run(&mut s, "photo.plan", json!({"intention": "x", "operations": [op("a", 0.3), op("b", -0.1)]}));
    run(&mut s, "photo.apply", json!({}));
    let layers = |s: &Session| s.active().unwrap().doc.layers.len();
    assert_eq!(layers(&s), 2, "two operations of one group are one group layer");
    run(&mut s, "photo.revise", json!({"overall": 0.5}));
    let doc = s.active().unwrap().doc.clone();
    assert!(doc.layers[1].children().unwrap().iter().all(|l| (l.opacity - 0.5).abs() < 1e-3));
    run(&mut s, "photo.revise", json!({"changes": [{"operation": "a", "remove": true}, {"operation": "b", "remove": true}]}));
    assert_eq!(layers(&s), 1, "an emptied group goes too");
    run(
        &mut s,
        "photo.revise",
        json!({"changes": [{"operation": "a", "restore": true, "params": {"exposure": 0.2}}], "add": [{"id": "c", "purpose": "c", "kind": "vibrance", "params": {"vibrance": 10}}]}),
    );
    assert_eq!(layers(&s), 3);
    // Each was one step.
    for n in [1, 2, 2, 1] {
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(layers(&s), n);
    }
}

#[test]
fn the_selection_of_the_person_is_kept_and_no_mask_comes_from_it() {
    let mut s = paint(8, window);
    run(&mut s, "photo.mask", json!({"mask": {"box": [10, 10, 50, 50]}}));
    let selection = s.active().unwrap().doc.selection.clone();
    assert!(selection.is_some());
    begin(&mut s, json!({"request": "x"}));
    run(&mut s, "photo.plan", json!({"intention": "x", "operations": [{"id": "a", "purpose": "b", "kind": "exposure", "params": {"exposure": 0.3}}]}));
    run(&mut s, "photo.apply", json!({}));
    let doc = s.active().unwrap().doc.clone();
    assert!(doc.selection == selection);
    let (raw, now) = (paint(8, window), pixels(&s));
    assert!(light(mean(&now, [200, 100, 10, 10])) > light(mean(&pixels(&raw), [200, 100, 10, 10])) * 1.03, "the whole picture is lifted");
}

#[test]
fn the_record_survives_its_file_and_reads_well() {
    let mut s = paint(8, window);
    begin(&mut s, json!({"request": "make it calm"}));
    face_marked(&mut s, json!(["light"]));
    let doc = s.active().unwrap().doc.clone();
    let bytes = magicpic_format::save_to_bytes(&doc, &Default::default()).unwrap();
    let mut t = Session::new();
    t.add_document(magicpic_format::load_from_bytes(&bytes).unwrap(), None);
    let v = run(&mut t, "photo.status", json!({}));
    assert_eq!(v["brief"]["request"], "make it calm");
    assert_eq!(v["elements"][0]["id"], "face");
    let v = run(&mut t, "document.inspect", json!({}));
    let text = v["notes"][0]["text"].as_str().unwrap();
    assert!(text.contains("Asked for: make it calm") && !text.contains('{'), "{text}");
    // One that can't be read is not written over silently.
    let mut d = (*doc).clone();
    d.notes[0].text = "Notes\nrecord: {broken".into();
    let mut t = Session::new();
    t.add_document(d, None);
    assert!(fails(&mut t, "photo.begin", json!({})).contains("restart"));
    run(&mut t, "photo.begin", json!({"restart": true}));
}

#[test]
fn taste_is_remembered_only_with_a_yes_and_can_be_taken_away() {
    let mut s = Session::new();
    let e = json!({"id": "warm", "likes": "warm evenings stay warm", "source": "said", "words": "đừng làm lạnh hoàng hôn"});
    assert!(fails(&mut s, "photo.taste", json!({"action": "remember", "entry": e})).contains("yes"));
    run(&mut s, "photo.taste", json!({"action": "remember", "entry": e, "agreed": true}));
    run(
        &mut s,
        "photo.taste",
        json!({"action": "remember", "agreed": true, "entry": {"id": "job", "likes": "white ground", "source": "chose", "scope": "project", "genre": "product"}}),
    );
    let v = run(&mut s, "photo.taste", json!({"action": "export"}));
    assert_eq!(v["profile"]["entries"].as_array().unwrap().len(), 1, "project entries stay out");
    add(&mut s, "p", 8, window);
    let b = begin(&mut s, json!({"request": "x", "genre": "landscape"}));
    assert_eq!(b["taste"]["entries"].as_array().unwrap().len(), 1);
    run(&mut s, "photo.taste", json!({"action": "forget"}));
    assert_eq!(run(&mut s, "photo.taste", json!({}))["remembered"], Value::Null);
    run(&mut s, "photo.taste", json!({"action": "import", "profile": v["text"], "agreed": true}));
    assert_eq!(run(&mut s, "photo.taste", json!({}))["remembered"][0]["id"], "warm");
}

#[test]
fn the_guide_has_every_genre_and_no_presets() {
    let mut s = Session::new();
    assert_eq!(guide::GENRES.len(), 24);
    for g in guide::GENRES {
        let v = run(&mut s, "photo.guide", json!({"genre": g.id}));
        assert!(v.as_object().unwrap().values().all(|x| x.as_str().is_some_and(|t| !t.is_empty())), "{v}");
        assert_eq!(guide::GENRES.iter().filter(|x| x.id == g.id).count(), 1);
    }
    for t in ["overview", "workflow", "principles", "decisions", "genres", "phrases", "masks", "operations", "coach", "choosing", "delivery", "withoutVision"] {
        run(&mut s, "photo.guide", json!({"topic": t}));
    }
    // The examples are real mask expressions, and the operations real parameters.
    for m in guide::topic_json("masks", None).unwrap()["examples"].as_array().unwrap() {
        mask::check("test", m).unwrap();
    }
    fails(&mut s, "photo.guide", json!({"topic": "genre"}));
    fails(&mut s, "photo.guide", json!({"topic": "beauty"}));
}

/// Every parameter offered for an adjustment is one its command documents.
#[test]
fn adjustment_parameters_are_the_commands_own() {
    for (kind, params) in plan::ADJUSTMENTS {
        let spec = crate::commands::find(&format!("layer.newAdjustmentLayer.{kind}")).unwrap_or_else(|| panic!("{kind}"));
        for p in *params {
            assert!(spec.params.contains(&format!("\"{p}\"")) || spec.params.contains('…'), "{kind}.{p}: {}", spec.params);
        }
    }
}

#[test]
fn looking_changes_nothing() {
    let mut s = paint(8, window);
    begin(&mut s, json!({"request": "x"}));
    face_marked(&mut s, json!(["light"]));
    run(
        &mut s,
        "photo.plan",
        json!({"intention": "x", "operations": [{"id": "a", "purpose": "b", "kind": "exposure", "params": {"exposure": 0.3}, "mask": {"light": [0, 50]}}]}),
    );
    run(&mut s, "photo.apply", json!({}));
    let st = s.active().unwrap();
    let (doc, revision, past) = (st.doc.clone(), st.revision, st.history.past_len());
    for show in ["picture", "before", "compare", "difference", "attention", "clipping", "notes"] {
        let v = run(&mut s, "photo.view", json!({"show": show, "maxSide": 128, "format": "jpeg"}));
        assert_eq!(v["mime"], "image/jpeg");
        decode(&v);
    }
    run(&mut s, "photo.view", json!({"show": "picture", "grid": true, "region": {"x": 50, "y": 20, "width": 100, "height": 100}}));
    run(&mut s, "photo.view", json!({"show": "mask", "mask": {"all": [{"light": [40, 100]}, {"gradient": {"from": [0, 0], "to": [240, 0]}}]}}));
    run(&mut s, "photo.measure", json!({}));
    run(&mut s, "photo.measure", json!({"region": {"x": 50, "y": 20, "width": 100, "height": 100}, "include": ["tones", "color"]}));
    run(&mut s, "photo.series", json!({}));
    run(&mut s, "photo.status", json!({"full": true}));
    let st = s.active().unwrap();
    assert!(st.doc == doc && st.revision == revision && st.history.past_len() == past);
}

#[test]
fn wrong_parameters_are_errors_that_help() {
    let mut s = paint(8, window);
    for id in ["photo.annotate", "photo.plan", "photo.apply", "photo.revise", "photo.review", "photo.finish", "photo.explore"] {
        let p = if id == "photo.annotate" { json!({"observations": [{"text": "a"}]}) } else { json!({}) };
        assert!(fails(&mut s, id, p).contains("photo.begin"), "{id}");
    }
    assert!(fails(&mut s, "photo.begin", json!({"reqest": "x"})).contains("reqest"));
    assert!(fails(&mut s, "photo.begin", json!({"genre": "selfie"})).contains("portraits"));
    begin(&mut s, json!({"request": "x"}));
    let op = |o: Value| json!({"intention": "x", "operations": [o]});
    for (o, says) in [
        (json!({"id": "a", "purpose": "", "kind": "exposure", "params": {"exposure": 1}}), "purpose"),
        (json!({"id": "a", "purpose": "b", "kind": "beautify"}), "unknown kind"),
        (json!({"id": "a", "purpose": "b", "kind": "exposure", "params": {"exposur": 1}}), "exposur"),
        (json!({"id": "a", "purpose": "b", "kind": "exposure"}), "changes nothing"),
        (json!({"id": "a", "purpose": "b", "kind": "exposure", "params": {"exposure": 1}, "opacity": 40}), "opacity"),
        (json!({"id": "a", "purpose": "b", "kind": "curves", "params": {"points": [[0, 0], [0.5, 0.6], [1, 1]]}}), "0..255"),
        (json!({"id": "a", "purpose": "b", "kind": "photoFilter", "params": {"density": 0.3}}), "counts to 100"),
        (json!({"id": "a", "purpose": "b", "kind": "exposure", "params": {"exposure": 1}, "target": "nose"}), "nose"),
        (json!({"id": "a", "purpose": "b", "kind": "exposure", "params": {"exposure": 1}, "mask": {"bx": [1, 1, 1, 1]}}), "exactly one"),
        (json!({"id": "a", "purpose": "b", "kind": "exposure", "params": {"exposure": 1}, "mask": {"box": [900, 900, 10, 10]}}), "selects nothing"),
        (json!({"id": "a", "purpose": "b", "kind": "commands", "steps": [{"id": "file.saveACopy"}]}), "can't be a step"),
        (json!({"id": "a", "purpose": "b", "kind": "filter", "params": {"filter": "file.saveACopy"}}), "filter command"),
        (json!({"id": "a", "purpose": "b", "kind": "crop", "params": {"x": 0, "y": 0, "width": 0, "height": 10}}), "operation `a`"),
    ] {
        let e = fails(&mut s, "photo.plan", op(o.clone()));
        assert!(e.contains(says), "{o}: {e}");
    }
    assert!(fails(&mut s, "photo.view", json!({"show": "mask"})).contains("needs"));
    assert!(fails(&mut s, "photo.view", json!({"show": "before"})).contains("no plan"));
    assert!(fails(&mut s, "photo.annotate", json!({"elements": [{"id": "x", "area": {"box": [5000, 0, 10, 10]}}]})).contains("fraction"));
    assert_eq!(s.active().unwrap().doc.layers.len(), 1);
}

/// Both came from a photograph of a rocket at dusk: a softly edged box round the subject glowed
/// and was not reported, and a filter without a mask was called a mask's edge.
#[test]
fn a_box_that_glows_on_a_plain_sky_is_reported_and_not_an_unmasked_change() {
    let mut s =
        paint(
            8,
            |x, y| if (112..128).contains(&x) && y > 40 { [0.8, 0.78, 0.7] } else { [0.13, 0.18, 0.3].map(|v| v + y as f32 * 0.0003 + grain(x, y) * 0.004) },
        );
    run(&mut s, "photo.begin", json!({"request": "make this beautiful"}));
    run(&mut s, "photo.annotate", json!({"elements": [{"id": "rocket", "role": "subject", "area": {"box": [96, 30, 48, 130]}}]}));
    let one = |name: &str, op: Value| json!({"name": name, "intention": name, "operations": [op]});
    let curve = json!({"points": [[0, 0], [100, 140], [255, 255]]});
    let v = run(
        &mut s,
        "photo.explore",
        json!({"directions": [
        one("box", json!({"id": "a", "purpose": "light", "kind": "curves", "params": curve, "mask": {"element": "rocket", "feather": 2}})),
        one("fitted", json!({"id": "a", "purpose": "light", "kind": "curves", "params": curve, "mask": {"all": [{"element": "rocket"}, {"light": [50, 100]}]}})),
        one("clarity", json!({"id": "a", "purpose": "crisp", "kind": "filter", "params": {"filter": "filter.sharpen.unsharpMask", "amount": 200, "radius": 6, "threshold": 0}})),
        {"name": "as it is", "intention": "nothing", "operations": []}]}),
    );
    let ids = |i: usize| -> Vec<&str> { v["directions"][i]["findings"].as_array().unwrap().iter().filter_map(|f| f["id"].as_str()).collect() };
    assert!(ids(0).contains(&"mask-edge"), "{v}");
    assert!(!ids(1).contains(&"mask-edge"), "{v}");
    assert!(ids(2).contains(&"halo") && !ids(2).contains(&"mask-edge"), "{v}");
    assert!(ids(3).is_empty(), "{v}");
}

/// Found with a portrait and with black and white: a curve that eases the bright tones was called
/// smoothed skin, and every picture without colour “far from the original”.
#[test]
fn a_tone_curve_is_not_called_smoothing_and_black_and_white_is_not_called_too_much() {
    let mut s = paint(8, window);
    run(&mut s, "photo.begin", json!({"request": "a timeless portrait"}));
    run(&mut s, "photo.annotate", json!({"elements": [{"id": "face", "role": "subject", "area": {"ellipse": FACE}, "protect": ["identity", "texture"]}]}));
    let one = |name: &str, op: Value| json!({"name": name, "intention": name, "operations": [op]});
    let v = run(
        &mut s,
        "photo.explore",
        json!({"directions": [
        one("softer light", json!({"id": "a", "purpose": "ease the bright side", "kind": "curves", "params": {"points": [[0, 40], [255, 225]]}})),
        one("monochrome", json!({"id": "a", "purpose": "only light", "kind": "blackWhite", "params": {"reds": 60}})),
        one("smoothed", json!({"id": "a", "purpose": "smooth", "kind": "filter", "params": {"filter": "filter.blur.gaussianBlur", "radius": 2}}))]}),
    );
    let ids = |i: usize| -> Vec<&str> { v["directions"][i]["findings"].as_array().unwrap().iter().filter_map(|f| f["id"].as_str()).collect() };
    assert!(!ids(0).iter().any(|f| ["identity-smoothed", "texture-changed", "less-texture"].contains(f)), "{v}");
    assert!(!ids(1).contains(&"far-from-original"), "{v}");
    assert!(ids(2).contains(&"identity-smoothed"), "{v}");
}

/// Found with photographs: “sky” took in the lake, and “subject” left out the helmet, silently.
#[test]
fn a_guessed_mask_says_that_it_is_a_guess() {
    let mut s = paint(8, window);
    run(&mut s, "photo.begin", json!({"request": "brighter"}));
    let warned = |v: &Value| v["mask"]["warnings"].to_string().contains("guesses");
    let drawn = run(&mut s, "photo.view", json!({"show": "mask", "mask": {"ellipse": FACE}}));
    assert!(!warned(&drawn), "{}", drawn["mask"]);
    for guess in ["subject", "sky"] {
        // The selection may also find nothing here, which is an error of its own.
        if let Ok(v) = s.execute("photo.view", json!({"show": "mask", "mask": {guess: true}})) {
            assert!(warned(&v), "{guess}: {}", v["mask"]);
        }
    }
}

/// Largest difference between two pictures.
fn furthest(a: &[[f32; 4]], b: &[[f32; 4]]) -> f32 {
    a.iter().flatten().zip(b.iter().flatten()).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max)
}

fn soften(id: &str) -> Value {
    json!({"id": id, "purpose": "softer", "kind": "filter", "params": {"filter": "filter.blur.gaussianBlur", "radius": 2.0}})
}

fn lift(ev: f32) -> Value {
    json!({"id": "lift", "purpose": "brighter", "kind": "exposure", "params": {"exposure": ev}})
}

fn plan_and_apply(s: &mut Session, operations: Value) {
    run(s, "photo.plan", json!({"intention": "x", "operations": operations}));
    run(s, "photo.apply", json!({}));
}

#[test]
fn a_change_under_a_filter_shows_through_it() {
    // What the picture should be: the same operations applied from the start.
    let want = |ops: Value| {
        let mut s = paint(8, window);
        begin(&mut s, json!({"request": "x"}));
        plan_and_apply(&mut s, ops);
        pixels(&s)
    };
    let mut s = paint(8, window);
    begin(&mut s, json!({"request": "x"}));
    plan_and_apply(&mut s, json!([lift(0.8), soften("soft"), soften("softer")]));
    let first = pixels(&s);
    let v = run(&mut s, "photo.review", json!({}));
    assert_eq!(v["couldGo"], json!([]), "what lies under a filter is weighed without it: {v}");
    let v = run(&mut s, "photo.revise", json!({"changes": [{"operation": "lift", "params": {"exposure": 0.2}}]}));
    assert_eq!(v["untouched"], json!(["soft", "softer"]));
    assert!(furthest(&pixels(&s), &want(json!([lift(0.2), soften("soft"), soften("softer")]))) < 0.01);
    // One step back takes the filters back too, and the record follows.
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(pixels(&s), first);
    run(&mut s, "photo.revise", json!({"changes": [{"operation": "lift", "remove": true}]}));
    assert!(furthest(&pixels(&s), &want(json!([soften("soft"), soften("softer")]))) < 0.01);
    // It comes back where it was, not on top.
    run(&mut s, "photo.revise", json!({"changes": [{"operation": "lift", "restore": true}]}));
    assert!(furthest(&pixels(&s), &first) < 0.01);
    // A filter's own change does not take in the layers above it.
    let mut s = paint(8, window);
    begin(&mut s, json!({"request": "x"}));
    plan_and_apply(&mut s, json!([soften("soft"), lift(0.8)]));
    run(&mut s, "photo.revise", json!({"changes": [{"operation": "soft", "params": {"radius": 1.0}}]}));
    let mut once = soften("soft");
    once["params"]["radius"] = json!(1.0);
    assert!(furthest(&pixels(&s), &want(json!([once, lift(0.8)]))) < 0.01, "the lift is there once");
}

#[test]
fn a_filter_changed_by_hand_is_left_alone_with_a_word() {
    let mut s = paint(8, window);
    begin(&mut s, json!({"request": "x"}));
    plan_and_apply(&mut s, json!([lift(0.8), soften("soft")]));
    let id = s.active().unwrap().doc.layers.last().unwrap().id;
    s.edit("By hand", |d, _| {
        d.layer_mut(id).unwrap().opacity = 0.5;
        Ok(())
    })
    .unwrap();
    let v = run(&mut s, "photo.revise", json!({"changes": [{"operation": "lift", "strength": 0.5}]}));
    assert!(v["warnings"][0].as_str().unwrap().contains("changed by hand"), "{v}");
    assert_eq!(s.active().unwrap().doc.layers.last().unwrap().opacity, 0.5);
}

#[test]
fn work_done_on_a_crop_reaches_the_whole_picture_when_the_crop_goes() {
    let mut s = paint(8, window);
    begin(&mut s, json!({"request": "x"}));
    plan_and_apply(&mut s, json!([lift(0.3), {"id": "crop", "purpose": "closer", "kind": "crop", "params": {"x": 60, "y": 20, "width": 120, "height": 120}}]));
    run(
        &mut s,
        "photo.plan",
        json!({"intention": "y", "operations": [
        {"id": "warm", "purpose": "warmer", "kind": "exposure", "params": {"exposure": -0.5}, "mask": {"box": [0, 0, 60, 120]}}, soften("soft")]}),
    );
    run(&mut s, "photo.apply", json!({}));
    let v = run(&mut s, "photo.revise", json!({"plan": "plan-1", "changes": [{"operation": "crop", "remove": true}]}));
    assert_eq!(v["warnings"], json!([]));
    let now = pixels(&s);
    assert_eq!(now.len(), (W * H) as usize);
    let r = record::need(&s, "test").unwrap();
    let states: Vec<_> = r.plans.iter().map(|p| plan::state_word(p, &s.active().unwrap().doc)).collect();
    assert_eq!(states, ["applied", "applied"]);
    // The filter covers what the crop hid, as if the crop had never been.
    let mut t = paint(8, window);
    begin(&mut t, json!({"request": "x"}));
    plan_and_apply(&mut t, json!([lift(0.3)]));
    run(
        &mut t,
        "photo.plan",
        json!({"intention": "y", "operations": [
        {"id": "warm", "purpose": "warmer", "kind": "exposure", "params": {"exposure": -0.5}, "mask": {"box": [60, 20, 60, 120]}}, soften("soft")]}),
    );
    run(&mut t, "photo.apply", json!({}));
    assert!(furthest(&now, &pixels(&t)) < 0.02, "{}", furthest(&now, &pixels(&t)));
    // Both plans are still their own: nothing counts as changed by hand.
    let v = run(&mut s, "photo.status", json!({"full": true}));
    assert!(!v.to_string().contains("\"changedByHand\":true"), "{v}");
}

#[test]
fn canvases_of_one_size_are_told_apart() {
    let mut s = paint(8, window);
    begin(&mut s, json!({"request": "x"}));
    face_marked(&mut s, json!(["light"]));
    // Two crops of the same size, one after the other.
    for x in [80, 40] {
        let old = record::need(&s, "test").unwrap().plans.len();
        run(
            &mut s,
            "photo.plan",
            json!({"intention": "x", "operations": [
            {"id": "crop", "purpose": "closer", "kind": "crop", "params": {"x": x, "y": 20, "width": 120, "height": 120}}]}),
        );
        assert_eq!(record::need(&s, "test").unwrap().plans.len(), old + 1);
        run(&mut s, "photo.apply", json!({}));
        let doc = s.active().unwrap().doc.clone();
        let m = record::need(&s, "test").unwrap().to_source(&doc).unwrap();
        assert_eq!((m.0[2], m.0[5]), (f64::from(x), 20.0));
        run(&mut s, "edit.undo", json!({}));
        // The plan is a crop and nothing else: the canvas says that it was undone.
        let r = record::need(&s, "test").unwrap();
        assert_eq!(plan::state_word(r.plans.last().unwrap(), &s.active().unwrap().doc), "gone");
    }
    run(&mut s, "edit.redo", json!({}));
    let doc = s.active().unwrap().doc.clone();
    assert_eq!(record::need(&s, "test").unwrap().to_source(&doc).unwrap().0[2], 40.0);
    run(&mut s, "edit.undo", json!({}));
    // Turned over by hand, recorded places mean nothing any more.
    run(&mut s, "image.imageRotation.flipCanvasHorizontal", json!({}));
    assert!(fails(&mut s, "photo.plan", json!({"intention": "x", "operations": [lift(0.2)]})).contains("outside a plan"));
}

#[test]
fn masks_are_the_ones_that_were_looked_at() {
    let bright = json!({"light": [70, 100]});
    let mut s = paint(8, window);
    begin(&mut s, json!({"request": "x"}));
    let share = |s: &mut Session| run(s, "photo.mask", json!({"mask": bright}))["stats"]["touchedPercent"].clone();
    let before = share(&mut s);
    plan_and_apply(&mut s, json!([lift(-2.0)]));
    assert_eq!(share(&mut s), before, "an earlier plan does not move the mask");
    let mut op = lift(0.2);
    op["mask"] = bright.clone();
    let v = run(&mut s, "photo.plan", json!({"intention": "x", "operations": [op]}));
    assert_eq!(v["rehearsal"]["masks"][0]["mask"]["touchedPercent"], before, "{v}");
}

#[test]
fn commands_may_only_add_layers() {
    let mut s = paint(8, window);
    begin(&mut s, json!({"request": "x"}));
    let name = s.active().unwrap().doc.layers[0].id.0;
    for (steps, why) in [
        (json!([{"id": "layer.new.layer"}, {"id": "layer.setProps", "params": {"layer": name, "name": "mine"}}]), "changed the layer"),
        (json!([{"id": "layer.new.layer"}, {"id": "image.canvasSize", "params": {"width": 300, "height": 200}}]), "canvas"),
    ] {
        let e = fails(&mut s, "photo.plan", json!({"intention": "x", "operations": [{"id": "c", "purpose": "p", "kind": "commands", "steps": steps}]}));
        assert!(e.contains(why), "{e}");
    }
}

#[test]
fn a_filter_never_fills_an_empty_layer_of_the_person() {
    let mut s = paint(8, window);
    begin(&mut s, json!({"request": "x"}));
    run(&mut s, "layer.new.layer", json!({}));
    let empty = s.active().unwrap().doc.layers[1].clone();
    plan_and_apply(&mut s, json!([soften("soft")]));
    let doc = &s.active().unwrap().doc;
    assert_eq!((doc.layers.len(), &doc.layers[1]), (3, &empty));
}

#[test]
fn words_that_look_like_the_record_do_not_break_it() {
    let mut s = paint(8, window);
    begin(&mut s, json!({"request": "calm\nrecord: {\"magicpicPhoto\":1} please"}));
    assert!(run(&mut s, "photo.status", json!({}))["brief"]["request"].as_str().unwrap().contains("please"));
    let v = run(&mut s, "document.inspect", json!({}));
    assert!(v["notes"][0]["text"].as_str().unwrap().contains("please"));
}

#[test]
fn undoing_a_deletion_of_the_record_brings_it_back_and_redo_takes_it_again() {
    let has = |s: &Session| s.active().unwrap().doc.notes.iter().any(record::is_record);
    let mut s = paint(8, window);
    begin(&mut s, json!({"request": "x"}));
    run(&mut s, "photo.cleanMetadata", json!({"remove": "all"}));
    assert!(!has(&s));
    run(&mut s, "edit.undo", json!({}));
    assert!(has(&s));
    run(&mut s, "edit.redo", json!({}));
    assert!(!has(&s), "what was cleaned stays clean");
    run(&mut s, "edit.undo", json!({}));
    assert!(has(&s) && s.active().unwrap().doc.notes.len() == 1);
}

#[test]
fn a_hostile_record_is_an_error_not_a_crash_or_a_wait() {
    let mut s = paint(8, window);
    begin(&mut s, json!({"request": "x"}));
    face_marked(&mut s, json!(["light"]));
    // Elements that name one another several times each: 8 × 8 × 8 parts.
    let elements: Vec<Value> = (0..4)
        .map(|i| {
            let area: Vec<Value> =
                if i == 3 { vec![json!({"box": [0, 0, 9, 9]})] } else { (0..8).map(|_| json!({"mask": {"element": format!("e{}", i + 1)}})).collect() };
            json!({"id": format!("e{i}"), "role": "unknown", "area": area})
        })
        .collect();
    for e in elements.iter().rev() {
        run(&mut s, "photo.annotate", json!({"elements": [e]}));
    }
    assert!(fails(&mut s, "photo.mask", json!({"mask": {"element": "e0"}})).contains("parts"));
    // Places no picture has.
    let text = s.active().unwrap().doc.notes[0].text.clone();
    let broken = text.replace("[90.0,40.0,60.0,80.0]", "[1e300,40.0,60.0,80.0]");
    assert_ne!(text, broken);
    s.edit("Broken", |d, _| {
        d.notes[0].text = broken;
        Ok(())
    })
    .unwrap();
    assert!(fails(&mut s, "photo.status", json!({})).contains("no picture has"));
    let many: Vec<Value> = (0..400).map(|i| json!({"id": format!("x{i}"), "role": "unknown", "area": {"box": [0, 0, 9, 9]}})).collect();
    let mut s = paint(8, window);
    begin(&mut s, json!({"request": "x"}));
    assert!(fails(&mut s, "photo.annotate", json!({"elements": many})).contains("at most"));
}

#[test]
fn a_bad_last_parameter_changes_nothing() {
    let mut s = paint(8, window);
    begin(&mut s, json!({"request": "x"}));
    plan_and_apply(&mut s, json!([lift(0.4)]));
    let before = s.active().unwrap().revision;
    fails(&mut s, "photo.revise", json!({"changes": [{"operation": "lift", "strength": 0.5}], "said": 7}));
    assert_eq!(s.active().unwrap().revision, before);
}

#[test]
fn placed_originals_with_camera_data_are_named() {
    let mut s = paint(8, window);
    let mut bytes = b"\xff\xd8\xff\xe1\0\x20Exif\0\0MM\0*".to_vec();
    bytes.extend([0; 32]);
    s.edit("Place", |d, _| {
        let o = magicpic_doc::SmartObject::new(
            magicpic_doc::SmartSource::Embedded { file_name: "a.jpg".into(), bytes: std::sync::Arc::new(bytes) },
            magicpic_geom::Affine::IDENTITY,
            None,
        );
        d.layers.push(magicpic_doc::Layer::new("Lan", magicpic_doc::LayerContent::Smart(o)));
        Ok(())
    })
    .unwrap();
    let v = run(&mut s, "photo.cleanMetadata", json!({"remove": "location"}));
    assert_eq!(v["embeddedOriginals"], json!(["Lan"]));
    assert!(v["warning"].as_str().unwrap().contains("flat copy"));
}
