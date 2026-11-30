use iai_engine::{CommandCall, Engine, HeadlessWorkspace, Policy, Reply, Source};
use serde_json::{Value, json};

fn run(e: &mut Engine, ws: &mut HeadlessWorkspace, cmd: &str, args: Value) -> Value {
    match e.session(ws).execute(CommandCall::new(cmd, args)) {
        Ok(Reply::Done { result, .. }) => result,
        other => panic!("{cmd}: {other:?}"),
    }
}

fn refused(e: &mut Engine, ws: &mut HeadlessWorkspace, cmd: &str, args: Value) -> String {
    match e.session(ws).execute(CommandCall::new(cmd, args)) {
        Err(err) => err
            .hint
            .as_ref()
            .and_then(|h| h.get("gate"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        Ok(r) => panic!("{cmd} went through: {r:?}"),
    }
}

/// A label and a line of words on a sheet: cut, drawn by the calls given,
/// reviewed (drawing waits meanwhile), fixed, reviewed again, saved, done.
#[test]
fn a_redraw_is_led_from_regions_to_the_end() {
    let mut e = Engine::new(crate::pro::cmds::registry(), Source::Agent, Policy::agent());
    let mut ws = HeadlessWorkspace::new();
    run(
        &mut e,
        &mut ws,
        "file.new",
        json!({"widthPx": 320, "heightPx": 200}),
    );
    run(
        &mut e,
        &mut ws,
        "select.rect",
        json!({"rect": {"x": 30, "y": 30, "w": 120, "h": 50}}),
    );
    run(&mut e, &mut ws, "edit.fill", json!({"color": "#E6F01E"}));
    run(&mut e, &mut ws, "select.none", json!({}));
    run(
        &mut e,
        &mut ws,
        "text.add",
        json!({"text": "Bai hoc mot", "x": 40, "y": 120, "sizePx": 30, "font": "Arial",
            "color": "#202020"}),
    );
    run(&mut e, &mut ws, "layer.flatten", json!({}));
    let sheet = run(&mut e, &mut ws, "vector.sheet", json!({}));
    let doc = sheet["doc"].as_u64().unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("iai_next_{}", std::process::id()));

    let n = run(&mut e, &mut ws, "vector.next", json!({"doc": doc}));
    assert_eq!(n["stage"], "cut", "{n}");
    let r = run(
        &mut e,
        &mut ws,
        "vector.regions",
        json!({"doc": doc, "folder": dir.display().to_string()}),
    );
    assert!(r["pngBase64"].as_str().is_some_and(|p| p.len() > 100));
    let kinds = &r["kinds"];
    assert!(kinds["text"].as_u64().unwrap_or(0) >= 1, "{r}");
    assert!(kinds["graphic"].as_u64().unwrap_or(0) >= 1, "{r}");

    // Draw what next gives, filling in what only the agent knows.
    for _ in 0..6 {
        let n = run(&mut e, &mut ws, "vector.next", json!({"doc": doc}));
        if n["stage"] != "draw" {
            break;
        }
        for call in n["calls"].as_array().cloned().unwrap_or_default() {
            let cmd = call["command"].as_str().unwrap_or_default().to_string();
            let mut args = call["args"].clone();
            match cmd.as_str() {
                "vector.text_line" => {
                    args["text"] = json!("Bai hoc mot");
                    let out = run(&mut e, &mut ws, &cmd, args);
                    // Every answer on the sheet says what comes next.
                    assert!(out.get("next").is_some(), "{out}");
                }
                "vector.fit" => {
                    let b = r["regions"]
                        .as_array()
                        .and_then(|v| {
                            v.iter()
                                .find(|x| x["id"] == call["region"])
                                .map(|x| x["box"].clone())
                        })
                        .unwrap_or(json!({}));
                    run(
                        &mut e,
                        &mut ws,
                        "vector.build",
                        json!({"doc": doc, "kind": "rect", "x": b["x"], "y": b["y"],
                            "w": b["w"], "h": b["h"], "fill": "#E6F01E", "name": "Nhãn"}),
                    );
                }
                _ => {
                    args["name"] = json!("Phần");
                    run(&mut e, &mut ws, &cmd, args);
                }
            }
        }
    }
    let n = run(&mut e, &mut ws, "vector.next", json!({"doc": doc}));
    assert_eq!(n["stage"], "review", "{n}");
    assert_eq!(n["left"], 0, "{n}");
    // Not done yet: no review, nothing saved.
    let ready = run(&mut e, &mut ws, "task.ready", json!({}));
    assert_eq!(ready["ready"], false, "{ready}");

    let pack = run(&mut e, &mut ws, "vector.review_pack", json!({"doc": doc}));
    assert_eq!(pack["round"], 1);
    assert!(pack["pngBase64"].as_str().is_some_and(|p| p.len() > 100));
    // G8: the drawing waits for the verdict.
    let gate = refused(
        &mut e,
        &mut ws,
        "vector.build",
        json!({"doc": doc, "kind": "rect", "x": 10, "y": 10, "w": 5, "h": 5,
            "fill": "#000000", "name": "x"}),
    );
    assert_eq!(gate, "reviewing");
    run(
        &mut e,
        &mut ws,
        "vector.review",
        json!({"doc": doc, "faults": [{"region": 1, "what": "màu nhãn nhạt", "severe": true}],
            "verdict": "ok"}),
    );
    // A severe fault is never ok: fix, then a second round.
    let n = run(&mut e, &mut ws, "vector.next", json!({"doc": doc}));
    assert_eq!(n["stage"], "fix", "{n}");
    assert_eq!(n["faults"][0]["what"], "màu nhãn nhạt");
    run(&mut e, &mut ws, "vector.review_pack", json!({"doc": doc}));
    run(
        &mut e,
        &mut ws,
        "vector.review",
        json!({"doc": doc, "faults": [], "verdict": "ok"}),
    );
    let n = run(&mut e, &mut ws, "vector.next", json!({"doc": doc}));
    assert_eq!(n["stage"], "save", "{n}");
    for call in n["calls"].as_array().cloned().unwrap_or_default() {
        let saved = run(&mut e, &mut ws, "vector.save", call["args"].clone());
        assert!(saved.get("notReady").is_none(), "{saved}");
    }
    let n = run(&mut e, &mut ws, "vector.next", json!({"doc": doc}));
    assert_eq!(n["stage"], "end", "{n}");
    assert!(
        n["report"]
            .as_str()
            .is_some_and(|r| r.contains("Soát 2 vòng") && r.contains("Ảnh gốc nhỏ")),
        "{n}"
    );
    let ready = run(&mut e, &mut ws, "task.ready", json!({}));
    assert_eq!(ready["ready"], true, "{ready}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Saved before it is finished: written, under a name that says so, and
/// the task may not be called done.
#[test]
fn a_redraw_saved_unfinished_says_so_in_its_name() {
    let mut e = Engine::new(crate::pro::cmds::registry(), Source::Agent, Policy::agent());
    let mut ws = HeadlessWorkspace::new();
    run(
        &mut e,
        &mut ws,
        "file.new",
        json!({"widthPx": 200, "heightPx": 120}),
    );
    run(
        &mut e,
        &mut ws,
        "select.rect",
        json!({"rect": {"x": 20, "y": 20, "w": 80, "h": 40}}),
    );
    run(&mut e, &mut ws, "edit.fill", json!({"color": "#2050D0"}));
    run(&mut e, &mut ws, "select.none", json!({}));
    let sheet = run(&mut e, &mut ws, "vector.sheet", json!({}));
    let doc = sheet["doc"].as_u64().unwrap_or(0);
    run(&mut e, &mut ws, "vector.regions", json!({"doc": doc}));
    let (px, py) = (
        sheet["picture"]["x"].as_i64().unwrap_or(0),
        sheet["picture"]["y"].as_i64().unwrap_or(0),
    );
    run(
        &mut e,
        &mut ws,
        "vector.build",
        json!({"doc": doc, "kind": "rect", "x": px, "y": py, "w": 4, "h": 4,
            "fill": "#2050D0", "name": "Mẩu"}),
    );
    let dir = std::env::temp_dir().join(format!("iai_next_unfinished_{}", std::process::id()));
    let path = dir.join("hop.svg");
    let saved = run(
        &mut e,
        &mut ws,
        "vector.save",
        json!({"doc": doc, "path": path.display().to_string()}),
    );
    assert!(
        saved["path"]
            .as_str()
            .is_some_and(|p| p.ends_with("hop-chua-dat.svg")),
        "{saved}"
    );
    assert!(
        saved["notReady"].as_array().is_some_and(|v| !v.is_empty()),
        "{saved}"
    );
    let ready = run(&mut e, &mut ws, "task.ready", json!({}));
    assert_eq!(ready["ready"], false, "{ready}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A real picture cut into regions, the numbered picture written:
/// `IAI_REGIONS_SAMPLE=<picture> IAI_REGIONS_OUT=<png>`.
#[test]
#[ignore]
fn regions_of_a_sample() {
    let (Ok(path), Ok(out)) = (
        std::env::var("IAI_REGIONS_SAMPLE"),
        std::env::var("IAI_REGIONS_OUT"),
    ) else {
        return;
    };
    let mut e = Engine::new(crate::pro::cmds::registry(), Source::Agent, Policy::agent());
    let mut ws = HeadlessWorkspace::new();
    run(&mut e, &mut ws, "file.open", json!({"path": path}));
    let sheet = run(&mut e, &mut ws, "vector.sheet", json!({}));
    let doc = sheet["doc"].as_u64().unwrap_or(0);
    let t = std::time::Instant::now();
    let r = run(&mut e, &mut ws, "vector.regions", json!({"doc": doc}));
    println!("in {:?}: {} {}", t.elapsed(), r["count"], r["kinds"]);
    for x in r["regions"].as_array().cloned().unwrap_or_default() {
        println!("{x}");
    }
    use base64::Engine as _;
    let png = base64::engine::general_purpose::STANDARD
        .decode(r["pngBase64"].as_str().unwrap_or_default())
        .unwrap_or_default();
    std::fs::write(out, png).unwrap();
    let n = run(&mut e, &mut ws, "vector.next", json!({"doc": doc}));
    println!(
        "next {}",
        serde_json::to_string(&n)
            .unwrap_or_default()
            .chars()
            .take(1500)
            .collect::<String>()
    );
}

/// The person's word on the rounds: «Soát thêm» needs one more round
/// passed (two more held at most); «Đạt» ends them.
#[test]
fn the_persons_verdict_on_the_review_rounds() {
    use crate::pro::cmds::vector_note::{Print, RedrawNote, Round};
    let mut note = RedrawNote::new(
        0,
        Print {
            paper: None,
            width_mm: 100.0,
            height_mm: 100.0,
        },
    );
    let round = |n: u32, ok: bool| Round {
        n,
        faults: Vec::new(),
        ok,
    };
    assert!(!super::reviewed(&note));
    note.rounds.push(round(1, true));
    assert!(super::reviewed(&note));
    note.owner_more = Some(1);
    assert!(!super::reviewed(&note));
    note.rounds.push(round(2, false));
    assert!(!super::reviewed(&note));
    note.rounds.push(round(3, false));
    assert!(super::reviewed(&note), "two more held: no more asked");
    note.owner_more = Some(3);
    note.rounds.push(round(4, true));
    assert!(super::reviewed(&note));
    note.owner_more = Some(4);
    note.owner_ok = true;
    assert!(super::reviewed(&note));
}

/// vector.build_region draws a region by the call worked out for it: a
/// shape at once, a line of words once its words are given; the regions
/// are then drawn (plan M1.3).
#[test]
fn a_region_is_built_by_its_number() {
    let mut e = Engine::new(crate::pro::cmds::registry(), Source::Agent, Policy::agent());
    let mut ws = HeadlessWorkspace::new();
    run(
        &mut e,
        &mut ws,
        "file.new",
        json!({"widthPx": 320, "heightPx": 200}),
    );
    run(
        &mut e,
        &mut ws,
        "select.rect",
        json!({"rect": {"x": 30, "y": 30, "w": 120, "h": 50}}),
    );
    run(&mut e, &mut ws, "edit.fill", json!({"color": "#E6F01E"}));
    run(&mut e, &mut ws, "select.none", json!({}));
    run(
        &mut e,
        &mut ws,
        "text.add",
        json!({"text": "Bai hoc mot", "x": 40, "y": 120, "sizePx": 30, "font": "Arial",
            "color": "#202020"}),
    );
    run(&mut e, &mut ws, "layer.flatten", json!({}));
    let sheet = run(&mut e, &mut ws, "vector.sheet", json!({}));
    let doc = sheet["doc"].as_u64().unwrap_or(0);
    let r = run(&mut e, &mut ws, "vector.regions", json!({"doc": doc}));
    let regions = r["regions"].as_array().cloned().unwrap_or_default();
    let of = |kind: &str| -> Vec<u64> {
        regions
            .iter()
            .filter(|g| g["kind"] == kind)
            .filter_map(|g| g["id"].as_u64())
            .collect()
    };
    let (shapes, words) = (of("graphic"), of("text"));
    assert!(!shapes.is_empty() && !words.is_empty(), "{r}");
    // The words not read yet: said so, nothing drawn.
    let b = run(
        &mut e,
        &mut ws,
        "vector.build_region",
        json!({"doc": doc, "ids": [shapes[0], words[0]]}),
    );
    let built = b["built"].as_array().unwrap();
    assert!(built[0]["result"].is_object(), "{b}");
    assert!(built[1]["error"].as_str().unwrap().contains("words"), "{b}");
    let t = run(
        &mut e,
        &mut ws,
        "vector.build_region",
        json!({"doc": doc, "id": words[0], "text": "Bai hoc mot"}),
    );
    assert_eq!(t["built"][0]["command"], "vector.text_line", "{t}");
    assert!(t["built"][0]["result"].is_object(), "{t}");
    let n = run(&mut e, &mut ws, "vector.next", json!({"doc": doc}));
    assert!(n["done"].as_u64().unwrap() >= 2, "{n}");
}

/// vector.regions_edit splits a region into boxes and merges regions back
/// (plan M1.2.2).
#[test]
fn regions_are_split_and_merged() {
    let mut e = Engine::new(crate::pro::cmds::registry(), Source::Agent, Policy::agent());
    let mut ws = HeadlessWorkspace::new();
    run(
        &mut e,
        &mut ws,
        "file.new",
        json!({"widthPx": 300, "heightPx": 160}),
    );
    run(
        &mut e,
        &mut ws,
        "select.rect",
        json!({"rect": {"x": 20, "y": 20, "w": 200, "h": 60}}),
    );
    run(&mut e, &mut ws, "edit.fill", json!({"color": "#E04040"}));
    run(&mut e, &mut ws, "select.none", json!({}));
    run(&mut e, &mut ws, "layer.flatten", json!({}));
    let sheet = run(&mut e, &mut ws, "vector.sheet", json!({}));
    let doc = sheet["doc"].as_u64().unwrap_or(0);
    let r = run(&mut e, &mut ws, "vector.regions", json!({"doc": doc}));
    let first = &r["regions"][0];
    let id = first["id"].as_u64().unwrap();
    let b = &first["box"];
    let (x, y) = (b["x"].as_i64().unwrap(), b["y"].as_i64().unwrap());
    let count = |e: &mut Engine, ws: &mut HeadlessWorkspace| {
        run(e, ws, "vector.next", json!({"doc": doc}))["regions"]
            .as_u64()
            .unwrap()
    };
    let before = count(&mut e, &mut ws);
    let split = run(
        &mut e,
        &mut ws,
        "vector.regions_edit",
        json!({"doc": doc, "edits": [{"id": id, "split": [
            {"x": x, "y": y, "w": 100, "h": 60}, {"x": x + 100, "y": y, "w": 100, "h": 60}]}]}),
    );
    let added: Vec<u64> = split["added"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_u64)
        .collect();
    assert_eq!(added.len(), 2, "{split}");
    assert_eq!(count(&mut e, &mut ws), before + 1);
    run(
        &mut e,
        &mut ws,
        "vector.regions_edit",
        json!({"doc": doc, "edits": [{"id": added[0], "merge": [added[1]]}]}),
    );
    assert_eq!(count(&mut e, &mut ws), before);
}

/// §8 point 11: a sheet made from the customer's own SVG is led to take its
/// vectors (vector.import) and save them, not to cut regions.
#[test]
fn a_customers_vector_file_is_imported_not_redrawn() {
    let dir = std::env::temp_dir().join(format!("iai_next_svg_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("logo_khach.svg");
    std::fs::write(
        &file,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100" viewBox="0 0 200 100"><rect x="10" y="10" width="80" height="60" fill="#E04040"/><circle cx="150" cy="50" r="30" fill="#2040C0"/></svg>"##,
    )
    .unwrap();
    let mut e = Engine::new(crate::pro::cmds::registry(), Source::Agent, Policy::agent());
    let mut ws = HeadlessWorkspace::new();
    // The picture of it open, as the window opens an SVG.
    run(
        &mut e,
        &mut ws,
        "file.new",
        json!({"widthPx": 200, "heightPx": 100}),
    );
    {
        use iai_engine::Workspace;
        ws.documents_mut()[0].path = Some(file.clone());
    }
    let sheet = run(&mut e, &mut ws, "vector.sheet", json!({}));
    let doc = sheet["doc"].as_u64().unwrap();
    let n = run(&mut e, &mut ws, "vector.next", json!({"doc": doc}));
    assert_eq!(n["stage"], "import", "{n}");
    let call = &n["calls"][0];
    assert_eq!(call["command"], "vector.import", "{n}");
    let got = run(&mut e, &mut ws, "vector.import", call["args"].clone());
    let tab = got["doc"].as_u64().unwrap();
    let n = run(&mut e, &mut ws, "vector.next", json!({"doc": doc}));
    assert_eq!(n["stage"], "end", "{n}");
    assert_eq!(n["calls"][0]["args"]["doc"], tab, "{n}");
    let _ = std::fs::remove_dir_all(&dir);
}

fn region(kind: &str, x: i32, y: i32, w: u32, h: u32) -> super::Region {
    super::Region {
        id: 1,
        kind: kind.into(),
        x,
        y,
        w,
        h,
        text: None,
        name: None,
        skip: None,
        build: None,
    }
}

fn layer(b: (i32, i32, i32, i32), filled: bool, text: bool) -> super::Drawn {
    super::Drawn { b, filled, text }
}

/// 10/11 audit: a rule is ticked by a line along it, not by a band, a word
/// or a photo crossing it.
#[test]
fn a_rule_is_ticked_by_a_line_not_by_what_crosses_it() {
    let r = region("rule", 10, 50, 200, 2);
    let band = layer((0, 30, 300, 90), true, false);
    assert!(!super::drawn(&r, &[band]));
    let word = layer((10, 40, 210, 60), true, true);
    assert!(!super::drawn(&r, &[word]));
    let line = layer((10, 49, 210, 52), false, false);
    assert!(super::drawn(&r, &[band, line]));
}

/// 10/11 audit: what is drawn inside a frame (words, a photo) does not
/// tick the frame; its own outline does.
#[test]
fn a_frame_is_ticked_by_its_own_outline() {
    let r = region("frame", 50, 50, 100, 100);
    let inside = [
        layer((55, 55, 145, 90), true, false),
        layer((55, 95, 145, 140), true, false),
    ];
    assert!(!super::drawn(&r, &inside));
    let outline = layer((50, 50, 150, 150), false, false);
    assert!(super::drawn(&r, &[inside[0], inside[1], outline]));
}

/// 10/11 audit: a word in a table (vector.table) is ticked by its cell's
/// text layer, as wide as the column.
#[test]
fn a_word_in_a_tables_cell_is_ticked() {
    let r = region("text", 100, 100, 60, 20);
    let cell = layer((90, 95, 400, 125), true, true);
    assert!(super::drawn(&r, &[cell]));
    // A shape that large still says nothing of it.
    let band = layer((90, 95, 400, 125), true, false);
    assert!(!super::drawn(&r, &[band]));
}

/// 10/11 audit (plan §8.5): a region drawn over in the wrong colour is not
/// done; in its colour it is.
#[test]
fn a_region_drawn_the_wrong_colour_is_not_done() {
    let (w, h) = (60u32, 40u32);
    let mut page = vec![255u8; (w * h * 4) as usize];
    // A red band on white paper.
    for y in 10..30 {
        for x in 10..50 {
            let i = ((y * w + x) * 4) as usize;
            page[i..i + 3].copy_from_slice(&[220, 30, 30]);
        }
    }
    let mut note = super::vector_note::RedrawNote::new(
        0,
        super::vector_note::Print {
            paper: None,
            width_mm: 10.0,
            height_mm: 10.0,
        },
    );
    note.regions = vec![region("graphic", 10, 10, 40, 20)];
    let at = super::super::vector_beside::Layout {
        x: 0,
        y: 0,
        w,
        h,
        dx: 0,
    };
    let mut cov = vec![0u8; (w * h) as usize];
    for y in 10..30 {
        for x in 10..50 {
            cov[(y * w + x) as usize] = 255;
        }
    }
    let painted = |c: [u8; 3]| {
        let mut rgb = vec![255u8; (w * h * 3) as usize];
        for y in 10..30 {
            for x in 10..50 {
                let i = ((y * w + x) * 3) as usize;
                rgb[i..i + 3].copy_from_slice(&c);
            }
        }
        rgb
    };
    let blue = super::score_from(&note, &at, w, h, &page, &cov, &painted([30, 30, 220]));
    assert_eq!(blue.done, 0, "{blue:?}");
    assert!(blue.short[0].colour.is_some_and(|k| k < 0.1), "{blue:?}");
    let red = super::score_from(&note, &at, w, h, &page, &cov, &painted([222, 32, 28]));
    assert_eq!(red.done, 1, "{red:?}");
}

/// 11/11: an element's cell drawn as its box alone, its symbol gone, is
/// not done; with the symbol drawn it is.
#[test]
fn a_cell_drawn_without_its_symbol_is_not_done() {
    let (w, h) = (80u32, 100u32);
    let mut page = vec![255u8; (w * h * 4) as usize];
    let teal = [140u8, 204, 202];
    // The symbol: an «H» of three black bars inside the cell.
    let in_symbol = |x: u32, y: u32| {
        (30..60).contains(&y)
            && ((25..31).contains(&x)
                || (49..55).contains(&x)
                || ((31..49).contains(&x) && (42..48).contains(&y)))
    };
    for y in 10..90 {
        for x in 10..70 {
            let i = ((y * w + x) * 4) as usize;
            let c = if in_symbol(x, y) { [3, 3, 3] } else { teal };
            page[i..i + 3].copy_from_slice(&c);
        }
    }
    let mut note = super::vector_note::RedrawNote::new(
        0,
        super::vector_note::Print {
            paper: None,
            width_mm: 10.0,
            height_mm: 10.0,
        },
    );
    note.regions = vec![region("graphic", 10, 10, 60, 80)];
    let at = super::super::vector_beside::Layout {
        x: 0,
        y: 0,
        w,
        h,
        dx: 0,
    };
    let mut cov = vec![0u8; (w * h) as usize];
    for y in 10..90 {
        for x in 10..70 {
            cov[(y * w + x) as usize] = 255;
        }
    }
    let drawn = |with_symbol: bool| {
        let mut rgb = vec![255u8; (w * h * 3) as usize];
        for y in 10..90 {
            for x in 10..70 {
                let i = ((y * w + x) * 3) as usize;
                let c = if with_symbol && in_symbol(x, y) {
                    [3, 3, 3]
                } else {
                    teal
                };
                rgb[i..i + 3].copy_from_slice(&c);
            }
        }
        rgb
    };
    let bare = super::score_from(&note, &at, w, h, &page, &cov, &drawn(false));
    assert_eq!(bare.done, 0, "{bare:?}");
    let whole = super::score_from(&note, &at, w, h, &page, &cov, &drawn(true));
    assert_eq!(whole.done, 1, "{whole:?}");
}

/// 11/11: a review «ok» does not wave off what the app measured short, and
/// a region of words is not made a «graphic».
#[test]
fn a_review_ok_keeps_what_the_app_measured_and_words_stay_words() {
    let mut e = Engine::new(crate::pro::cmds::registry(), Source::Agent, Policy::agent());
    let mut ws = HeadlessWorkspace::new();
    run(
        &mut e,
        &mut ws,
        "file.new",
        json!({"widthPx": 320, "heightPx": 200}),
    );
    run(
        &mut e,
        &mut ws,
        "text.add",
        json!({"text": "Bai hoc mot", "x": 40, "y": 80, "sizePx": 30, "font": "Arial",
            "color": "#202020"}),
    );
    run(&mut e, &mut ws, "layer.flatten", json!({}));
    let sheet = run(&mut e, &mut ws, "vector.sheet", json!({}));
    let doc = sheet["doc"].as_u64().unwrap_or(0);
    let r = run(&mut e, &mut ws, "vector.regions", json!({"doc": doc}));
    let text = r["regions"]
        .as_array()
        .and_then(|v| {
            v.iter()
                .find(|x| x["kind"] == "text")
                .map(|x| x["id"].clone())
        })
        .unwrap_or(json!(0));
    let gate = refused(
        &mut e,
        &mut ws,
        "vector.regions_edit",
        json!({"doc": doc, "edits": [{"id": text, "kind": "graphic", "name": "x"}]}),
    );
    assert_eq!(gate, "text_kind");
    // Nothing drawn: the app measures the words short; an «ok» with no
    // faults becomes a round to fix.
    run(&mut e, &mut ws, "vector.review_pack", json!({"doc": doc}));
    let said = run(
        &mut e,
        &mut ws,
        "vector.review",
        json!({"doc": doc, "faults": [], "verdict": "ok"}),
    );
    assert_eq!(said["ok"], false, "{said}");
    assert!(
        said["measured"]
            .as_array()
            .is_some_and(|m| m.contains(&text)),
        "{said}"
    );
}
