use super::*;
use std::time::Duration;

use iai_engine::{CommandCall, Engine, HeadlessWorkspace, JobState, Policy, Reply, Source};
use serde_json::{Value, json};

struct Setup {
    engine: Engine,
    ws: HeadlessWorkspace,
}

impl Setup {
    fn new() -> Self {
        Self {
            engine: Engine::new(crate::pro::cmds::registry(), Source::Test, Policy::all()),
            ws: HeadlessWorkspace::new(),
        }
    }

    fn try_run(&mut self, command: &str, args: Value) -> Result<Value, CmdError> {
        let mut s = self.engine.session(&mut self.ws);
        match s.execute(CommandCall::new(command, args))? {
            Reply::Done { result, .. } => Ok(result),
            Reply::Started { job } => match s.wait(job, Duration::from_secs(120)) {
                Some(JobState::Done { result, .. }) => Ok(result),
                Some(JobState::Failed { error }) => Err(error),
                other => panic!("{command}: {other:?}"),
            },
        }
    }

    fn run(&mut self, command: &str, args: Value) -> Value {
        self.try_run(command, args)
            .unwrap_or_else(|e| panic!("{command} failed: {e:?}"))
    }
}

/// A folder of its own, removed after.
struct Folder(std::path::PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("iai-card-sheet-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn path(&self, file: &str) -> String {
        self.0.join(file).display().to_string()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A photo of a card (pale, with print) lying flat on `ground`, its corners
/// (163, 440) to (797, 840); none when `ground` is all there is.
fn photo(path: &str, ground: [u8; 3], card: bool) {
    image::RgbImage::from_fn(960, 1280, |x, y| {
        let n = ((x * 7 + y * 13) % 17) as u8;
        if !card || !((163..797).contains(&x) && (440..840).contains(&y)) {
            return image::Rgb([ground[0].saturating_add(n), ground[1], ground[2]]);
        }
        if (360..760).contains(&x) && (y / 24) % 2 == 1 && (520..800).contains(&y) {
            image::Rgb([60, 70, 80])
        } else {
            image::Rgb([210, 230, 220])
        }
    })
    .save(path)
    .unwrap();
}

fn layers(s: &mut Setup) -> Vec<Value> {
    s.run("doc.inspect", json!({}))["layers"]
        .as_array()
        .unwrap()
        .clone()
}

fn bounds(layer: &Value) -> (i64, i64, i64, i64) {
    let b = &layer["bounds"];
    let n = |k: &str| b[k].as_i64().unwrap();
    (n("x"), n("y"), n("w"), n("h"))
}

#[test]
fn cards_lie_flat_front_and_back_in_a_row_and_a_screenshot_lies_down() {
    let dir = Folder::new("rows");
    photo(&dir.path("truoc.png"), [185, 40, 45], true);
    photo(&dir.path("sau.png"), [40, 40, 40], true);
    image::RgbImage::from_pixel(500, 1000, image::Rgb([30, 140, 200]))
        .save(dir.path("man_hinh.png"))
        .unwrap();
    let mut s = Setup::new();
    let made = s.run(
        "print.card_sheet",
        json!({"items": [
            {"front": {"path": dir.path("truoc.png")}, "back": {"path": dir.path("sau.png")}},
            {"screen": {"path": dir.path("man_hinh.png")}}
        ]}),
    );
    assert_eq!(
        (made["pages"].clone(), made["rows"].clone()),
        (json!(1), json!(2))
    );
    assert_eq!(made["cards"].as_array().unwrap().len(), 2);
    // Plain cards, no ID card's print: which way up is a guess, worth a look.
    assert_eq!(made["unsure"], json!(["truoc.png", "sau.png"]));
    let doc = s.run("doc.inspect", json!({}));
    assert_eq!(
        (
            doc["widthPx"].clone(),
            doc["heightPx"].clone(),
            doc["dpi"].clone()
        ),
        (json!(2480), json!(3508), json!(300.0))
    );
    let all = layers(&mut s);
    let by_name = |name: &str| {
        all.iter()
            .find(|l| l["name"] == json!(name))
            .unwrap_or_else(|| panic!("no layer {name}"))
            .clone()
    };
    // A4 at 300 dpi; cards 1011 × 638 with 118 between, rows 191 apart.
    assert_eq!(
        bounds(&by_name("Thẻ 1 trước (cần xem)")),
        (170, 191, 1011, 638)
    );
    assert_eq!(
        bounds(&by_name("Thẻ 1 sau (cần xem)")),
        (1299, 191, 1011, 638)
    );
    // Upright 500 × 1000: lying down, as tall as a card.
    assert_eq!(bounds(&by_name("Màn hình 2")), (602, 1020, 1276, 638));
}

#[test]
fn copies_run_on_to_more_pages_and_a_card_that_is_not_there_is_named() {
    let dir = Folder::new("pages");
    photo(&dir.path("the.png"), [185, 40, 45], true);
    photo(&dir.path("trong.png"), [185, 40, 45], false);
    let mut s = Setup::new();
    let made = s.run(
        "print.card_sheet",
        json!({"items": [{"front": {"path": dir.path("the.png")}, "copies": 3},
                         {"front": {"path": dir.path("the.png")}}], "copies": 2}),
    );
    // Three of the first, two of the second: five rows, two pages.
    assert_eq!(
        (made["rows"].clone(), made["pages"].clone()),
        (json!(5), json!(2))
    );
    let doc = s.run("doc.inspect", json!({}));
    assert_eq!(doc["pageList"].as_array().unwrap().len(), 2);
    // One side alone sits in the middle.
    let one = layers(&mut s)
        .into_iter()
        .find(|l| l["name"] == json!("Thẻ 1 trước (2) (cần xem)"))
        .unwrap();
    assert_eq!(bounds(&one).0, (2480 - 1011) / 2);

    let e = s
        .try_run(
            "print.card_sheet",
            json!({"items": [{"front": {"path": dir.path("trong.png")}}]}),
        )
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::NotFound);
    assert!(e.message.contains("trong.png"), "{}", e.message);
    // Its corners, given, are enough.
    let given = s.run(
        "print.card_sheet",
        json!({"items": [{"front": {"path": dir.path("trong.png"),
                                    "corners": [[100, 100], [900, 100], [900, 600], [100, 600]]}}]}),
    );
    assert_eq!(given["cards"][0]["found"], Value::Null);
}

#[test]
fn an_item_is_a_card_or_a_screen_and_each_side_has_one_source() {
    let mut s = Setup::new();
    for bad in [
        json!({"items": [{"front": {"path": "a.png"}, "screen": {"path": "b.png"}}]}),
        json!({"items": [{}]}),
        json!({"items": [{"front": {"path": "a.png", "doc": 1}}]}),
        json!({"items": [{"front": {"path": "a.png", "turn": 45}}]}),
    ] {
        let e = s.try_run("print.card_sheet", bad).unwrap_err();
        assert_eq!(e.code, ErrorCode::BadParams);
    }
}

/// A photo of an ID card of the 2021 kind (its blank print) lying upside
/// down and a little turned on a cloth of green and white stripes.
fn id_card_photo(path: &str) {
    let print = image::load_from_memory(KINDS[0].png).unwrap().to_luma8();
    let (pw, ph) = (print.width() as f32, print.height() as f32);
    let (angle, size, centre) = (183f32.to_radians(), 1.1f32, (560.0f32, 700.0f32));
    let (sin, cos) = angle.sin_cos();
    image::RgbImage::from_fn(1100, 1400, |x, y| {
        let (dx, dy) = (x as f32 - centre.0, y as f32 - centre.1);
        let u = (dx * cos + dy * sin) / size + pw / 2.0;
        let v = (-dx * sin + dy * cos) / size + ph / 2.0;
        if (0.0..pw - 1.0).contains(&u) && (0.0..ph - 1.0).contains(&v) {
            let g = print.get_pixel(u as u32, v as u32).0[0];
            return image::Rgb([g, g, g.saturating_add(8)]);
        }
        if (x / 45) % 2 == 0 {
            image::Rgb([60, 165, 70])
        } else {
            image::Rgb([236, 238, 234])
        }
    })
    .save(path)
    .unwrap();
}

#[test]
fn an_id_card_upside_down_on_stripes_comes_out_upright_and_is_not_turned_again() {
    let dir = Folder::new("upright");
    id_card_photo(&dir.path("nguoc.png"));
    // Told to turn it, as a card found by its edges alone needed.
    let made = make(Wanted {
        from: From::File(dir.path("nguoc.png")),
        corners: None,
        turn: 180,
        screen: false,
    })
    .unwrap_or_else(|(_, e)| panic!("{e:?}"));
    assert_eq!(
        made.found.as_ref().and_then(|f| f.kind.as_deref()),
        Some("front-2021")
    );
    let want = image::imageops::resize(
        &image::load_from_memory(KINDS[0].png).unwrap().to_luma8(),
        made.image.width(),
        made.image.height(),
        image::imageops::FilterType::Triangle,
    );
    let off = |flip: bool| {
        let (w, h) = (want.width(), want.height());
        let mut sum = 0u64;
        for y in 0..h {
            for x in 0..w {
                let (sx, sy) = if flip { (w - 1 - x, h - 1 - y) } else { (x, y) };
                let got = made.image.get_pixel(sx, sy).0[1] as i64;
                sum += (got - want.get_pixel(x, y).0[0] as i64).unsigned_abs();
            }
        }
        sum as f64 / (w * h) as f64
    };
    let (upright, flipped) = (off(false), off(true));
    assert!(
        upright < 12.0 && flipped > 2.0 * upright,
        "{upright} {flipped}"
    );
}

/// Lay flat the card of each photo of `IAI_CARD_PROBE_DIR` as the sheet
/// does, into `IAI_CARD_PROBE_OUT` (`NN_the.png`), saying what was found.
#[test]
#[ignore = "probe: needs IAI_CARD_PROBE_DIR"]
fn probe_lay_flat() {
    let Some(dir) = std::env::var_os("IAI_CARD_PROBE_DIR") else {
        return;
    };
    let out = std::path::PathBuf::from(std::env::var_os("IAI_CARD_PROBE_OUT").unwrap_or_default());
    let _ = std::fs::create_dir_all(&out);
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("jpg")))
        .collect();
    files.sort();
    for (n, path) in files.iter().enumerate() {
        let started = std::time::Instant::now();
        let made = make(Wanted {
            from: From::File(path.display().to_string()),
            corners: None,
            turn: 0,
            screen: false,
        });
        let took = started.elapsed();
        match made {
            Ok(ready) => {
                let found = ready
                    .found
                    .as_ref()
                    .map(|f| (f.kind.clone(), f.found, f.corners.clone()));
                println!("{n:02} {found:?} in {took:?}");
                ready
                    .image
                    .save(out.join(format!("{n:02}_the.png")))
                    .unwrap();
            }
            Err((_, e)) => println!("{n:02} none ({}) in {took:?}", e.message),
        }
    }
}

#[test]
fn a_card_on_the_page_is_cut_again_from_its_photo_and_the_next_to_check_is_shown() {
    let dir = Folder::new("fix");
    photo(&dir.path("the.png"), [185, 40, 45], true);
    let mut s = Setup::new();
    s.run(
        "print.card_sheet",
        json!({"items": [{"front": {"path": dir.path("the.png")}},
                         {"front": {"path": dir.path("the.png")}}]}),
    );
    let card = layers(&mut s)
        .into_iter()
        .find(|l| l["name"] == json!("Thẻ 1 trước (cần xem)"))
        .unwrap();
    let id = card["id"].as_u64().unwrap();
    let source = s.run("print.card_source", json!({"layer": id}));
    assert_eq!(source["path"], json!(dir.path("the.png")));
    assert_eq!(source["doubtful"], json!(true));
    // The first card still to check is picked, then the second.
    let next = s.run("print.card_next", json!({}));
    assert_eq!(
        (next["left"].clone(), next["layer"].clone()),
        (json!(2), json!(id))
    );
    assert_ne!(s.run("print.card_next", json!({}))["layer"], json!(id));

    // Turned over, it stays where it was and is no longer marked: cut
    // again with its corners taken round twice.
    let corners = source["corners"].as_array().unwrap().clone();
    let fixed = s.run(
        "print.card_fix",
        json!({"layer": id, "corners": corners, "turnBy": 180}),
    );
    let round: Vec<Value> = (0..4).map(|i| corners[(i + 2) % 4].clone()).collect();
    assert_eq!(fixed["corners"], json!(round));
    assert_eq!(fixed["turn"], json!(0));
    // A quarter turn: the bottom-left corner to the top-left, still lying down.
    let quarter = s.run("print.card_fix", json!({"layer": id, "turnBy": 90}));
    let once: Vec<Value> = (0..4).map(|i| round[(i + 3) % 4].clone()).collect();
    assert_eq!(quarter["corners"], json!(once));
    s.run("edit.undo", json!({}));
    let after = layers(&mut s)
        .into_iter()
        .find(|l| l["id"] == json!(id))
        .unwrap();
    assert_eq!(after["name"], json!("Thẻ 1 trước"));
    assert_eq!(bounds(&after), bounds(&card));
    assert_eq!(
        s.run("print.card_source", json!({"layer": id}))["doubtful"],
        json!(false)
    );
    // One step back and it is as it was.
    s.run("edit.undo", json!({}));
    let undone = layers(&mut s)
        .into_iter()
        .find(|l| l["id"] == json!(id))
        .unwrap();
    assert_eq!(undone["name"], json!("Thẻ 1 trước (cần xem)"));
    // A layer not cut from a photo has nothing to cut again.
    let background = layers(&mut s)
        .into_iter()
        .find(|l| l["isBackground"] == json!(true))
        .unwrap();
    let e = s
        .try_run("print.card_fix", json!({"layer": background["id"]}))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::NotFound);
}

#[test]
fn a_fixed_id_photo_goes_into_every_print_of_its_person_marks_kept() {
    use iai_engine::Workspace;
    let mut s = Setup::new();
    // A sheet: two prints of one person (one lying sideways), one of another,
    // each a grey photo framed by 2 px of marks.
    let mut sheet = Canvas::new(200, 100);
    let print = |id: u32, at: i32, path: &str, turn: u32| {
        let (w, h) = if turn == 90 { (34u32, 24u32) } else { (24, 34) };
        let mut layer = Layer::from_rgba(id, "Ảnh", vec![90; (w * h * 4) as usize], w, h);
        layer.offset = (at, 10);
        layer.cut = Some(std::sync::Arc::new(iai_doc::cut_source::CutSource {
            path: path.to_string(),
            corners: [
                (2.0, 2.0),
                ((w - 2) as f32, 2.0),
                ((w - 2) as f32, (h - 2) as f32),
                (2.0, (h - 2) as f32),
            ],
            turn,
            kind: "id-photo".to_string(),
            doubtful: false,
        }));
        layer
    };
    sheet.layer_stack.layers.push(print(11, 10, "lan.jpg", 0));
    sheet.layer_stack.layers.push(print(12, 60, "lan.jpg", 90));
    sheet.layer_stack.layers.push(print(13, 120, "minh.jpg", 0));
    let id = s.ws.new_document_id();
    s.ws.add(crate::core::document::Document::from_canvas(
        id, sheet, None,
    ));
    // The person's photo, fixed: top half red, bottom half blue.
    let fixed = Canvas::from_rgba(
        (0..40 * 60)
            .flat_map(|i| {
                if i / 40 < 30 {
                    [255, 0, 0, 255]
                } else {
                    [0, 0, 255, 255]
                }
            })
            .collect(),
        40,
        60,
    );
    let from = s.ws.new_document_id();
    s.ws.add(crate::core::document::Document::from_canvas(
        from, fixed, None,
    ));
    let put = s.run(
        "print.photo_put",
        json!({"doc": id.0, "layer": 11, "from": from.0}),
    );
    assert_eq!(put["prints"], json!(2));
    let doc = s.ws.documents().iter().find(|d| d.id == id).unwrap();
    let px = |layer: u32, x: u32, y: u32| {
        let l = doc
            .canvas
            .layer_stack
            .layers
            .iter()
            .find(|l| l.id == layer)
            .unwrap();
        let p = l.tiles.get_pixel(x, y);
        [p.0, p.1, p.2]
    };
    // Upright: red at the top, blue at the bottom, the marks kept.
    assert_eq!(px(11, 12, 4), [255, 0, 0]);
    assert_eq!(px(11, 12, 30), [0, 0, 255]);
    assert_eq!(px(11, 0, 0), [90, 90, 90]);
    // Lying sideways (turned clockwise): its top at the right.
    assert_eq!(px(12, 30, 12), [255, 0, 0]);
    assert_eq!(px(12, 4, 12), [0, 0, 255]);
    // Another person's print left alone.
    assert_eq!(px(13, 12, 4), [90, 90, 90]);
}
