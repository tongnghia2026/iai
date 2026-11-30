//! The redraw's probe (plan 08/11, §4): pictures made by iAi itself, so
//! their words and parts are known, cut into regions and drawn by following
//! `vector.next` alone (the steps that need Gemini done the simplest way:
//! the words known, illustrations kept as they are, the review passed), then
//! scored. The fast test holds each picture to a floor; the ignored one
//! prints the table and adds a line to `target/vector-probe/lich_su.csv`.

use iai_engine::{CommandCall, Engine, HeadlessWorkspace, Policy, Reply, Source};
use serde_json::{Value, json};

struct Probe {
    e: Engine,
    ws: HeadlessWorkspace,
}

impl Probe {
    fn new() -> Self {
        Self {
            e: Engine::new(crate::pro::cmds::registry(), Source::Agent, Policy::agent()),
            ws: HeadlessWorkspace::new(),
        }
    }

    fn run(&mut self, cmd: &str, args: Value) -> Result<Value, String> {
        match self
            .e
            .session(&mut self.ws)
            .execute(CommandCall::new(cmd, args))
        {
            Ok(Reply::Done { result, .. }) => Ok(result),
            Ok(other) => Err(format!("{cmd}: {other:?}")),
            Err(e) => Err(format!("{cmd}: {e}")),
        }
    }

    fn must(&mut self, cmd: &str, args: Value) -> Value {
        self.run(cmd, args).unwrap_or_else(|e| panic!("{e}"))
    }
}

/// A picture to probe: how it is made, and the words on it (their place
/// on the picture, top-left, and their text).
struct Sample {
    name: &'static str,
    width: u32,
    height: u32,
    make: fn(&mut Probe),
    words: &'static [((i32, i32), &'static str)],
    /// Its JPEG at 60 % is past what the regions read (a table's words
    /// 10 px tall, 10/11): drawn and put in the table, not held to the
    /// bar. A customer's small picture is enlarged by the person first.
    worse_too_small: bool,
}

fn worksheet(p: &mut Probe) {
    // A yellow label, a flower of four colours (pixels first, on the
    // picture's own layer), a dashed green frame round a title, two lines
    // of words.
    p.must(
        "select.rect",
        json!({"rect": {"x": 40, "y": 100, "w": 140, "h": 50}}),
    );
    p.must("edit.fill", json!({"color": "#E6F01E"}));
    for (rect, c) in [
        ((250, 110, 20, 20), "#F0C828"),
        ((230, 110, 20, 20), "#E63C78"),
        ((270, 110, 20, 20), "#E63C78"),
        ((250, 90, 20, 20), "#783CC8"),
        ((250, 130, 20, 20), "#3CA03C"),
    ] {
        p.must(
            "select.rect",
            json!({"rect": {"x": rect.0, "y": rect.1, "w": rect.2, "h": rect.3}}),
        );
        p.must("edit.fill", json!({"color": c}));
    }
    p.must("select.none", json!({}));
    p.must(
        "vector.build",
        json!({"kind": "rect", "x": 20, "y": 20, "w": 300, "h": 50, "corner": 10,
            "stroke": "#20A060", "strokeWidth": 2, "dash": [9, 5], "name": "Khung"}),
    );
    p.must(
        "text.add",
        json!({"text": "Bai mot", "x": 40, "y": 30, "sizePx": 30, "font": "Arial", "color": "#202020"}),
    );
    p.must(
        "text.add",
        json!({"text": "hoc sinh gioi", "x": 40, "y": 180, "sizePx": 28, "font": "Arial", "color": "#202020"}),
    );
}

fn dark_price_list(p: &mut Probe) {
    p.must(
        "select.rect",
        json!({"rect": {"x": 0, "y": 0, "w": 360, "h": 220}}),
    );
    p.must("edit.fill", json!({"color": "#141418"}));
    p.must("select.none", json!({}));
    p.must(
        "vector.build",
        json!({"kind": "rect", "x": 20, "y": 20, "w": 320, "h": 180, "corner": 14,
            "stroke": "#D8B048", "strokeWidth": 3, "name": "Khung"}),
    );
    p.must(
        "text.add",
        json!({"text": "CAT TOC 50K", "x": 50, "y": 60, "sizePx": 36, "font": "Arial",
            "bold": true, "color": "#F0C850"}),
    );
    p.must(
        "text.add",
        json!({"text": "GOI DAU 30K", "x": 50, "y": 130, "sizePx": 36, "font": "Arial",
            "bold": true, "color": "#F0C850"}),
    );
}

fn shop_sign(p: &mut Probe) {
    // A band shading blue to teal, a round white logo with a ring, a
    // warning triangle, the shop's name and its phone.
    let band = p.must(
        "vector.build",
        json!({"kind": "rect", "x": 0, "y": 0, "w": 400, "h": 160, "fill": "#2050C0",
            "name": "Nền"}),
    );
    p.must(
        "vector.gradient",
        json!({"layer": band["layer"], "from": [0, 80], "to": [400, 80],
            "colors": ["#2050C0", "#20A0A0"]}),
    );
    p.must(
        "vector.build",
        json!({"kind": "circle", "cx": 70, "cy": 80, "r": 46, "fill": "#FFFFFF", "name": "Logo"}),
    );
    p.must(
        "vector.build",
        json!({"kind": "ring", "cx": 70, "cy": 80, "r": 36, "width": 6, "stroke": "#E04040",
            "name": "Vòng"}),
    );
    p.must(
        "vector.build",
        json!({"kind": "polygon", "cx": 360, "cy": 120, "r": 22, "sides": 3, "angleDeg": -90,
            "fill": "#F0D020", "name": "Tam giác"}),
    );
    p.must(
        "text.add",
        json!({"text": "TIEM BANH", "x": 130, "y": 40, "sizePx": 40, "font": "Arial",
            "bold": true, "color": "#FFFFFF"}),
    );
    p.must(
        "text.add",
        json!({"text": "0905 123 456", "x": 130, "y": 100, "sizePx": 26, "font": "Arial",
            "color": "#FFFFFF"}),
    );
}

fn menu_table(p: &mut Probe) {
    // A ruled table of three rows, two columns, a title over it.
    p.must(
        "text.add",
        json!({"text": "THUC DON", "x": 120, "y": 14, "sizePx": 30, "font": "Arial",
            "bold": true, "color": "#8B2010"}),
    );
    p.must(
        "vector.build",
        json!({"kind": "grid", "x": 20, "y": 60, "w": 320, "h": 150,
            "rows": [60, 110, 160, 210], "columns": [20, 240, 340],
            "stroke": "#404040", "strokeWidth": 2, "name": "Bảng"}),
    );
    for (y, dish, price) in [
        (72, "Pho bo", "40K"),
        (122, "Bun cha", "35K"),
        (172, "Com tam", "30K"),
    ] {
        p.must(
            "text.add",
            json!({"text": dish, "x": 32, "y": y, "sizePx": 26, "font": "Arial", "color": "#202020"}),
        );
        p.must(
            "text.add",
            json!({"text": price, "x": 252, "y": y, "sizePx": 26, "font": "Arial", "color": "#202020"}),
        );
    }
}

fn labels(p: &mut Probe) {
    // Two rounded labels in orange, a star between them, a word on each.
    for x in [20, 220] {
        p.must(
            "vector.build",
            json!({"kind": "rect", "x": x, "y": 40, "w": 140, "h": 70, "corner": 16,
                "fill": "#F08020", "name": "Nhãn"}),
        );
    }
    p.must(
        "vector.build",
        json!({"kind": "star", "cx": 190, "cy": 160, "r": 28, "inner": 12, "sides": 5,
            "angleDeg": -90, "fill": "#E0A020", "name": "Sao"}),
    );
    p.must(
        "text.add",
        json!({"text": "MOI", "x": 60, "y": 58, "sizePx": 32, "font": "Arial", "bold": true,
            "color": "#FFFFFF"}),
    );
    p.must(
        "text.add",
        json!({"text": "GIAM", "x": 252, "y": 58, "sizePx": 32, "font": "Arial", "bold": true,
            "color": "#FFFFFF"}),
    );
}

fn yellow_price_list(p: &mut Probe) {
    // The fifth try's kind of page (10/11): yellow all over, a pink band
    // with white words, a white panel with lines of prices, a thin pink
    // frame round an offer at the foot.
    p.must(
        "vector.build",
        json!({"kind": "rect", "x": 0, "y": 0, "w": 420, "h": 300, "fill": "#FCE505", "name": "Nền"}),
    );
    p.must(
        "vector.build",
        json!({"kind": "rect", "x": 0, "y": 16, "w": 420, "h": 50, "fill": "#EE066E", "name": "Dải"}),
    );
    p.must(
        "text.add",
        json!({"text": "DEAL NGON", "x": 120, "y": 22, "sizePx": 34, "font": "Arial",
            "bold": true, "color": "#FFFFFF"}),
    );
    p.must(
        "vector.build",
        json!({"kind": "rect", "x": 20, "y": 84, "w": 380, "h": 120, "fill": "#FFFFFF", "name": "Bảng"}),
    );
    for (y, item, price) in [(96, "Vivo Y05", "4.990K"), (136, "Oppo A3", "3.590K")] {
        p.must(
            "text.add",
            json!({"text": item, "x": 36, "y": y, "sizePx": 24, "font": "Arial", "color": "#0A206A"}),
        );
        p.must(
            "text.add",
            json!({"text": price, "x": 270, "y": y, "sizePx": 24, "font": "Arial",
                "bold": true, "color": "#EE066E"}),
        );
    }
    p.must(
        "vector.build",
        json!({"kind": "rect", "x": 20, "y": 222, "w": 380, "h": 62, "corner": 12,
            "stroke": "#EE066E", "strokeWidth": 3, "name": "Khung"}),
    );
    p.must(
        "text.add",
        json!({"text": "Tra cham 0%", "x": 120, "y": 238, "sizePx": 26, "font": "Arial",
            "bold": true, "color": "#0A206A"}),
    );
}

fn icon_row(p: &mut Probe) {
    // Four flat icons in a row, a word under each.
    p.must(
        "vector.build",
        json!({"kind": "polygon", "cx": 50, "cy": 60, "r": 30, "sides": 3, "angleDeg": -90,
            "fill": "#E04040", "name": "Tam giác"}),
    );
    p.must(
        "vector.build",
        json!({"kind": "rect", "x": 105, "y": 35, "w": 70, "h": 50, "corner": 12,
            "fill": "#2080E0", "name": "Nhãn"}),
    );
    p.must(
        "vector.build",
        json!({"kind": "circle", "cx": 240, "cy": 60, "r": 28, "fill": "#20A060", "name": "Tròn"}),
    );
    p.must(
        "vector.build",
        json!({"kind": "star", "cx": 330, "cy": 60, "r": 30, "inner": 13, "sides": 5,
            "angleDeg": -90, "fill": "#E0A020", "name": "Sao"}),
    );
    for (x, word) in [(28, "Nhanh"), (115, "Gon"), (215, "Sach"), (305, "Ngon")] {
        p.must(
            "text.add",
            json!({"text": word, "x": x, "y": 110, "sizePx": 24, "font": "Arial", "color": "#303030"}),
        );
    }
}

fn dotted_form(p: &mut Probe) {
    // A form: labels with dotted lines to write on.
    p.must(
        "text.add",
        json!({"text": "PHIEU DANG KY", "x": 90, "y": 14, "sizePx": 30, "font": "Arial",
            "bold": true, "color": "#1A3A8A"}),
    );
    for (y, label) in [(70, "Ho ten"), (120, "Lop"), (170, "Truong")] {
        p.must(
            "text.add",
            json!({"text": label, "x": 20, "y": y, "sizePx": 24, "font": "Arial", "color": "#202020"}),
        );
        p.must(
            "vector.build",
            json!({"kind": "line", "x": 120, "y": y + 24, "w": 240, "h": 0, "stroke": "#606060",
                "strokeWidth": 2, "dash": [1, 6], "name": "Chấm"}),
        );
    }
}

const SAMPLES: [Sample; 8] = [
    Sample {
        name: "phieu_bai_tap",
        width: 360,
        height: 240,
        make: worksheet,
        words: &[((40, 30), "Bai mot"), ((40, 180), "hoc sinh gioi")],
        worse_too_small: false,
    },
    Sample {
        name: "bang_gia_toi",
        width: 360,
        height: 220,
        make: dark_price_list,
        words: &[((50, 60), "CAT TOC 50K"), ((50, 130), "GOI DAU 30K")],
        worse_too_small: false,
    },
    Sample {
        name: "bien_hieu",
        width: 400,
        height: 160,
        make: shop_sign,
        words: &[((130, 40), "TIEM BANH"), ((130, 100), "0905 123 456")],
        worse_too_small: false,
    },
    Sample {
        name: "thuc_don",
        width: 360,
        height: 230,
        make: menu_table,
        words: &[
            ((120, 14), "THUC DON"),
            ((32, 72), "Pho bo"),
            ((252, 72), "40K"),
            ((32, 122), "Bun cha"),
            ((252, 122), "35K"),
            ((32, 172), "Com tam"),
            ((252, 172), "30K"),
        ],
        worse_too_small: true,
    },
    Sample {
        name: "tem_nhan",
        width: 380,
        height: 200,
        make: labels,
        words: &[((60, 58), "MOI"), ((252, 58), "GIAM")],
        worse_too_small: false,
    },
    Sample {
        name: "bang_gia_vang",
        width: 420,
        height: 300,
        make: yellow_price_list,
        words: &[
            ((120, 22), "DEAL NGON"),
            ((36, 96), "Vivo Y05"),
            ((270, 96), "4.990K"),
            ((36, 136), "Oppo A3"),
            ((270, 136), "3.590K"),
            ((120, 238), "Tra cham 0%"),
        ],
        worse_too_small: false,
    },
    Sample {
        name: "hang_bieu_tuong",
        width: 380,
        height: 150,
        make: icon_row,
        words: &[
            ((28, 110), "Nhanh"),
            ((115, 110), "Gon"),
            ((215, 110), "Sach"),
            ((305, 110), "Ngon"),
        ],
        worse_too_small: false,
    },
    Sample {
        name: "phieu_dong_cham",
        width: 380,
        height: 210,
        make: dotted_form,
        words: &[
            ((90, 14), "PHIEU DANG KY"),
            ((20, 70), "Ho ten"),
            ((20, 120), "Lop"),
            ((20, 170), "Truong"),
        ],
        // Its labels 10 px tall at 60 %: the OCR check drops them.
        worse_too_small: true,
    },
];

/// One picture's result.
#[derive(Debug)]
struct Row {
    kinds: String,
    coverage: f64,
    done: u64,
    regions: u64,
    stage: String,
    millis: u128,
}

/// Make `s`, cut it, draw it by `vector.next` alone, review, save; score.
/// `worse`: the picture written as a JPEG at 60 % of its size and opened
/// again first, as a customer's picture comes (plan §8, point 25: a
/// picture iAi drew itself is too clean to set the bar by).
/// The picture made rough as a phone photo of a print is (plan §8, point
/// 25): halved and enlarged back, turned half a degree, grain of σ 3.
fn roughen(path: &std::path::Path) -> Option<()> {
    let img = image::open(path).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    let small = image::imageops::resize(
        &img,
        (w / 2).max(1),
        (h / 2).max(1),
        image::imageops::FilterType::Triangle,
    );
    let back = image::imageops::resize(&small, w, h, image::imageops::FilterType::Triangle);
    let (s, c) = 0.5f32.to_radians().sin_cos();
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    let mut seed = 0x2545_f491_u32;
    let mut grain = || {
        // Twelve uniforms: near a normal of σ 1.
        let mut sum = 0.0f32;
        for _ in 0..12 {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            sum += (seed as f32) / (u32::MAX as f32);
        }
        (sum - 6.0) * 3.0
    };
    let mut out = image::RgbaImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let (sx, sy) = (cx + dx * c + dy * s, cy - dx * s + dy * c);
            let px = if sx >= 0.0 && sy >= 0.0 && sx < w as f32 && sy < h as f32 {
                *back.get_pixel(sx as u32, sy as u32)
            } else {
                image::Rgba([255, 255, 255, 255])
            };
            let n = grain();
            let ch = |v: u8| (f32::from(v) + n).round().clamp(0.0, 255.0) as u8;
            out.put_pixel(x, y, image::Rgba([ch(px[0]), ch(px[1]), ch(px[2]), 255]));
        }
    }
    out.save(path).ok()
}

/// How a sample is given: as drawn, as a JPEG at 60 %, or made rough.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Given {
    Clean,
    Jpeg,
    Rough,
}

fn drive(s: &Sample, out: &std::path::Path, worse: bool) -> Row {
    drive_as(s, out, if worse { Given::Jpeg } else { Given::Clean })
}

fn drive_as(s: &Sample, out: &std::path::Path, given: Given) -> Row {
    let worse = given != Given::Clean;
    let t = std::time::Instant::now();
    let mut p = Probe::new();
    p.must(
        "file.new",
        json!({"widthPx": s.width, "heightPx": s.height}),
    );
    (s.make)(&mut p);
    p.must("layer.flatten", json!({}));
    let k = if given == Given::Jpeg { 0.6 } else { 1.0 };
    if given == Given::Rough {
        let _ = std::fs::create_dir_all(out);
        let png = out.join(format!("{}_tho.png", s.name));
        p.must("file.export", json!({"path": png.display().to_string()}));
        let _ = roughen(&png);
        p.must("file.open", json!({"path": png.display().to_string()}));
    }
    if given == Given::Jpeg {
        let _ = std::fs::create_dir_all(out);
        let jpg = out.join(format!("{}_kem.jpg", s.name));
        let long = (s.width.max(s.height) as f64 * k).round() as u32;
        p.must(
            "file.export",
            json!({"path": jpg.display().to_string(), "longEdgePx": long}),
        );
        p.must("file.open", json!({"path": jpg.display().to_string()}));
    }
    let sheet = p.must("vector.sheet", json!({}));
    let doc = sheet["doc"].as_u64().unwrap_or(0);
    let (px, py) = (
        sheet["picture"]["x"].as_i64().unwrap_or(0),
        sheet["picture"]["y"].as_i64().unwrap_or(0),
    );
    let regions = p.must(
        "vector.regions",
        json!({"doc": doc, "folder": out.display().to_string()}),
    );
    let kinds = regions["kinds"].to_string();
    if std::env::var("IAI_PROBE_SAY").is_ok() {
        println!("{} worse {worse} picture at {px},{py}", s.name);
        for r in regions["regions"].as_array().cloned().unwrap_or_default() {
            println!("  R {} {} {}", r["id"], r["kind"], r["box"]);
        }
    }
    let boxes: Vec<Value> = regions["regions"].as_array().cloned().unwrap_or_default();
    // The words of a line's box: the sample's words whose place falls in it.
    let words_at = |b: &Value| -> String {
        let (x, y, w, h) = (
            b["x"].as_i64().unwrap_or(0) - px,
            b["y"].as_i64().unwrap_or(0) - py,
            b["w"].as_i64().unwrap_or(0),
            b["h"].as_i64().unwrap_or(0),
        );
        s.words
            .iter()
            .filter(|((wx, wy), _)| {
                let (wx, wy) = ((f64::from(*wx) * k) as i64, (f64::from(*wy) * k) as i64);
                wx >= x - 12 && wx <= x + w && wy >= y - 20 && wy <= y + h
            })
            .map(|(_, t)| *t)
            .collect::<Vec<_>>()
            .join(" ")
    };
    for _ in 0..12 {
        let n = p.must("vector.next", json!({"doc": doc}));
        match n["stage"].as_str().unwrap_or("") {
            "draw" => {}
            "review" => {
                let _ = p.run("vector.review_pack", json!({"doc": doc}));
                let _ = p.run(
                    "vector.review",
                    json!({"doc": doc, "faults": [], "verdict": "ok"}),
                );
                continue;
            }
            "save" => {
                for c in n["calls"].as_array().cloned().unwrap_or_default() {
                    let _ = p.run("vector.save", c["args"].clone());
                }
                continue;
            }
            _ => break,
        }
        for call in n["calls"].as_array().cloned().unwrap_or_default() {
            let cmd = call["command"].as_str().unwrap_or_default().to_string();
            let mut args = call["args"].clone();
            let id = call["region"].clone();
            let b = boxes
                .iter()
                .find(|r| r["id"] == id)
                .map(|r| r["box"].clone())
                .unwrap_or(json!({}));
            let done = match cmd.as_str() {
                "vector.text_line" => {
                    let words = words_at(&b);
                    if args.get("runs").is_some() {
                        if let Some(o) = args.as_object_mut() {
                            o.remove("runs");
                        }
                    }
                    args["text"] = json!(if words.is_empty() {
                        "x".to_string()
                    } else {
                        words
                    });
                    p.run(&cmd, args)
                }
                // Illustrations: kept (no image assistant here); a large
                // one, to be looked at and split, kept whole (it was left
                // undrawn, and passed only for the background under it).
                "vector.art_sample" | "vector.look" => p.run(
                    "vector.keep",
                    json!({"doc": doc, "box": b, "name": "Minh họa"}),
                ),
                // Each piece in its own colour (a flower of four colours is
                // not one shape of one).
                "vector.fit" => {
                    let mut last: Result<Value, String> = Err("no objects".into());
                    for id in args["objects"].as_array().cloned().unwrap_or_default() {
                        let one = p.run(
                            "vector.draw",
                            json!({"doc": doc, "objects": [id], "as": "curve", "name": "Hình"}),
                        );
                        if last.is_err() || one.is_ok() {
                            last = one;
                        }
                    }
                    last
                }
                _ => {
                    if args.get("name").is_some() {
                        args["name"] = json!("Phần");
                    }
                    p.run(&cmd, args)
                }
            };
            if std::env::var("IAI_PROBE_SAY").is_ok() {
                match &done {
                    Err(e) => println!("{} {cmd}: {e}", s.name),
                    Ok(v) if cmd == "vector.text_line" => println!("{} text_line: {v}", s.name),
                    _ => {}
                }
            }
            if done.is_err() {
                // Left out: the probe says so in its numbers.
                let _ = p.run(
                    "vector.regions_edit",
                    json!({"doc": doc, "edits": [{"id": id, "skip": "probe"}]}),
                );
            }
        }
    }
    let score = p.must("vector.score", json!({"doc": doc}));
    let n = p.must("vector.next", json!({"doc": doc}));
    if std::env::var("IAI_PROBE_SAY").is_ok() && n["stage"] != "end" {
        println!(
            "{}: {n}
{score}",
            s.name
        );
    }
    Row {
        kinds,
        coverage: score["coverage"].as_f64().unwrap_or(0.0),
        done: score["done"].as_u64().unwrap_or(0),
        regions: score["regions"].as_u64().unwrap_or(0),
        stage: n["stage"].as_str().unwrap_or("").to_string(),
        millis: t.elapsed().as_millis(),
    }
}

/// Each sample drawn by the app's lead alone covers most of its ink and
/// reaches the end.
#[test]
fn the_samples_are_redrawn_by_the_lead_alone() {
    let out = std::env::temp_dir().join(format!("iai_probe_{}", std::process::id()));
    for s in &SAMPLES {
        let row = drive(s, &out, false);
        assert!(row.coverage >= 0.85, "{row:?}");
        assert!(row.done * 10 >= row.regions * 8, "{row:?}");
        assert_eq!(row.stage, "end", "{row:?}");
        // Made worse (a JPEG at 60 %): still most of it.
        let row = drive(s, &out, true);
        if s.worse_too_small {
            continue;
        }
        assert!(row.coverage >= 0.75, "{} worse: {row:?}", s.name);
        assert!(
            row.done * 10 >= row.regions * 6,
            "{} worse: {row:?}",
            s.name
        );
    }
    let _ = std::fs::remove_dir_all(&out);
}

/// The table, and a line of history:
/// `cargo test -p iai-pro --lib vector_redraw_probe -- --ignored --nocapture`.
#[test]
#[ignore]
fn vector_redraw_probe() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("target")
        .join("vector-probe");
    let _ = std::fs::create_dir_all(&root);
    let commit = std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    println!("tên            | phủ   | vùng xong | chặng | ms    | loại");
    let mut lines = String::new();
    for s in &SAMPLES {
        for given in [Given::Clean, Given::Jpeg, Given::Rough] {
            let row = drive_as(s, &root.join(s.name), given);
            let name = format!(
                "{}{}",
                s.name,
                match given {
                    Given::Clean => "",
                    Given::Jpeg => " (kém)",
                    Given::Rough => " (thô)",
                }
            );
            println!(
                "{:<22} | {:.3} | {:>3}/{:<3}   | {:<5} | {:>5} | {}",
                name, row.coverage, row.done, row.regions, row.stage, row.millis, row.kinds
            );
            lines.push_str(&format!(
                "{commit},{name},{:.3},{},{},{}\n",
                row.coverage, row.done, row.regions, row.millis
            ));
        }
    }
    use std::io::Write as _;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(root.join("lich_su.csv"))
    {
        let _ = f.write_all(lines.as_bytes());
    }
}

/// A customer's picture (never in the repository), cut into regions:
/// `IAI_REGIONS_PICTURE=<path> cargo test -p iai-pro --lib regions_of_a_picture -- --ignored --nocapture`.
#[test]
#[ignore]
fn regions_of_a_picture() {
    let Ok(path) = std::env::var("IAI_REGIONS_PICTURE") else {
        return;
    };
    let mut p = Probe::new();
    p.must("file.open", json!({"path": path}));
    let sheet = p.must("vector.sheet", json!({}));
    let doc = sheet["doc"].as_u64().unwrap_or(0);
    let objs = p.must("vector.objects", json!({"doc": doc}));
    let list = objs["objects"].as_array().cloned().unwrap_or_default();
    println!("objects {} palette {}", list.len(), objs["palette"]);
    let mut big: Vec<&Value> = list.iter().collect();
    big.sort_by_key(|o| -(o["area"].as_i64().unwrap_or(0)));
    for o in big.iter().take(8) {
        println!(
            "  big {} {} {} area {} w {}",
            o["id"], o["color"], o["bounds"], o["area"], o["width"]
        );
    }
    if let Ok(area) = std::env::var("IAI_REGIONS_IN") {
        let v: Vec<i64> = area
            .split(',')
            .filter_map(|t| t.trim().parse().ok())
            .collect();
        for o in &big {
            let b = &o["bounds"];
            let (x, y) = (b["x"].as_i64().unwrap_or(0), b["y"].as_i64().unwrap_or(0));
            let (bw, bh) = (b["w"].as_i64().unwrap_or(0), b["h"].as_i64().unwrap_or(0));
            if v.len() == 4
                && x >= v[0]
                && y >= v[1]
                && x + bw <= v[0] + v[2]
                && y + bh <= v[1] + v[3]
                && o["area"].as_i64().unwrap_or(0) > 1500
            {
                println!(
                    "  in {} {} {} area {} w {}",
                    o["id"], o["color"], b, o["area"], o["width"]
                );
            }
        }
    }
    let r = p.must("vector.regions", json!({"doc": doc}));
    println!("kinds {}", r["kinds"]);
    for g in r["regions"].as_array().cloned().unwrap_or_default() {
        println!("  R {} {} {}", g["id"], g["kind"], g["box"]);
    }
}
