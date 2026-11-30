use super::*;

use iai_engine::{
    CommandCall, Engine, HeadlessWorkspace, JobState, Policy, Reply, Source, Workspace,
};
use serde_json::{Value, json};

fn engine() -> (Engine, HeadlessWorkspace) {
    (
        Engine::new(crate::pro::cmds::registry(), Source::Test, Policy::all()),
        HeadlessWorkspace::new(),
    )
}

/// Run a command, waiting for it when it is a job.
fn try_run(
    engine: &mut Engine,
    ws: &mut HeadlessWorkspace,
    command: &str,
    args: Value,
) -> Result<Value, CmdError> {
    let mut s = engine.session(ws);
    match s.execute(CommandCall::new(command, args))? {
        Reply::Done { result, .. } => Ok(result),
        Reply::Started { job } => match s.wait(job, std::time::Duration::from_secs(120)) {
            Some(JobState::Done { result, .. }) => Ok(result),
            Some(JobState::Failed { error }) => Err(error),
            other => panic!("{command}: {other:?}"),
        },
    }
}

fn run(engine: &mut Engine, ws: &mut HeadlessWorkspace, command: &str, args: Value) -> Value {
    try_run(engine, ws, command, args).unwrap_or_else(|e| panic!("{command}: {e:?}"))
}

/// A white page with a black disc, a black ring and two black lobes either
/// side of x = 150 joined by a bar (symmetric), anti-aliased.
fn page(engine: &mut Engine, ws: &mut HeadlessWorkspace) {
    let (w, h) = (240u32, 120u32);
    run(engine, ws, "file.new", json!({"widthPx": w, "heightPx": h}));
    let ink = |x: f32, y: f32| {
        let d = |cx: f32, cy: f32| ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
        let lobe = |cx: f32| (x - cx).powi(2) / 196.0 + (y - 90.0).powi(2) / 64.0 < 1.0;
        let bar = (x - 150.0).abs() < 14.0 && (y - 90.0).abs() < 3.0;
        d(30.0, 30.0) < 18.0
            || (12.0..22.0).contains(&d(90.0, 40.0))
            || lobe(130.0)
            || lobe(170.0)
            || bar
    };
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let mut n = 0u32;
            for sy in 0..4 {
                for sx in 0..4 {
                    n += u32::from(ink(
                        x as f32 + (sx as f32 + 0.5) / 4.0,
                        y as f32 + (sy as f32 + 0.5) / 4.0,
                    ));
                }
            }
            let v = (255 - n * 255 / 16) as u8;
            rgba.extend_from_slice(&[v, v, v, 255]);
        }
    }
    let canvas = &mut ws.documents_mut()[0].canvas;
    canvas.layer_stack.layers[0].tiles = iai_raster::tile::TileMap::from_rgba(&rgba, w, h);
    canvas.flatten_full();
}

#[test]
fn a_picture_is_traced_into_a_group_of_vector_layers_and_checked() {
    let (mut engine, mut ws) = engine();
    page(&mut engine, &mut ws);
    let t = run(&mut engine, &mut ws, "vector.trace", json!({}));
    let objects = t["objects"].as_array().unwrap();
    assert_eq!(objects.len(), 3, "{t}");
    // Disc, ring, then the lobes: as the page reads.
    let canvas = &ws.documents()[0].canvas;
    let group = canvas
        .layer_stack
        .layers
        .iter()
        .find(|l| l.id == t["group"].as_u64().unwrap() as u32)
        .unwrap();
    assert!(group.is_group());
    assert_eq!(group.name, "Vẽ lại vector");
    for o in objects {
        let id = o["layer"].as_u64().unwrap() as u32;
        let l = canvas
            .layer_stack
            .layers
            .iter()
            .find(|l| l.id == id)
            .unwrap();
        assert_eq!(l.parent_id, Some(group.id));
        let LayerType::Vector(VectorGeometry::Path(obj)) = &l.layer_type else {
            panic!("not a path");
        };
        assert!(matches!(
            obj.style.fill,
            iai_doc::vector::style::Paint::Solid(_)
        ));
    }
    // The ring keeps its hole.
    let ring = &objects[1];
    assert!(ring["bounds"]["x"].as_i64().unwrap() > 60, "{ring}");
    let lobes = objects
        .iter()
        .find(|o| o["bounds"]["w"].as_u64().unwrap() > 60)
        .expect("the lobes, one object");
    let v = &lobes["symmetry"]["vertical"];
    assert!((v["at"].as_f64().unwrap() - 150.0).abs() <= 0.5, "{lobes}");
    assert!(v["score"].as_f64().unwrap() > 0.95, "{lobes}");

    let c = run(
        &mut engine,
        &mut ws,
        "vector.check",
        json!({"source": t["source"], "layers": [t["group"]], "threshold": t["threshold"], "diff": true}),
    );
    assert!(c["percent"].as_f64().unwrap() >= 99.0, "{c}");
    assert_eq!(c["layers"].as_array().unwrap().len(), 3);
    let diff = c["diffDoc"].as_u64().unwrap() as u32;
    assert!(
        ws.documents()
            .iter()
            .any(|d| d.id.0 == diff && d.title == "Chỗ lệch")
    );
    // The tab the person looks at stays where it was.
    assert_eq!(ws.active(), Some(0));
}

#[test]
fn a_symmetric_object_is_retraced_mirrored_into_the_same_group() {
    let (mut engine, mut ws) = engine();
    page(&mut engine, &mut ws);
    let t = run(&mut engine, &mut ws, "vector.trace", json!({}));
    let lobes = t["objects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["bounds"]["w"].as_u64().unwrap() > 60)
        .unwrap()
        .clone();
    run(
        &mut engine,
        &mut ws,
        "layer.delete",
        json!({"layer": lobes["layer"]}),
    );
    let b = &lobes["bounds"];
    let r = run(
        &mut engine,
        &mut ws,
        "vector.trace",
        json!({
            "rect": {"x": b["x"].as_i64().unwrap() - 4, "y": b["y"].as_i64().unwrap() - 4,
                     "w": b["w"].as_u64().unwrap() + 8, "h": b["h"].as_u64().unwrap() + 8},
            "mirror": {"axis": "vertical", "at": 150.0},
            "into": t["group"],
            "name": "Hoa văn"
        }),
    );
    assert_eq!(r["group"], t["group"]);
    let id = r["objects"][0]["layer"].as_u64().unwrap() as u32;
    let canvas = &ws.documents()[0].canvas;
    let l = canvas
        .layer_stack
        .layers
        .iter()
        .find(|l| l.id == id)
        .unwrap();
    assert_eq!(l.name, "Hoa văn 1");
    assert_eq!(l.parent_id, Some(t["group"].as_u64().unwrap() as u32));
    // Its nodes mirror each other about x = 150.
    let LayerType::Vector(VectorGeometry::Path(obj)) = &l.layer_type else {
        panic!("not a path");
    };
    let xs: Vec<f32> = iai_doc::vector::flatten::flatten_path(&obj.path, 0.05)
        .into_iter()
        .flatten()
        .map(|p| p.x)
        .collect();
    let (lo, hi) = xs
        .iter()
        .fold((f32::MAX, f32::MIN), |a, &x| (a.0.min(x), a.1.max(x)));
    assert!(((lo + hi) / 2.0 - 150.0).abs() < 0.3, "{lo} {hi}");
}

#[test]
fn nodes_are_read_moved_simplified_and_undone_in_one_step() {
    let (mut engine, mut ws) = engine();
    page(&mut engine, &mut ws);
    let t = run(&mut engine, &mut ws, "vector.trace", json!({}));
    let disc = t["objects"][0]["layer"].clone();
    let n = run(&mut engine, &mut ws, "vector.nodes", json!({"layer": disc}));
    assert_eq!(n["contours"].as_array().unwrap().len(), 1);
    let before = n["total"].as_u64().unwrap();
    let first = &n["contours"][0]["nodes"][0];
    let (x, y) = (first["x"].as_f64().unwrap(), first["y"].as_f64().unwrap());
    let m = run(
        &mut engine,
        &mut ws,
        "vector.nodes",
        json!({"layer": disc, "edits": [
            {"op": "move", "contour": 0, "node": 0, "x": x + 5.0, "y": y},
            {"op": "kind", "contour": 0, "node": 0, "kind": "corner"}
        ]}),
    );
    let moved = &m["contours"][0]["nodes"][0];
    assert!(
        (moved["x"].as_f64().unwrap() - (x + 5.0)).abs() < 0.11,
        "{m}"
    );
    assert_eq!(moved["kind"], "corner");
    run(&mut engine, &mut ws, "edit.undo", json!({}));
    let back = run(&mut engine, &mut ws, "vector.nodes", json!({"layer": disc}));
    assert!((back["contours"][0]["nodes"][0]["x"].as_f64().unwrap() - x).abs() < 0.11);

    // A loose tracing simplified: fewer nodes, still a disc.
    let loose = run(
        &mut engine,
        &mut ws,
        "vector.trace",
        json!({"tolerance": 0.05, "name": "Lỏng"}),
    );
    let lid = loose["objects"][0]["layer"].clone();
    let many = run(&mut engine, &mut ws, "vector.nodes", json!({"layer": lid}))["total"]
        .as_u64()
        .unwrap();
    let s = run(
        &mut engine,
        &mut ws,
        "vector.nodes",
        json!({"layer": lid, "edits": [{"op": "simplify", "tolerance": 0.5}]}),
    );
    let few = s["total"].as_u64().unwrap();
    assert!(
        few < many && few <= before + 2,
        "{many} -> {few} (traced {before})"
    );
    let b = &s["bounds"];
    assert!((36..=42).contains(&b["w"].as_i64().unwrap()), "{s}");
}

#[test]
fn a_shape_is_not_a_path_to_edit_and_a_blank_page_has_nothing_to_trace() {
    let (mut engine, mut ws) = engine();
    run(
        &mut engine,
        &mut ws,
        "file.new",
        json!({"widthPx": 50, "heightPx": 50}),
    );
    let e = try_run(&mut engine, &mut ws, "vector.trace", json!({})).unwrap_err();
    assert_eq!(e.code, ErrorCode::NotFound);
    let shape = run(
        &mut engine,
        &mut ws,
        "vector.add_shape",
        json!({"shape": "rectangle", "rect": {"x": 5, "y": 5, "w": 20, "h": 20}, "fill": "#000000"}),
    );
    let e = engine
        .session(&mut ws)
        .execute(CommandCall::new(
            "vector.nodes",
            json!({"layer": shape["layer"]}),
        ))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::BadParams);
}

#[test]
fn the_vector_layers_are_saved_as_svg_and_pdf_without_the_picture() {
    let dir = std::env::temp_dir().join(format!("iai-vector-save-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (mut engine, mut ws) = engine();
    page(&mut engine, &mut ws);
    run(&mut engine, &mut ws, "vector.trace", json!({}));
    let svg = dir.join("hoa_van.svg");
    let r = run(
        &mut engine,
        &mut ws,
        "vector.save",
        json!({"path": svg.display().to_string()}),
    );
    assert_eq!(r["vectors"], 3);
    let text = std::fs::read_to_string(&svg).unwrap();
    assert!(text.matches("<path").count() >= 3, "{text}");
    assert!(!text.contains("<image"), "the picture is left out");
    let pdf = dir.join("hoa_van.pdf");
    run(
        &mut engine,
        &mut ws,
        "vector.save",
        json!({"path": pdf.display().to_string()}),
    );
    assert!(std::fs::read(&pdf).unwrap().starts_with(b"%PDF"));
    // The document keeps its picture.
    assert!(ws.documents()[0].canvas.layer_stack.layers[0].visible);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A white page with a red disc on a blue square and a black bar: a logo.
fn logo(engine: &mut Engine, ws: &mut HeadlessWorkspace) {
    let (w, h) = (160u32, 120u32);
    run(engine, ws, "file.new", json!({"widthPx": w, "heightPx": h}));
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let mut c = [255.0f32; 3];
            let mut lay = |cov: f32, col: [f32; 3]| {
                let cov = cov.clamp(0.0, 1.0);
                for k in 0..3 {
                    c[k] = c[k] * (1.0 - cov) + col[k] * cov;
                }
            };
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let sq = (30.5 - (fx - 60.0).abs()).min(30.5 - (fy - 50.0).abs());
            lay(sq, [30.0, 60.0, 200.0]);
            let d = ((fx - 60.0).powi(2) + (fy - 50.0).powi(2)).sqrt();
            lay(18.5 - d, [220.0, 30.0, 30.0]);
            let bar = (4.5 - (fy - 100.0).abs()).min(50.5 - (fx - 80.0).abs());
            lay(bar, [10.0, 10.0, 10.0]);
            rgba.extend_from_slice(&[c[0] as u8, c[1] as u8, c[2] as u8, 255]);
        }
    }
    let canvas = &mut ws.documents_mut()[0].canvas;
    canvas.layer_stack.layers[0].tiles = iai_raster::tile::TileMap::from_rgba(&rgba, w, h);
    canvas.flatten_full();
}

#[test]
fn a_logo_of_colours_is_traced_one_layer_per_colour_and_checked_by_colour() {
    let (mut engine, mut ws) = engine();
    logo(&mut engine, &mut ws);
    let t = run(&mut engine, &mut ws, "vector.trace", json!({}));
    assert_eq!(t["mode"], "color", "{t}");
    let objects = t["objects"].as_array().unwrap();
    assert_eq!(objects.len(), 3, "{t}");
    // The largest colour (blue) at the bottom, then red and black above.
    let colour = |o: &Value| {
        let c = o["color"].as_str().unwrap();
        let v = |i: usize| u8::from_str_radix(&c[i..i + 2], 16).unwrap();
        (v(1), v(3), v(5))
    };
    let (r, _, b) = colour(&objects[0]);
    assert!(b > 150 && r < 80, "{t}");
    let canvas = &ws.documents()[0].canvas;
    let index = |o: &Value| {
        let id = o["layer"].as_u64().unwrap() as u32;
        canvas
            .layer_stack
            .layers
            .iter()
            .position(|l| l.id == id)
            .unwrap()
    };
    assert!(index(&objects[0]) < index(&objects[1]) && index(&objects[1]) < index(&objects[2]));
    let c = run(
        &mut engine,
        &mut ws,
        "vector.check",
        json!({"source": t["source"], "layers": [t["group"]], "diff": true}),
    );
    assert!(c["colorPercent"].as_f64().unwrap() >= 97.0, "{c}");

    // The same logo traced as ink alone: the check sees the colours wrong.
    run(
        &mut engine,
        &mut ws,
        "layer.delete",
        json!({"layer": t["group"]}),
    );
    let ink = run(&mut engine, &mut ws, "vector.trace", json!({"mode": "ink"}));
    assert_eq!(ink["mode"], "ink");
    let c = run(
        &mut engine,
        &mut ws,
        "vector.check",
        json!({"source": ink["source"], "layers": [ink["group"]]}),
    );
    assert!(c["colorPercent"].as_f64().unwrap() < 90.0, "{c}");
    assert!(c["verdict"].as_str().unwrap().contains("color"), "{c}");
}

/// M4.4: `liveText` also writes the drawing with its words as real text.
#[test]
fn an_svg_with_live_text_keeps_the_words_as_text() {
    let dir = std::env::temp_dir().join(format!("iai-vector-live-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (mut engine, mut ws) = engine();
    page(&mut engine, &mut ws);
    run(&mut engine, &mut ws, "vector.trace", json!({}));
    run(
        &mut engine,
        &mut ws,
        "text.add",
        json!({"text": "Giá 50K & <ưu đãi>", "x": 10, "y": 10, "sizePx": 30, "font": "Arial",
               "bold": true, "color": "#C02020"}),
    );
    let svg = dir.join("bang_gia.svg");
    let r = run(
        &mut engine,
        &mut ws,
        "vector.save",
        json!({"path": svg.display().to_string(), "liveText": true}),
    );
    let live = r["liveTextPath"].as_str().expect("the live file");
    assert!(live.ends_with("bang_gia-chu-that.svg"), "{r}");
    let text = std::fs::read_to_string(live).unwrap();
    assert!(text.contains("font-family=\"Arial\""), "{text}");
    assert!(text.contains("Giá 50K &amp; &lt;ưu đãi&gt;"), "{text}");
    assert!(text.contains("font-weight=\"bold\""), "{text}");
    // The curves' file keeps the words as outlines.
    let curves = std::fs::read_to_string(&svg).unwrap();
    assert!(!curves.contains("<text"), "outlines only");
    let _ = std::fs::remove_dir_all(&dir);
}

/// M4.3.2: a line painted with a gradient stays vectors in the PDF (a
/// filled outline with a shading), the picture nowhere.
#[test]
fn a_gradient_outline_stays_vector_in_the_pdf() {
    let dir = std::env::temp_dir().join(format!("iai-vector-gline-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (mut engine, mut ws) = engine();
    run(
        &mut engine,
        &mut ws,
        "file.new",
        json!({"widthPx": 200, "heightPx": 120}),
    );
    let ring = run(
        &mut engine,
        &mut ws,
        "vector.build",
        json!({"kind": "circle", "cx": 100, "cy": 60, "r": 40, "fill": "#FFFFFF",
               "stroke": "#000000", "strokeWidth": 8, "name": "Vòng"}),
    );
    run(
        &mut engine,
        &mut ws,
        "vector.gradient",
        json!({"layer": ring["layer"], "from": [60, 60], "to": [140, 60], "stroke": true,
               "colors": ["#E02020", "#2020E0"]}),
    );
    let pdf = dir.join("vong.pdf");
    run(
        &mut engine,
        &mut ws,
        "vector.save",
        json!({"path": pdf.display().to_string()}),
    );
    let bytes = std::fs::read(&pdf).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(!text.contains("/Subtype /Image"), "no picture in it");
    assert!(text.contains("/ShadingType"), "the gradient as a shading");
    // The document is as it was: one layer, its outline a gradient.
    let names = ws.documents()[0]
        .canvas
        .layer_stack
        .layers
        .iter()
        .filter(|l| l.name.contains("(nét)"))
        .count();
    assert_eq!(names, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// §8 point 24: a PDF with bleed: the page grown, the background carried
/// out to the new edge, crop marks; the size said is the trimmed one.
#[test]
fn a_pdf_with_bleed_carries_the_background_out() {
    let dir = std::env::temp_dir().join(format!("iai-vector-bleed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (mut engine, mut ws) = engine();
    run(
        &mut engine,
        &mut ws,
        "file.new",
        json!({"widthPx": 300, "heightPx": 200}),
    );
    run(
        &mut engine,
        &mut ws,
        "vector.build",
        json!({"kind": "rect", "x": 0, "y": 0, "w": 300, "h": 200, "fill": "#20A060", "name": "Nền"}),
    );
    let pdf = dir.join("to_roi.pdf");
    let plain = run(
        &mut engine,
        &mut ws,
        "vector.save",
        json!({"path": dir.join("khong.pdf").display().to_string()}),
    );
    let bled = run(
        &mut engine,
        &mut ws,
        "vector.save",
        json!({"path": pdf.display().to_string(), "bleedMm": 3}),
    );
    assert_eq!(plain["widthMm"], bled["widthMm"], "{bled}");
    let text = String::from_utf8_lossy(&std::fs::read(&pdf).unwrap()).to_string();
    assert!(text.contains("/TrimBox"), "trim box for the shop");
    assert!(
        !text.contains("/Subtype /Image"),
        "the background stays a vector"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
