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

fn in_star(px: f32, py: f32) -> bool {
    let pts: Vec<(f32, f32)> = (0..10)
        .map(|k| {
            let a = std::f32::consts::PI * k as f32 / 5.0 - std::f32::consts::FRAC_PI_2;
            let r = if k % 2 == 0 { 22.0 } else { 9.0 };
            (60.0 + r * a.cos(), 50.0 + r * a.sin())
        })
        .collect();
    let mut inside = false;
    let mut j = pts.len() - 1;
    for i in 0..pts.len() {
        let (a, b) = (pts[i], pts[j]);
        if (a.1 > py) != (b.1 > py) && px < (b.0 - a.0) * (py - a.1) / (b.1 - a.1) + a.0 {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// White page: a thin teal ring broken into dashes, a yellow star, two
/// yellow ellipses alike (one turned), a green band with a teal halo.
fn page(engine: &mut Engine, ws: &mut HeadlessWorkspace) {
    let (w, h) = (240u32, 160u32);
    run(engine, ws, "file.new", json!({"widthPx": w, "heightPx": h}));
    let mut rgba = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let mut c = [255u8, 255, 255];
            let d = ((fx - 170.0).powi(2) + (fy - 60.0).powi(2)).sqrt();
            let ang = (fy - 60.0).atan2(fx - 170.0).to_degrees().rem_euclid(360.0);
            if (d - 45.0).abs() < 1.0 && (ang as u32 / 15).is_multiple_of(2) {
                c = [55, 150, 155];
            }
            if in_star(fx, fy) {
                c = [250, 240, 10];
            }
            let e1 = ((fx - 40.0) / 14.0).powi(2) + ((fy - 120.0) / 6.0).powi(2) < 1.0;
            let (rx, ry) = (
                (fx - 100.0) * 0.866 + (fy - 120.0) * 0.5,
                -(fx - 100.0) * 0.5 + (fy - 120.0) * 0.866,
            );
            let e2 = (rx / 14.0).powi(2) + (ry / 6.0).powi(2) < 1.0;
            if e1 || e2 {
                c = [250, 240, 10];
            }
            if (fy - 140.0).abs() < 6.0 && fx > 130.0 && fx < 230.0 {
                c = [0, 170, 10];
            } else if (fy - 133.5).abs() < 0.6 && fx > 130.0 && fx < 230.0 {
                c = [55, 150, 155];
            }
            rgba.extend_from_slice(&[c[0], c[1], c[2], 255]);
        }
    }
    let canvas = &mut ws.documents_mut()[0].canvas;
    canvas.layer_stack.layers[0].tiles = iai_raster::tile::TileMap::from_rgba(&rgba, w, h);
    canvas.flatten_full();
}

fn find(objs: &[Value], pred: impl Fn(&Value) -> bool) -> &Value {
    objs.iter().find(|o| pred(o)).expect("object")
}

fn x_of(v: &Value) -> i64 {
    v["bounds"]["x"].as_i64().unwrap_or(0)
}

fn y_of(v: &Value) -> i64 {
    v["bounds"]["y"].as_i64().unwrap_or(0)
}

fn dashes_of(o: &Value) -> Vec<u32> {
    o["objects"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| v["width"].as_f64().unwrap() < 3.0 && x_of(v) > 110 && y_of(v) < 110)
        .map(|v| v["id"].as_u64().unwrap() as u32)
        .collect()
}

#[test]
fn objects_are_drawn_one_by_one_as_true_shapes_curves_and_copies() {
    let (mut engine, mut ws) = engine();
    page(&mut engine, &mut ws);
    let o = run(&mut engine, &mut ws, "vector.objects", json!({}));
    assert!(o["numberedDoc"].is_u64());
    let objs = o["objects"].as_array().unwrap().clone();
    let star = find(&objs, |v| v["looks"].as_str().unwrap().starts_with("star"));
    let band = find(&objs, |v| v["bounds"]["w"].as_i64().unwrap() > 90);
    // The halo went to the band.
    assert!(y_of(band) <= 133, "{band}");
    let ellipses: Vec<&Value> = objs
        .iter()
        .filter(|v| y_of(v) > 100 && x_of(v) < 130)
        .collect();
    assert_eq!(ellipses.len(), 2, "{o}");
    let dashes = dashes_of(&o);
    assert!(dashes.len() >= 6, "{o}");

    run(
        &mut engine,
        &mut ws,
        "vector.plan",
        json!({"items": ["Vòng tròn", "Ngôi sao", "Lá"]}),
    );
    // The frame: its dashes, one whole circle.
    let ring = run(
        &mut engine,
        &mut ws,
        "vector.draw",
        json!({"objects": dashes, "as": "ring", "name": "Vòng tròn"}),
    );
    assert_eq!(ring["drawnAs"], "ring");
    // The star: a true star.
    let s = run(
        &mut engine,
        &mut ws,
        "vector.draw",
        json!({"objects": [star["id"]], "name": "Ngôi sao"}),
    );
    assert_eq!(s["drawnAs"], "star", "{s}");
    assert!(s["score"].as_f64().unwrap() > 0.85, "{s}");
    // The band: a curve, few nodes.
    let b = run(
        &mut engine,
        &mut ws,
        "vector.draw",
        json!({"objects": [band["id"]], "as": "curve", "name": "Dải lá"}),
    );
    assert!(b["nodes"].as_u64().unwrap() <= 12, "{b}");
    assert!(b["score"].as_f64().unwrap() > 0.9, "{b}");
    // One leaf drawn, cloned onto its turned twin.
    let (a, c) = if x_of(ellipses[0]) < x_of(ellipses[1]) {
        (ellipses[0], ellipses[1])
    } else {
        (ellipses[1], ellipses[0])
    };
    let leaf = run(
        &mut engine,
        &mut ws,
        "vector.draw",
        json!({"objects": [a["id"]], "as": "curve", "name": "Lá 1", "group": "Lá"}),
    );
    let cl = run(
        &mut engine,
        &mut ws,
        "vector.clone",
        json!({"layer": leaf["layer"], "from": a["id"], "to": [c["id"]], "name": "Lá"}),
    );
    assert!(cl["copies"][0]["score"].as_f64().unwrap() > 0.85, "{cl}");
    assert_eq!(cl["copies"][0]["name"], "Lá 2");
    // Every layer in the redraw's group; the leaves in their own group.
    let canvas = &ws.documents()[0].canvas;
    let stack = &canvas.layer_stack;
    let main = stack
        .layers
        .iter()
        .find(|l| l.is_group() && l.name == GROUP_NAME)
        .unwrap();
    let leaves = stack
        .layers
        .iter()
        .find(|l| l.is_group() && l.name == "Lá")
        .unwrap();
    assert_eq!(leaves.parent_id, Some(main.id));
    let by_id = |id: &Value| {
        stack
            .layers
            .iter()
            .find(|l| l.id == id.as_u64().unwrap() as u32)
            .unwrap()
    };
    assert_eq!(by_id(&ring["layer"]).parent_id, Some(main.id));
    assert_eq!(by_id(&cl["copies"][0]["layer"]).parent_id, Some(leaves.id));
    // Later layers lie above earlier ones.
    let index = |id: &Value| {
        stack
            .layers
            .iter()
            .position(|l| l.id == id.as_u64().unwrap() as u32)
            .unwrap()
    };
    assert!(index(&s["layer"]) > index(&ring["layer"]));

    let look = run(
        &mut engine,
        &mut ws,
        "vector.look",
        json!({"rect": {"x": 100, "y": 0, "w": 140, "h": 120}}),
    );
    assert!(look["doc"].is_u64());
}

#[test]
fn letters_along_a_circle_are_measured_and_set_as_text() {
    let (mut engine, mut ws) = engine();
    page(&mut engine, &mut ws);
    let o = run(
        &mut engine,
        &mut ws,
        "vector.objects",
        json!({"numbered": false}),
    );
    let f = run(
        &mut engine,
        &mut ws,
        "vector.fit",
        json!({"objects": dashes_of(&o)}),
    );
    let arc = &f["arc"];
    assert!((arc["cx"].as_f64().unwrap() - 170.0).abs() < 1.0, "{f}");
    assert!((arc["r"].as_f64().unwrap() - 45.0).abs() < 1.5, "{f}");
    let t = run(
        &mut engine,
        &mut ws,
        "vector.text_arc",
        json!({"text": "AB C", "font": "Arial", "bold": true, "color": "#03046D",
               "cx": 170, "cy": 60, "r": 30, "fromDeg": 200, "toDeg": 340, "capHeight": 10}),
    );
    assert_eq!(t["letters"], 3, "{t}");
    let canvas = &ws.documents()[0].canvas;
    let l = canvas
        .layer_stack
        .layers
        .iter()
        .find(|l| l.id == t["group"].as_u64().unwrap() as u32)
        .unwrap();
    assert_eq!(l.name, "Chữ: AB C");
    // One text layer, still editable, set along the circle.
    let LayerType::Text(td) = &l.layer_type else {
        panic!("a text layer");
    };
    assert!(td.path.is_some());
    assert_eq!(td.content, "AB C");
    // Its letters sit on the circle of radius 30, the middle of the
    // capitals on it.
    for g in iai_text::text::text_vector_objects(td, l.offset) {
        for poly in iai_doc::vector::flatten::flatten_path(&g.path, 0.5) {
            for q in poly {
                let d = ((q.x - 170.0).powi(2) + (q.y - 60.0).powi(2)).sqrt();
                assert!((d - 30.0).abs() < 8.0, "{d}");
            }
        }
    }
}

/// The owner's logo redrawn as the agent would: `IAI_TRACE_SAMPLE=<logo>
/// IAI_TRACE_RENDER=<png> cargo test -p iai-pro --lib redraw_the_logo --
/// --ignored --nocapture`.
#[test]
#[ignore = "reads a picture named by IAI_TRACE_SAMPLE"]
fn redraw_the_logo() {
    let Ok(path) = std::env::var("IAI_TRACE_SAMPLE") else {
        return;
    };
    let (mut engine, mut ws) = engine();
    run(&mut engine, &mut ws, "file.open", json!({"path": path}));
    let o = run(&mut engine, &mut ws, "vector.objects", json!({}));
    println!("hints: {}", o["outlineHints"]);
    let objs = o["objects"].as_array().unwrap().clone();
    let colour = |v: &Value| v["color"].as_str().unwrap_or("").to_string();
    let area = |v: &Value| v["area"].as_u64().unwrap_or(0);
    let ids = |pred: &dyn Fn(&Value) -> bool| -> Vec<u64> {
        objs.iter()
            .filter(|v| pred(v))
            .map(|v| v["id"].as_u64().unwrap())
            .collect()
    };
    let teal = "#37979B";
    let blue = "#03046D";
    let yellow = "#FEF405";
    let outer = ids(&|v| colour(v) == teal && area(v) >= 1000);
    let inner = ids(&|v| colour(v) == teal && area(v) < 1000);
    let letters = ids(&|v| colour(v) == blue && area(v) > 200);
    let width = |v: &Value| v["width"].as_f64().unwrap_or(9.0);
    let thin = |v: &Value| width(v) < 3.0;
    // Back to front: the big pieces, the largest first.
    let mut big: Vec<&Value> = objs
        .iter()
        .filter(|v| area(v) > 1500 && !thin(v) && colour(v) != teal && colour(v) != yellow)
        .collect();
    big.sort_by_key(|v| std::cmp::Reverse(area(v)));
    let small = ids(&|v| {
        area(v) <= 1500 && !thin(v) && colour(v) != teal && colour(v) != yellow && colour(v) != blue
    });
    let lines = ids(&|v| thin(v) && colour(v) != teal && colour(v) != blue);
    let grains = ids(&|v| colour(v) == yellow);
    let mut log = Vec::new();
    for id in &outer {
        log.push(run(
            &mut engine,
            &mut ws,
            "vector.draw",
            json!({"objects": [id], "as": "ring", "name": "Vòng ngoài"}),
        ));
    }
    log.push(run(
        &mut engine,
        &mut ws,
        "vector.draw",
        json!({"objects": inner, "as": "ring", "name": "Vòng trong"}),
    ));
    for v in &big {
        // A shape with lines in it: drawn whole, the lines' pixels too, in
        // its own colour; the lines go on top after.
        let mut with: Vec<u64> = vec![v["id"].as_u64().unwrap()];
        for t in v["touches"].as_array().unwrap() {
            if let Some(o) = objs.iter().find(|o| o["id"] == *t)
                && thin(o)
                && colour(o) != teal
            {
                with.push(t.as_u64().unwrap());
            }
        }
        log.push(run(
            &mut engine,
            &mut ws,
            "vector.draw",
            json!({"objects": with, "as": "curve", "tolerance": 1.2, "fill": colour(v),
                   "name": format!("Mảng {}", v["id"])}),
        ));
    }
    for id in &small {
        log.push(run(
            &mut engine,
            &mut ws,
            "vector.draw",
            json!({"objects": [id], "name": format!("Chi tiết {id}")}),
        ));
    }
    for id in &lines {
        log.push(run(
            &mut engine,
            &mut ws,
            "vector.draw",
            json!({"objects": [id], "as": "curve", "name": format!("Đường {id}")}),
        ));
    }
    for id in &grains {
        log.push(run(
            &mut engine,
            &mut ws,
            "vector.draw",
            json!({"objects": [id], "tolerance": 1.2, "name": format!("Vàng {id}"), "group": "Bông lúa"}),
        ));
    }
    let fit = run(
        &mut engine,
        &mut ws,
        "vector.fit",
        json!({"objects": letters}),
    );
    println!("letters arc {}", fit["arc"]);
    let arc = &fit["arc"];
    if arc.is_object() {
        log.push(run(
            &mut engine,
            &mut ws,
            "vector.text_arc",
            json!({"text": "TRUONG MAM NON MINH THAO 1", "font": "Arial", "bold": true,
                   "color": blue, "cx": arc["cx"], "cy": arc["cy"], "r": arc["r"],
                   "fromDeg": arc["fromDeg"], "toDeg": arc["toDeg"],
                   "capHeight": arc["thickness"].as_f64().unwrap_or(30.0)}),
        ));
    }
    for l in &log {
        println!("{} {} {}", l["drawnAs"], l["score"], l["nodes"]);
    }
    if let Ok(out) = std::env::var("IAI_TRACE_RENDER") {
        let look = run(&mut engine, &mut ws, "vector.look", json!({}));
        let id = look["doc"].as_u64().unwrap() as u32;
        let d = ws.documents().iter().find(|d| d.id.0 == id).unwrap();
        let px = d.canvas.flatten_for_export();
        image::RgbaImage::from_raw(d.canvas.width, d.canvas.height, px)
            .unwrap()
            .save(out)
            .unwrap();
    }
}

/// A real picture's objects, timed: `IAI_VECTOR_SAMPLE=<png>` (the periodic
/// table of 09/11 held the window 75 s). Run in release:
/// `cargo test -p iai-pro --release --lib objects_of_a_sample -- --ignored --nocapture`.
#[test]
#[ignore]
fn objects_of_a_sample_are_found_quickly() {
    let Ok(path) = std::env::var("IAI_VECTOR_SAMPLE") else {
        return;
    };
    let (mut engine, mut ws) = engine();
    run(&mut engine, &mut ws, "file.open", json!({"path": path}));
    run(&mut engine, &mut ws, "vector.sheet", json!({}));
    let t = std::time::Instant::now();
    let o = run(
        &mut engine,
        &mut ws,
        "vector.objects",
        json!({"numbered": false}),
    );
    let took = t.elapsed();
    let lines = run(&mut engine, &mut ws, "vector.text_lines", json!({}));
    let tall: Vec<f64> = lines["lines"]
        .as_array()
        .map(|v| {
            v.iter()
                .filter_map(|l| l["letterHeight"].as_f64())
                .collect()
        })
        .unwrap_or_default();
    let biggest = tall.iter().copied().fold(0.0, f64::max);
    // The tallest lines: letters or parts of a drawing taken for them.
    if let Some(all) = lines["lines"].as_array() {
        for l in all
            .iter()
            .filter(|l| l["letterHeight"].as_f64().unwrap_or(0.0) > 40.0)
        {
            println!("tall line {l}");
        }
    }
    println!(
        "objects {} in {took:?}; lines {}, tallest letters {biggest:.0} px",
        o["objects"].as_array().map_or(0, Vec::len),
        tall.len()
    );
    if !cfg!(debug_assertions) {
        assert!(took.as_secs_f32() < 3.0, "{took:?}");
    }
}
