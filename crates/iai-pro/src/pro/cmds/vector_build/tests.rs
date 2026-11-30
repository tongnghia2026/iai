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

fn run(engine: &mut Engine, ws: &mut HeadlessWorkspace, command: &str, args: Value) -> Value {
    let mut s = engine.session(ws);
    match s.execute(CommandCall::new(command, args)) {
        Ok(Reply::Done { result, .. }) => result,
        Ok(Reply::Started { job }) => match s.wait(job, std::time::Duration::from_secs(120)) {
            Some(JobState::Done { result, .. }) => result,
            other => panic!("{command}: {other:?}"),
        },
        Err(e) => panic!("{command}: {e:?}"),
    }
}

/// A white page with `paint(x, y)`'s colours on it.
fn page(
    engine: &mut Engine,
    ws: &mut HeadlessWorkspace,
    w: u32,
    h: u32,
    paint: impl Fn(f32, f32) -> [u8; 3],
) {
    run(engine, ws, "file.new", json!({"widthPx": w, "heightPx": h}));
    let mut rgba = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let c = paint(x as f32 + 0.5, y as f32 + 0.5);
            rgba.extend_from_slice(&[c[0], c[1], c[2], 255]);
        }
    }
    let canvas = &mut ws.documents_mut()[0].canvas;
    canvas.layer_stack.layers[0].tiles = iai_raster::tile::TileMap::from_rgba(&rgba, w, h);
    canvas.flatten_full();
}

fn layer_names(ws: &mut HeadlessWorkspace) -> Vec<String> {
    ws.documents_mut()[0]
        .canvas
        .layer_stack
        .layers
        .iter()
        .map(|l| l.name.clone())
        .collect()
}

#[test]
fn outlined_art_becomes_stacked_pieces_with_fill_and_stroke() {
    let (mut engine, mut ws) = engine();
    // Two orange discs edged in red, the right one over the left.
    page(&mut engine, &mut ws, 170, 120, |fx, fy| {
        let dl = ((fx - 60.0).powi(2) + (fy - 60.0).powi(2)).sqrt();
        let dr = ((fx - 100.0).powi(2) + (fy - 60.0).powi(2)).sqrt();
        let mut c = [255, 255, 255];
        if dl < 36.0 {
            c = if dl > 32.0 {
                [200, 30, 0]
            } else {
                [255, 140, 0]
            };
        }
        if dr < 36.0 {
            c = if dr > 32.0 {
                [200, 30, 0]
            } else {
                [255, 140, 0]
            };
        }
        c
    });
    let out = run(
        &mut engine,
        &mut ws,
        "vector.outlined",
        json!({"name": "Hai đĩa", "pieceName": "Đĩa", "colors": 6}),
    );
    let pieces = out["pieces"].as_array().expect("pieces");
    assert_eq!(pieces.len(), 2, "{out}");
    assert!(pieces[0]["hidden"].as_u64().unwrap() > 300, "{out}");
    assert_eq!(out["strokeColor"], "#C81E00", "{out}");
    let names = layer_names(&mut ws);
    assert!(names.contains(&"Hai đĩa".to_string()), "{names:?}");
    assert!(names.contains(&"Đĩa 1".to_string()) && names.contains(&"Đĩa 2".to_string()));
    // Each piece filled and stroked, the stroke round-joined.
    let doc = &ws.documents_mut()[0];
    let layer = doc
        .canvas
        .layer_stack
        .layers
        .iter()
        .find(|l| l.name == "Đĩa 1")
        .expect("piece");
    let LayerType::Vector(VectorGeometry::Path(o)) = &layer.layer_type else {
        panic!("not a path");
    };
    assert!(matches!(
        o.style.fill,
        iai_doc::vector::style::Paint::Solid(_)
    ));
    assert!(matches!(
        o.style.stroke,
        iai_doc::vector::style::Paint::Solid(_)
    ));
    assert!((o.style.stroke_style.width - 4.0).abs() < 1.5);
    assert_eq!(o.style.stroke_style.join, LineJoin::Round);
}

#[test]
fn a_gear_is_built_from_its_measures_and_a_layer_repeats_round() {
    let (mut engine, mut ws) = engine();
    run(
        &mut engine,
        &mut ws,
        "file.new",
        json!({"widthPx": 200, "heightPx": 200}),
    );
    let g = run(
        &mut engine,
        &mut ws,
        "vector.build",
        json!({"kind": "gear", "cx": 100, "cy": 100, "r": 80, "inner": 64, "sides": 16,
               "hole": 20, "fill": "#336699", "name": "Bánh răng"}),
    );
    assert_eq!(g["nodes"], 16 * 4 + 4, "{g}");
    let b = &g["bounds"];
    assert!((b["w"].as_i64().unwrap() - 160).abs() <= 4, "{g}");
    let ring = run(
        &mut engine,
        &mut ws,
        "vector.build",
        json!({"kind": "ring", "cx": 100, "cy": 100, "r": 90, "width": 3,
               "stroke": "#000000", "name": "Vòng viền"}),
    );
    let petal = run(
        &mut engine,
        &mut ws,
        "vector.build",
        json!({"kind": "ellipse", "cx": 100, "cy": 40, "rx": 6, "ry": 18,
               "fill": "#FF0000", "name": "Cánh hoa 1"}),
    );
    let r = run(
        &mut engine,
        &mut ws,
        "vector.repeat",
        json!({"layer": petal["layer"], "count": 6, "cx": 100, "cy": 100, "name": "Cánh hoa"}),
    );
    assert_eq!(r["layers"].as_array().unwrap().len(), 5);
    let names = layer_names(&mut ws);
    assert!(names.contains(&"Cánh hoa 6".to_string()), "{names:?}");
    // The third petal, a third of a turn on: below and right of the centre.
    let doc = &ws.documents_mut()[0];
    let third = doc
        .canvas
        .layer_stack
        .layers
        .iter()
        .find(|l| l.name == "Cánh hoa 3")
        .expect("petal");
    let (cx, cy) = (
        third.offset.0 as f32 + third.width as f32 / 2.0,
        third.offset.1 as f32 + third.height as f32 / 2.0,
    );
    assert!((cx - (100.0 + 60.0 * 0.866)).abs() < 3.0, "{cx}");
    assert!((cy - 130.0).abs() < 3.0, "{cy}");
    let _ = ring;
}

#[test]
fn an_svg_file_opens_as_vector_layers() {
    let (mut engine, mut ws) = engine();
    let dir = std::env::temp_dir().join(format!("iai_import_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let file = dir.join("logo.svg");
    std::fs::write(
        &file,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="60">
            <rect x="5" y="5" width="50" height="30" fill="#00aa00"/>
            <circle cx="90" cy="30" r="20" fill="none" stroke="#ff0000" stroke-width="4"/>
        </svg>"##,
    )
    .expect("write");
    let out = run(
        &mut engine,
        &mut ws,
        "vector.import",
        json!({"path": file.display().to_string()}),
    );
    assert_eq!(out["shapeLayers"], 2, "{out}");
    assert_eq!(out["width"], 120);
    let names = ws
        .documents_mut()
        .last()
        .expect("doc")
        .canvas
        .layer_stack
        .layers
        .iter()
        .map(|l| l.name.clone())
        .collect::<Vec<_>>();
    assert!(
        names.contains(&"Hình 1".to_string()) && names.contains(&"Nét vector".to_string()),
        "{names:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn lines_of_letters_are_found_with_their_size() {
    let (mut engine, mut ws) = engine();
    // Two rows of dark «u» shapes like letters: five 10 px tall, then five
    // 20 px tall in red; and a big green panel that is no letter (solid
    // blocks are cells, not letters). (A short row twice the print's size
    // is read by the OCR model to be believed: these shapes are no words.)
    page(&mut engine, &mut ws, 300, 160, |fx, fy| {
        let in_row = |y0: f32, h: f32, n: u32, w: f32, gap: f32| {
            let t = (w / 4.0).max(2.0);
            (0..n).any(|k| {
                let x0 = 20.0 + k as f32 * (w + gap);
                let inside = fx >= x0 && fx < x0 + w && fy >= y0 && fy < y0 + h;
                let hollow = fx >= x0 + t && fx < x0 + w - t && fy < y0 + h - t;
                inside && !hollow
            })
        };
        if in_row(20.0, 10.0, 5, 7.0, 3.0) {
            [20, 20, 20]
        } else if in_row(60.0, 20.0, 5, 14.0, 5.0) {
            [220, 0, 0]
        } else if fx > 200.0 && fy > 100.0 {
            [0, 160, 0]
        } else {
            [255, 255, 255]
        }
    });
    let out = run(&mut engine, &mut ws, "vector.text_lines", json!({}));
    let lines = out["lines"].as_array().expect("lines");
    assert_eq!(lines.len(), 2, "{out}");
    assert_eq!(lines[0]["objects"].as_array().unwrap().len(), 5);
    assert!(
        (lines[0]["letterHeight"].as_f64().unwrap() - 10.0).abs() < 1.5,
        "{out}"
    );
    assert!(
        (lines[1]["letterHeight"].as_f64().unwrap() - 20.0).abs() < 1.5,
        "{out}"
    );
    assert_eq!(lines[1]["color"], "#DC0000");
}

#[test]
fn light_is_read_off_the_picture_and_a_shape_glows() {
    let (mut engine, mut ws) = engine();
    // Dark blue at the left fading to light blue at the right.
    page(&mut engine, &mut ws, 200, 100, |fx, _| {
        let t = fx / 200.0;
        [(20.0 + 180.0 * t) as u8, (40.0 + 180.0 * t) as u8, 255]
    });
    let disc = run(
        &mut engine,
        &mut ws,
        "vector.build",
        json!({"kind": "circle", "cx": 100, "cy": 50, "r": 40, "fill": "#000000",
               "name": "Nút"}),
    );
    let g = run(
        &mut engine,
        &mut ws,
        "vector.gradient",
        json!({"layer": disc["layer"], "from": [10, 50], "to": [190, 50]}),
    );
    let colours = g["colors"].as_array().expect("colours");
    assert_eq!(colours.len(), 4, "{g}");
    assert_ne!(colours[0], colours[3]);
    let doc = &ws.documents_mut()[0];
    let layer = doc
        .canvas
        .layer_stack
        .layers
        .iter()
        .find(|l| l.name == "Nút")
        .expect("disc");
    let LayerType::Vector(VectorGeometry::Path(o)) = &layer.layer_type else {
        panic!("path");
    };
    assert!(matches!(
        o.style.fill,
        iai_doc::vector::style::Paint::Gradient(_)
    ));
    let glow = run(
        &mut engine,
        &mut ws,
        "vector.glow",
        json!({"layer": disc["layer"], "color": "#66CCFF", "size": 12}),
    );
    // 12 px of light: a ring every 1.5 px.
    assert_eq!(glow["layers"].as_array().unwrap().len(), 8);
    let names = layer_names(&mut ws);
    let gi = names
        .iter()
        .position(|n| n == "Ánh sáng: Nút")
        .expect("group");
    let li = names.iter().position(|n| n == "Nút").expect("layer");
    assert!(gi < li, "the glow is under the shape: {names:?}");
}

#[test]
fn a_shape_casts_a_soft_shadow_under_itself() {
    let (mut engine, mut ws) = engine();
    page(&mut engine, &mut ws, 200, 100, |_, _| [255, 255, 255]);
    let disc = run(
        &mut engine,
        &mut ws,
        "vector.build",
        json!({"kind": "circle", "cx": 100, "cy": 50, "r": 30, "fill": "#FF0000",
               "name": "Nút"}),
    );
    let hard = run(
        &mut engine,
        &mut ws,
        "vector.shadow",
        json!({"layer": disc["layer"], "offset": [5, 5]}),
    );
    assert_eq!(hard["layers"].as_array().unwrap().len(), 1, "{hard}");
    let soft = run(
        &mut engine,
        &mut ws,
        "vector.shadow",
        json!({"layer": disc["layer"], "offset": [6, 8], "blur": 9}),
    );
    assert_eq!(soft["layers"].as_array().unwrap().len(), 6, "{soft}");
    let names = layer_names(&mut ws);
    let gi = names
        .iter()
        .position(|n| n == "Bóng đổ: Nút")
        .expect("group");
    let li = names.iter().position(|n| n == "Nút").expect("layer");
    assert!(gi < li, "the shadow is under the shape: {names:?}");
    // The shadow sits where it was moved to.
    let doc = &ws.documents_mut()[0];
    let ring = doc
        .canvas
        .layer_stack
        .layers
        .iter()
        .find(|l| l.name == "Bóng 6")
        .expect("ring");
    let LayerType::Vector(VectorGeometry::Path(o)) = &ring.layer_type else {
        panic!("path");
    };
    let p = o.transform.apply_point(Point::new(0.0, 0.0));
    let q = doc
        .canvas
        .layer_stack
        .layers
        .iter()
        .find(|l| l.name == "Nút")
        .and_then(|l| match &l.layer_type {
            LayerType::Vector(VectorGeometry::Path(o)) => {
                Some(o.transform.apply_point(Point::new(0.0, 0.0)))
            }
            _ => None,
        })
        .expect("disc");
    assert!((p.x - q.x - 6.0).abs() < 0.01 && (p.y - q.y - 8.0).abs() < 0.01);
}

#[test]
fn fades_blends_extrusions_and_grids() {
    let (mut engine, mut ws) = engine();
    page(&mut engine, &mut ws, 300, 200, |_, _| [255, 255, 255]);
    let a = run(
        &mut engine,
        &mut ws,
        "vector.build",
        json!({"kind": "circle", "cx": 40, "cy": 50, "r": 20, "fill": "#FF0000", "name": "A"}),
    );
    let b = run(
        &mut engine,
        &mut ws,
        "vector.build",
        json!({"kind": "rect", "cx": 240, "cy": 50, "w": 50, "h": 50, "fill": "#0000FF",
               "name": "B"}),
    );
    let blend = run(
        &mut engine,
        &mut ws,
        "vector.blend",
        json!({"from": a["layer"], "to": b["layer"], "steps": 3}),
    );
    assert_eq!(blend["layers"].as_array().unwrap().len(), 3, "{blend}");
    let ext = run(
        &mut engine,
        &mut ws,
        "vector.extrude",
        json!({"layer": b["layer"], "depth": [8, 10], "shade": true}),
    );
    assert_eq!(ext["layers"].as_array().unwrap().len(), 1, "{ext}");
    let grid = run(
        &mut engine,
        &mut ws,
        "vector.grid",
        json!({"layer": a["layer"], "columns": 3, "rows": 2, "dx": 50, "dy": 60}),
    );
    assert_eq!(grid["layers"].as_array().unwrap().len(), 5, "{grid}");
    let scat = run(
        &mut engine,
        &mut ws,
        "vector.scatter",
        json!({"layer": a["layer"], "along": b["layer"], "count": 6, "rotate": true}),
    );
    assert_eq!(scat["layers"].as_array().unwrap().len(), 6, "{scat}");
    run(
        &mut engine,
        &mut ws,
        "vector.fade",
        json!({"layer": a["layer"], "from": [20, 50], "to": [60, 50]}),
    );
    let doc = &ws.documents_mut()[0];
    let l = doc
        .canvas
        .layer_stack
        .layers
        .iter()
        .find(|l| l.name == "A")
        .expect("A");
    let LayerType::Vector(VectorGeometry::Path(o)) = &l.layer_type else {
        panic!("path");
    };
    let iai_doc::vector::style::Paint::Gradient(g) = o.style.fill else {
        panic!("a fade");
    };
    assert!(g.stops[1].color.to_rgba8()[3] < 5);
    let names = layer_names(&mut ws);
    let si = names.iter().position(|n| n == "Khối: B").expect("side");
    let bi = names.iter().position(|n| n == "B").expect("B");
    assert!(si < bi, "the side under the face: {names:?}");
}

#[test]
fn a_glow_stays_vectors_in_the_svg() {
    let (mut engine, mut ws) = engine();
    page(&mut engine, &mut ws, 200, 100, |_, _| [255, 255, 255]);
    let disc = run(
        &mut engine,
        &mut ws,
        "vector.build",
        json!({"kind": "circle", "cx": 100, "cy": 50, "r": 20, "fill": "#FF00FF", "name": "Đèn"}),
    );
    run(
        &mut engine,
        &mut ws,
        "vector.glow",
        json!({"layer": disc["layer"], "color": "#FF66FF", "size": 9}),
    );
    // Only the vectors: the picture layer hidden.
    let doc = &mut ws.documents_mut()[0];
    for l in &mut doc.canvas.layer_stack.layers {
        if matches!(l.layer_type, LayerType::Raster) {
            l.visible = false;
        }
    }
    let svg = iai_formats::svg::build_svg(&doc.canvas).expect("svg");
    assert!(
        svg.contains("stroke-opacity"),
        "the rings are see-through paths"
    );
    assert!(!svg.contains("<image"), "nothing turned into pixels");
}

#[test]
fn an_inner_glow_is_cut_by_the_shape_in_the_svg() {
    let (mut engine, mut ws) = engine();
    page(&mut engine, &mut ws, 200, 100, |_, _| [255, 255, 255]);
    let disc = run(
        &mut engine,
        &mut ws,
        "vector.build",
        json!({"kind": "circle", "cx": 100, "cy": 50, "r": 30, "fill": "#2040A0", "name": "Nút"}),
    );
    let g = run(
        &mut engine,
        &mut ws,
        "vector.glow",
        json!({"layer": disc["layer"], "color": "#FFFFFF", "size": 8, "inner": true}),
    );
    assert!(g["layers"].as_array().unwrap().len() >= 6, "{g}");
    let doc = &mut ws.documents_mut()[0];
    let shape = disc["layer"].as_u64().unwrap() as u32;
    assert!(
        doc.canvas
            .layer_stack
            .layers
            .iter()
            .filter(|l| l.clip_parent_id == Some(shape))
            .count()
            >= 6
    );
    for l in &mut doc.canvas.layer_stack.layers {
        if matches!(l.layer_type, LayerType::Raster) {
            l.visible = false;
        }
    }
    let svg = iai_formats::svg::build_svg(&doc.canvas).expect("svg");
    assert!(svg.contains("clip-path"), "cut by the shape");
    assert!(!svg.contains("<image"), "still vectors");
}

#[test]
fn knives_fillets_and_tables() {
    let (mut engine, mut ws) = engine();
    page(&mut engine, &mut ws, 400, 300, |_, _| [255, 255, 255]);
    let sq = run(
        &mut engine,
        &mut ws,
        "vector.build",
        json!({"kind": "rect", "cx": 80, "cy": 80, "w": 100, "h": 100, "fill": "#00AA00",
               "name": "Ô"}),
    );
    let cut = run(
        &mut engine,
        &mut ws,
        "vector.knife",
        json!({"layer": sq["layer"], "from": [30, 30], "to": [130, 130], "gap": 6}),
    );
    assert_eq!(cut["layers"].as_array().unwrap().len(), 2, "{cut}");
    let star = run(
        &mut engine,
        &mut ws,
        "vector.build",
        json!({"kind": "star", "cx": 250, "cy": 80, "r": 60, "inner": 25, "sides": 5,
               "fill": "#FFAA00", "name": "Sao"}),
    );
    run(
        &mut engine,
        &mut ws,
        "vector.round_corners",
        json!({"layer": star["layer"], "radius": 6}),
    );
    let t = run(
        &mut engine,
        &mut ws,
        "vector.table",
        json!({"x": 20, "y": 170, "w": 360, "h": 120,
               "cells": [["Món", "Giá"], ["Phở bò", "45.000"], ["Bún chả", "40.000"]],
               "columns": [3, 1], "rules": "#333333", "headerFill": "#AA0000",
               "headerColor": "#FFFFFF", "stripeFill": "#EEEEEE"}),
    );
    let texts = t["texts"].as_array().unwrap();
    assert_eq!(texts.len(), 3);
    assert_eq!(texts[1].as_array().unwrap().len(), 2, "{t}");
    let names = layer_names(&mut ws);
    assert!(names.iter().any(|n| n == "Bảng"), "{names:?}");
    assert!(names.iter().any(|n| n == "Đường kẻ"), "{names:?}");
    assert!(
        !names.iter().any(|n| n == "Ô"),
        "the cut replaces the square: {names:?}"
    );
}

#[test]
fn tables_join_cells_and_read_spreadsheets() {
    let (mut engine, mut ws) = engine();
    page(&mut engine, &mut ws, 400, 300, |_, _| [255, 255, 255]);
    let dir = std::env::temp_dir().join(format!("iai_table_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let csv = dir.join("gia.csv");
    std::fs::write(&csv, "Món,Nhỏ,Lớn\nPhở,40,50\nBún,35,45\n").unwrap();
    let t = run(
        &mut engine,
        &mut ws,
        "vector.table",
        json!({"x": 20, "y": 20, "w": 360, "h": 120, "file": csv.to_string_lossy(),
               "merge": [[1, 1, 2, 1]], "rules": "#000000"}),
    );
    let texts = t["texts"].as_array().unwrap();
    assert_eq!(texts.len(), 3, "{t}");
    assert_eq!(texts[0].as_array().unwrap().len(), 3, "{t}");
    // Row 2's middle cell is inside the merge: no text of its own.
    assert_eq!(texts[2].as_array().unwrap().len(), 2, "{t}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rules_skip_the_inside_of_joined_cells() {
    let spans = super::TableSpans::new(3, 3, &[[0, 0, 1, 3]]);
    assert!(!spans.rule_down(0, 1) && !spans.rule_down(0, 2));
    assert!(spans.rule_down(1, 1));
    assert!(spans.rule_across(1, 0));
    assert_eq!(spans.span_at(0, 0), Some((1, 3)));
    assert_eq!(spans.span_at(0, 1), None);
    assert_eq!(super::runs(3, |c| c != 1), vec![(0, 1), (2, 3)]);
}

#[test]
fn knife_and_fade_find_their_line_on_the_shape() {
    let (mut engine, mut ws) = engine();
    page(&mut engine, &mut ws, 400, 300, |_, _| [255, 255, 255]);
    let sq = run(
        &mut engine,
        &mut ws,
        "vector.build",
        json!({"kind": "rect", "cx": 100, "cy": 100, "w": 100, "h": 100, "fill": "#0000AA",
               "name": "Vuông"}),
    );
    run(
        &mut engine,
        &mut ws,
        "vector.fade",
        json!({"layer": sq["layer"]}),
    );
    let cut = run(
        &mut engine,
        &mut ws,
        "vector.knife",
        json!({"layer": sq["layer"], "vertical": true}),
    );
    assert_eq!(cut["layers"].as_array().unwrap().len(), 2, "{cut}");
}

#[test]
fn scatter_spaces_evenly() {
    let line = [[0.0, 0.0], [100.0, 0.0]];
    let at = super::spaced_along(&line, false, 5);
    let xs: Vec<f32> = at.iter().map(|(p, _)| p[0]).collect();
    assert_eq!(xs, vec![0.0, 25.0, 50.0, 75.0, 100.0]);
    let sq = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
    let at = super::spaced_along(&sq, true, 4);
    assert_eq!(at.len(), 4);
    assert!((at[2].0[0] - 10.0).abs() < 1e-3 && (at[2].0[1] - 10.0).abs() < 1e-3);
}

#[test]
fn envelope_bends_a_bar_into_an_arch_and_subdividing_keeps_the_shape() {
    use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
    let bar = PathData::new(
        vec![Contour::new(
            vec![
                Node::sharp(iai_geom::geometry::Point::new(0.0, 40.0)),
                Node::sharp(iai_geom::geometry::Point::new(100.0, 40.0)),
                Node::sharp(iai_geom::geometry::Point::new(100.0, 60.0)),
                Node::sharp(iai_geom::geometry::Point::new(0.0, 60.0)),
            ],
            true,
        )],
        FillRule::NonZero,
    );
    let fine = super::subdivide(&bar, 4);
    assert_eq!(fine.contours[0].nodes.len(), 16);
    let b0 = iai_doc::vector::flatten::tight_bounds(&bar, 0.1).map(|r| (r.x, r.y, r.w, r.h));
    let b1 = iai_doc::vector::flatten::tight_bounds(&fine, 0.1).map(|r| (r.x, r.y, r.w, r.h));
    assert_eq!(b0, b1);
    let Some(arch) = super::envelope(&bar, super::EnvelopeKind::Arch, 0.5) else {
        panic!("no arch")
    };
    // The middle of the top edge rose by half the height (10 px); the ends stay.
    let top_mid = arch.contours[0]
        .nodes
        .iter()
        .filter(|n| (n.anchor.x - 50.0).abs() < 0.5)
        .map(|n| n.anchor.y)
        .fold(f32::INFINITY, f32::min);
    assert!((top_mid - 30.0).abs() < 0.5, "{top_mid}");
    let left = &arch.contours[0].nodes[0].anchor;
    assert!((left.y - 40.0).abs() < 0.5);
}

#[test]
fn a_circle_saves_as_eps_in_cmyk() {
    let (mut engine, mut ws) = engine();
    run(
        &mut engine,
        &mut ws,
        "file.new",
        json!({"widthPx": 200, "heightPx": 100}),
    );
    run(
        &mut engine,
        &mut ws,
        "vector.build",
        json!({"kind": "circle", "cx": 50, "cy": 50, "r": 20, "fill": "#ff0000", "name": "Tròn"}),
    );
    run(
        &mut engine,
        &mut ws,
        "text.add",
        json!({"text": "AB", "x": 100, "y": 20, "sizePx": 30, "color": "#000000"}),
    );
    let dir = std::env::temp_dir().join("iai_eps_test");
    let path = dir.join("a.eps");
    run(
        &mut engine,
        &mut ws,
        "vector.save",
        json!({"path": path.display().to_string(), "cmyk": true}),
    );
    let eps = std::fs::read_to_string(&path).unwrap_or_default();
    let _ = std::fs::remove_dir_all(dir);
    assert!(eps.starts_with("%!PS-Adobe-3.0 EPSF-3.0"));
    assert!(eps.contains("curveto"));
    assert!(eps.contains("0.0000 1.0000 1.0000 0.0000 setcmykcolor"));
    // The letters went as curves in black.
    assert!(eps.contains("0.0000 0.0000 0.0000 1.0000 setcmykcolor"));
    assert!(eps.trim_end().ends_with("%%EOF"));
}

/// Stage 9: an inner glow (rings cut by the shape, a PowerClip) goes into
/// a PDF as vectors under a clip path, not as pixels.
#[test]
fn an_inner_glow_goes_into_the_pdf_cut_by_a_clip_path() {
    let (mut engine, mut ws) = engine();
    run(
        &mut engine,
        &mut ws,
        "file.new",
        json!({"widthPx": 200, "heightPx": 100}),
    );
    let disc = run(
        &mut engine,
        &mut ws,
        "vector.build",
        json!({"kind": "circle", "cx": 100, "cy": 50, "r": 30, "fill": "#2244AA", "name": "Nút"}),
    );
    run(
        &mut engine,
        &mut ws,
        "vector.glow",
        json!({"layer": disc["layer"], "color": "#FFFFFF", "size": 10, "inner": true}),
    );
    let canvas = &ws.documents_mut()[0].canvas;
    let picked = iai_canvas::print::collect_pdf_vectors(canvas);
    assert!(
        picked.objects.iter().any(|o| !o.clips.is_empty()),
        "the rings are cut by the shape's outline"
    );
    let clipped: Vec<u32> = canvas
        .layer_stack
        .layers
        .iter()
        .filter(|l| l.clip_parent_id.is_some())
        .map(|l| l.id)
        .collect();
    assert!(!clipped.is_empty());
    assert!(
        clipped
            .iter()
            .all(|id| picked.promoted_layer_ids.contains(id))
    );
}

/// Stage 9: a fade goes into a PDF as vector bands, see-through step by
/// step, not as pixels.
#[test]
fn a_fade_goes_into_the_pdf_as_vector_bands() {
    let (mut engine, mut ws) = engine();
    run(
        &mut engine,
        &mut ws,
        "file.new",
        json!({"widthPx": 200, "heightPx": 100}),
    );
    let sq = run(
        &mut engine,
        &mut ws,
        "vector.build",
        json!({"kind": "rect", "cx": 100, "cy": 50, "w": 120, "h": 60, "fill": "#CC2200", "name": "Băng"}),
    );
    run(
        &mut engine,
        &mut ws,
        "vector.fade",
        json!({"layer": sq["layer"]}),
    );
    let canvas = &ws.documents_mut()[0].canvas;
    let picked = iai_canvas::print::collect_pdf_vectors(canvas);
    let id = sq["layer"].as_u64().unwrap_or(0) as u32;
    assert!(
        picked.promoted_layer_ids.contains(&id),
        "the fade stays vectors"
    );
    let alphas: Vec<f32> = picked
        .objects
        .iter()
        .filter(|o| !o.clips.is_empty())
        .map(|o| o.fill_alpha)
        .collect();
    assert!(alphas.len() > 20, "{}", alphas.len());
    let (lo, hi) = alphas
        .iter()
        .fold((1.0f32, 0.0f32), |(a, b), &x| (a.min(x), b.max(x)));
    assert!(hi - lo > 0.5, "from {lo} to {hi}");
    // And the page's PDF has the cuts in it.
    let dir = std::env::temp_dir().join("iai_fade_pdf");
    let path = dir.join("a.pdf");
    run(
        &mut engine,
        &mut ws,
        "vector.save",
        json!({"path": path.display().to_string()}),
    );
    assert!(std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) > 0);
    let _ = std::fs::remove_dir_all(dir);
}

/// Stage 9: a freeform gradient is see-through radial blots cut by the
/// shape, and stays vectors in SVG and PDF.
#[test]
fn a_freeform_gradient_is_blots_cut_by_the_shape() {
    let (mut engine, mut ws) = engine();
    run(
        &mut engine,
        &mut ws,
        "file.new",
        json!({"widthPx": 200, "heightPx": 200}),
    );
    let ball = run(
        &mut engine,
        &mut ws,
        "vector.build",
        json!({"kind": "circle", "cx": 100, "cy": 100, "r": 60, "fill": "#2050C0", "name": "Quả cầu"}),
    );
    let out = run(
        &mut engine,
        &mut ws,
        "vector.freeform",
        json!({"layer": ball["layer"], "points": [
            {"x": 80, "y": 80, "color": "#FFFFFF"},
            {"x": 130, "y": 140, "color": "#001040"}
        ], "reach": 50}),
    );
    assert_eq!(out["layers"].as_array().map(Vec::len), Some(2));
    let doc = &mut ws.documents_mut()[0];
    let names: Vec<String> = doc
        .canvas
        .layer_stack
        .layers
        .iter()
        .map(|l| l.name.clone())
        .collect();
    assert!(names.iter().any(|n| n.starts_with("Màu 1")), "{names:?}");
    assert!(
        doc.canvas
            .layer_stack
            .layers
            .iter()
            .any(|l| l.clip_parent_id.is_some())
    );
    for l in &mut doc.canvas.layer_stack.layers {
        if matches!(l.layer_type, LayerType::Raster) {
            l.visible = false;
        }
    }
    let svg = iai_formats::svg::build_svg(&doc.canvas).expect("svg");
    assert!(svg.contains("radialGradient"), "the blots are gradients");
    assert!(!svg.contains("<image"), "nothing turned into pixels");
    // In the PDF: banded and cut, not pixels.
    let picked = iai_canvas::print::collect_pdf_vectors(&doc.canvas);
    let blot = out["layers"][0].as_u64().unwrap_or(0) as u32;
    assert!(picked.promoted_layer_ids.contains(&blot) || picked.objects.len() > 2);
}

#[test]
fn pdf_font_names_become_families() {
    assert_eq!(
        super::font_family_of("TimesNewRomanPS-BoldMT"),
        "Times New Roman"
    );
    assert_eq!(super::font_family_of("ABCDEF+ArialMT"), "Arial");
    assert_eq!(super::font_family_of("Arial-BoldMT"), "Arial");
    assert_eq!(super::font_family_of("Roboto-Regular"), "Roboto");
    assert_eq!(super::font_family_of("UTMAvo"), "UTM Avo");
}

#[test]
fn pdf_pictures_land_as_picture_layers_at_their_place() {
    let mut canvas = crate::core::canvas::Canvas::from_rgba(vec![255u8; 100 * 100 * 4], 100, 100);
    // 2 × 2 (red, green / blue, white) stretched over x 20–60, y 10–50.
    let p = crate::core::pdf_vectors::PdfPicture {
        rgba: vec![
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
        ],
        width: 2,
        height: 2,
        transform: [20.0, 0.0, 0.0, 20.0, 20.0, 10.0],
        after_shapes: 0,
    };
    let made = super::place_pictures(&mut canvas, &[p]);
    assert_eq!(made.len(), 1);
    let l = canvas
        .layer_stack
        .layers
        .iter()
        .find(|l| l.id == made[0])
        .cloned();
    let Some(l) = l else {
        panic!("no picture layer")
    };
    assert_eq!(l.offset, (20, 10));
    assert_eq!((l.width, l.height), (40, 40));
    assert_eq!(l.tiles.get_pixel(5, 5), (255, 0, 0, 255), "red top-left");
    assert_eq!(
        l.tiles.get_pixel(35, 35),
        (255, 255, 255, 255),
        "white bottom-right"
    );
    assert!(
        canvas
            .layer_stack
            .layers
            .iter()
            .any(|g| g.is_group() && g.name == "Ảnh trong file")
    );
}

/// 09/11 (second try): the worksheet's dashed frames came out solid; build
/// had no dash.
#[test]
fn a_frame_is_built_dashed() {
    let (mut e, mut ws) = engine();
    run(
        &mut e,
        &mut ws,
        "file.new",
        json!({"widthPx": 200, "heightPx": 120}),
    );
    let r = run(
        &mut e,
        &mut ws,
        "vector.build",
        json!({"kind": "rect", "x": 20, "y": 20, "w": 160, "h": 80, "corner": 12,
            "stroke": "#E08020", "strokeWidth": 2, "dash": [8, 5], "name": "Khung"}),
    );
    let id = r["layer"].as_u64().unwrap() as u32;
    let l = ws.documents()[0]
        .canvas
        .layer_stack
        .layers
        .iter()
        .find(|l| l.id == id)
        .unwrap()
        .clone();
    let LayerType::Vector(VectorGeometry::Path(o)) = &l.layer_type else {
        panic!("{:?}", l.layer_type);
    };
    assert_eq!(o.style.stroke_style.dash.as_slice(), &[8.0, 5.0]);
    assert_eq!(o.style.stroke_style.cap, LineCap::Butt);
}

/// Gold lettering: a text layer given a gradient keeps its words, shows the
/// colours top to bottom, and writes them as a vector gradient (plan M3.3).
#[test]
fn lettering_takes_a_gradient_and_stays_text() {
    let mut e = iai_engine::Engine::new(
        crate::pro::cmds::registry(),
        iai_engine::Source::Agent,
        iai_engine::Policy::agent(),
    );
    let mut ws = iai_engine::HeadlessWorkspace::new();
    let mut run = |cmd: &str, args: serde_json::Value| match e
        .session(&mut ws)
        .execute(iai_engine::CommandCall::new(cmd, args))
    {
        Ok(iai_engine::Reply::Done { result, .. }) => result,
        other => panic!("{cmd}: {other:?}"),
    };
    run(
        "file.new",
        serde_json::json!({"widthPx": 300, "heightPx": 120}),
    );
    let t = run(
        "text.add",
        serde_json::json!({"text": "VIP", "x": 40, "y": 20, "sizePx": 70, "font": "Arial",
            "bold": true, "color": "#000000"}),
    );
    let layer = t["layer"].as_u64().unwrap();
    let painted = run(
        "vector.gradient",
        serde_json::json!({"layer": layer, "from": [100, 25], "to": [100, 90],
            "colors": ["#FFF2A0", "#C08010"]}),
    );
    assert_eq!(painted["colors"][0], "#FFF2A0");
    use iai_engine::Workspace;
    let d = &ws.documents()[0];
    let l = d
        .canvas
        .layer_stack
        .layers
        .iter()
        .find(|l| u64::from(l.id) == layer)
        .unwrap();
    let iai_doc::layer::LayerType::Text(td) = &l.layer_type else {
        panic!("not text any more");
    };
    assert_eq!(td.content, "VIP");
    let fill = td.fill.as_ref().expect("fill");
    assert!((fill.angle_deg - 90.0).abs() < 1.0, "{fill:?}");
    // Light at the top of the letters, dark at the foot.
    let px = l.flatten_tiles();
    let (w, h) = (l.width as usize, l.height as usize);
    let row_mean = |y: usize| {
        let (mut s, mut n) = (0u32, 0u32);
        for x in 0..w {
            let i = (y * w + x) * 4;
            if px[i + 3] > 200 {
                s += u32::from(px[i + 2]);
                n += 1;
            }
        }
        (n > 0).then(|| s / n)
    };
    let rows: Vec<u32> = (0..h).filter_map(row_mean).collect();
    assert!(rows.len() > 10);
    assert!(rows[0] > rows[rows.len() - 1] + 60, "{rows:?}");
    // The file has the gradient on the letters' paths.
    let svg = iai_formats::svg::build_svg(&d.canvas).unwrap();
    assert!(svg.contains("linearGradient"), "no gradient in the SVG");
}

/// Lettering no font draws: outlined as one clean layer that covers the
/// letters, shaded down them when asked (plan M3.5).
#[test]
fn lettering_is_outlined_clean_and_shaded() {
    let mut e = iai_engine::Engine::new(
        crate::pro::cmds::registry(),
        iai_engine::Source::Agent,
        iai_engine::Policy::agent(),
    );
    let mut ws = iai_engine::HeadlessWorkspace::new();
    let mut run = |cmd: &str, args: serde_json::Value| match e
        .session(&mut ws)
        .execute(iai_engine::CommandCall::new(cmd, args))
    {
        Ok(iai_engine::Reply::Done { result, .. }) => result,
        other => panic!("{cmd}: {other:?}"),
    };
    run(
        "file.new",
        serde_json::json!({"widthPx": 320, "heightPx": 140}),
    );
    run(
        "text.add",
        serde_json::json!({"text": "Relax", "x": 30, "y": 30, "sizePx": 70, "font": "Arial",
            "bold": true, "italic": true, "color": "#C08020"}),
    );
    run("layer.flatten", serde_json::json!({}));
    let sheet = run("vector.sheet", serde_json::json!({}));
    let doc = sheet["doc"].as_u64().unwrap_or(0);
    let (px, py) = (
        sheet["picture"]["x"].as_i64().unwrap_or(0),
        sheet["picture"]["y"].as_i64().unwrap_or(0),
    );
    let out = run(
        "vector.lettering",
        serde_json::json!({"doc": doc, "box": {"x": px + 20, "y": py + 20, "w": 280, "h": 100},
            "text": "Relax", "gradient": true}),
    );
    assert!(out["nodes"].as_u64().unwrap_or(0) > 10, "{out}");
    assert!(
        out["nodes"].as_u64().unwrap_or(0) < 400,
        "too many nodes: {out}"
    );
    assert_eq!(out["colors"].as_array().map(Vec::len), Some(3), "{out}");
    let check = run("vector.check", serde_json::json!({"doc": doc}));
    assert!(check["percent"].as_f64().unwrap_or(0.0) >= 90.0, "{check}");
}

/// Hand lettering: the pale hairline joining two letters is kept, the
/// letters one piece (10/11, «hanxawm» broke at its joins).
#[test]
fn hand_lettering_keeps_its_hairlines() {
    let mut e = iai_engine::Engine::new(
        crate::pro::cmds::registry(),
        iai_engine::Source::Agent,
        iai_engine::Policy::agent(),
    );
    let mut ws = iai_engine::HeadlessWorkspace::new();
    let mut run = |cmd: &str, args: serde_json::Value| match e
        .session(&mut ws)
        .execute(iai_engine::CommandCall::new(cmd, args))
    {
        Ok(iai_engine::Reply::Done { result, .. }) => result,
        other => panic!("{cmd}: {other:?}"),
    };
    run(
        "file.new",
        serde_json::json!({"widthPx": 240, "heightPx": 120}),
    );
    // Two strokes, and a pale hairline 1 px high between them.
    for (rect, c) in [
        ((40, 30, 12, 50), "#303030"),
        ((140, 30, 12, 50), "#303030"),
        ((52, 70, 88, 1), "#8C8C8C"),
    ] {
        run(
            "select.rect",
            serde_json::json!({"rect": {"x": rect.0, "y": rect.1, "w": rect.2, "h": rect.3}}),
        );
        run("edit.fill", serde_json::json!({"color": c}));
    }
    run("select.none", serde_json::json!({}));
    let sheet = run("vector.sheet", serde_json::json!({}));
    let doc = sheet["doc"].as_u64().unwrap_or(0);
    let (px, py, dx) = (
        sheet["picture"]["x"].as_i64().unwrap_or(0),
        sheet["picture"]["y"].as_i64().unwrap_or(0),
        sheet["vectorX"].as_i64().unwrap_or(0),
    );
    let out = run(
        "vector.lettering",
        serde_json::json!({"doc": doc, "box": {"x": px + 30, "y": py + 20, "w": 140, "h": 70},
            "text": "ll"}),
    );
    let layer = out["layer"].as_u64().unwrap();
    use iai_engine::Workspace;
    let d = ws
        .documents()
        .iter()
        .find(|d| u64::from(d.id.0) == doc)
        .unwrap();
    let l = d
        .canvas
        .layer_stack
        .layers
        .iter()
        .find(|l| u64::from(l.id) == layer)
        .unwrap();
    let px_ = l.flatten_tiles();
    // The hairline's middle, on the drawing's side.
    let (hx, hy) = (
        px + 96 + dx - i64::from(l.offset.0),
        py + 70 - i64::from(l.offset.1),
    );
    let at = |x: i64, y: i64| -> u8 {
        if x < 0 || y < 0 || x >= i64::from(l.width) || y >= i64::from(l.height) {
            return 0;
        }
        px_[((y * i64::from(l.width) + x) * 4 + 3) as usize]
    };
    let covered = (-1..=1).any(|k| at(hx, hy + k) > 100);
    assert!(covered, "the hairline is lost: {out}");
}

/// M1.3: gold with its bright streak off-centre (three stops, unevenly
/// spaced) is read with `sample` into a few stops that follow it within
/// ΔE 3; `stops` places colours where they are given.
#[test]
fn a_sampled_gradient_follows_uneven_gold_within_three() {
    let (mut engine, mut ws) = engine();
    let gold = |t: f32| -> [u8; 3] {
        // Dark gold, a pale streak at 0.3, back to deep amber.
        let stops = [
            (0.0f32, [150.0f32, 100.0, 20.0]),
            (0.3, [255.0, 240.0, 170.0]),
            (1.0, [190.0, 120.0, 10.0]),
        ];
        let k = if t <= 0.3 { 0 } else { 1 };
        let (t0, a) = stops[k];
        let (t1, b) = stops[k + 1];
        let u = ((t - t0) / (t1 - t0)).clamp(0.0, 1.0);
        std::array::from_fn(|i| (a[i] + (b[i] - a[i]) * u) as u8)
    };
    page(&mut engine, &mut ws, 300, 80, |fx, _| gold(fx / 300.0));
    let bar = run(
        &mut engine,
        &mut ws,
        "vector.build",
        json!({"kind": "rect", "cx": 150, "cy": 40, "w": 300, "h": 80, "fill": "#000000",
               "name": "Dải vàng"}),
    );
    let g = run(
        &mut engine,
        &mut ws,
        "vector.gradient",
        json!({"layer": bar["layer"], "from": [1, 40], "to": [299, 40], "sample": 32}),
    );
    let fit = g["fitDeltaE"].as_f64().expect("fitDeltaE");
    assert!(fit <= 3.0, "{g}");
    let n = g["colors"].as_array().unwrap().len();
    assert!((3..=8).contains(&n), "{g}");
    let offsets = g["offsets"].as_array().expect("uneven offsets");
    assert!(
        offsets
            .iter()
            .any(|o| (o.as_f64().unwrap() - 0.3).abs() < 0.05),
        "the streak is kept: {g}"
    );
    let placed = run(
        &mut engine,
        &mut ws,
        "vector.gradient",
        json!({"layer": bar["layer"], "from": [0, 40], "to": [300, 40],
               "stops": [{"offset": 0.0, "color": "#000000"}, {"offset": 0.8, "color": "#FF0000"},
                         {"offset": 1.0, "color": "#FFFFFF"}]}),
    );
    assert_eq!(placed["offsets"], json!([0.0, 0.8, 1.0]), "{placed}");
    let mut s = engine.session(&mut ws);
    let both = s.execute(CommandCall::new(
        "vector.gradient",
        json!({"layer": bar["layer"], "colors": ["#000000", "#FFFFFF"], "sample": 16}),
    ));
    assert!(both.is_err());
}

/// M3.4: words glow and cast a shadow from their letters' outlines and
/// stay text; made again after the words change, the light takes the
/// place of the old one.
#[test]
fn words_glow_and_cast_a_shadow_and_stay_text() {
    let (mut engine, mut ws) = engine();
    page(&mut engine, &mut ws, 300, 120, |_, _| [20, 20, 20]);
    let words = run(
        &mut engine,
        &mut ws,
        "text.add",
        json!({"text": "RELAX", "x": 20, "y": 20, "sizePx": 60, "color": "#E8B830",
               "font": "Arial", "bold": true, "name": "Chữ · RELAX"}),
    );
    let glow = run(
        &mut engine,
        &mut ws,
        "vector.glow",
        json!({"layer": words["layer"], "color": "#FFD860", "size": 9}),
    );
    assert!(!glow["layers"].as_array().unwrap().is_empty(), "{glow}");
    run(
        &mut engine,
        &mut ws,
        "vector.glow",
        json!({"layer": words["layer"], "color": "#FFD860", "size": 6}),
    );
    let names = layer_names(&mut ws);
    assert_eq!(
        names
            .iter()
            .filter(|n| *n == "Ánh sáng: Chữ · RELAX")
            .count(),
        1,
        "{names:?}"
    );
    let shadow = run(
        &mut engine,
        &mut ws,
        "vector.shadow",
        json!({"layer": words["layer"], "color": "#000000", "offset": [4, 4], "blur": 4}),
    );
    assert!(!shadow["layers"].as_array().unwrap().is_empty(), "{shadow}");
    let doc = &ws.documents_mut()[0];
    let l = doc
        .canvas
        .layer_stack
        .layers
        .iter()
        .find(|l| l.name == "Chữ · RELAX")
        .expect("words");
    assert!(matches!(l.layer_type, LayerType::Text(_)));
    // The words made longer (as the Type tool writes them): the light and
    // the shadow follow.
    let width_of = |ws: &mut HeadlessWorkspace, prefix: &str| -> u32 {
        ws.documents_mut()[0]
            .canvas
            .layer_stack
            .layers
            .iter()
            .filter(|l| l.name.starts_with(prefix) && !l.is_group())
            .filter_map(|l| {
                let LayerType::Vector(VectorGeometry::Path(o)) = &l.layer_type else {
                    return None;
                };
                o.layer_bounds(0.5).map(|b| b.w.round() as u32)
            })
            .max()
            .unwrap_or(0)
    };
    let (glow_before, shadow_before) = (width_of(&mut ws, "Ánh sáng"), width_of(&mut ws, "Bóng"));
    run(
        &mut engine,
        &mut ws,
        "text.set",
        json!({"layer": words["layer"], "origin": [20, 20], "type": {
            "text": "RELAX VIP", "sizePx": 60, "color": [232, 184, 48, 255],
            "font": {"kind": "builtin", "name": "Arial"}, "align": "left",
            "lineHeight": 1.2, "bold": true, "italic": false, "underline": false,
            "trackingPx": 0, "opacity": 1, "stretchX": 1, "rotation": 0,
            "flipX": false, "flipY": false}}),
    );
    let (glow_after, shadow_after) = (width_of(&mut ws, "Ánh sáng"), width_of(&mut ws, "Bóng"));
    assert!(
        glow_after > glow_before + 40,
        "{glow_before} → {glow_after}"
    );
    assert!(
        shadow_after > shadow_before + 40,
        "{shadow_before} → {shadow_after}"
    );
}

/// 10/11, the price list's «STT» column: a figure standing alone, as tall
/// as the print, is a line of words of its own.
#[test]
fn a_lone_figure_is_a_line() {
    let (mut engine, mut ws) = engine();
    page(&mut engine, &mut ws, 320, 120, |_, _| [255, 255, 255]);
    run(
        &mut engine,
        &mut ws,
        "text.add",
        json!({"text": "GIA BAN LE", "x": 80, "y": 30, "sizePx": 36, "font": "Arial",
               "color": "#202020"}),
    );
    run(
        &mut engine,
        &mut ws,
        "text.add",
        json!({"text": "7", "x": 20, "y": 30, "sizePx": 36, "font": "Arial", "color": "#202020"}),
    );
    run(&mut engine, &mut ws, "layer.flatten", json!({}));
    let found = run(&mut engine, &mut ws, "vector.text_lines", json!({}));
    let lines = found["lines"].as_array().expect("lines");
    assert!(
        lines
            .iter()
            .any(|l| l["bounds"]["x"].as_i64().unwrap() < 40
                && l["bounds"]["w"].as_i64().unwrap() < 30),
        "{found}"
    );
}

/// M3.3: a coloured outline round words, under them, following them when
/// they are edited; the words stay text.
#[test]
fn words_get_an_outline_that_follows_them() {
    let (mut engine, mut ws) = engine();
    page(&mut engine, &mut ws, 300, 120, |_, _| [255, 255, 255]);
    let words = run(
        &mut engine,
        &mut ws,
        "text.add",
        json!({"text": "SALE", "x": 20, "y": 20, "sizePx": 60, "font": "Arial",
               "bold": true, "color": "#F0C020"}),
    );
    let ring = run(
        &mut engine,
        &mut ws,
        "vector.text_stroke",
        json!({"layer": words["layer"], "width": 4, "color": "#202020"}),
    );
    let ring_id = ring["layers"][0].as_u64().unwrap() as u32;
    let width = |ws: &mut HeadlessWorkspace| -> f32 {
        let l = ws.documents_mut()[0]
            .canvas
            .layer_stack
            .layers
            .iter()
            .find(|l| l.id == ring_id)
            .cloned()
            .expect("ring");
        let LayerType::Vector(VectorGeometry::Path(o)) = &l.layer_type else {
            panic!("path");
        };
        assert!((o.style.stroke_style.width - 8.0).abs() < 1e-3);
        o.layer_bounds(0.5).map_or(0.0, |b| b.w)
    };
    let before = width(&mut ws);
    let names = layer_names(&mut ws);
    let g = names
        .iter()
        .position(|n| n == "Viền chữ: SALE")
        .expect("group");
    let t = names.iter().position(|n| n == "SALE").expect("words");
    assert!(g < t, "the outline is under the words: {names:?}");
    run(
        &mut engine,
        &mut ws,
        "text.set",
        json!({"layer": words["layer"], "origin": [20, 20], "type": {
            "text": "SALE OFF", "sizePx": 60, "color": [240, 192, 32, 255],
            "font": {"kind": "builtin", "name": "Arial"}, "align": "left",
            "lineHeight": 1.2, "bold": true, "italic": false, "underline": false,
            "trackingPx": 0, "opacity": 1, "stretchX": 1, "rotation": 0,
            "flipX": false, "flipY": false}}),
    );
    assert!(width(&mut ws) > before + 60.0);
}
