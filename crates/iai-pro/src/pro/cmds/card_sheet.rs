//! "Xếp căn cước" as a command (`print.card_sheet`): ID cards customers
//! photographed at a slant, each laid flat at its real size with its front
//! and back side by side, and phone screenshots of the electronic ID turned
//! sideways, four rows to an A4 page. A Vietnamese ID card is known by its
//! print, which finds it whatever it lies on and turns it the right way up.

use std::path::Path;
use std::sync::OnceLock;

use iai_engine::{
    Apply, CmdError, Command, CommandMeta, Effect, ErrorCode, Job, Plan, Session, Validate,
};
use iai_imaging::card_find::{
    CardPrint, ID_CARD_ASPECT, find_by_print, find_card, snap_corners, upright,
};
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use iai_doc::cut_source::CutSource;

use crate::core::canvas::Canvas;
use crate::core::layer::Layer;

/// Pixels per inch of the pages.
const DPI: f32 = 300.0;
/// A4, in millimetres.
const A4_MM: (f32, f32) = (210.0, 297.0);
/// An ID card, in millimetres.
pub(super) const CARD_MM: (f32, f32) = (85.6, 53.98);
/// Kept clear at the sides of a page, in millimetres.
const SIDE_MM: f32 = 10.0;
/// Below this, a card found is worth a look.
pub(super) const UNSURE: f32 = 0.3;
/// The most pages one document holds: the cards of every page stay in
/// memory (some 20 MB a page), the flat picture only of the page shown.
pub(super) const MAX_PAGES: usize = 250;
/// What a card worth a look is called on the page, after its name.
pub(super) const DOUBTFUL: &str = " (cần xem)";

pub(super) fn px(mm: f32) -> u32 {
    (mm / 25.4 * DPI).round() as u32
}

/// A kind of ID card known by its print: a blank card of the kind, the
/// median of many laid flat (what differs from card to card washes out),
/// and the fields that are the holder's own, in millimetres from its
/// top-left, smoothed flat in it and left out of the matching.
struct Kind {
    name: &'static str,
    png: &'static [u8],
    own: &'static [[f32; 4]],
}

const KINDS: [Kind; 4] = [
    Kind {
        name: "front-2021",
        png: include_bytes!("card_sheet/prints/front21.png"),
        own: &[
            [1.5, 18.0, 24.5, 48.0],
            [67.0, 2.0, 82.0, 15.5],
            [33.0, 21.5, 67.0, 27.0],
            [23.5, 28.5, 72.0, 34.0],
            [47.0, 33.0, 67.0, 37.5],
            [39.0, 36.0, 48.0, 40.5],
            [23.5, 42.0, 82.0, 47.0],
            [55.0, 45.5, 85.6, 50.5],
            [23.5, 49.0, 85.6, 54.0],
            [12.0, 46.5, 25.0, 51.0],
        ],
    },
    Kind {
        name: "back-2021",
        png: include_bytes!("card_sheet/prints/back21.png"),
        own: &[
            [1.5, 2.5, 52.0, 8.5],
            [38.0, 7.0, 52.0, 11.0],
            [46.0, 1.0, 85.6, 26.0],
            [19.0, 30.5, 50.0, 35.5],
            [16.0, 35.5, 84.0, 41.0],
            [2.5, 40.5, 84.0, 50.5],
        ],
    },
    Kind {
        name: "front-2024",
        png: include_bytes!("card_sheet/prints/front24.png"),
        own: &[
            [0.5, 18.0, 24.0, 52.0],
            [22.5, 24.0, 62.0, 29.5],
            [22.5, 31.5, 70.0, 37.0],
            [22.5, 40.5, 47.0, 44.5],
            [62.0, 40.5, 78.0, 44.5],
        ],
    },
    Kind {
        name: "back-2024",
        png: include_bytes!("card_sheet/prints/back24.png"),
        own: &[
            [24.0, 0.0, 62.0, 3.5],
            [0.5, 3.0, 62.0, 7.0],
            [0.5, 11.0, 62.0, 15.5],
            [29.0, 18.0, 62.0, 22.0],
            [29.0, 23.5, 62.0, 28.0],
            [61.0, 0.5, 85.0, 22.0],
            [16.0, 35.5, 84.0, 41.0],
            [2.5, 40.5, 84.0, 50.5],
        ],
    },
];

/// The kinds' prints, made once, and the name of each.
pub(super) struct Known {
    pub(super) prints: Vec<CardPrint>,
    pub(super) names: Vec<&'static str>,
}

/// The kinds' prints, made on first use. Never first called from rayon's
/// pool (see `CardSheet::plan`).
pub(super) fn known() -> &'static Known {
    static KNOWN: OnceLock<Known> = OnceLock::new();
    KNOWN.get_or_init(|| {
        let (mut prints, mut names) = (Vec::new(), Vec::new());
        for kind in &KINDS {
            let Ok(picture) = image::load_from_memory(kind.png) else {
                continue;
            };
            let picture = picture.to_luma8();
            let (w, h) = picture.dimensions();
            let per_mm = w as f32 / CARD_MM.0;
            let own: Vec<[f32; 4]> = kind.own.iter().map(|r| r.map(|v| v * per_mm)).collect();
            if let Some(print) = CardPrint::new(picture.into_raw(), w, h, &own) {
                prints.push(print);
                names.push(kind.name);
            }
        }
        Known { prints, names }
    })
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CardSheetParams {
    /// What goes on the pages, row by row: a card (its front, its back or
    /// both) or a phone screenshot.
    #[schemars(length(min = 1, max = 1000))]
    pub items: Vec<CardItem>,
    /// Prints of each item, unless the item says otherwise.
    #[serde(default = "one")]
    #[schemars(range(min = 1, max = 20))]
    pub copies: u32,
    /// Rows on a page.
    #[serde(default = "four")]
    #[schemars(range(min = 1, max = 5))]
    pub per_page: u32,
    /// Space between a card's front and back, in millimetres.
    #[serde(default = "ten")]
    #[schemars(range(min = 0.0, max = 30.0))]
    pub gap_mm: f32,
}

fn one() -> u32 {
    1
}

fn four() -> u32 {
    4
}

fn ten() -> f32 {
    10.0
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CardItem {
    pub front: Option<Side>,
    pub back: Option<Side>,
    /// A phone screenshot (the electronic ID), in a row of its own as tall
    /// as a card, turned to lie down when it stands up.
    pub screen: Option<Side>,
    #[schemars(range(min = 1, max = 20))]
    pub copies: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Side {
    /// A photo: the card is found in it and laid flat (as
    /// `image.perspective_crop` does); a screenshot is used whole.
    #[schemars(length(min = 1, max = 4096))]
    pub path: Option<String>,
    /// Or a document, used as it shows (a card already laid flat).
    pub doc: Option<u32>,
    /// The card's four corners `[x, y]` in the photo, any order, when it is
    /// not found by itself; they are fitted to its edges.
    #[schemars(length(min = 4, max = 4))]
    pub corners: Option<Vec<[f32; 2]>>,
    /// Turn it clockwise after laying it flat: 0, 90, 180 or 270. Not
    /// needed for a Vietnamese ID card whose print is recognised (`kind` in
    /// the result): that comes out upright by itself and this is left alone.
    #[serde(default)]
    pub turn: u32,
}

impl Validate for CardSheetParams {
    fn validate(&self) -> Result<(), CmdError> {
        for (i, item) in self.items.iter().enumerate() {
            let card = item.front.is_some() || item.back.is_some();
            if card == item.screen.is_some() {
                return Err(CmdError::bad_param(
                    &format!("items[{i}]"),
                    "a card (front, back) or a screen, not both",
                ));
            }
            for side in [&item.front, &item.back, &item.screen]
                .into_iter()
                .flatten()
            {
                if side.path.is_some() == side.doc.is_some() {
                    return Err(CmdError::bad_param(
                        &format!("items[{i}]"),
                        "each side a `path` or a `doc`",
                    ));
                }
                if side.turn % 90 != 0 || side.turn >= 360 {
                    return Err(CmdError::bad_param(
                        &format!("items[{i}].turn"),
                        "0, 90, 180 or 270",
                    ));
                }
                if side.corners.as_ref().is_some_and(|c| c.len() != 4) {
                    return Err(CmdError::bad_param(
                        &format!("items[{i}].corners"),
                        "four [x, y] corners",
                    ));
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CardFound {
    pub path: String,
    /// Top-left, top-right, bottom-right, bottom-left, in the photo.
    pub corners: Vec<[f32; 2]>,
    /// How much what was found looks like a card, 0 to 1; none when the
    /// corners were given.
    pub found: Option<f32>,
    /// The kind of Vietnamese ID card its print showed (`front-2021`,
    /// `back-2021`, `front-2024`, `back-2024`), laid flat upright; none when
    /// not recognised (then laid flat as found, turned by `turn`).
    pub kind: Option<String>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CardSheetMade {
    /// The new document, a page per sheet of A4.
    pub doc: u32,
    pub pages: usize,
    pub rows: usize,
    pub cards: Vec<CardFound>,
    /// Photos whose card is worth a look (`doc.preview`, then `corners`).
    pub unsure: Vec<String>,
}

static CARD_SHEET: CommandMeta = CommandMeta {
    id: "print.card_sheet",
    label_vi: "Xếp căn cước lên A4",
    label_en: "ID Card Sheet",
    doc: "Lay ID cards out on A4 for printing, at their real size (85.6 × 53.98 mm), a row per \
          card with its front and back side by side, four rows a page: each card is found in \
          its photo and laid flat, however slanted; a Vietnamese ID card (2021 or 2024 kind, \
          either side) is known by its print, whatever it lies on, and comes out upright \
          without `turn`. A phone screenshot (the electronic ID) \
          takes a row of its own, turned to lie down. Opens ONE new document however many \
          pages, a page per sheet and a layer per print, each card remembering the photo it \
          was cut from (the user fixes any card from its right-click menu), cards worth a look \
          marked; then stop: the user looks it over and prints it. Do not `export.pdf` unless \
          asked. Prints nothing.",
    effects: &[Effect::Edit, Effect::ReadFiles],
    featured: true,
};

pub struct CardSheet;

/// Where a side's pixels come from.
pub(super) enum From {
    File(String),
    Pixels(image::RgbaImage),
}

pub(super) struct Wanted {
    pub(super) from: From,
    pub(super) corners: Option<[(f32, f32); 4]>,
    pub(super) turn: u32,
    pub(super) screen: bool,
}

/// A side ready to lay on a page, what was found making it, and the photo
/// and corners it was cut with.
pub(super) struct Ready {
    pub(super) image: image::RgbaImage,
    pub(super) found: Option<CardFound>,
    pub(super) cut: Option<CutSource>,
}

/// A row of a page.
pub(super) struct Row {
    pub(super) item: usize,
    pub(super) copy: u32,
    pub(super) front: Option<usize>,
    pub(super) back: Option<usize>,
    pub(super) screen: Option<usize>,
    /// Whose card it is, after its name on the page (the name its back reads).
    pub(super) label: Option<String>,
}

fn not_found(names: &[String]) -> CmdError {
    CmdError::new(
        ErrorCode::NotFound,
        format!(
            "no card found in {}: give its `corners` (read off `doc.preview` of the photo)",
            names.join(", ")
        ),
    )
    .vi(format!("Không tìm thấy thẻ trong ảnh {}", names.join(", ")))
}

pub(super) fn read(path: &str) -> Result<Canvas, CmdError> {
    crate::formats::FormatRegistry::new()
        .import(Path::new(path))
        .map_err(|e| {
            CmdError::new(ErrorCode::NotFound, format!("{path}: {e}"))
                .vi(format!("Không đọc được ảnh {path}"))
        })
}

pub(super) fn file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

pub(super) fn turned(image: image::RgbaImage, turn: u32) -> image::RgbaImage {
    match turn {
        90 => image::imageops::rotate90(&image),
        180 => image::imageops::rotate180(&image),
        270 => image::imageops::rotate270(&image),
        _ => image,
    }
}

/// The card in the photo `path` (read into `canvas`) laid flat at its size.
fn lay_flat(
    canvas: Canvas,
    path: String,
    corners: Option<[(f32, f32); 4]>,
    turn: u32,
) -> Result<Ready, (String, CmdError)> {
    let name = file_name(&path);
    let (w, h) = (canvas.width, canvas.height);
    let rgba = canvas.flatten_for_export();
    let known = known();
    let (corners, score, kind) = match corners {
        Some(rough) => {
            let snapped = snap_corners(&rgba, w, h, rough);
            match upright(&rgba, w, h, snapped, &known.prints) {
                Some(card) => (card.corners, None, Some(card.print)),
                None => (snapped, None, None),
            }
        }
        None => match find_by_print(&rgba, w, h, &known.prints) {
            Some(card) => (card.corners, Some(card.score), Some(card.print)),
            // Its print not seen clearly enough: found by its edges, and put
            // the right way up when the print agrees with them.
            None => match find_card(&rgba, w, h, ID_CARD_ASPECT) {
                Some(card) => match upright(&rgba, w, h, card.corners, &known.prints) {
                    Some(up) => (up.corners, Some(card.score), Some(up.print)),
                    None => (card.corners, Some(card.score), None),
                },
                None => return Err((name.clone(), not_found(&[name]))),
            },
        },
    };
    cut_card(canvas, path, corners, score, kind, turn)
}

/// The card at `corners` of the photo `path` (read into `canvas`) laid flat
/// at its size; `print` is the kind its print showed, `score` how card-like
/// what was found looked (none when the corners were given).
fn cut_card(
    mut canvas: Canvas,
    path: String,
    corners: [(f32, f32); 4],
    score: Option<f32>,
    kind: Option<usize>,
    turn: u32,
) -> Result<Ready, (String, CmdError)> {
    let (card_w, card_h) = (px(CARD_MM.0), px(CARD_MM.1));
    let name = file_name(&path);
    let known = known();
    if !canvas.crop_perspective(corners, card_w, card_h, true) {
        return Err((name.clone(), not_found(&[name])));
    }
    let image = image::RgbaImage::from_raw(card_w, card_h, canvas.flatten_for_export())
        .ok_or_else(|| (name, CmdError::internal("empty card")))?;
    let kind = kind.and_then(|k| known.names.get(k)).map(|n| n.to_string());
    // A card read the right way up is not turned again.
    let turn = if kind.is_some() { 0 } else { turn };
    let cut = CutSource {
        path: path.clone(),
        corners,
        turn,
        kind: kind.clone().unwrap_or_default(),
        // Its print not recognised (which way up is a guess) or its edges
        // not clear.
        doubtful: kind.is_none() || score.is_some_and(|s| s < UNSURE),
    };
    Ok(Ready {
        image: turned(image, turn),
        found: Some(CardFound {
            path,
            corners: corners.iter().map(|&(x, y)| [x, y]).collect(),
            found: score,
            kind,
        }),
        cut: Some(cut),
    })
}

/// Covered this much of a photo, no other card is looked for in it.
const NO_ROOM: f32 = 0.55;

/// Another card in the photo `path` beside those at `covered` (their
/// corners, in its pixels), laid flat: two cards shot side by side came out
/// as one, the other left out (02/11). Looked for by its print alone with
/// those covered over (edges alone would find the cover); none when the
/// photo has no room left for one, or none is seen.
pub(super) fn another_by_print(path: &str, covered: &[[(f32, f32); 4]]) -> Option<Ready> {
    let canvas = read(path).ok()?;
    let (w, h) = (canvas.width, canvas.height);
    let area: f32 = covered.iter().map(quad_area).sum();
    if area > NO_ROOM * (w as f32 * h as f32) {
        return None;
    }
    let mut rgba = canvas.flatten_for_export();
    for quad in covered {
        cover(&mut rgba, w, h, quad);
    }
    let card = find_by_print(&rgba, w, h, &known().prints)?;
    cut_card(
        canvas,
        path.to_string(),
        card.corners,
        Some(card.score),
        Some(card.print),
        0,
    )
    .ok()
}

/// The area of a quadrilateral (shoelace).
fn quad_area(q: &[(f32, f32); 4]) -> f32 {
    let twice: f32 = (0..4)
        .map(|i| {
            let (a, b) = (q[i], q[(i + 1) % 4]);
            a.0 * b.1 - b.0 * a.1
        })
        .sum();
    twice.abs() / 2.0
}

/// Paint the quadrilateral `q` (a little grown, for the card's rim and its
/// sleeve) flat grey in `rgba`.
fn cover(rgba: &mut [u8], w: u32, h: u32, q: &[(f32, f32); 4]) {
    let (cx, cy) = (
        q.iter().map(|p| p.0).sum::<f32>() / 4.0,
        q.iter().map(|p| p.1).sum::<f32>() / 4.0,
    );
    let grown = q.map(|(x, y)| (cx + (x - cx) * 1.06, cy + (y - cy) * 1.06));
    let side = |a: (f32, f32), b: (f32, f32), x: f32, y: f32| {
        (b.0 - a.0) * (y - a.1) - (b.1 - a.1) * (x - a.0)
    };
    let x0 = grown.iter().map(|p| p.0).fold(f32::MAX, f32::min).max(0.0) as u32;
    let y0 = grown.iter().map(|p| p.1).fold(f32::MAX, f32::min).max(0.0) as u32;
    let x1 = (grown.iter().map(|p| p.0).fold(f32::MIN, f32::max).ceil() as u32).min(w);
    let y1 = (grown.iter().map(|p| p.1).fold(f32::MIN, f32::max).ceil() as u32).min(h);
    for y in y0..y1 {
        for x in x0..x1 {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let sides = (0..4).map(|i| side(grown[i], grown[(i + 1) % 4], px, py));
            let (mut pos, mut neg) = (false, false);
            for s in sides {
                pos |= s > 0.0;
                neg |= s < 0.0;
            }
            if !(pos && neg) {
                let i = (y as usize * w as usize + x as usize) * 4;
                rgba[i..i + 4].copy_from_slice(&[128, 128, 128, 255]);
            }
        }
    }
}

/// A card laid flat at its size, or a screenshot as it is.
pub(super) fn make(wanted: Wanted) -> Result<Ready, (String, CmdError)> {
    let (card_w, card_h) = (px(CARD_MM.0), px(CARD_MM.1));
    let source = match wanted.from {
        From::Pixels(image) => image,
        From::File(path) => {
            let canvas = read(&path).map_err(|e| (file_name(&path), e))?;
            if !wanted.screen {
                return lay_flat(canvas, path, wanted.corners, wanted.turn);
            }
            let (w, h) = (canvas.width, canvas.height);
            image::RgbaImage::from_raw(w, h, canvas.flatten_for_export())
                .ok_or_else(|| (file_name(&path), CmdError::internal("empty photo")))?
        }
    };
    let image = if wanted.screen {
        // Lying down, unless told how to turn it.
        let turn = match (wanted.turn, source.height() > source.width()) {
            (0, true) => 90,
            (turn, _) => turn,
        };
        turned(source, turn)
    } else {
        // A document: fitted into a card's size.
        let fit =
            (card_w as f32 / source.width() as f32).min(card_h as f32 / source.height() as f32);
        let (w, h) = (
            ((source.width() as f32 * fit).round() as u32).max(1),
            ((source.height() as f32 * fit).round() as u32).max(1),
        );
        turned(
            image::imageops::resize(&source, w, h, image::imageops::FilterType::Lanczos3),
            wanted.turn,
        )
    };
    Ok(Ready {
        image,
        found: None,
        cut: None,
    })
}

/// A screenshot made as tall as a card, or narrower to fit the page.
fn screen_size(image: &image::RgbaImage) -> (u32, u32) {
    let (card_h, room) = (px(CARD_MM.1), px(A4_MM.0 - 2.0 * SIDE_MM));
    let s = (card_h as f32 / image.height() as f32).min(room as f32 / image.width() as f32);
    (
        ((image.width() as f32 * s).round() as u32).max(1),
        ((image.height() as f32 * s).round() as u32).max(1),
    )
}

/// The pages: rows of `per_page`, evenly spaced down a white A4. Their
/// flat pictures are not made: only the page shown needs one.
pub(super) fn pages(rows: &[Row], ready: &[Ready], per_page: u32, gap_mm: f32) -> Vec<Canvas> {
    let (page_w, page_h) = (px(A4_MM.0), px(A4_MM.1));
    let (card_w, card_h) = (px(CARD_MM.0), px(CARD_MM.1));
    let gap = px(gap_mm);
    let per_page = per_page.max(1) as usize;
    let space = page_h.saturating_sub(per_page as u32 * card_h) / (per_page as u32 + 1);
    rows.chunks(per_page)
        .map(|on_page| {
            let mut canvas = Canvas::new_unflattened(page_w, page_h);
            canvas.metadata.resolution_ppi = DPI;
            let stack = &mut canvas.layer_stack;
            if let Some(background) = stack.layers.first_mut() {
                background.is_background = true;
            }
            let mut next = 1u32;
            let mut place = |image: &image::RgbaImage,
                             name: String,
                             cut: Option<&CutSource>,
                             x: u32,
                             y: u32| {
                let doubtful = cut.is_some_and(|c| c.doubtful);
                let name = if doubtful {
                    format!("{name}{DOUBTFUL}")
                } else {
                    name
                };
                let mut layer = Layer::from_rgba(
                    next,
                    &name,
                    image.as_raw().clone(),
                    image.width(),
                    image.height(),
                );
                layer.offset = (x as i32, y as i32);
                layer.cut = cut.cloned().map(std::sync::Arc::new);
                stack.layers.push(layer);
                next += 1;
            };
            for (i, row) in on_page.iter().enumerate() {
                let top = space + i as u32 * (card_h + space);
                let n = row.item + 1;
                let copy = match (row.copy, &row.label) {
                    (1, None) => String::new(),
                    (1, Some(who)) => format!(" — {who}"),
                    (c, None) => format!(" ({c})"),
                    (c, Some(who)) => format!(" ({c}) — {who}"),
                };
                if let Some(s) = row.screen.and_then(|s| ready.get(s)) {
                    let (w, h) = screen_size(&s.image);
                    let image = image::imageops::resize(
                        &s.image,
                        w,
                        h,
                        image::imageops::FilterType::Lanczos3,
                    );
                    place(
                        &image,
                        format!("Màn hình {n}{copy}"),
                        None,
                        page_w.saturating_sub(w) / 2,
                        top + (card_h - h.min(card_h)) / 2,
                    );
                    continue;
                }
                let sides: Vec<(&Ready, &str)> = [(row.front, "trước"), (row.back, "sau")]
                    .into_iter()
                    .filter_map(|(i, name)| i.and_then(|i| ready.get(i)).map(|r| (r, name)))
                    .collect();
                let width =
                    sides.len() as u32 * card_w + (sides.len().saturating_sub(1)) as u32 * gap;
                let mut x = page_w.saturating_sub(width) / 2;
                for (side, name) in sides {
                    let (w, h) = (side.image.width(), side.image.height());
                    place(
                        &side.image,
                        format!("Thẻ {n} {name}{copy}"),
                        side.cut.as_ref(),
                        x + card_w.saturating_sub(w) / 2,
                        top + card_h.saturating_sub(h) / 2,
                    );
                    x += card_w + gap;
                }
            }
            let top = stack.layers.len() - 1;
            if let Some(layer) = stack.layers.get_mut(top) {
                layer.selected = true;
            }
            stack.active_idx = top;
            stack.set_next_id(next);
            canvas.pixels_stale = true;
            canvas
        })
        .collect()
}

impl Command for CardSheet {
    type Params = CardSheetParams;
    type Output = CardSheetMade;

    fn meta(&self) -> &'static CommandMeta {
        &CARD_SHEET
    }

    fn plan(
        &self,
        s: &mut Session<'_>,
        p: CardSheetParams,
    ) -> Result<Plan<CardSheetMade>, CmdError> {
        // The prints are made here, on the caller's thread: made first from
        // a pool thread, that thread could take up, while it waits on its own
        // parallel work, another card wanting them, and wait on itself.
        known();
        let mut wanted: Vec<Wanted> = Vec::new();
        let mut rows: Vec<Row> = Vec::new();
        for (item, card) in p.items.iter().enumerate() {
            let mut take = |side: &Option<Side>, screen: bool| -> Result<Option<usize>, CmdError> {
                let Some(side) = side else { return Ok(None) };
                let from = match (&side.path, side.doc) {
                    (Some(path), _) => From::File(path.clone()),
                    (None, Some(doc)) => {
                        let c = s.canvas(Some(doc))?;
                        let image =
                            image::RgbaImage::from_raw(c.width, c.height, c.flatten_for_export())
                                .ok_or_else(|| CmdError::internal("empty document"))?;
                        From::Pixels(image)
                    }
                    (None, None) => return Err(CmdError::bad_param("items", "a path or a doc")),
                };
                let corners = side
                    .corners
                    .as_ref()
                    .map(|c| [0, 1, 2, 3].map(|i| c.get(i).map_or((0.0, 0.0), |p| (p[0], p[1]))));
                wanted.push(Wanted {
                    from,
                    corners,
                    turn: side.turn,
                    screen,
                });
                Ok(Some(wanted.len() - 1))
            };
            let (front, back, screen) = (
                take(&card.front, false)?,
                take(&card.back, false)?,
                take(&card.screen, true)?,
            );
            for copy in 1..=card.copies.unwrap_or(p.copies).clamp(1, 20) {
                rows.push(Row {
                    item,
                    copy,
                    front,
                    back,
                    screen,
                    label: None,
                });
            }
        }
        let (per_page, gap_mm) = (p.per_page.clamp(1, 5), p.gap_mm.clamp(0.0, 30.0));
        let pages_wanted = rows.len().div_ceil(per_page as usize);
        if pages_wanted > MAX_PAGES {
            return Err(CmdError::new(
                ErrorCode::TooLarge,
                format!("{pages_wanted} pages asked; at most {MAX_PAGES} in one document"),
            )
            .vi(format!(
                "Cần {pages_wanted} trang A4 — nhiều quá, mỗi tài liệu tối đa {MAX_PAGES} trang"
            )));
        }
        Ok(Plan::Job(Job {
            doc: None,
            label_vi: "Đang xếp căn cước".into(),
            work: Box::new(move |cx| {
                cx.progress(0.1, "Đang tìm thẻ trong ảnh…");
                let made: Vec<Result<Ready, (String, CmdError)>> =
                    wanted.into_par_iter().map(make).collect();
                cx.check_cancelled()?;
                let mut ready = Vec::with_capacity(made.len());
                let mut missing = Vec::new();
                for m in made {
                    match m {
                        Ok(r) => ready.push(r),
                        Err((name, e)) if e.code == ErrorCode::NotFound => {
                            missing.push(name);
                            ready.push(Ready {
                                image: image::RgbaImage::new(1, 1),
                                found: None,
                                cut: None,
                            });
                        }
                        Err((_, e)) => return Err(e),
                    }
                }
                if !missing.is_empty() {
                    return Err(not_found(&missing));
                }
                cx.progress(0.7, "Đang xếp trang…");
                let sheets = pages(&rows, &ready, per_page, gap_mm);
                let cards: Vec<CardFound> = ready.iter().filter_map(|r| r.found.clone()).collect();
                let unsure = ready
                    .iter()
                    .filter_map(|r| r.cut.as_ref())
                    .filter(|c| c.doubtful)
                    .map(|c| file_name(&c.path))
                    .collect();
                let row_count = rows.len();
                Ok(
                    Box::new(move |s: &mut Session<'_>| open(s, sheets, row_count, cards, unsure))
                        as Apply<CardSheetMade>,
                )
            }),
        }))
    }
}

/// The pages, as one new document shown.
pub(super) fn open(
    s: &mut Session<'_>,
    sheets: Vec<Canvas>,
    rows: usize,
    cards: Vec<CardFound>,
    unsure: Vec<String>,
) -> Result<CardSheetMade, CmdError> {
    let count = sheets.len();
    let mut pages = sheets.into_iter();
    let mut first = pages
        .next()
        .ok_or_else(|| CmdError::internal("no page was made"))?;
    first.ensure_pixels();
    let id = s.new_document_id();
    let mut doc = crate::core::document::Document::from_canvas(id, first, None);
    if count > 1 {
        doc.pages = std::iter::once(None).chain(pages.map(Some)).collect();
        doc.active_artboard = 0;
    }
    doc.title = format!("Căn cước — {count} trang A4");
    s.add_document(doc);
    s.show(id.0)?;
    let look = match unsure.len() {
        0 => String::new(),
        n => format!(" — {n} thẻ cần xem (tên lớp có chữ «cần xem»)"),
    };
    s.notice(
        format!("Đã xếp {rows} hàng căn cước lên {count} trang A4{look}"),
        "ID cards laid out",
    );
    Ok(CardSheetMade {
        doc: id.0,
        pages: count,
        rows,
        cards,
        unsure,
    })
}

#[cfg(test)]
mod tests;
