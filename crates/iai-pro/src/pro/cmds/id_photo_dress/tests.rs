use super::*;

use iai_engine::{CommandCall, Engine, HeadlessWorkspace, Policy, Reply, Source, Workspace};
use serde_json::json;

#[test]
fn the_similarity_found_is_the_one_that_moved_the_points() {
    let truth = Similarity {
        re: 1.2 * 0.3f32.cos(),
        im: 1.2 * 0.3f32.sin(),
        tx: 40.0,
        ty: -25.0,
    };
    let from: Vec<[f32; 2]> = (0..30)
        .map(|i| [(i * 37 % 211) as f32, (i * 53 % 173) as f32])
        .collect();
    let to: Vec<[f32; 2]> = from.iter().map(|p| truth.apply(*p)).collect();
    let (found, left) = similarity(&from, &to).unwrap();
    assert!(left < 1e-2, "{left}");
    for (a, b) in [
        (found.re, truth.re),
        (found.im, truth.im),
        (found.tx, truth.tx),
        (found.ty, truth.ty),
    ] {
        assert!((a - b).abs() < 1e-3, "{found:?} vs {truth:?}");
    }
    assert!((found.scale() - 1.2).abs() < 1e-4);
    // There and back.
    let back = found.inverse().unwrap();
    let p = back.apply(found.apply([12.0, 34.0]));
    assert!((p[0] - 12.0).abs() < 1e-3 && (p[1] - 34.0).abs() < 1e-3);
    assert!(similarity(&from[..1], &to[..1]).is_none());
}

#[test]
fn a_picture_is_drawn_where_the_similarity_puts_it() {
    // A 4×4 picture, one red pixel at (1, 2).
    let mut src = vec![0u8; 4 * 4 * 4];
    for px in src.chunks_exact_mut(4) {
        px.copy_from_slice(&[0, 0, 255, 255]);
    }
    src[(2 * 4 + 1) * 4..(2 * 4 + 1) * 4 + 4].copy_from_slice(&[255, 0, 0, 255]);
    // Moved 3 right and 1 down, onto 8×8.
    let moved = Similarity {
        re: 1.0,
        im: 0.0,
        tx: 3.0,
        ty: 1.0,
    };
    let out = warp(&src, 4, 4, &moved, 8, 8);
    let at = |x: usize, y: usize| &out[(y * 8 + x) * 4..(y * 8 + x) * 4 + 4];
    assert_eq!(at(4, 3), [255, 0, 0, 255]);
    assert_eq!(at(3, 1), [0, 0, 255, 255]);
    // Where it does not reach: nothing.
    assert_eq!(at(0, 0)[3], 0);
    assert_eq!(at(7, 7)[3], 0);
}

#[test]
fn softening_keeps_an_even_map_even_and_blurs_an_edge() {
    let (w, h) = (20, 10);
    let mut even = vec![200u8; w * h];
    soften(&mut even, w, h, 3);
    assert!(even.iter().all(|&v| v == 200));
    let mut edge: Vec<u8> = (0..w * h)
        .map(|i| if i % w < 10 { 0 } else { 255 })
        .collect();
    soften(&mut edge, w, h, 2);
    let row: Vec<u8> = edge[5 * w..6 * w].to_vec();
    assert_eq!((row[0], row[19]), (0, 255));
    assert!(
        row[9] > 0 && row[9] < 255 && row[10] > 0 && row[10] < 255,
        "{row:?}"
    );
}

fn engine() -> (Engine, HeadlessWorkspace) {
    (
        Engine::new(crate::pro::cmds::registry(), Source::Test, Policy::all()),
        HeadlessWorkspace::new(),
    )
}

fn run(
    engine: &mut Engine,
    ws: &mut HeadlessWorkspace,
    command: &str,
    args: serde_json::Value,
) -> serde_json::Value {
    match engine
        .session(ws)
        .execute(CommandCall::new(command, args))
        .unwrap_or_else(|e| panic!("{command}: {e:?}"))
    {
        Reply::Done { result, .. } => result,
        other => panic!("{command}: {other:?}"),
    }
}

#[test]
fn the_ai_is_shown_the_photo_with_what_the_customer_photo_missed_in_grey() {
    let dir = std::env::temp_dir().join(format!("iai-dress-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (mut engine, mut ws) = engine();
    run(
        &mut engine,
        &mut ws,
        "file.new",
        json!({"widthPx": 30, "heightPx": 40}),
    );

    // Not an ID photo of iAi's: as it looks, nothing missing.
    let plain = dir.join("plain.png");
    let r = run(
        &mut engine,
        &mut ws,
        "id_photo.dress_input",
        json!({"path": plain.display().to_string()}),
    );
    assert_eq!(r["missing"], false);
    let img = image::open(&plain).unwrap().to_rgb8();
    assert_eq!(img.dimensions(), (30, 40));
    assert_eq!(img.get_pixel(15, 35).0, [255, 255, 255]);

    // An ID photo whose customer's photo reached down to row 30 only.
    {
        let doc = &mut ws.documents_mut()[0];
        let canvas = &mut doc.canvas;
        let idx = canvas.layer_stack.add_layer(30, 40);
        let layer = &mut canvas.layer_stack.layers[idx];
        layer.name = ORIGINAL_LAYER.to_string();
        let rgba: Vec<u8> = (0..30 * 40)
            .flat_map(|i| {
                if i / 30 < 30 {
                    [10, 20, 30, 255]
                } else {
                    [0, 0, 0, 0]
                }
            })
            .collect();
        layer.tiles = TileMap::from_rgba(&rgba, 30, 40);
        layer.add_mask(false);
    }
    let marked = dir.join("marked.png");
    let r = run(
        &mut engine,
        &mut ws,
        "id_photo.dress_input",
        json!({"path": marked.display().to_string()}),
    );
    assert_eq!(r["missing"], true);
    let img = image::open(&marked).unwrap().to_rgb8();
    assert_eq!(img.get_pixel(15, 35).0, MISSING_GREY);
    assert_ne!(img.get_pixel(15, 5).0, MISSING_GREY);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dressing_wants_a_picture_that_opens() {
    let (mut engine, mut ws) = engine();
    run(
        &mut engine,
        &mut ws,
        "file.new",
        json!({"widthPx": 30, "heightPx": 40}),
    );
    let e = engine
        .session(&mut ws)
        .execute(CommandCall::new(
            "id_photo.dress",
            json!({"path": std::env::temp_dir().join("iai-no-such-picture.jpg").display().to_string()}),
        ))
        .unwrap_err();
    // A machine without the model (the CI builder) is told that first.
    let installed = SEGMENT_MODEL.is_installed();
    assert!(
        matches!(e.code, ErrorCode::Io | ErrorCode::NotEnabled) && installed
            || matches!(e.code, ErrorCode::ModelMissing) && !installed,
        "{e:?}"
    );
}

/// With the real models: `IAI_DRESS_DIR` holds `chat.jpg` (a tight shot) and
/// `ai.jpg` (a picture an AI drew of it); writes what the AI is shown, the
/// dressed photo both ways, and the layer's mask beside them.
#[test]
#[ignore]
fn probe_dress_with_the_real_models() {
    let Ok(dir) = std::env::var("IAI_DRESS_DIR") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let at = |name: &str| dir.join(name).display().to_string();
    for keep in [false, true] {
        let (mut engine, mut ws) = engine();
        let mut go = |command: &str, args: serde_json::Value| {
            let mut s = engine.session(&mut ws);
            match s.execute(CommandCall::new(command, args)) {
                Ok(Reply::Done { result, .. }) => result,
                Ok(Reply::Started { job }) => {
                    match s.wait(job, std::time::Duration::from_secs(600)) {
                        Some(iai_engine::JobState::Done { result, .. }) => result,
                        other => panic!("{command}: {other:?}"),
                    }
                }
                Err(e) => panic!("{command}: {e:?}"),
            }
        };
        go("file.open", json!({"path": at("chat.jpg")}));
        go("id_photo.make", json!({"size": "3x4", "backdrop": "white"}));
        let shown = go("id_photo.dress_input", json!({"path": at("input.jpg")}));
        println!("input: {shown}");
        let t = std::time::Instant::now();
        let dressed = go(
            "id_photo.dress",
            json!({"path": at("ai.jpg"), "keepClothes": keep}),
        );
        println!("dress (keep {keep}) in {:?}: {dressed}", t.elapsed());
        let tag = if keep { "giu_ao" } else { "thay_ao" };
        go(
            "file.export",
            json!({"path": at(&format!("ket_qua_{tag}.jpg"))}),
        );
        let canvas = &ws.documents_mut()[0].canvas;
        let layer = canvas
            .layer_stack
            .layers
            .iter()
            .find(|l| l.name == LAYER_NAME)
            .unwrap();
        let mask = layer.mask.as_ref().unwrap().tiles.flatten();
        let grey: Vec<u8> = mask.chunks_exact(4).map(|p| p[0]).collect();
        image::GrayImage::from_raw(canvas.width, canvas.height, grey)
            .unwrap()
            .save(dir.join(format!("mask_{tag}.png")))
            .unwrap();
    }
}
