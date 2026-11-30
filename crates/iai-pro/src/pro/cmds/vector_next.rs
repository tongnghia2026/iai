//! The app keeps the pace of a redraw (plan 08/11, §1.2–1.7, M1–M2): the
//! picture is cut into regions (`vector.regions`), each with the call that
//! draws it; `vector.next` says what to do now (draw the regions left,
//! review, fix, save, end), worked out from the sheet's notebook and the
//! drawing, not from a conversation an agent app may have cut short; every
//! answer on the sheet carries a short `next`. A review round
//! (`vector.review_pack`, then `vector.review`) shows the worst regions
//! side by side and records what is wrong; drawing waits meanwhile (G8).
//! `vector.score` measures each region; `task.ready` tells the agent link
//! whether the task may be called done (G6).

use std::hash::{Hash, Hasher};

use iai_doc::layer::LayerType;
use iai_engine::cmds::common::RectPx;
use iai_engine::{
    CmdError, Command, CommandCall, CommandMeta, Effect, ErrorCode, Plan, Session, Validate,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::vector_draw::{Picture, hex};
use super::vector_note::{self, Fault, RedrawNote, Region, Round, Saved};
use crate::core::canvas::Canvas;
use crate::core::trace::regions::{self, Kind, Part, Source};

/// The rounds a review may take before the drawing is saved as it is.
pub const MAX_ROUNDS: usize = 4;

/// Whether the drawing is reviewed: a round passed (or the most held), or
/// the person found it good. After the person asked for another round,
/// one more must pass (two more held at most).
pub fn reviewed(note: &RedrawNote) -> bool {
    if note.owner_ok {
        return true;
    }
    let held = note.rounds.len() as u32;
    let passed = note.rounds.last().is_some_and(|r| r.ok);
    match note.owner_more {
        Some(after) => (held > after && passed) || held >= after + 2,
        None => passed || note.rounds.len() >= MAX_ROUNDS,
    }
}
/// Calls given at a time.
const CALLS: usize = 8;

fn not_sheet() -> CmdError {
    CmdError::new(ErrorCode::NotEnabled, "not a redraw sheet (vector.sheet)")
        .vi("Chỉ dùng trên tờ vẽ lại (vector.sheet)")
}

/// The sheet's notebook.
fn note_of(canvas: &Canvas) -> Result<RedrawNote, CmdError> {
    if super::vector_beside::layout(canvas).is_none() {
        return Err(not_sheet());
    }
    vector_note::read(canvas).ok_or_else(not_sheet)
}

/// A fingerprint of the drawing: changes when a layer of it is added,
/// taken away, moved or changed.
pub fn fingerprint(canvas: &Canvas) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for l in &canvas.layer_stack.layers {
        if l.is_group() || !super::vector_beside::in_drawing(canvas, l.id) {
            continue;
        }
        (l.id, &l.name, l.offset, l.width, l.height, l.visible).hash(&mut h);
        format!("{:?}", l.layer_type).hash(&mut h);
        if l.is_raster() {
            // A placed picture's pixels: a sample is enough.
            let px = l.flatten_tiles();
            px.iter().step_by(4099).for_each(|b| b.hash(&mut h));
        }
    }
    h.finish()
}

/// A layer of the drawing, by where it lies on the picture.
#[derive(Debug, Clone, Copy)]
struct Drawn {
    /// `(x0, y0, x1, y1)`.
    b: (i32, i32, i32, i32),
    /// Filled (a frame drawn as an outline covers only its line).
    filled: bool,
    /// A text layer (its box is its cell or line, not its ink).
    text: bool,
}

/// The drawing's layers, by where they lie on the picture.
fn drawn_boxes(canvas: &Canvas) -> Vec<Drawn> {
    let stack = &canvas.layer_stack;
    stack
        .layers
        .iter()
        .enumerate()
        .filter(|(i, l)| !l.is_group() && stack.is_effectively_visible(*i))
        .filter_map(|(_, l)| {
            let (x, y, w, h) = super::vector_beside::on_picture(canvas, l.id)?;
            let filled = match &l.layer_type {
                LayerType::Vector(iai_doc::vector::object::VectorGeometry::Path(d)) => {
                    !matches!(d.style.fill, iai_doc::vector::style::Paint::None)
                }
                _ => true,
            };
            let text = matches!(l.layer_type, LayerType::Text(_));
            // A straight line's box has no thickness: a pixel at least.
            Some(Drawn {
                b: (x, y, x + w.max(1) as i32, y + h.max(1) as i32),
                filled,
                text,
            })
        })
        .collect()
}

/// Whether region `r` has something drawn over it: half of it or more
/// under layers not much larger than it (a page-wide band says nothing of
/// a word on it), outlines counting only for lines and frames.
fn drawn(r: &Region, boxes: &[Drawn]) -> bool {
    if r.skip.is_some() {
        return true;
    }
    let pad = 3;
    let (x0, y0) = (r.x - pad, r.y - pad);
    let (x1, y1) = (r.x + r.w as i32 + pad, r.y + r.h as i32 + pad);
    let area = (i64::from(r.w.max(1)) * i64::from(r.h.max(1))) as f64;
    // A rule is a line: drawn when a line-like layer runs along most of its
    // length (a 2 px line never covers half its box, 10/11: a table's
    // rules were asked for again and again). A layer merely crossing it —
    // a band, a word, a photo — says nothing of it (10/11 audit).
    if r.kind == "rule" {
        let tall = r.h > r.w;
        let long = f64::from(if tall { y1 - y0 } else { x1 - x0 }).max(1.0);
        let thick = i32::try_from(if tall { r.w } else { r.h }).unwrap_or(i32::MAX);
        let most = (thick * 3).max(12);
        let mut along = 0.0f64;
        for d in boxes.iter().filter(|d| !d.text) {
            let b = d.b;
            let across = if tall { b.2 - b.0 } else { b.3 - b.1 };
            if across > most {
                continue;
            }
            let ix = (x1.min(b.2) - x0.max(b.0)).max(0);
            let iy = (y1.min(b.3) - y0.max(b.1)).max(0);
            if ix > 0 && iy > 0 {
                along += f64::from(if tall { iy } else { ix });
            }
        }
        return along >= 0.6 * long;
    }
    // A frame or grid is drawn by its own layer: an outline round it, or a
    // filled box that is most of it (a bordered panel). What is drawn
    // inside it — its words, a photo — is not the frame (10/11 audit).
    if matches!(r.kind.as_str(), "frame" | "grid") {
        // A grid drawn as its lines (vector.table's rules): the lines
        // inside it spanning most of it both ways.
        if r.kind == "grid" {
            let inside: Vec<_> = boxes
                .iter()
                .filter(|d| !d.text && !d.filled)
                .map(|d| d.b)
                .filter(|b| b.0 >= x0 && b.1 >= y0 && b.2 <= x1 && b.3 <= y1)
                .collect();
            if let (Some(l), Some(t), Some(rr), Some(bb)) = (
                inside.iter().map(|b| b.0).min(),
                inside.iter().map(|b| b.1).min(),
                inside.iter().map(|b| b.2).max(),
                inside.iter().map(|b| b.3).max(),
            ) && inside.len() >= 3
                && f64::from(rr - l) >= 0.8 * f64::from(r.w)
                && f64::from(bb - t) >= 0.8 * f64::from(r.h)
            {
                return true;
            }
        }
        return boxes.iter().filter(|d| !d.text).any(|d| {
            let b = d.b;
            let ix = i64::from((x1.min(b.2) - x0.max(b.0)).max(0));
            let iy = i64::from((y1.min(b.3) - y0.max(b.1)).max(0));
            let inter = (ix * iy) as f64;
            let ba = (i64::from(b.2 - b.0) * i64::from(b.3 - b.1)).max(1) as f64;
            let union = area + ba - inter;
            inter / union.max(1.0) >= 0.6
        });
    }
    let mut covered = 0.0f64;
    for d in boxes {
        if !d.filled {
            continue;
        }
        let b = d.b;
        let ba = (i64::from(b.2 - b.0) * i64::from(b.3 - b.1)) as f64;
        // A layer much larger than the region says nothing of it: the
        // page's background drawn made a 742 × 437 header «drawn» (10/11).
        // Words are the exception: a table's cell (vector.table) is a
        // text layer as wide as its column, over a word much smaller.
        let words = d.text && r.kind == "text";
        if r.kind != "background" && !words && ba > 2.0 * area {
            continue;
        }
        // The share of the region itself under it (the margin round a
        // small word is most of its padded box, 10/11).
        let (rx1, ry1) = (r.x + r.w as i32, r.y + r.h as i32);
        let ix = i64::from((rx1.min(b.2) - r.x.max(b.0)).max(0));
        let iy = i64::from((ry1.min(b.3) - r.y.max(b.1)).max(0));
        covered += (ix * iy) as f64;
    }
    covered >= 0.45 * area
}

/// A redraw sheet's regions as the person's checklist on the «Nhờ AI làm»
/// window: each in plain words, ticked once something is drawn over it.
/// `None` when the sheet is not cut into regions yet.
pub fn region_ticks(canvas: &Canvas) -> Option<Vec<(String, bool)>> {
    let note = vector_note::read(canvas)?;
    if note.regions.is_empty() {
        return None;
    }
    let boxes = drawn_boxes(canvas);
    Some(
        note.regions
            .iter()
            .map(|r| (region_words(r), drawn(r, &boxes)))
            .collect(),
    )
}

/// A region in the person's words: «Vùng 7 · Chữ «Giảm ngay»».
fn region_words(r: &Region) -> String {
    let kind = match r.kind.as_str() {
        "background" => "Nền",
        "text" => "Chữ",
        "frame" => "Khung",
        "grid" => "Lưới ô",
        "rule" => "Đường kẻ",
        "illustration" => "Hình minh họa",
        "photo" => "Ảnh chụp",
        _ => "Hình",
    };
    let said = r.text.as_ref().or(r.name.as_ref()).map(|t| {
        let short: String = t.chars().take(28).collect();
        if short.chars().count() < t.chars().count() {
            format!(" «{short}…»")
        } else {
            format!(" «{short}»")
        }
    });
    let left = if r.skip.is_some() { " (bỏ qua)" } else { "" };
    format!("Vùng {} · {kind}{}{left}", r.id, said.unwrap_or_default())
}

/// The call that draws a region found.
fn build_call(doc: u32, p: &Part, b: RectPx, folder: Option<&str>, page: u64) -> Value {
    let rect = json!({"x": b.x, "y": b.y, "w": b.w, "h": b.h});
    let folder = folder.unwrap_or("<the results folder>");
    match &p.source {
        Source::Page(c) => json!({"command": "vector.build", "args": {
            "doc": doc, "kind": "rect", "x": b.x, "y": b.y, "w": b.w, "h": b.h,
            "fill": hex(*c), "name": if p.kind == Kind::Background { "Nền" } else { "Ô nền" }}}),
        Source::Line(colours) if colours.len() > 1 => {
            let runs: Vec<Value> = colours
                .iter()
                .map(|c| json!({"text": format!("<the words in {}>", hex(*c))}))
                .collect();
            json!({"command": "vector.text_line", "args": {"doc": doc, "box": rect, "runs": runs}})
        }
        Source::Line(_) => json!({"command": "vector.text_line", "args": {
            "doc": doc, "box": rect,
            "text": "<the words there, every Vietnamese mark>"}}),
        Source::Frame(f) => super::vector_frames::frame_out(doc, f).build,
        Source::Grid(g) => super::vector_frames::grid_out(doc, g).build,
        Source::Rule(r) => super::vector_frames::rule_out(doc, r).build,
        Source::Objects { ids, .. } => match p.kind {
            // A large «illustration» is mostly several things together (a
            // header's lettering over the products' photos, 10/11): looked
            // at and split before anything is generated.
            Kind::Illustration if u64::from(b.w) * u64::from(b.h) * 100 > page * 15 => json!({
                "command": "vector.look", "args": {"doc": doc, "rect": rect},
                "then": "This region is large: split it with vector.regions_edit {id, split: [boxes]} into what it \
                         holds (a photo of the customer's products: \"photo\"; big styled \
                         words: \"text\" or lettering; a band or label: \"graphic\"; a small \
                         drawn figure: \"illustration\" with its own box), then follow \
                         vector.next. Never generate it whole."}),
            Kind::Illustration => json!({"command": "vector.art_sample", "args": {
                "doc": doc, "box": rect, "name": "<what it shows>", "folder": folder}}),
            Kind::Photo => json!({"command": "vector.keep", "args": {
                "doc": doc, "box": rect, "name": "<what it shows>"}}),
            _ => json!({"command": "vector.fit", "args": {
                "doc": doc, "objects": ids.iter().take(40).collect::<Vec<_>>()},
                "then": "vector.build the shape it fits, with its colour"}),
        },
    }
}

/// The call that draws a region of kind `kind` at its box (the agent
/// changed its kind, or added it).
fn build_for(doc: u32, r: &Region, folder: Option<&str>) -> Value {
    let rect = json!({"x": r.x, "y": r.y, "w": r.w, "h": r.h});
    let name = r.name.clone().unwrap_or_else(|| "<what it shows>".into());
    let folder = folder.unwrap_or("<the results folder>");
    match r.kind.as_str() {
        "text" => json!({"command": "vector.text_line", "args": {
            "doc": doc, "box": rect,
            "text": r.text.clone().unwrap_or_else(|| "<the words there, every Vietnamese mark>".into())}}),
        "illustration" => json!({"command": "vector.art_sample", "args": {
            "doc": doc, "box": rect, "name": name, "folder": folder}}),
        "photo" => json!({"command": "vector.keep", "args": {
            "doc": doc, "box": rect, "name": name}}),
        "frame" | "grid" | "rule" => json!({"command": "vector.frames", "args": {
            "doc": doc, "rect": rect},
            "then": "run the build call it gives for this box"}),
        "background" => json!({"command": "vector.build", "args": {
            "doc": doc, "kind": "rect", "x": r.x, "y": r.y, "w": r.w, "h": r.h,
            "fill": "<the colour>", "name": "Nền"}}),
        _ => json!({"command": "vector.objects", "args": {"doc": doc},
            "then": "vector.fit the objects in this box, then vector.build the shape"}),
    }
}

/// A region's call with what is known of it filled in.
fn call_of(doc: u32, r: &Region, folder: Option<&str>) -> Value {
    let mut call = r.build.clone().unwrap_or_else(|| build_for(doc, r, folder));
    if let Some(args) = call.get_mut("args").and_then(Value::as_object_mut) {
        if r.kind == "text"
            && let Some(t) = &r.text
        {
            args.insert("text".into(), json!(t));
        }
        if let Some(n) = &r.name
            && args.contains_key("name")
        {
            args.insert("name".into(), json!(n));
        }
    }
    call
}

/// What to do for regions of one kind, in a sentence.
fn rule_for(kind: &str) -> &'static str {
    match kind {
        "text" => {
            "Words: read them on the picture (vector.look on the box when small), every \
             Vietnamese mark, and set the line with vector.text_line as given (a line in \
             several colours: one box round it all and \"runs\"). Gold or metallic letters \
             (colour changing down them): then vector.gradient on the text layer, \"from\" the \
             letters' top \"to\" their foot, \"sample\": 24 (it keeps the stops that follow \
             the picture; fitDeltaE over 3: say so); it stays text. A \
             logo's or hand lettering no font is like (vector.match_font best under 0.5): \
             vector.lettering draws it as clean outlines. A coloured rim round the letters: \
             vector.text_stroke on the text layer. Never trace letters."
        }
        "illustration" => {
            "Illustration: vector.art_sample, then the image assistant with its prompt word for \
             word, then its \"then\" call (vector.place_art; \"shapeMatch\" under 0.5: another pose or \
             size, generate it again; never raise \"tolerance\": it eats the figure). A repeated one: generate once, place \
             it in every box. A photo of the customer's own food or product: vector.regions_edit \
             it to \"photo\" and keep it (vector.keep). Never build an illustration from shapes."
        }
        "photo" => {
            "Photo: vector.keep keeps it as it is; words printed over it (a price on a dish):              \"removeText\": true takes them out, then set each of its \"words\" boxes with              vector.text_line."
        }
        "frame" | "grid" | "rule" => {
            "Frames, rules and grids: run the build call as given (colour, width, dashes and \
             corner measured), with a name."
        }
        "background" => {
            "Background: one rectangle of its colour, or vector.gradient on it (\"sample\": 24 \
         for more than two colours)."
        }
        _ => {
            "Shape: vector.fit on its objects, then vector.build the shape it fits (rect with \
             corner, circle, ring, star, arc…; a fitted triangle: vector.draw \"as\": \
             \"triangle\") in its colour; a smooth change of colour is vector.gradient on it \
             (\"sample\": 24 when it passes more than two colours)."
        }
    }
}

/// How far a redraw is.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Next {
    /// "cut" (regions to find), "draw", "review", "fix", "save" or "end".
    pub stage: String,
    pub regions: usize,
    pub done: usize,
    pub left: usize,
    /// The calls to make now, in order.
    pub calls: Vec<Value>,
    /// What to keep to while making them.
    pub rules: String,
    /// The faults of the last review round, while they are fixed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub faults: Vec<Fault>,
    /// At the end: what to tell the person, in Vietnamese, filled in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report: Option<String>,
}

/// The file names the drawing is saved as: beside the customer's results,
/// called after the picture.
fn save_paths(canvas_title: &str, note: &RedrawNote) -> (String, String) {
    let stem = canvas_title
        .trim_start_matches("Vẽ lại – ")
        .rsplit_once('.')
        .map_or(canvas_title, |(s, _)| s)
        .trim()
        .to_string();
    let stem = if stem.is_empty() {
        "ve_lai".into()
    } else {
        stem
    };
    let folder = note
        .folder
        .clone()
        .unwrap_or_else(|| "<the results folder>".into());
    let sep = if folder.ends_with(['\\', '/']) {
        ""
    } else {
        "\\"
    };
    (
        format!("{folder}{sep}{stem}_vector.svg"),
        format!("{folder}{sep}{stem}_vector.pdf"),
    )
}

/// The report the agent gives the person at the end.
fn report(note: &RedrawNote, done: usize, ready: bool) -> String {
    let mut by: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
    for r in &note.regions {
        *by.entry(r.kind.as_str()).or_default() += 1;
    }
    let vi = |k: &str| match k {
        "text" => "dòng chữ",
        "frame" => "khung",
        "grid" => "lưới kẻ",
        "rule" => "đường kẻ",
        "graphic" => "hình",
        "illustration" => "hình minh họa",
        "photo" => "ảnh chụp giữ nguyên",
        _ => "nền",
    };
    let kinds: Vec<String> = by.iter().map(|(k, n)| format!("{n} {}", vi(k))).collect();
    let skipped: Vec<String> = note
        .regions
        .iter()
        .filter_map(|r| r.skip.as_ref().map(|why| format!("vùng {} ({why})", r.id)))
        .collect();
    let mut s = format!(
        "Tờ vẽ lại có {} vùng ({}); đã vẽ {done}.",
        note.regions.len(),
        kinds.join(", ")
    );
    if !skipped.is_empty() {
        s.push_str(&format!(" Bỏ qua: {}.", skipped.join("; ")));
    }
    match note.rounds.last() {
        Some(r) if r.ok => s.push_str(&format!(" Soát {} vòng, vòng cuối đạt.", note.rounds.len())),
        Some(r) => {
            let left: Vec<&str> = r.faults.iter().map(|f| f.what.as_str()).collect();
            s.push_str(&format!(
                " Soát {} vòng; còn: {}.",
                note.rounds.len(),
                left.join("; ")
            ));
        }
        None => s.push_str(" Chưa soát vòng nào."),
    }
    if let Some(saved) = &note.saved {
        s.push_str(&format!(" File: {}.", saved.paths.join(", ")));
    }
    if !ready {
        s.push_str(" CHƯA ĐẠT: file có đuôi «-chua-dat», cần xem lại.");
    }
    s.push_str(" Mở file SVG / PDF để xem; chữ là chữ thật, sửa được.");
    s
}

/// The next step of the redraw on `doc`.
pub fn next_of(s: &Session<'_>, doc: u32) -> Result<Next, CmdError> {
    let canvas = s.canvas(Some(doc))?;
    let note = note_of(canvas)?;
    let title = s
        .document(Some(doc))
        .map(|d| d.title.clone())
        .unwrap_or_default();
    let boxes = drawn_boxes(canvas);
    let folder = note.folder.as_deref();
    let left: Vec<&Region> = note.regions.iter().filter(|r| !drawn(r, &boxes)).collect();
    let (regions, done) = (note.regions.len(), note.regions.len() - left.len());
    let mut next = Next {
        stage: String::new(),
        regions,
        done,
        left: left.len(),
        calls: Vec::new(),
        rules: String::new(),
        faults: Vec::new(),
        report: None,
    };
    // The customer's own vector file: taken as it is, then saved; nothing
    // to draw from its picture.
    if let Some(file) = &note.source_file {
        match note.imported {
            None => {
                next.stage = "import".into();
                next.calls
                    .push(json!({"command": "vector.import", "args": {"path": file}}));
                next.rules = "The customer gave a vector file: take its vectors as they are \
                              with vector.import (a new tab; a PDF of several pages: one call \
                              a page, \"page\": n). Then vector.next."
                    .into();
            }
            Some(tab) => {
                next.stage = "end".into();
                let (svg, pdf) = save_paths(&title, &note);
                next.calls.push(
                    json!({"command": "vector.save", "args": {"doc": tab, "path": svg, "liveText": true}}),
                );
                next.calls
                    .push(json!({"command": "vector.save", "args": {"doc": tab, "path": pdf}}));
                next.calls
                    .push(json!({"tool": "iai_task_end", "args": {"status": "done"}}));
                next.rules = "Its vectors are in the tab vector.import opened: look at it \
                              against the picture (doc.preview), save it, end the task and \
                              tell the person it was taken from their own file."
                    .into();
            }
        }
        return Ok(next);
    }
    if note.regions.is_empty() {
        next.stage = "cut".into();
        let mut args = json!({"doc": doc});
        if let Some(f) = folder {
            args["folder"] = json!(f);
        }
        next.calls
            .push(json!({"command": "vector.regions", "args": args}));
        next.rules = "Cut the picture into its regions first; look at the numbered picture it \
                      answers and put a wrong kind right with vector.regions_edit."
            .into();
        return Ok(next);
    }
    if let Some(round) = note.reviewing {
        next.stage = "review".into();
        next.calls.push(json!({"command": "vector.review", "args": {
            "doc": doc, "round": round,
            "faults": [{"region": "<id>", "what": "<what is wrong, in Vietnamese>", "severe": "<true|false>"}],
            "verdict": "<ok|fix>"}}));
        next.rules = "You are the reviewer now: drawing waits. Compare each pair (picture left, \
                      drawing right): missing parts, wrong colour, wrong size or place, a word \
                      read wrong, an illustration unlike the original. List every fault; \
                      verdict ok only when a customer would accept it. The app measures too: \
                      the regions it finds unlike the picture become severe faults of the \
                      round whatever the verdict."
            .into();
        return Ok(next);
    }
    if !left.is_empty() {
        next.stage = "draw".into();
        next.calls = left
            .iter()
            .take(CALLS)
            .map(|r| {
                let mut c = call_of(doc, r, folder);
                if let Some(o) = c.as_object_mut() {
                    o.insert("region".into(), json!(r.id));
                }
                c
            })
            .collect();
        let mut kinds: Vec<&str> = left.iter().take(CALLS).map(|r| r.kind.as_str()).collect();
        kinds.dedup();
        next.rules = kinds
            .iter()
            .map(|k| rule_for(k))
            .collect::<Vec<_>>()
            .join(" ");
        next.rules.push_str(
            " A region's call can also be run by its number: vector.build_region {\"id\", \
             \"text\"}.",
        );
        return Ok(next);
    }
    let last = note.rounds.last();
    if !reviewed(&note) {
        match last {
            Some(r) if !r.ok => {
                next.stage = "fix".into();
                next.faults = r.faults.clone();
                next.calls
                    .push(json!({"command": "vector.review_pack", "args": {"doc": doc}}));
                next.rules = "Fix every fault of the last round (edit.undo / layer.delete and \
                              draw it again, or set it right), then call vector.review_pack \
                              for the next round."
                    .into();
            }
            _ => {
                next.stage = "review".into();
                next.calls
                    .push(json!({"command": "vector.review_pack", "args": {"doc": doc}}));
                next.rules = "Every region is drawn: review the drawing now. vector.review_pack \
                              shows the regions side by side; answer with vector.review."
                    .into();
            }
        }
        return Ok(next);
    }
    let now = fingerprint(canvas);
    let saved = note.saved.as_ref().filter(|sv| sv.drawing == now);
    match saved {
        Some(sv) => {
            next.stage = "end".into();
            let status = if sv.ready { "done" } else { "failed" };
            next.calls
                .push(json!({"tool": "iai_task_end", "args": {"status": status}}));
            let mut said = report(&note, done, sv.ready);
            // A small picture limits how true the words and lines can be
            // (plan section 8, point 33): the person is told to enlarge it.
            if let Some(at) = super::vector_beside::layout(canvas)
                && at.w.max(at.h) < 1000
            {
                said.push_str(&format!(
                    " Ảnh gốc nhỏ ({} × {} px): phóng to ảnh trước rồi vẽ lại thì chữ và nét \
                     sẽ sát hơn.",
                    at.w, at.h
                ));
            }
            next.report = Some(said);
            next.rules = "End the task and tell the person the report, as it is: never say \
                          «100 %» or that it matches perfectly."
                .into();
        }
        None => {
            next.stage = "save".into();
            let (svg, pdf) = save_paths(&title, &note);
            next.calls
                .push(json!({"command": "vector.save", "args": {"doc": doc, "path": svg, "liveText": true}}));
            next.calls
                .push(json!({"command": "vector.save", "args": {"doc": doc, "path": pdf}}));
            next.rules = "Save the SVG and the PDF.".into();
        }
    }
    Ok(next)
}

/// What every answer on a redraw sheet carries (kept short).
pub fn after(s: &mut Session<'_>, call: &CommandCall, result: &mut Value) {
    if matches!(
        call.command.as_str(),
        "vector.next" | "vector.regions" | "vector.score" | "task.ready" | "doc.preview"
    ) {
        return;
    }
    let named = call
        .args
        .get("doc")
        .and_then(Value::as_u64)
        .and_then(|d| u32::try_from(d).ok());
    let Ok(doc) = s.doc_id(named) else { return };
    let has_regions = s
        .canvas(Some(doc))
        .ok()
        .and_then(vector_note::read)
        .is_some_and(|n| !n.regions.is_empty());
    if !has_regions {
        return;
    }
    let Ok(n) = next_of(s, doc) else { return };
    let Some(obj) = result.as_object_mut() else {
        return;
    };
    // G12: a sheet of hundreds of layers made doc.inspect's answer too long
    // to read (09/11): the first ones and how many, vector.next for the
    // rest.
    if call.command == "doc.inspect"
        && let Some(Value::Array(layers)) = obj.get_mut("layers")
        && layers.len() > 40
    {
        let count = layers.len();
        layers.truncate(40);
        obj.insert("layerCount".into(), json!(count));
        obj.insert(
            "layersCut".into(),
            json!("the first 40 layers; vector.next and vector.score tell what is drawn"),
        );
    }
    let first = n.calls.first().cloned();
    obj.insert(
        "next".into(),
        json!({"stage": n.stage, "left": n.left, "call": first,
               "more": "vector.next gives the steps and rules"}),
    );
}

// ---- vector.regions ---------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RegionsParams {
    /// The redraw sheet; the document shown when omitted.
    pub doc: Option<u32>,
    /// Where the customer's results go (the illustrations' samples are
    /// written there).
    #[schemars(length(min = 1, max = 4096))]
    pub folder: Option<String>,
}

impl Validate for RegionsParams {}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RegionOut {
    pub id: u32,
    pub kind: String,
    #[serde(rename = "box")]
    pub area: RectPx,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RegionsOut {
    pub count: usize,
    /// How many of each kind.
    pub kinds: std::collections::BTreeMap<String, usize>,
    /// The regions, in drawing order (at most 80 listed; vector.next gives
    /// them all in turn).
    pub regions: Vec<RegionOut>,
    /// The picture with each region boxed and numbered (green words, blue
    /// frames and lines, orange shapes, red illustrations).
    pub png_base64: String,
}

static REGIONS: CommandMeta = CommandMeta {
    id: "vector.regions",
    label_vi: "Tách vùng để vẽ lại",
    label_en: "Find Regions",
    doc: "On a redraw sheet: cut the picture into the regions a designer redraws one by one \
          (background, flat shapes, frames, rules and ruled grids, illustrations, lines of \
          words), each with the call that draws it, kept in the sheet's notebook; answers the \
          picture with them boxed and numbered. Put a wrong kind right with \
          vector.regions_edit (a photo of the customer's own product is a \"photo\"). Then \
          follow vector.next.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct RegionsCmd;

fn png_of(img: &image::RgbaImage) -> Result<String, CmdError> {
    use base64::Engine as _;
    let mut png = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| CmdError::internal(format!("PNG: {e}")))?;
    Ok(base64::engine::general_purpose::STANDARD.encode(&png))
}

/// A number in a small tag at `(x, y)`.
fn tag(img: &mut image::RgbaImage, x: u32, y: u32, n: u32, c: [u8; 3]) {
    let text = n.to_string();
    let s = 2u32;
    let (tw, th) = (text.len() as u32 * 4 * s + s, 7 * s);
    let (iw, ih) = img.dimensions();
    let (x, y) = (x.min(iw.saturating_sub(tw)), y.min(ih.saturating_sub(th)));
    for yy in 0..th {
        for xx in 0..tw {
            if x + xx < iw && y + yy < ih {
                img.put_pixel(x + xx, y + yy, image::Rgba([c[0], c[1], c[2], 255]));
            }
        }
    }
    for (ci, ch) in text.bytes().enumerate() {
        let d = crate::core::trace::objects::DIGITS[usize::from(ch - b'0')];
        for (row, bits) in d.iter().enumerate() {
            for col in 0..3u32 {
                if bits >> (2 - col) & 1 == 1 {
                    for a in 0..s {
                        for b in 0..s {
                            let px = x + s + ci as u32 * 4 * s + col * s + b;
                            let py = y + s + row as u32 * s + a;
                            if px < iw && py < ih {
                                img.put_pixel(px, py, image::Rgba([255, 255, 255, 255]));
                            }
                        }
                    }
                }
            }
        }
    }
}

fn kind_colour(kind: &str) -> [u8; 3] {
    match kind {
        "text" => [20, 150, 40],
        "frame" | "grid" | "rule" => [30, 90, 220],
        "illustration" | "photo" => [220, 30, 30],
        "background" => [120, 120, 120],
        _ => [230, 130, 0],
    }
}

/// The picture of `scan` with `regions` boxed and numbered, at most 1600 px.
fn overview(
    page: &[u8],
    w: u32,
    scan: (u32, u32, u32, u32),
    regions: &[Region],
) -> image::RgbaImage {
    let (sw, sh) = (scan.2 - scan.0, scan.3 - scan.1);
    let k = (1600.0 / sw.max(sh) as f32).min(1.0);
    let (ow, oh) = (((sw as f32) * k) as u32, ((sh as f32) * k) as u32);
    let mut img = image::RgbaImage::new(ow.max(1), oh.max(1));
    for (x, y, p) in img.enumerate_pixels_mut() {
        let (sx, sy) = (
            scan.0 + (x as f32 / k) as u32,
            scan.1 + (y as f32 / k) as u32,
        );
        let i = (sy as usize * w as usize + sx as usize) * 4;
        let c = page.get(i..i + 3).unwrap_or(&[255, 255, 255]);
        // Faded, so the boxes stand out.
        let f = |v: u8| (255.0 - (255.0 - f32::from(v)) * 0.55) as u8;
        *p = image::Rgba([f(c[0]), f(c[1]), f(c[2]), 255]);
    }
    for r in regions {
        let c = kind_colour(&r.kind);
        let to = |v: i32, o: u32| ((v as f32 - o as f32) * k).max(0.0) as u32;
        let (x0, y0) = (to(r.x, scan.0), to(r.y, scan.1));
        let (x1, y1) = (to(r.x + r.w as i32, scan.0), to(r.y + r.h as i32, scan.1));
        for x in x0..=x1.min(ow.saturating_sub(1)) {
            for y in [y0, y1.min(oh.saturating_sub(1))] {
                if y < oh {
                    img.put_pixel(x, y, image::Rgba([c[0], c[1], c[2], 255]));
                }
            }
        }
        for y in y0..=y1.min(oh.saturating_sub(1)) {
            for x in [x0, x1.min(ow.saturating_sub(1))] {
                if x < ow {
                    img.put_pixel(x, y, image::Rgba([c[0], c[1], c[2], 255]));
                }
            }
        }
        tag(&mut img, x0, y0.saturating_sub(14), r.id, c);
    }
    img
}

impl Command for RegionsCmd {
    type Params = RegionsParams;
    type Output = RegionsOut;
    fn meta(&self) -> &'static CommandMeta {
        &REGIONS
    }
    fn plan(&self, s: &mut Session<'_>, p: RegionsParams) -> Result<Plan<RegionsOut>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        let (mut note, scan, w) = {
            let canvas = s.canvas(Some(doc))?;
            let note = note_of(canvas)?;
            let at = super::vector_beside::layout(canvas).ok_or_else(not_sheet)?;
            let scan = (
                at.x.max(0) as u32,
                at.y.max(0) as u32,
                (at.x + at.w as i32).max(0) as u32,
                (at.y + at.h as i32).max(0) as u32,
            );
            (note, scan, canvas.width)
        };
        let todo = super::vector_draw::cut_todo(
            s,
            &Picture {
                doc: Some(doc),
                ..Picture::default()
            },
        )?;
        if let Some(f) = &p.folder {
            note.folder = Some(f.clone());
        }
        let _ = w;
        // The long part on a worker: the window stays live (the worksheet
        // took 5 s to cut).
        Ok(Plan::Job(iai_engine::Job {
            doc: Some(doc),
            label_vi: "Đang tách vùng để vẽ lại".into(),
            work: Box::new(move |cx| {
                cx.progress(0.1, "Đang tách đối tượng…");
                let objs = todo.objects()?;
                cx.progress(0.6, "Đang tìm chữ, khung, hình…");
                let lines = super::vector_guard::word_lines(&objs);
                let parts = regions::find(&todo.page, todo.w, scan, &objs, &lines);
                let (note, out) = regions_out(doc, note, &parts, &todo.page, todo.w, scan)?;
                Ok(Box::new(move |s: &mut Session<'_>| {
                    todo.remember(s, &objs);
                    vector_note::write(s.canvas_mut(Some(doc))?, &note);
                    iai_diag::note(
                        "redraw",
                        &format!("regions {} on doc {doc}", note.regions.len()),
                    );
                    Ok(out)
                }) as iai_engine::Apply<RegionsOut>)
            }),
        }))
    }
}

/// The notebook with `parts` as its regions, and the answer.
fn regions_out(
    doc: u32,
    mut note: RedrawNote,
    parts: &[Part],
    page: &[u8],
    w: u32,
    scan: (u32, u32, u32, u32),
) -> Result<(RedrawNote, RegionsOut), CmdError> {
    {
        let folder = note.folder.clone();
        note.regions = parts
            .iter()
            .enumerate()
            .map(|(i, part)| {
                let b = part.bounds;
                let area = RectPx {
                    x: b.0 as i32,
                    y: b.1 as i32,
                    w: (b.2 - b.0).max(1),
                    h: (b.3 - b.1).max(1),
                };
                Region {
                    id: i as u32 + 1,
                    kind: part.kind.name().into(),
                    x: area.x,
                    y: area.y,
                    w: area.w,
                    h: area.h,
                    text: None,
                    name: None,
                    skip: None,
                    build: Some(build_call(
                        doc,
                        part,
                        area,
                        folder.as_deref(),
                        u64::from(scan.2 - scan.0) * u64::from(scan.3 - scan.1),
                    )),
                }
            })
            .collect();
        note.rounds.clear();
        note.reviewing = None;
        note.saved = None;
        let img = overview(page, w, scan, &note.regions);
        let png_base64 = png_of(&img)?;
        let mut kinds = std::collections::BTreeMap::new();
        for r in &note.regions {
            *kinds.entry(r.kind.clone()).or_insert(0usize) += 1;
        }
        let out = RegionsOut {
            count: note.regions.len(),
            kinds,
            regions: note
                .regions
                .iter()
                .take(80)
                .map(|r| RegionOut {
                    id: r.id,
                    kind: r.kind.clone(),
                    area: RectPx {
                        x: r.x,
                        y: r.y,
                        w: r.w,
                        h: r.h,
                    },
                })
                .collect(),
            png_base64,
        };
        Ok((note, out))
    }
}

// ---- vector.regions_edit ---------------------------------------------------

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RegionEdit {
    /// The region; leave it out with `box` and `kind` to add one.
    pub id: Option<u32>,
    /// "background", "graphic", "frame", "grid", "rule", "illustration",
    /// "photo" or "text".
    pub kind: Option<String>,
    /// A line's words as read, every Vietnamese mark in.
    pub text: Option<String>,
    /// What it shows ("Chú ong").
    pub name: Option<String>,
    /// Leave it out, and why (never a line of words; a few percent of the
    /// picture at most).
    pub skip: Option<String>,
    /// Draw it after all (a skip taken back).
    #[serde(default)]
    pub unskip: bool,
    /// A new region's box, or a region's box set right.
    #[serde(rename = "box")]
    pub area: Option<RectPx>,
    /// Other regions taken into this one (its box grows round them; they
    /// are gone): the pieces of one thing cut apart.
    #[serde(default)]
    pub merge: Vec<u32>,
    /// This region cut into these boxes, each a region of its kind (or of
    /// `kind`): several things the cut took for one (a header's lettering
    /// and the photos beside it).
    #[serde(default)]
    pub split: Vec<RectPx>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RegionsEditParams {
    pub doc: Option<u32>,
    #[schemars(length(min = 1, max = 500))]
    pub edits: Vec<RegionEdit>,
}

impl Validate for RegionsEditParams {
    fn validate(&self) -> Result<(), CmdError> {
        for e in &self.edits {
            if let Some(k) = &e.kind
                && Kind::from_name(k).is_none()
            {
                return Err(CmdError::bad_param(
                    "kind",
                    "background, graphic, frame, grid, rule, illustration, photo or text",
                ));
            }
            if e.id.is_none() && (!e.merge.is_empty() || !e.split.is_empty()) {
                return Err(CmdError::bad_param(
                    "id",
                    "the region to merge into or split",
                ));
            }
            if e.split.len() == 1 || e.split.len() > 40 {
                return Err(CmdError::bad_param("split", "2 to 40 boxes"));
            }
            if e.id.is_none() && (e.area.is_none() || e.kind.is_none()) {
                return Err(CmdError::bad_param(
                    "box",
                    "a new region needs its box and kind",
                ));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RegionsEdited {
    pub changed: usize,
    pub added: Vec<u32>,
    pub count: usize,
}

static REGIONS_EDIT: CommandMeta = CommandMeta {
    id: "vector.regions_edit",
    label_vi: "Sửa vùng vẽ lại",
    label_en: "Edit Regions",
    doc: "Put the regions of vector.regions right: a kind (a photo of the customer's own \
          product is \"photo\", kept as it is; a flat icon read as an illustration is a \
          \"graphic\"), a line's words, what a region shows, a region left out on purpose \
          (`skip` with the reason: never a line of words, 3 % of the picture at most), a \
          region missed (`box` and `kind`), pieces of one thing joined (`merge`: other \
          regions taken in), several things cut apart (`split`: the boxes). Kept in the \
          sheet's notebook, not undone by edit.undo.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct RegionsEditCmd;

impl Command for RegionsEditCmd {
    type Params = RegionsEditParams;
    type Output = RegionsEdited;
    fn meta(&self) -> &'static CommandMeta {
        &REGIONS_EDIT
    }
    fn plan(
        &self,
        s: &mut Session<'_>,
        p: RegionsEditParams,
    ) -> Result<Plan<RegionsEdited>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        let (mut note, pic_area) = {
            let canvas = s.canvas(Some(doc))?;
            let at = super::vector_beside::layout(canvas).ok_or_else(not_sheet)?;
            (note_of(canvas)?, f64::from(at.w) * f64::from(at.h))
        };
        let folder = note.folder.clone();
        let (mut changed, mut added) = (0usize, Vec::new());
        for e in &p.edits {
            // Merge: the others' boxes into this one's, the others gone.
            if let Some(id) = e.id
                && !e.merge.is_empty()
            {
                let others: Vec<Region> = note
                    .regions
                    .iter()
                    .filter(|r| e.merge.contains(&r.id) && r.id != id)
                    .cloned()
                    .collect();
                if others.len() != e.merge.iter().filter(|m| **m != id).count() {
                    return Err(CmdError::new(
                        ErrorCode::NotFound,
                        "a region to merge is not there",
                    )
                    .vi("Không có vùng cần gộp"));
                }
                if let Some(r) = note.regions.iter_mut().find(|r| r.id == id) {
                    for o in &others {
                        let (x0, y0) = (r.x.min(o.x), r.y.min(o.y));
                        let x1 = (r.x + r.w as i32).max(o.x + o.w as i32);
                        let y1 = (r.y + r.h as i32).max(o.y + o.h as i32);
                        (r.x, r.y, r.w, r.h) = (x0, y0, (x1 - x0) as u32, (y1 - y0) as u32);
                    }
                    r.build = None;
                }
                note.regions
                    .retain(|r| !e.merge.contains(&r.id) || r.id == id);
            }
            // Split: this region becomes one per box.
            if let Some(id) = e.id
                && !e.split.is_empty()
            {
                let Some(at) = note.regions.iter().position(|r| r.id == id) else {
                    return Err(
                        CmdError::new(ErrorCode::NotFound, format!("no region {id}"))
                            .vi(format!("Không có vùng {id}")),
                    );
                };
                if note.regions[at].kind == "text" && e.kind.as_deref().is_some_and(|k| k != "text")
                {
                    return Err(super::vector_guard::refuse(
                        "text_kind",
                        "the pieces of a region of words stay text",
                        "Các phần tách ra từ vùng chữ vẫn phải là chữ",
                        json!({"region": id}),
                    ));
                }
                let old = note.regions.remove(at);
                let mut next_id = note.regions.iter().map(|r| r.id).max().unwrap_or(0).max(id);
                for b in &e.split {
                    next_id += 1;
                    let mut r = Region {
                        id: next_id,
                        kind: e.kind.clone().unwrap_or_else(|| old.kind.clone()),
                        x: b.x,
                        y: b.y,
                        w: b.w,
                        h: b.h,
                        text: None,
                        name: None,
                        skip: None,
                        build: None,
                    };
                    r.build = Some(build_for(doc, &r, folder.as_deref()));
                    note.regions.push(r);
                    added.push(next_id);
                }
                continue;
            }
            match e.id {
                Some(id) => {
                    let r = note
                        .regions
                        .iter_mut()
                        .find(|r| r.id == id)
                        .ok_or_else(|| {
                            CmdError::new(ErrorCode::NotFound, format!("no region {id}"))
                                .vi(format!("Không có vùng {id}"))
                        })?;
                    if let Some(k) = &e.kind
                        && *k != r.kind
                    {
                        // Words stay words: 47 lines of a table were made
                        // «graphic» to get past the rule that a line is
                        // typed again, then traced in pieces (11/11).
                        if r.kind == "text" {
                            return Err(super::vector_guard::refuse(
                                "text_kind",
                                "a region of words stays text: type it with vector.text_line \
                                 (decorative lettering: vector.lettering); a box cut wrong is \
                                 set right with `box`, `merge` or `split`",
                                "Vùng chữ phải giữ là chữ: gõ lại bằng vector.text_line (chữ \
                                 kiểu: vector.lettering); vùng cắt sai thì sửa bằng box / \
                                 merge / split",
                                json!({"region": id}),
                            ));
                        }
                        r.kind = k.clone();
                        r.build = None;
                    }
                    if let Some(b) = e.area {
                        r.x = b.x;
                        r.y = b.y;
                        r.w = b.w;
                        r.h = b.h;
                        r.build = None;
                    }
                    if e.text.is_some() {
                        r.text = e.text.clone();
                    }
                    if e.name.is_some() {
                        r.name = e.name.clone();
                    }
                    if e.unskip {
                        r.skip = None;
                    }
                    if let Some(why) = &e.skip {
                        if r.kind == "text" {
                            return Err(super::vector_guard::refuse(
                                "skip_text",
                                "a line of words is never left out: set it with vector.text_line",
                                "Không được bỏ qua dòng chữ: gõ lại bằng vector.text_line",
                                json!({}),
                            ));
                        }
                        r.skip = Some(why.clone());
                    }
                    if r.build.is_none() {
                        r.build = Some(build_for(doc, r, folder.as_deref()));
                    }
                    changed += 1;
                }
                None => {
                    let (Some(b), Some(k)) = (e.area, e.kind.clone()) else {
                        continue;
                    };
                    let id = note.regions.iter().map(|r| r.id).max().unwrap_or(0) + 1;
                    let mut r = Region {
                        id,
                        kind: k,
                        x: b.x,
                        y: b.y,
                        w: b.w,
                        h: b.h,
                        text: e.text.clone(),
                        name: e.name.clone(),
                        skip: None,
                        build: None,
                    };
                    r.build = Some(build_for(doc, &r, folder.as_deref()));
                    note.regions.push(r);
                    added.push(id);
                }
            }
        }
        // Left out: a few percent of the picture at most (plan §8.3).
        let skipped: f64 = note
            .regions
            .iter()
            .filter(|r| r.skip.is_some())
            .map(|r| f64::from(r.w) * f64::from(r.h))
            .sum();
        if skipped > 0.03 * pic_area {
            return Err(super::vector_guard::refuse(
                "skip_too_much",
                "the regions left out cover more than 3 % of the picture: draw them",
                "Phần bỏ qua quá 3 % ảnh: hãy vẽ chúng",
                json!({}),
            ));
        }
        let count = note.regions.len();
        vector_note::write(s.canvas_mut(Some(doc))?, &note);
        Ok(Plan::Done(RegionsEdited {
            changed,
            added,
            count,
        }))
    }
}

// ---- vector.score -----------------------------------------------------------

/// How much of a region's ink the drawing covers, give or take two pixels.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RegionScore {
    pub id: u32,
    pub kind: String,
    #[serde(rename = "box")]
    pub area: RectPx,
    /// 0..1.
    pub covered: f32,
    /// Share of the drawn pixels over the region in the picture's colour
    /// there, 0..1 (`None`: too little drawn to say).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub colour: Option<f32>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Scored {
    /// Share of the picture's ink the drawing covers, 0..1.
    pub coverage: f32,
    pub regions: usize,
    /// Regions covered well enough (or left out on purpose).
    pub done: usize,
    /// The regions short of it, worst first (20 at most).
    pub short: Vec<RegionScore>,
    /// Whether the drawing may be saved as done.
    pub ready: bool,
    /// Why not, when not.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
}

static SCORE: CommandMeta = CommandMeta {
    id: "vector.score",
    label_vi: "Chấm bản vẽ lại",
    label_en: "Score Redraw",
    doc: "On a redraw sheet with regions: how much of each region's ink the drawing covers \
          (give or take 2 px), the regions short of it, worst first, and whether the drawing \
          is ready to save as done (every region drawn or left out, 90 % of the ink covered, \
          a review round passed). Changes nothing.",
    effects: &[Effect::Query],
    featured: false,
};

pub struct ScoreCmd;

/// What a region needs covered to count as drawn.
fn needed(kind: &str) -> f32 {
    match kind {
        "text" | "frame" | "rule" | "grid" => 0.5,
        "background" => 0.8,
        _ => 0.6,
    }
}

/// The share of a region's drawn pixels that must be in the picture's
/// colour (words and lines are thin: a pixel off at their edges is a
/// mismatch, so less is asked of them).
fn colour_needed(kind: &str) -> f32 {
    match kind {
        "text" | "frame" | "rule" | "grid" => 0.4,
        "background" => 0.8,
        _ => 0.6,
    }
}

/// Whether the drawing's colour at `(x, y)` (`rgb`, three bytes a pixel)
/// is the picture's (`page`, four) there or a pixel away: about ΔE 25.
fn colour_near(page: &[u8], rgb: &[u8], w: usize, h: usize, x: usize, y: usize) -> bool {
    let Some(d) = rgb.get((y * w + x) * 3..(y * w + x) * 3 + 3) else {
        return true;
    };
    for ny in y.saturating_sub(1)..=(y + 1).min(h.saturating_sub(1)) {
        for nx in x.saturating_sub(1)..=(x + 1).min(w.saturating_sub(1)) {
            let i = (ny * w + nx) * 4;
            let Some(p) = page.get(i..i + 3) else {
                continue;
            };
            let dist: f32 = (0..3)
                .map(|k| (f32::from(p[k]) - f32::from(d[k])).powi(2))
                .sum();
            if dist <= 60.0 * 60.0 {
                return true;
            }
        }
    }
    false
}

/// The share of a region's own marks the drawing has in their colour.
const MARKS_NEEDED: f32 = 0.6;

/// A region's own marks — the picture's pixels in the box `(x0, y0, x1,
/// y1)` far from its main colour (the cell's teal, the page's white) — and
/// the share of them the drawing (`rgb`) has in the picture's colour, a
/// pixel either way. `None` when they are too few to say (a plain shape).
fn own_marks(
    page: &[u8],
    rgb: &[u8],
    w: usize,
    h: usize,
    (x0, y0, x1, y1): (usize, usize, usize, usize),
) -> Option<f32> {
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let at = |x: usize, y: usize| {
        let i = (y * w + x) * 4;
        page.get(i..i + 3).map(|p| [p[0], p[1], p[2]])
    };
    // The main colour: the commonest, in steps of 16, sampled (a large
    // region is not walked whole for it).
    let step = (((x1 - x0) * (y1 - y0)) / 40_000).max(1);
    let mut counts: std::collections::HashMap<[u8; 3], (u32, [u32; 3])> =
        std::collections::HashMap::new();
    let mut k = 0usize;
    for y in y0..y1 {
        for x in x0..x1 {
            k += 1;
            if !k.is_multiple_of(step) {
                continue;
            }
            let Some(p) = at(x, y) else { continue };
            let e = counts.entry([p[0] >> 4, p[1] >> 4, p[2] >> 4]).or_default();
            e.0 += 1;
            for c in 0..3 {
                e.1[c] += u32::from(p[c]);
            }
        }
    }
    let (n, sum) = counts.values().max_by_key(|(n, _)| *n)?;
    let main = sum.map(|s| s as f32 / *n as f32);
    let (mut marks, mut same) = (0u64, 0u64);
    for y in y0..y1 {
        for x in x0..x1 {
            let Some(p) = at(x, y) else { continue };
            let far = (0..3)
                .map(|c| (f32::from(p[c]) - main[c]).powi(2))
                .sum::<f32>()
                > 70.0 * 70.0;
            if far {
                marks += 1;
                if colour_near(page, rgb, w, h, x, y) {
                    same += 1;
                }
            }
        }
    }
    let area = ((x1 - x0) * (y1 - y0)) as u64;
    // A few stray pixels (an edge, noise) are not marks.
    (marks >= 24 && marks * 50 >= area).then(|| same as f32 / marks as f32)
}

/// The score of the redraw on `doc`.
pub fn score_of(s: &Session<'_>, doc: u32) -> Result<Scored, CmdError> {
    Ok(score_inputs(s, doc)?.score())
}

/// What a score is worked out from, copied off the sheet so the work can
/// run off the window's thread (a sheet of a hundred layers is seconds).
pub struct ScoreInputs {
    note: RedrawNote,
    at: super::vector_beside::Layout,
    w: u32,
    h: u32,
    page: Vec<u8>,
    /// The drawing's layers, each its pixels and where they lie over the
    /// picture.
    drawn: Vec<(Vec<u8>, u32, u32, i64, i64)>,
}

/// [`ScoreInputs`] of the sheet `doc`.
pub fn score_inputs(s: &Session<'_>, doc: u32) -> Result<ScoreInputs, CmdError> {
    let canvas = s.canvas(Some(doc))?;
    let note = note_of(canvas)?;
    let at = super::vector_beside::layout(canvas).ok_or_else(not_sheet)?;
    let idx = super::vector_trace::source_index(canvas, None)?;
    let page = super::vector_trace::page_pixels(canvas, idx);
    let drawn = super::vector_trace::tracing_layers(canvas, None)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| canvas.layer_stack.layers.get(i))
        .map(|l| {
            let back = super::vector_beside::drawing_shift(canvas, l.id) as i64;
            (
                l.flatten_tiles(),
                l.width,
                l.height,
                i64::from(l.offset.0) - back,
                i64::from(l.offset.1),
            )
        })
        .collect();
    Ok(ScoreInputs {
        note,
        at,
        w: canvas.width,
        h: canvas.height,
        page,
        drawn,
    })
}

impl ScoreInputs {
    /// The drawing laid over the picture: its coverage (alpha), and its
    /// colours on white.
    fn laid(&self) -> (Vec<u8>, Vec<u8>) {
        let (w, h) = (self.w as i64, self.h as i64);
        let mut cov = vec![0u8; (w * h) as usize];
        let mut rgb: Vec<f32> = vec![255.0; (w * h * 3) as usize];
        for (px, lw, lh, ox, oy) in &self.drawn {
            let (lw, lh) = (i64::from(*lw), i64::from(*lh));
            for y in 0..lh {
                let py = oy + y;
                if py < 0 || py >= h {
                    continue;
                }
                for x in 0..lw {
                    let qx = ox + x;
                    if qx < 0 || qx >= w {
                        continue;
                    }
                    let si = ((y * lw + x) * 4) as usize;
                    let Some(src) = px.get(si..si + 4) else {
                        continue;
                    };
                    if src[3] == 0 {
                        continue;
                    }
                    let d = (py * w + qx) as usize;
                    cov[d] = cov[d].max(src[3]);
                    let a = f32::from(src[3]) / 255.0;
                    for k in 0..3 {
                        rgb[d * 3 + k] = rgb[d * 3 + k] * (1.0 - a) + f32::from(src[k]) * a;
                    }
                }
            }
        }
        (
            cov,
            rgb.into_iter()
                .map(|v| v.round().clamp(0.0, 255.0) as u8)
                .collect(),
        )
    }

    /// The score.
    pub fn score(&self) -> Scored {
        let (cov, rgb) = self.laid();
        score_from(&self.note, &self.at, self.w, self.h, &self.page, &cov, &rgb)
    }
}

fn score_from(
    note: &RedrawNote,
    at: &super::vector_beside::Layout,
    cw: u32,
    ch: u32,
    page: &[u8],
    cov: &[u8],
    rgb: &[u8],
) -> Scored {
    let (w, h) = (cw as usize, ch as usize);
    let (x0, y0) = (at.x.max(0) as usize, at.y.max(0) as usize);
    let (x1, y1) = (
        ((at.x + at.w as i32).max(0) as usize).min(w),
        ((at.y + at.h as i32).max(0) as usize).min(h),
    );
    // The drawing's mask over the picture, two pixels wider.
    let (pw, ph) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
    let mut m = vec![false; pw * ph];
    for y in 0..ph {
        for x in 0..pw {
            m[y * pw + x] = cov[(y0 + y) * w + x0 + x] >= 64;
        }
    }
    for _ in 0..2 {
        let prev = m.clone();
        for y in 0..ph {
            for x in 0..pw {
                if prev[y * pw + x] {
                    continue;
                }
                let near = [(-1i64, 0i64), (1, 0), (0, -1), (0, 1)]
                    .iter()
                    .any(|(dx, dy)| {
                        let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                        nx >= 0
                            && ny >= 0
                            && (nx as usize) < pw
                            && (ny as usize) < ph
                            && prev[ny as usize * pw + nx as usize]
                    });
                m[y * pw + x] = near;
            }
        }
    }
    let paper =
        crate::core::trace::frames::paper(page, cw, (x0 as u32, y0 as u32, x1 as u32, y1 as u32));
    let inky = |x: usize, y: usize| {
        let i = (y * w + x) * 4;
        page.get(i..i + 3).is_some_and(|p| {
            (0..3)
                .map(|k| (f32::from(p[k]) - f32::from(paper[k])).powi(2))
                .sum::<f32>()
                > 40.0 * 40.0
        })
    };
    let (mut ink, mut hit) = (0u64, 0u64);
    for y in y0..y1 {
        for x in x0..x1 {
            if inky(x, y) {
                ink += 1;
                if m[(y - y0) * pw + x - x0] {
                    hit += 1;
                }
            }
        }
    }
    let coverage = if ink == 0 {
        1.0
    } else {
        hit as f32 / ink as f32
    };
    let mut scores: Vec<RegionScore> = Vec::new();
    let mut done = 0;
    for r in &note.regions {
        if r.skip.is_some() {
            done += 1;
            continue;
        }
        let (rx0, ry0) = ((r.x.max(0) as usize).max(x0), (r.y.max(0) as usize).max(y0));
        let rx1 = ((r.x + r.w as i32).max(0) as usize).min(x1);
        let ry1 = ((r.y + r.h as i32).max(0) as usize).min(y1);
        let (mut n, mut c) = (0u64, 0u64);
        // The colour drawn against the picture's (plan §8.5): a page-coloured
        // band drawn the wrong colour was 100 % «covered» (10/11).
        let (mut seen, mut same) = (0u64, 0u64);
        for y in ry0..ry1 {
            for x in rx0..rx1 {
                if r.kind == "background" || inky(x, y) {
                    n += 1;
                    if m[(y - y0) * pw + x - x0] {
                        c += 1;
                    }
                    if cov.get(y * w + x).is_some_and(|a| *a >= 128) {
                        seen += 1;
                        if colour_near(page, rgb, w, h, x, y) {
                            same += 1;
                        }
                    }
                }
            }
        }
        let covered = if n == 0 { 1.0 } else { c as f32 / n as f32 };
        let mut colour = (seen >= 16).then(|| same as f32 / seen as f32);
        // The region's own marks — what stands out of its main colour: the
        // symbol in an element's cell, the letters on a band — in the
        // picture's colour too. A cell drawn as its box alone, its symbol
        // gone, was «drawn» (11/11: a periodic table lost most symbols).
        let mut marks_ok = true;
        if r.kind != "background"
            && let Some(marks) = own_marks(page, rgb, w, h, (rx0, ry0, rx1, ry1))
            && marks < MARKS_NEEDED
        {
            marks_ok = false;
            colour = Some(colour.map_or(marks, |k| k.min(marks)));
        }
        if covered >= needed(&r.kind)
            && marks_ok
            && colour.is_none_or(|k| k >= colour_needed(&r.kind))
        {
            done += 1;
        } else {
            scores.push(RegionScore {
                id: r.id,
                kind: r.kind.clone(),
                area: RectPx {
                    x: r.x,
                    y: r.y,
                    w: r.w,
                    h: r.h,
                },
                covered: (covered * 100.0).round() / 100.0,
                colour: colour.map(|k| (k * 100.0).round() / 100.0),
            });
        }
    }
    scores.sort_by(|a, b| a.covered.total_cmp(&b.covered));
    let mut reasons = Vec::new();
    if !scores.is_empty() {
        reasons.push(format!(
            "{} vùng chưa vẽ đủ (đầu tiên: vùng {}) / {} regions not drawn",
            scores.len(),
            scores[0].id,
            scores.len()
        ));
    }
    if coverage < 0.9 {
        reasons.push(format!(
            "bản vẽ mới phủ {:.0} % mực của ảnh (cần 90 %) / the drawing covers {:.0} % of the ink",
            coverage * 100.0,
            coverage * 100.0
        ));
    }
    let reviewed = reviewed(note);
    if !reviewed {
        reasons.push("chưa có vòng soát đạt / no review round passed yet".into());
    }
    let total = note.regions.len();
    scores.truncate(20);
    Scored {
        coverage: (coverage * 1000.0).round() / 1000.0,
        regions: total,
        done,
        short: scores,
        ready: reasons.is_empty(),
        reasons,
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct DocParams {
    pub doc: Option<u32>,
}

impl Validate for DocParams {}

impl Command for ScoreCmd {
    type Params = DocParams;
    type Output = Scored;
    fn meta(&self) -> &'static CommandMeta {
        &SCORE
    }
    fn plan(&self, s: &mut Session<'_>, p: DocParams) -> Result<Plan<Scored>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        let inputs = score_inputs(s, doc)?;
        Ok(Plan::Job(iai_engine::Job {
            doc: Some(doc),
            label_vi: "Đang chấm bản vẽ lại".into(),
            work: Box::new(move |cx| {
                cx.progress(0.2, "Đang chấm bản vẽ lại…");
                let out = inputs.score();
                Ok(Box::new(move |_: &mut Session<'_>| {
                    iai_diag::note(
                        "redraw",
                        &format!(
                            "score cov {:.1} done {}/{} ready {}",
                            out.coverage * 100.0,
                            out.done,
                            out.regions,
                            out.ready
                        ),
                    );
                    Ok(out)
                }) as iai_engine::Apply<Scored>)
            }),
        }))
    }
}

// ---- vector.build_region -----------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BuildRegionParams {
    /// The redraw sheet; the document shown when omitted.
    pub doc: Option<u32>,
    /// One region (vector.regions' number).
    pub id: Option<u32>,
    /// Or several, built one after the other (shapes, frames, rules: the
    /// quick ones).
    #[serde(default)]
    pub ids: Vec<u32>,
    /// A line's words as read on the picture, every Vietnamese mark in
    /// (one region of words; vector.regions_edit keeps them for several).
    #[schemars(length(min = 1, max = 500))]
    pub text: Option<String>,
    /// A font for a line of words (vector.match_font's best); the line's
    /// own measure picks one when omitted.
    #[schemars(length(min = 1, max = 200))]
    pub font: Option<String>,
    /// The layer's name; the region's own (what it shows) when omitted.
    #[schemars(length(min = 1, max = 100))]
    pub name: Option<String>,
}

impl Validate for BuildRegionParams {
    fn validate(&self) -> Result<(), CmdError> {
        if self.id.is_none() && self.ids.is_empty() {
            return Err(CmdError::bad_param("id", "a region's number, or ids"));
        }
        if self.ids.len() > 60 {
            return Err(CmdError::bad_param("ids", "60 regions at most at a time"));
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RegionBuilt {
    pub region: u32,
    /// The command run for it.
    pub command: String,
    /// What it answered.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// Why it was not built (the words not read yet, a failed command).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// An illustration, or a large mixed region: the call to make first
    /// (the image assistant's sample; a look before splitting it), not run
    /// here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub needs: Option<Value>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RegionsBuilt {
    pub built: Vec<RegionBuilt>,
}

static BUILD_REGION: CommandMeta = CommandMeta {
    id: "vector.build_region",
    label_vi: "Dựng vùng của bản vẽ lại",
    label_en: "Build Region",
    doc: "On a redraw sheet: draw region `id` (or `ids`) of vector.regions with the call the \
          app worked out for it — a background's rectangle, a frame's or rule's measured \
          build, a shape fitted, a line of words set as real text (`text`: the words as read, \
          every Vietnamese mark; `font` optional). An illustration is not drawn here: its \
          answer `needs` the image assistant's sample call; a large mixed region needs a look \
          and vector.regions_edit first. Each region is its own undo step.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct BuildRegionCmd;

/// The call that draws region `r`, filled in from `p`; `Err` when it cannot
/// be built here (the words not read yet), `Ok(Err(needs))` when another
/// call comes first.
fn region_call(
    doc: u32,
    r: &Region,
    p: &BuildRegionParams,
    folder: Option<&str>,
) -> Result<Result<CommandCall, Value>, String> {
    let mut call = call_of(doc, r, folder);
    let command = call
        .get("command")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if command == "vector.art_sample" || command == "vector.look" {
        return Ok(Err(call));
    }
    let Some(args) = call.get_mut("args").and_then(Value::as_object_mut) else {
        return Err("no call for this region".into());
    };
    let named = p
        .name
        .clone()
        .or_else(|| r.name.clone())
        .unwrap_or_else(|| region_words(r));
    if args.get("name").is_some() {
        args.insert("name".into(), json!(named));
    }
    // A shape: drawn from its objects (its true shape when one fits).
    if command == "vector.fit" {
        let objects = args.get("objects").cloned().unwrap_or(json!([]));
        return Ok(Ok(CommandCall::new(
            "vector.draw",
            json!({"doc": doc, "objects": objects, "name": named}),
        )));
    }
    if command == "vector.text_line" {
        if let Some(t) = p.text.as_ref().or(r.text.as_ref()) {
            args.remove("runs");
            args.insert("text".into(), json!(t));
        }
        if let Some(f) = &p.font {
            args.insert("font".into(), json!(f));
        }
        let unread = args
            .get("text")
            .and_then(Value::as_str)
            .is_none_or(|t| t.starts_with('<'))
            && args
                .get("runs")
                .is_none_or(|r| r.to_string().contains("<the words"));
        if unread {
            return Err(
                "the words are not read yet: give `text` (or vector.regions_edit them)".into(),
            );
        }
    }
    let unfilled = args
        .values()
        .any(|v| v.as_str().is_some_and(|t| t.starts_with('<')));
    if unfilled {
        return Err(format!("the call has blanks to fill: {call}"));
    }
    let args = call.get("args").cloned().unwrap_or(json!({}));
    Ok(Ok(CommandCall::new(command, args)))
}

impl Command for BuildRegionCmd {
    type Params = BuildRegionParams;
    type Output = Value;
    fn meta(&self) -> &'static CommandMeta {
        &BUILD_REGION
    }
    fn plan(&self, s: &mut Session<'_>, p: BuildRegionParams) -> Result<Plan<Value>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        let note = note_of(s.canvas(Some(doc))?)?;
        let mut ids: Vec<u32> = p.id.into_iter().chain(p.ids.iter().copied()).collect();
        ids.dedup();
        let registry = s.registry_arc();
        let folder = note.folder.clone();
        let mut built = Vec::new();
        for id in ids {
            let Some(r) = note.regions.iter().find(|r| r.id == id) else {
                return Err(CmdError::bad_param(
                    "id",
                    &format!("a region of vector.regions (no {id})"),
                ));
            };
            let mut out = RegionBuilt {
                region: id,
                command: String::new(),
                result: None,
                error: None,
                needs: None,
            };
            if r.skip.is_some() {
                out.error = Some("left out (skip)".into());
                built.push(out);
                continue;
            }
            match region_call(doc, r, &p, folder.as_deref()) {
                Err(why) => out.error = Some(why),
                Ok(Err(needs)) => {
                    out.command = needs
                        .get("command")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    out.needs = Some(needs);
                }
                Ok(Ok(call)) => {
                    out.command = call.command.clone();
                    let ran = registry
                        .get(&call.command)
                        .ok_or_else(|| CmdError::bad_param("command", &call.command))
                        .and_then(|cmd| match cmd.plan_json(s, call.args.clone())? {
                            Plan::Done(v) => Ok(v),
                            // A long one runs here, the window waiting:
                            // few regions build that way (a photo kept).
                            Plan::Job(job) => {
                                let apply = iai_engine::jobs::run_job_here(BUILD_REGION.id, job)?;
                                apply(s)
                            }
                        });
                    match ran {
                        Ok(v) => out.result = Some(v),
                        Err(e) => out.error = Some(e.to_string()),
                    }
                }
            }
            built.push(out);
        }
        let out = serde_json::to_value(RegionsBuilt { built })
            .map_err(|e| CmdError::internal(e.to_string()))?;
        Ok(Plan::Done(out))
    }
}

// ---- vector.next ------------------------------------------------------------

static NEXT: CommandMeta = CommandMeta {
    id: "vector.next",
    label_vi: "Bước kế tiếp của bản vẽ lại",
    label_en: "Next Redraw Step",
    doc: "On a redraw sheet: what to do now, worked out from the sheet (not from the \
          conversation): the stage (cut, draw, review, fix, save, end), how many regions are \
          drawn and left, the calls to make now in order (fill in what only you can: the \
          words read on the picture, what an illustration shows) and the rules for them; at \
          the end, the report for the person. Every answer on the sheet carries a short \
          `next` too. Changes nothing.",
    effects: &[Effect::Query],
    featured: false,
};

pub struct NextCmd;

impl Command for NextCmd {
    type Params = DocParams;
    type Output = Next;
    fn meta(&self) -> &'static CommandMeta {
        &NEXT
    }
    fn plan(&self, s: &mut Session<'_>, p: DocParams) -> Result<Plan<Next>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        // The agent follows the app's lead from here (gate G11).
        if s.source() == iai_engine::Source::Agent
            && let Ok(canvas) = s.canvas_mut(Some(doc))
            && let Some(mut note) = vector_note::read(canvas)
            && !note.led
        {
            note.led = true;
            vector_note::write(canvas, &note);
        }
        let n = next_of(s, doc)?;
        iai_diag::note(
            "redraw",
            &format!("next {} done {}/{}", n.stage, n.done, n.regions),
        );
        Ok(Plan::Done(n))
    }
}

// ---- vector.review_pack / vector.review --------------------------------------

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewPack {
    pub round: u32,
    /// The regions shown, top to bottom (the original left, the drawing
    /// right), with how much of each the drawing covers.
    pub shown: Vec<RegionScore>,
    /// The whole drawing's coverage of the ink.
    pub coverage: f32,
    pub png_base64: String,
}

static REVIEW_PACK: CommandMeta = CommandMeta {
    id: "vector.review_pack",
    label_vi: "Gói ảnh soát bản vẽ",
    label_en: "Review Pack",
    doc: "Open a review round on a redraw sheet: the regions most likely wrong (least \
          covered first, then the illustrations and lines of words), each as the original \
          beside the drawing at full size, in one picture. Drawing waits until \
          vector.review gives the round's faults and verdict.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct ReviewPackCmd;

impl Command for ReviewPackCmd {
    type Params = DocParams;
    type Output = ReviewPack;
    fn meta(&self) -> &'static CommandMeta {
        &REVIEW_PACK
    }
    fn plan(&self, s: &mut Session<'_>, p: DocParams) -> Result<Plan<ReviewPack>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        let inputs = score_inputs(s, doc)?;
        Ok(Plan::Job(iai_engine::Job {
            doc: Some(doc),
            label_vi: "Đang gói ảnh soát".into(),
            work: Box::new(move |cx| {
                cx.progress(0.2, "Đang so bản vẽ với ảnh gốc…");
                let (cov, laid) = inputs.laid();
                let scored = score_from(
                    &inputs.note,
                    &inputs.at,
                    inputs.w,
                    inputs.h,
                    &inputs.page,
                    &cov,
                    &laid,
                );
                // The regions to show: the short ones, then words and
                // illustrations, largest first, eight at most.
                let mut pick: Vec<RegionScore> = scored.short.clone();
                let mut rest: Vec<&Region> = inputs
                    .note
                    .regions
                    .iter()
                    .filter(|r| r.skip.is_none() && !pick.iter().any(|p| p.id == r.id))
                    .filter(|r| {
                        matches!(
                            r.kind.as_str(),
                            "illustration" | "text" | "frame" | "graphic"
                        )
                    })
                    .collect();
                rest.sort_by_key(|r| std::cmp::Reverse(u64::from(r.w) * u64::from(r.h)));
                for r in rest {
                    pick.push(RegionScore {
                        id: r.id,
                        kind: r.kind.clone(),
                        area: RectPx {
                            x: r.x,
                            y: r.y,
                            w: r.w,
                            h: r.h,
                        },
                        covered: 1.0,
                        colour: None,
                    });
                }
                pick.truncate(8);
                let img = pack_image(&inputs.page, &laid, inputs.w, inputs.h, &pick);
                let png_base64 = png_of(&img)?;
                let coverage = scored.coverage;
                let short: Vec<u32> = scored.short.iter().map(|r| r.id).collect();
                Ok(Box::new(move |s: &mut Session<'_>| {
                    let mut note = note_of(s.canvas(Some(doc))?)?;
                    let round = note.rounds.len() as u32 + 1;
                    note.reviewing = Some(round);
                    note.measured_short = short;
                    vector_note::write(s.canvas_mut(Some(doc))?, &note);
                    iai_diag::note("redraw", &format!("review round {round} opened"));
                    Ok(ReviewPack {
                        round,
                        shown: pick,
                        coverage,
                        png_base64,
                    })
                }) as iai_engine::Apply<ReviewPack>)
            }),
        }))
    }
}

/// The regions `pick` as rows: the picture's part left, the drawing's
/// right, each part at full size (enlarged to 120 px high when smaller,
/// shrunk to fit 900 px wide), the rows stacked to 2048 px at most.
fn pack_image(page: &[u8], laid: &[u8], w: u32, h: u32, pick: &[RegionScore]) -> image::RgbaImage {
    let mut rows: Vec<(image::RgbaImage, image::RgbaImage)> = Vec::new();
    let mut total = 0u32;
    for r in pick {
        let pad = 8i32;
        let x0 = (r.area.x - pad).clamp(0, w as i32 - 1) as u32;
        let y0 = (r.area.y - pad).clamp(0, h as i32 - 1) as u32;
        let x1 = ((r.area.x + r.area.w as i32 + pad).max(0) as u32).min(w);
        let y1 = ((r.area.y + r.area.h as i32 + pad).max(0) as u32).min(h);
        let (cw, ch) = (x1.saturating_sub(x0).max(1), y1.saturating_sub(y0).max(1));
        let crop = |rgb: bool| {
            let mut im = image::RgbaImage::new(cw, ch);
            for (x, y, p) in im.enumerate_pixels_mut() {
                let i = (y0 + y) as usize * w as usize + (x0 + x) as usize;
                let c = if rgb {
                    laid.get(i * 3..i * 3 + 3).unwrap_or(&[255, 255, 255])
                } else {
                    page.get(i * 4..i * 4 + 3).unwrap_or(&[255, 255, 255])
                };
                *p = image::Rgba([c[0], c[1], c[2], 255]);
            }
            im
        };
        let k = (120.0 / ch as f32).max(1.0).min(900.0 / cw as f32).min(4.0);
        let (sw, sh) = (((cw as f32) * k) as u32, ((ch as f32) * k) as u32);
        let a = image::imageops::resize(
            &crop(false),
            sw.max(1),
            sh.max(1),
            image::imageops::FilterType::Triangle,
        );
        let b = image::imageops::resize(
            &crop(true),
            sw.max(1),
            sh.max(1),
            image::imageops::FilterType::Triangle,
        );
        if total + sh + 24 > 2048 && !rows.is_empty() {
            break;
        }
        total += sh + 24;
        rows.push((a, b));
    }
    let width = rows
        .iter()
        .map(|(a, _)| a.width() * 2 + 30)
        .max()
        .unwrap_or(200)
        .max(200);
    let mut out =
        image::RgbaImage::from_pixel(width, total.max(24), image::Rgba([235, 235, 235, 255]));
    let mut y = 0u32;
    for ((a, b), r) in rows.iter().zip(pick) {
        tag(&mut out, 4, y + 4, r.id, kind_colour(&r.kind));
        image::imageops::overlay(&mut out, a, 10, i64::from(y + 20));
        image::imageops::overlay(&mut out, b, i64::from(a.width() + 20), i64::from(y + 20));
        y += a.height() + 24;
    }
    out
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ReviewParams {
    pub doc: Option<u32>,
    /// The round vector.review_pack opened.
    pub round: Option<u32>,
    /// What is wrong, one by one: the region (or layer), what, and whether
    /// a customer would see it at once (`severe`).
    #[serde(default)]
    pub faults: Vec<Fault>,
    /// "ok" (a customer would accept it) or "fix".
    pub verdict: String,
}

impl Validate for ReviewParams {
    fn validate(&self) -> Result<(), CmdError> {
        if !matches!(self.verdict.as_str(), "ok" | "fix") {
            return Err(CmdError::bad_param("verdict", "\"ok\" or \"fix\""));
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Reviewed {
    pub round: u32,
    pub ok: bool,
    pub faults: usize,
    /// Regions the app measured short that the review did not name: added
    /// as severe faults (draw them again before the next round).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub measured: Vec<u32>,
}

static REVIEW: CommandMeta = CommandMeta {
    id: "vector.review",
    label_vi: "Ghi kết quả soát",
    label_en: "Record Review",
    doc: "Close a review round on a redraw sheet: the faults found (region or layer, what is \
          wrong in Vietnamese, severe or not) and the verdict, \"ok\" or \"fix\". A round with \
          a severe fault is never ok. Drawing may go on after it.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct ReviewCmd;

impl Command for ReviewCmd {
    type Params = ReviewParams;
    type Output = Reviewed;
    fn meta(&self) -> &'static CommandMeta {
        &REVIEW
    }
    fn plan(&self, s: &mut Session<'_>, p: ReviewParams) -> Result<Plan<Reviewed>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        let mut note = note_of(s.canvas(Some(doc))?)?;
        let n = note.reviewing.or(p.round).ok_or_else(|| {
            CmdError::new(
                ErrorCode::NotEnabled,
                "no review round is open: vector.review_pack first",
            )
            .vi("Chưa mở vòng soát: gọi vector.review_pack trước")
        })?;
        // What the app measured short goes in as faults of its own: a
        // reviewer's «ok» does not wave off a region whose drawing is not
        // the picture (11/11).
        let mut faults = p.faults.clone();
        let measured: Vec<u32> = note
            .measured_short
            .iter()
            .copied()
            .filter(|id| !faults.iter().any(|f| f.region == Some(*id)))
            .collect();
        for id in &measured {
            faults.push(Fault {
                region: Some(*id),
                layer: None,
                what: "iAi đo: phần vẽ chưa khớp ảnh gốc (thiếu nét / sai màu)".into(),
                severe: true,
            });
        }
        let ok = p.verdict == "ok" && !faults.iter().any(|f| f.severe);
        note.rounds.push(Round {
            n,
            faults: faults.clone(),
            ok,
        });
        note.reviewing = None;
        note.measured_short.clear();
        vector_note::write(s.canvas_mut(Some(doc))?, &note);
        iai_diag::note(
            "redraw",
            &format!(
                "review round {n}: {} faults (severe {}, measured {}) {}",
                faults.len(),
                faults.iter().filter(|f| f.severe).count(),
                measured.len(),
                if ok { "ok" } else { "fix" }
            ),
        );
        Ok(Plan::Done(Reviewed {
            round: n,
            ok,
            faults: faults.len(),
            measured,
        }))
    }
}

// ---- task.ready (G6) --------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ReadyParams {
    /// The documents the task worked on: only redraw sheets among them are
    /// checked (an old redraw tab, or one changed by hand after it was
    /// saved, does not hold up another task, 10/11 audit). All open
    /// sheets when left out.
    #[serde(default)]
    pub docs: Option<Vec<u32>>,
}

impl Validate for ReadyParams {}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Ready {
    pub ready: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
    /// What to tell the person, when there is a redraw.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report: Option<String>,
}

static READY: CommandMeta = CommandMeta {
    id: "task.ready",
    label_vi: "Việc đã xong chưa",
    label_en: "Task Ready",
    doc: "Whether the work open may be called done: a redraw sheet only once its regions are \
          drawn, a review round passed and the files saved since. Asked before an agent \
          ends a task as done. Changes nothing.",
    effects: &[Effect::Query],
    featured: false,
};

pub struct ReadyCmd;

/// Whether the redraw on `doc` is ready, and why not.
pub fn ready_of(s: &Session<'_>, doc: u32) -> Result<(bool, Vec<String>), CmdError> {
    let canvas = s.canvas(Some(doc))?;
    let note = note_of(canvas)?;
    if note.regions.is_empty() {
        return Ok((true, Vec::new()));
    }
    let scored = score_of(s, doc)?;
    let mut reasons = scored.reasons;
    let now = fingerprint(canvas);
    match &note.saved {
        Some(sv) if sv.drawing == now => {}
        Some(_) => {
            reasons.push("bản vẽ đã đổi sau lần lưu cuối: lưu lại / changed since saved".into())
        }
        None => reasons.push("chưa lưu file / not saved yet".into()),
    }
    Ok((reasons.is_empty(), reasons))
}

impl Command for ReadyCmd {
    type Params = ReadyParams;
    type Output = Ready;
    fn meta(&self) -> &'static CommandMeta {
        &READY
    }
    fn plan(&self, s: &mut Session<'_>, p: ReadyParams) -> Result<Plan<Ready>, CmdError> {
        let sheets: Vec<u32> = s
            .workspace()
            .documents()
            .iter()
            .filter(|d| p.docs.as_ref().is_none_or(|docs| docs.contains(&d.id.0)))
            .filter(|d| {
                super::vector_beside::layout(&d.canvas).is_some()
                    && vector_note::read(&d.canvas).is_some_and(|n| !n.regions.is_empty())
            })
            .map(|d| d.id.0)
            .collect();
        // Copied off each sheet here, scored on a worker (a sheet of a
        // hundred layers is seconds; the window stays live).
        let mut todo = Vec::new();
        for doc in sheets {
            let canvas = s.canvas(Some(doc))?;
            let note = note_of(canvas)?;
            let now = fingerprint(canvas);
            let done = next_of(s, doc).ok().map(|n| n.done);
            todo.push((note, now, done, score_inputs(s, doc)?));
        }
        Ok(Plan::Job(iai_engine::Job {
            doc: None,
            label_vi: "Đang kiểm bản vẽ lại đã xong chưa".into(),
            work: Box::new(move |cx| {
                cx.progress(0.2, "Đang kiểm bản vẽ lại…");
                let mut out = Ready {
                    ready: true,
                    reasons: Vec::new(),
                    report: None,
                };
                for (note, now, done, inputs) in todo {
                    let mut reasons = inputs.score().reasons;
                    match &note.saved {
                        Some(sv) if sv.drawing == now => {}
                        Some(_) => reasons.push(
                            "bản vẽ đã đổi sau lần lưu cuối: lưu lại / changed since saved".into(),
                        ),
                        None => reasons.push("chưa lưu file / not saved yet".into()),
                    }
                    let ok = reasons.is_empty();
                    out.ready &= ok;
                    out.reasons.extend(reasons);
                    if let Some(done) = done {
                        out.report = Some(report(&note, done, ok));
                    }
                }
                Ok(Box::new(move |_: &mut Session<'_>| Ok(out)) as iai_engine::Apply<Ready>)
            }),
        }))
    }
}

/// The calls that count as drawing (what waits during a review).
pub fn draws(command: &str) -> bool {
    let reads = [
        "vector.look",
        "vector.check",
        "vector.check_text",
        "vector.objects",
        "vector.fit",
        "vector.frames",
        "vector.text_lines",
        "vector.repeats",
        "vector.score",
        "vector.next",
        "vector.review",
        "vector.review_pack",
        "vector.match_font",
    ];
    if reads.contains(&command) {
        return false;
    }
    ["vector.", "text.", "layer.", "edit.", "select.", "image."]
        .iter()
        .any(|p| command.starts_with(p))
}

/// Mark the save of `paths` in the notebook of `doc`.
pub fn mark_saved(s: &mut Session<'_>, doc: u32, path: &str, ready: bool) {
    let Ok(canvas) = s.canvas(Some(doc)) else {
        return;
    };
    let Some(mut note) = vector_note::read(canvas) else {
        return;
    };
    let now = fingerprint(canvas);
    let mut paths = match &note.saved {
        Some(sv) if sv.drawing == now => sv.paths.clone(),
        _ => Vec::new(),
    };
    if !paths.iter().any(|p| p == path) {
        paths.push(path.to_string());
    }
    let ready = ready
        && note
            .saved
            .as_ref()
            .is_none_or(|sv| sv.drawing != now || sv.ready);
    note.saved = Some(Saved {
        paths,
        drawing: now,
        ready,
    });
    if let Ok(c) = s.canvas_mut(Some(doc)) {
        vector_note::write(c, &note);
    }
}

#[cfg(test)]
mod tests;
