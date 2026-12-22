//! The photographic workflow over MCP, the way a client goes it: headless against real files,
//! and bridged against an app stand-in that runs the real engine.
//!
//! What a vision model would say about the picture is written into these tests by hand (the
//! scene is painted by [`portrait`]): they prove the tools, not anybody's taste. Runs with a real
//! model are described in `docs/photographic-intelligence-evaluation.md`.

use magicpic_automation::{Headless, MagicpicMcp};
use serde_json::{Value, json};

use crate::seeing::{CONTROL_TOKEN, Mcp, Workspace, call, connect, engine_app, error_of, image_of, json_of};

const W: u32 = 480;
const H: u32 = 320;
/// The painted face: x, y, width, height of its ellipse.
const FACE: [f32; 4] = [180.0, 80.0, 120.0, 160.0];

/// A face lit by a window at the left of a dim room, with fine texture everywhere and a small
/// bright sign at the right.
fn portrait(x: u32, y: u32) -> [u8; 3] {
    let h = (x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263)).wrapping_mul(1_274_126_177);
    let g = (((h >> 16) & 0xff) as f32 / 255.0 - 0.5) * 0.04;
    let (dx, dy) = ((x as f32 - FACE[0] - FACE[2] / 2.0) / (FACE[2] / 2.0), (y as f32 - FACE[1] - FACE[3] / 2.0) / (FACE[3] / 2.0));
    let c = if dx * dx + dy * dy <= 1.0 {
        let l = 0.8 - (x as f32 - FACE[0]) / FACE[2] * 0.5 + g;
        [l, l * 0.76, l * 0.6]
    } else if x < 70 {
        [0.95 + g * 0.2, 0.9 + g * 0.2, 0.78 + g * 0.2]
    } else if (400..440).contains(&x) && (40..70).contains(&y) {
        [0.85 + g, 0.12 + g, 0.12 + g]
    } else {
        let l = 0.25 - x as f32 / W as f32 * 0.12 + g;
        [l, l * 0.92, l * 0.82]
    };
    c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
}

fn write_picture(ws: &Workspace, name: &str, f: impl Fn(u32, u32) -> [u8; 3], exif: Option<Vec<u8>>) {
    let px: Vec<u8> = (0..W * H).flat_map(|i| f(i % W, i / W)).collect();
    let mut img = magicpic_codecs::Image::from_u8(W, H, magicpic_codecs::ChannelLayout::Rgb, px).unwrap();
    img.meta.exif = exif;
    let format = if name.ends_with(".jpg") { magicpic_codecs::Format::Jpeg } else { magicpic_codecs::Format::Png };
    std::fs::write(ws.0.join(name), magicpic_codecs::encode(&img, format, &Default::default()).unwrap()).unwrap();
}

async fn run(client: &Mcp, id: &str, params: Value) -> Value {
    json_of(&call(client, "command_run", json!({"id": id, "params": params})).await)
}

async fn fails(client: &Mcp, id: &str, params: Value) -> String {
    error_of(&call(client, "command_run", json!({"id": id, "params": params})).await)
}

/// Look: the picture must arrive as an image, not as text.
async fn look(client: &Mcp, params: Value) -> (magicpic_codecs::Image, Value) {
    let r = call(client, "command_run", json!({"id": "photo.view", "params": params})).await;
    let (img, _, _) = image_of(&r);
    let note = json_of(&r);
    assert!(note.get("base64").is_none(), "the bytes are not repeated as text");
    (img, note)
}

fn at(img: &magicpic_codecs::Image, x: u32, y: u32) -> f32 {
    let px = img.to_rgba8();
    let mut s = 0.0;
    for j in y..y + 8 {
        for i in x..x + 8 {
            let k = ((j * img.dimensions().0 + i) * 4) as usize;
            s += px[k..k + 3].iter().map(|v| f32::from(*v)).sum::<f32>() / 3.0 / 64.0;
        }
    }
    s
}

/// Brief, look, record, plan, apply. Gives the plan's reply.
async fn develop(client: &Mcp) -> Value {
    // The wish as it was said, and what is only assumed.
    let v = run(client, "photo.begin", json!({"request": "Ảnh mẹ mình hơi tối, làm đẹp lên giúp mình nhé", "genre": "portraits", "assumed": [{"what": "for the family album", "confidence": "medium"}]})).await;
    assert_eq!(v["brief"]["language"], "vi");
    // The picture as it is, two other ways of seeing it, and one part at full size.
    let (whole, _) = look(client, json!({"maxSide": 480})).await;
    assert_eq!(whole.dimensions(), (W, H));
    for view in ["luminance", "masses"] {
        image_of(&call(client, "render_preview", json!({"view": view, "max_side": 300})).await);
    }
    let (close, _) = look(client, json!({"region": {"x": 190, "y": 100, "width": 100, "height": 100}})).await;
    assert_eq!(close.dimensions(), (100, 100), "full size, pixel for pixel");
    let v = run(client, "photo.measure", json!({"region": {"x": 180, "y": 80, "width": 120, "height": 160}})).await;
    assert_eq!(v["light"]["brighterTowards"], "left", "{v}");
    // What was seen, where, and what must stay.
    run(
        client,
        "photo.annotate",
        json!({
            "observations": [
                {"text": "The window lights the left cheek; the right side falls into shadow", "area": {"box": [180, 80, 120, 160]}, "basis": "view"},
                {"text": "The red sign pulls the eye out of the picture", "area": {"box": [400, 40, 40, 30]}, "basis": "view"},
                {"text": "Quiet and close", "kind": "interpretation"}],
            "elements": [
                {"id": "face", "name": "her face", "role": "subject", "area": {"ellipse": FACE}, "protect": ["identity", "texture", "light", "warmth"]},
                {"id": "window", "role": "light", "area": {"box": [0, 0, 70, 320]}, "protect": ["highlights"]},
                {"id": "sign", "role": "distraction", "area": {"box": [400, 40, 40, 30]}}],
        }),
    )
    .await;
    let r = call(client, "command_run", json!({"id": "photo.plan", "params": {
        "name": "Closer to her", "intention": "Her face comes forward out of the quiet room; the window stays the light",
        "operations": [
            {"id": "sign-quiet", "purpose": "The sign stops calling", "kind": "hueSaturation", "params": {"saturation": -75, "lightness": -30}, "mask": {"element": "sign", "grow": 3, "feather": 2}, "target": "sign"},
            {"id": "face-light", "purpose": "A little more light where she looks", "kind": "curves", "params": {"points": [[0, 0], [115, 148], [255, 255]]}, "mask": {"element": "face", "feather": 14}, "target": "face"},
            {"id": "warmth", "purpose": "The evening in the room", "kind": "photoFilter", "params": {"density": 45}}],
    }})).await;
    let v = json_of(&r);
    assert_eq!(v["plan"], "plan-1", "{v}");
    v
}

#[tokio::test(flavor = "multi_thread")]
async fn one_sentence_becomes_a_reviewed_edit_with_a_checked_export() {
    let ws = Workspace::new("photo-e2e");
    write_picture(&ws, "me.png", portrait, None);
    let raw = std::fs::read(ws.0.join("me.png")).unwrap();
    let client = connect(ws.server()).await;

    // Discovery: the server says what to do with such a wish, and where to read more.
    let info = client.peer_info().unwrap();
    let instructions = info.instructions.clone().unwrap();
    assert!(instructions.contains("photo.guide") && instructions.contains("đẹp hơn"));
    let prompts = client.list_all_prompts().await.unwrap();
    assert_eq!(prompts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["develop_photo", "choose_photos", "review_photo"]);
    let guide = run(&client, "photo.guide", json!({"topic": "workflow"})).await;
    assert!(guide.to_string().contains("photo.annotate"));
    let listed = json_of(&call(&client, "command_list", json!({"filter": "photo.", "brief": true})).await);
    assert!(listed.as_array().unwrap().iter().filter(|c| c["id"].as_str().unwrap().starts_with("photo.")).count() >= 15);

    json_of(&call(&client, "doc_open", json!({"path": "me.png"})).await);
    develop(&client).await;
    let revision = json_of(&call(&client, "doc_inspect", json!({})).await)["revision"].as_u64().unwrap();
    assert_eq!(json_of(&call(&client, "doc_inspect", json!({})).await)["layers"].as_array().unwrap().len(), 1, "looking and planning changed nothing");
    look(&client, json!({"show": "plan"})).await;

    // Applied only to the picture it was made for, in one step.
    let e = error_of(&call(&client, "command_run", json!({"id": "photo.apply", "expect_revision": revision + 40})).await);
    assert!(e.contains("changed since"), "{e}");
    let v = json_of(&call(&client, "command_run", json!({"id": "photo.apply", "params": {"plan": "plan-1"}, "expect_revision": revision})).await);
    assert_eq!(v["layers"].as_array().unwrap().len(), 3);
    let state = json_of(&call(&client, "doc_inspect", json!({})).await);
    let layers = state["layers"].as_array().unwrap();
    assert_eq!(layers.len(), 4);
    assert_eq!(layers.iter().filter(|l| l["hasMask"] == true).count(), 3, "every adjustment can be masked by hand later: {state}");

    // Look at before and after, and close up; then review what is really there.
    let (sheet, _) = look(&client, json!({"show": "compare"})).await;
    assert!(sheet.dimensions().0 > W || sheet.dimensions().1 > H);
    look(&client, json!({"element": "face"})).await;
    let v = run(
        &client,
        "photo.review",
        json!({"verdicts": [{"by": "colorist", "words": "The whole room turned orange; the window lost its white", "keep": false}]}),
    )
    .await;
    assert!(v["findings"].as_array().unwrap().iter().all(|f| f["evidence"].is_object() || f["evidence"].is_string()), "{v}");
    // The questionable one is reduced, and nothing else is touched.
    let v = run(&client, "photo.revise", json!({"changes": [{"operation": "warmth", "strength": 0.35, "mask": {"element": "window", "invert": true, "feather": 20}}], "because": "the filter coloured the window light"})).await;
    assert_eq!(v["untouched"], json!(["sign-quiet", "face-light"]));
    let (after, _) = look(&client, json!({"maxSide": 480})).await;
    let (before, _) = look(&client, json!({"show": "before", "maxSide": 480})).await;
    assert!(at(&after, 210, 150) > at(&before, 210, 150) + 4.0, "her face is lighter");
    assert!(at(&after, 415, 50) < at(&before, 415, 50) - 10.0, "the sign is quieter");
    assert!((at(&after, 20, 150) - at(&before, 20, 150)).abs() < 2.0, "the window is as it was");
    let v = run(&client, "photo.finish", json!({"outcome": "delivered", "summary": "Mặt mẹ sáng hơn một chút, tấm biển đỏ dịu xuống, ánh cửa sổ giữ nguyên."}))
        .await;
    assert_eq!(v["changes"].as_array().unwrap().len(), 3);

    // The master keeps the layers; the copy is flat, and is opened again and compared.
    json_of(&call(&client, "doc_save", json!({"path": "me.pcraft"})).await);
    json_of(&call(&client, "doc_export", json!({"path": "me-final.jpg", "quality": 92, "metadata": "none"})).await);
    json_of(&call(&client, "doc_open", json!({"path": "me-final.jpg"})).await);
    let v = run(&client, "photo.check", json!({"master": 0, "expect": {"width": W, "height": H, "noMetadata": true}})).await;
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(std::fs::read(ws.0.join("me.png")).unwrap(), raw, "the original file is untouched");
    // Another day, another client: the work can be taken up again.
    let again = connect(ws.server()).await;
    json_of(&call(&again, "doc_open", json!({"path": "me.pcraft"})).await);
    let v = run(&again, "photo.status", json!({})).await;
    assert_eq!(v["plans"][0]["state"], "applied");
    assert!(v["brief"]["request"].as_str().unwrap().contains("mẹ"));
    run(&again, "photo.revise", json!({"said": "Ảnh đẹp nhưng da hơi giả", "changes": [{"operation": "face-light", "strength": 0.6}]})).await;
    again.cancel().await.unwrap();
    client.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_way_works_in_the_running_app() {
    let ws = Workspace::new("photo-bridge");
    write_picture(&ws, "me.png", portrait, None);
    let mut backend = Headless::trusted_local();
    backend.handle("doc.open", json!({"path": ws.0.join("me.png")})).unwrap();
    let (addr, app) = engine_app(backend).await;
    let client = connect(MagicpicMcp::bridge(&addr, CONTROL_TOKEN).unwrap()).await;
    develop(&client).await;
    run(&client, "photo.apply", json!({})).await;
    look(&client, json!({"show": "compare"})).await;
    run(&client, "photo.review", json!({"verdicts": [{"by": "photographer", "words": "She is in front now", "keep": true}]})).await;
    run(&client, "photo.revise", json!({"changes": [{"operation": "warmth", "remove": true}]})).await;
    look(&client, json!({"show": "compare"})).await;
    run(&client, "photo.finish", json!({"outcome": "delivered", "summary": "x"})).await;
    assert!(error_of(&call(&client, "photos_sheet", json!({})).await).contains("photo.series"));
    assert!(error_of(&call(&client, "doc_export", json!({"path": "x.jpg", "metadata": "none"})).await).contains("photo.cleanMetadata"));
    client.cancel().await.unwrap();
    let (backend, _) = app.await.unwrap();
    assert_eq!(backend.session.active().unwrap().doc.layer_count(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_without_eyes_is_not_allowed_to_say_it_saw() {
    let ws = Workspace::new("photo-blind");
    write_picture(&ws, "me.png", portrait, None);
    let client = connect(ws.server()).await;
    json_of(&call(&client, "doc_open", json!({"path": "me.png"})).await);
    run(&client, "photo.begin", json!({"request": "brighter", "vision": false})).await;
    assert!(fails(&client, "photo.annotate", json!({"observations": [{"text": "She smiles"}]})).await.contains("vision"));
    let guide = run(&client, "photo.guide", json!({"topic": "withoutVision"})).await;
    assert!(!guide.to_string().is_empty());
    // Nobody can go around the guard by batching.
    let e = json_of(&call(&client, "command_batch", json!({"atomic": true, "steps": [{"id": "photo.apply"}]})).await);
    assert!(e.to_string().contains("error"), "{e}");
    client.cancel().await.unwrap();
}

/// EXIF with a time, and a GPS directory.
fn exif(second: u32) -> Vec<u8> {
    let mut b = b"II*\0\x08\0\0\0".to_vec();
    let entry = |b: &mut Vec<u8>, tag: u16, kind: u16, n: u32, v: u32| {
        b.extend(tag.to_le_bytes());
        b.extend(kind.to_le_bytes());
        b.extend(n.to_le_bytes());
        b.extend(v.to_le_bytes());
    };
    b.extend(2u16.to_le_bytes());
    entry(&mut b, 0x8769, 4, 1, 38);
    entry(&mut b, 0x8825, 4, 1, 76);
    b.extend([0; 4]);
    b.extend(1u16.to_le_bytes()); // 38
    entry(&mut b, 0x9003, 2, 20, 56);
    b.extend([0; 4]); // ..56
    b.extend(format!("2026:05:01 10:00:{second:02}\0").as_bytes()); // ..76
    b.extend(1u16.to_le_bytes());
    entry(&mut b, 2, 5, 3, 94);
    b.extend([0; 4]);
    b.extend([21, 0, 0, 0, 1, 0, 0, 0].repeat(3));
    b
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_is_looked_through_and_the_choice_is_written_down() {
    let ws = Workspace::new("photo-cull");
    let shifted = |d: u32| move |x: u32, y: u32| portrait((x + d).min(W - 1), y);
    write_picture(&ws, "a1.jpg", shifted(0), Some(exif(1)));
    write_picture(&ws, "a2.jpg", shifted(3), Some(exif(2)));
    write_picture(&ws, "b.jpg", |x, y| [(x / 2) as u8, (y / 2) as u8, 90], Some(exif(40)));
    std::fs::write(ws.0.join("broken.jpg"), b"not a picture").unwrap();
    std::fs::write(ws.0.join("notes.txt"), b"x").unwrap();
    let client = connect(ws.server()).await;
    let r = call(&client, "photos_sheet", json!({"limit": 3})).await;
    let (img, mime, _) = image_of(&r);
    assert!(img.dimensions().0 > 500 && mime == "image/jpeg");
    let v = json_of(&r);
    assert_eq!((v["total"].as_u64(), v["nextOffset"].as_u64()), (Some(4), Some(3)));
    assert_eq!(v["belongTogether"][0]["numbers"], json!([1, 2]), "{v}");
    assert_eq!(v["pictures"][0]["path"], "a1.jpg");
    assert_eq!(v["pictures"][1]["taken"], "2026:05:01 10:00:02");
    let id = v["pictures"][0]["id"].clone();
    let v = json_of(&call(&client, "photos_sheet", json!({"offset": 3})).await);
    assert_eq!(v["unread"][0]["path"], "broken.jpg");
    // Nothing was opened for it.
    assert_eq!(json_of(&call(&client, "session_list", json!({})).await)["documents"], json!([]));

    let choice = |path: &str, c: &str| json!({"path": path, "choice": c, "reason": "her eyes are open"});
    let args =
        json!({"file": "choice.json", "note": "for grandmother", "pictures": [choice("a2.jpg", "pick"), choice("a1.jpg", "no"), choice("b.jpg", "maybe")]});
    let v = json_of(&call(&client, "photos_select", args.clone()).await);
    assert_eq!((v["picks"].as_u64(), v["nos"].as_u64()), (Some(1), Some(1)));
    assert!(error_of(&call(&client, "photos_select", args).await).contains("not written over"));
    let file: Value = serde_json::from_slice(&std::fs::read(ws.0.join("choice.json")).unwrap()).unwrap();
    assert_eq!(file["pictures"][1]["id"], id);
    let v = json_of(&call(&client, "photos_sheet", json!({"selection": "choice.json"})).await);
    assert_eq!(v["pictures"].as_array().unwrap().iter().map(|p| p["path"].as_str().unwrap()).collect::<Vec<_>>(), ["a2.jpg", "b.jpg"]);
    for f in ["a1.jpg", "a2.jpg", "b.jpg", "broken.jpg"] {
        assert!(ws.0.join(f).exists());
    }
    for (args, says) in [
        (json!({"file": "x.txt", "pictures": [choice("b.jpg", "pick")]}), ".json"),
        (json!({"file": "../x.json", "pictures": [choice("b.jpg", "pick")]}), "automation"),
        (json!({"file": "x.json", "pictures": [choice("b.jpg", "reject")]}), "pick, maybe or no"),
        (json!({"file": "x.json", "pictures": [choice("gone.jpg", "pick")]}), "gone.jpg"),
        (json!({"file": "x.json", "pictures": []}), "1 to"),
    ] {
        let e = error_of(&call(&client, "photos_select", args).await);
        assert!(e.contains(says), "{e}");
    }
    assert!(error_of(&call(&client, "photos_sheet", json!({"dir": "../"})).await).contains("automation"));
    assert!(error_of(&call(&client, "photos_sheet", json!({"selection": "notes.txt"})).await).contains("selection file"));
    client.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn pictures_of_one_name_in_two_folders_are_two_pictures() {
    let (a, b) = (Workspace::new("photo-root-a"), Workspace::new("photo-root-b"));
    write_picture(&a, "1.jpg", portrait, None);
    write_picture(&b, "1.jpg", |x, y| [(x / 2) as u8, (y / 2) as u8, 90], None);
    write_picture(&b, "2.jpg", portrait, None);
    let ws = magicpic_automation::AuthorizedWorkspace::with_read_roots([a.0.as_path(), b.0.as_path()], None).unwrap();
    let client = connect(MagicpicMcp::headless_with_workspace(ws)).await;
    let v = json_of(&call(&client, "photos_sheet", json!({})).await);
    let ids: std::collections::HashSet<&str> = v["pictures"].as_array().unwrap().iter().map(|p| p["id"].as_str().unwrap()).collect();
    // The two called 1.jpg differ; 2.jpg is the same picture as the first of them.
    assert_eq!((v["total"].as_u64(), v["unread"].as_array().unwrap().len(), ids.len()), (Some(3), 0, 2), "{v}");
    client.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_copy_can_leave_the_house_without_saying_where_it_was_taken() {
    let ws = Workspace::new("photo-private");
    write_picture(&ws, "a.jpg", portrait, Some(exif(1)));
    let client = connect(ws.server()).await;
    json_of(&call(&client, "doc_open", json!({"path": "a.jpg"})).await);
    for (name, metadata, location, camera) in [("all.jpg", "all", true, true), ("there.jpg", "noLocation", false, true), ("none.jpg", "none", false, false)] {
        json_of(&call(&client, "doc_export", json!({"path": name, "metadata": metadata})).await);
        let bytes = std::fs::read(ws.0.join(name)).unwrap();
        let img = magicpic_codecs::decode(&bytes).unwrap();
        assert_eq!(img.meta.exif.is_some(), camera, "{name}");
        json_of(&call(&client, "doc_open", json!({"path": name})).await);
        let v = run(&client, "photo.check", json!({"master": 0, "expect": {"noLocation": true}})).await;
        assert_eq!(v["ok"], !location, "{name}: {v}");
        json_of(&call(&client, "doc_close", json!({})).await);
        json_of(&call(&client, "doc_select", json!({"index": 0})).await);
    }
    assert!(error_of(&call(&client, "doc_export", json!({"path": "x.jpg", "metadata": "some"})).await).contains("noLocation"));
    // What is left out can't be put back, so it never takes the place of a file.
    let before = std::fs::read(ws.0.join("all.jpg")).unwrap();
    for path in ["all.jpg", "a.jpg"] {
        for tool in ["doc_export", "doc_save"] {
            let e = error_of(&call(&client, tool, json!({"path": path, "metadata": "none"})).await);
            assert!(e.contains("already"), "{e}");
        }
    }
    assert_eq!(std::fs::read(ws.0.join("all.jpg")).unwrap(), before);
    // A placed original keeps its own EXIF inside a layered file; a flat copy does not have it.
    json_of(&call(&client, "doc_place", json!({"path": "a.jpg"})).await);
    let e = error_of(&call(&client, "doc_save", json!({"path": "layered.psd", "metadata": "noLocation"})).await);
    assert!(e.contains("placed originals") && !ws.0.join("layered.psd").exists(), "{e}");
    json_of(&call(&client, "doc_export", json!({"path": "flat.jpg", "metadata": "none"})).await);
    assert!(magicpic_codecs::decode(&std::fs::read(ws.0.join("flat.jpg")).unwrap()).unwrap().meta.exif.is_none());
    // A clean-up can be tied to the state that was looked at, like every edit of the workflow.
    let r = call(&client, "command_run", json!({"id": "photo.cleanMetadata", "params": {"remove": "location"}, "expect_revision": 1})).await;
    assert!(error_of(&r).contains("Nothing was changed"));
    client.cancel().await.unwrap();
}
