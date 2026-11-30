//! `vector.text_line`: a line of words on the picture set as real text where
//! it is, the way it looks. The agent reads the words (with every
//! Vietnamese mark) and gives the line's box; the app measures the ink
//! there and fits the text to it: its size, how wide it runs, its place, its
//! colour and how heavy its strokes are. On the second try (09/11) Gemini
//! judged sizes by eye off a small preview and set the words 2.3 times too
//! small, and a line of three colours as three guessed layers.
//!
//! The size is fitted on the letters' bodies (the middle height of the
//! letters, marks and dots left out) and the line set on the picture's
//! baseline: fitted on the whole ink, from the top of a mark to the foot of
//! a g, the same type came out 33 to 41 px from line to line (09/11, third
//! try), the fonts placing Vietnamese marks at heights of their own; and
//! the dashes of a frame just under a title were taken for ink.

use iai_canvas::canvas::text_layer::rasterize_into_layer;
use iai_doc::model::text::{GlyphStyle, TextData, TextFontFamily};
use iai_engine::cmds::common::{RectPx, parse_color};
use iai_engine::{CmdError, Command, CommandMeta, Effect, ErrorCode, Plan, Session, Validate};
use iai_geom::geometry::Rect;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::vector_draw::{Picture, change, cut, hex, put_in, target_group};
use crate::core::trace::objects::Objects;

/// A piece of the line in a colour of its own.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Run {
    #[schemars(length(min = 1, max = 2000))]
    pub text: String,
    /// "#RRGGBB"; read off the picture where the piece is when omitted.
    pub color: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TextLineParams {
    /// The redraw sheet (or any picture); the document shown when omitted.
    pub doc: Option<u32>,
    /// The line's box on the picture (vector.text_lines' bounds will do):
    /// the ink in and just around it is measured.
    #[serde(rename = "box")]
    pub area: RectPx,
    /// The words as they read on the picture, every Vietnamese mark in.
    #[schemars(length(min = 1, max = 2000))]
    pub text: Option<String>,
    /// Or the line in pieces of different colours ("Bài 1: Điền ", "tr / ch",
    /// " vào chỗ chấm"): their words joined make the line.
    pub runs: Option<Vec<Run>>,
    /// A font installed here ("Arial", "Quicksand", "Times New Roman");
    /// "auto": the installed font most like the picture's letters (a
    /// second or two; give the font it answers to the other lines of the
    /// same look); Arial when omitted.
    #[schemars(length(min = 1, max = 200))]
    pub font: Option<String>,
    /// Bold; measured off the strokes when omitted.
    pub bold: Option<bool>,
    #[serde(default)]
    pub italic: bool,
    /// The colour of the whole line; read off the picture when omitted.
    pub color: Option<String>,
    /// The layer's name; «Chữ · <the first words>» when omitted.
    #[schemars(length(min = 1, max = 200))]
    pub name: Option<String>,
    /// The group (inside the drawing) the layer goes in.
    #[schemars(length(min = 1, max = 200))]
    pub group: Option<String>,
}

impl Validate for TextLineParams {
    fn validate(&self) -> Result<(), CmdError> {
        if self.area.w < 2 || self.area.h < 3 {
            return Err(CmdError::bad_param("box", "the line's box"));
        }
        let words = self.words();
        if words.trim().is_empty() || words.contains('\n') {
            return Err(CmdError::bad_param(
                "text",
                "the words of one line (or runs)",
            ));
        }
        if self.text.is_some() && self.runs.is_some() {
            return Err(CmdError::bad_param("runs", "text or runs, not both"));
        }
        for c in self
            .runs
            .iter()
            .flatten()
            .filter_map(|r| r.color.as_ref())
            .chain(self.color.as_ref())
        {
            parse_color("color", c)?;
        }
        Ok(())
    }
}

impl TextLineParams {
    fn words(&self) -> String {
        match &self.runs {
            Some(runs) => runs.iter().map(|r| r.text.as_str()).collect(),
            None => self.text.clone().unwrap_or_default(),
        }
    }
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TextLineSet {
    pub layer: u32,
    /// The ink measured on the picture.
    pub ink: RectPx,
    /// Where the text's own ink came to lie, on the picture.
    pub placed: RectPx,
    /// The farthest the two are apart, pixels: at the ends of the line and
    /// on its baseline.
    pub off_px: f32,
    pub size_px: f32,
    /// How much it was widened (1: as the font draws it).
    pub stretch_x: f32,
    pub tracking_px: f32,
    pub bold: bool,
    /// The font set.
    pub font: String,
    /// The colour(s) set, in order of the runs.
    pub colors: Vec<String>,
    /// Said when the words had to be squeezed or spread far to fill the
    /// ink: a word read wrong or left out, or a box taking in more.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warn: Option<String>,
}

static TEXT_LINE: CommandMeta = CommandMeta {
    id: "vector.text_line",
    label_vi: "Gõ lại dòng chữ đúng chỗ",
    label_en: "Set Text Line",
    doc: "Set one line of words of the picture as real, editable text, fitted by measure: give \
          the line's box on the picture (as vector.text_lines answers it) and the words you \
          read there, with every Vietnamese mark (`text`), or the line in pieces of their own \
          colours (`runs`: [{\"text\", \"color\"?}]: one layer, each piece its colour). iAi \
          measures the ink there and sets the size, width, place, colour (read off the \
          picture when not given) and boldness (from the strokes) so the text covers the \
          same ink. Choose `font` by the letters' look (round, with feet, condensed…). \
          Use it instead of text.add for every line on a redraw. One undo step.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct TextLineCmd;

/// The boxes of the shapes `td` draws with its anchor at `origin`
/// (`(x0, y0, x1, y1)`): its letters, marks and dots, a letter's holes
/// left out (the inside of an o).
fn glyph_boxes(td: &TextData, origin: (i32, i32)) -> Vec<(f32, f32, f32, f32)> {
    use iai_doc::vector::path::{FillRule, PathData};
    let delta = iai_text::text::rasterize_placed(td).map_or((0, 0), |(_, d)| d);
    let offset = (origin.0 + delta.0, origin.1 + delta.1);
    let mut boxes: Vec<(f32, f32, f32, f32)> = iai_text::text::text_to_curves(td, offset)
        .iter()
        .flat_map(|g| g.path.contours.clone())
        .filter_map(|c| {
            iai_doc::vector::flatten::tight_bounds(&PathData::new(vec![c], FillRule::NonZero), 0.5)
        })
        .map(|r| (r.x, r.y, r.x + r.w, r.y + r.h))
        .collect();
    let inside = |a: &(f32, f32, f32, f32), b: &(f32, f32, f32, f32)| {
        a != b && a.0 >= b.0 && a.1 >= b.1 && a.2 <= b.2 && a.3 <= b.3
    };
    let all = boxes.clone();
    boxes.retain(|a| !all.iter().any(|b| inside(a, b)));
    boxes
}

/// The boxes of the picture's letters among the objects `ids`, as blobs
/// of their pixels that hang together (eight ways) whatever colour piece
/// they are: a red letter in a JPG is a red core and pink rims, many
/// objects (09/11: «Họ tên» measured as 18 pieces). Where a rim of mixed
/// colour ties a mark to its letter (dark on yellow), [`letters`] reads
/// better.
fn blobs(objs: &Objects, ids: &[u32]) -> Vec<(f32, f32, f32, f32)> {
    let Some((x0, y0, x1, y1)) = objs.bounds(ids) else {
        return Vec::new();
    };
    {
        let (w, h) = ((x1 - x0) as usize, (y1 - y0) as usize);
        let set: std::collections::HashSet<u32> = ids.iter().copied().collect();
        let mut ink = vec![false; w * h];
        for y in 0..h {
            for x in 0..w {
                let i = (y0 as usize + y) * objs.w as usize + x0 as usize + x;
                ink[y * w + x] = objs.of.get(i).is_some_and(|o| set.contains(o));
            }
        }
        let mut seen = vec![false; w * h];
        let mut out = Vec::new();
        for start in 0..w * h {
            if !ink[start] || seen[start] {
                continue;
            }
            let (mut b, mut stack) = ((usize::MAX, usize::MAX, 0, 0), vec![start]);
            seen[start] = true;
            while let Some(i) = stack.pop() {
                let (x, y) = (i % w, i / w);
                b = (b.0.min(x), b.1.min(y), b.2.max(x + 1), b.3.max(y + 1));
                for (dx, dy) in [
                    (-1i64, -1i64),
                    (0, -1),
                    (1, -1),
                    (-1, 0),
                    (1, 0),
                    (-1, 1),
                    (0, 1),
                    (1, 1),
                ] {
                    let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                    if nx < 0 || ny < 0 || nx as usize >= w || ny as usize >= h {
                        continue;
                    }
                    let j = ny as usize * w + nx as usize;
                    if ink[j] && !seen[j] {
                        seen[j] = true;
                        stack.push(j);
                    }
                }
            }
            out.push((
                (x0 as usize + b.0) as f32,
                (y0 as usize + b.1) as f32,
                (x0 as usize + b.2) as f32,
                (y0 as usize + b.3) as f32,
            ));
        }
        out
    }
}

/// The boxes of the picture's letters among the objects `ids`: the pieces
/// lying over one another joined (a letter's core and rim); a mark over its
/// letter and the next letter stay apart, as in the font.
fn letters(objs: &Objects, ids: &[u32]) -> Vec<(f32, f32, f32, f32)> {
    let mut root: Vec<usize> = (0..ids.len()).collect();
    fn find(root: &mut [usize], i: usize) -> usize {
        let mut i = i;
        while root[i] != i {
            root[i] = root[root[i]];
            i = root[i];
        }
        i
    }
    for (a, id) in ids.iter().enumerate() {
        let Some(o) = objs.get(*id) else { continue };
        for t in &o.touches {
            // One letter's pieces lie over one another, both ways; letters
            // side by side joined by a rim of mixed colour (dark on
            // yellow) do not, nor a mark over its letter (the font draws
            // it apart).
            let over = |p: &crate::core::trace::objects::Object| {
                let half = |a0: u32, a1: u32, b0: u32, b1: u32| {
                    let common = a1.min(b1).saturating_sub(a0.max(b0));
                    common * 2 >= (a1 - a0).min(b1 - b0)
                };
                half(o.bounds.0, o.bounds.2, p.bounds.0, p.bounds.2)
                    && half(o.bounds.1, o.bounds.3, p.bounds.1, p.bounds.3)
            };
            if let Some(b) = ids.iter().position(|x| x == t)
                && objs.get(*t).is_some_and(over)
            {
                let (ra, rb) = (find(&mut root, a), find(&mut root, b));
                root[ra] = rb;
            }
        }
    }
    let mut boxes: std::collections::HashMap<usize, (f32, f32, f32, f32)> =
        std::collections::HashMap::new();
    for (a, id) in ids.iter().enumerate() {
        let Some(o) = objs.get(*id) else { continue };
        let b = o.bounds;
        let b = (b.0 as f32, b.1 as f32, b.2 as f32, b.3 as f32);
        let r = find(&mut root, a);
        boxes
            .entry(r)
            .and_modify(|u| *u = (u.0.min(b.0), u.1.min(b.1), u.2.max(b.2), u.3.max(b.3)))
            .or_insert(b);
    }
    boxes.into_values().collect()
}

/// The letters' bodies of the shapes `boxes`: the heights, low to high,
/// and the middle foot (the baseline) of those at least a third as tall as
/// the tallest (marks, dots and commas left out).
fn body(boxes: &[(f32, f32, f32, f32)]) -> Option<(Vec<f32>, f32)> {
    let tallest = boxes.iter().map(|b| b.3 - b.1).fold(0.0f32, f32::max);
    let mut hs: Vec<f32> = Vec::new();
    let mut feet: Vec<f32> = Vec::new();
    for b in boxes.iter().filter(|b| b.3 - b.1 >= 0.35 * tallest) {
        hs.push(b.3 - b.1);
        feet.push(b.3);
    }
    if hs.is_empty() || tallest <= 0.0 {
        return None;
    }
    hs.sort_by(f32::total_cmp);
    feet.sort_by(f32::total_cmp);
    Some((hs, feet[feet.len() / 2]))
}

/// How much bigger the letters `a` are than `b` (heights low to high, the
/// same words): the middle of the ratios at five heights from a fifth to
/// four fifths up. One middle height alone is the small letters' or the
/// tall ones' by a letter more or less (a letter the picture split in two
/// turned it, 09/11).
fn scale(a: &[f32], b: &[f32]) -> Option<f32> {
    if a.is_empty() || b.is_empty() {
        return None;
    }
    let at = |v: &[f32], q: f32| v[((v.len() - 1) as f32 * q).round() as usize];
    let mut ks: Vec<f32> = [0.2f32, 0.35, 0.5, 0.65, 0.8]
        .iter()
        .filter_map(|q| {
            let d = at(b, *q);
            (d > 0.5).then(|| at(a, *q) / d)
        })
        .collect();
    ks.sort_by(f32::total_cmp);
    ks.get(ks.len() / 2).copied()
}

/// Fonts never matched: symbols, icons, emoji.
const NOT_LETTERS: [&str; 12] = [
    "symbol",
    "wingdings",
    "webdings",
    "marlett",
    "mdl2",
    "emoji",
    "holo",
    "fluent",
    "icons",
    "mt extra",
    "bookshelf",
    "dings",
];

/// The installed fonts most like the picture's letters `ink` for `words`
/// (plan 08/11, M3.2): each font drawing every letter of them is sized on
/// the letters' bodies, widened to the ink's width, laid on the ink and
/// scored by how much of the two cover each other, less for the widening
/// it needed. Best first, `top` of them.
fn match_fonts(
    objs: &Objects,
    ink: &Ink,
    words: &str,
    bold: bool,
    top: usize,
) -> Vec<(String, f32)> {
    use iai_text::text::SystemFonts;
    use rayon::prelude::*;
    let (ix0, iy0, ix1, iy1) = ink.rect;
    let (tw, th) = ((ix1 - ix0) as f32, (iy1 - iy0) as f32);
    // The picture's ink, a few pixels round.
    let pad = 4u32;
    let (rx0, ry0) = (ix0.saturating_sub(pad), iy0.saturating_sub(pad));
    let (rw, rh) = (ix1 + pad - rx0, iy1 + pad - ry0);
    let set: std::collections::HashSet<u32> = ink.ids.iter().copied().collect();
    let mut pic = vec![false; (rw * rh) as usize];
    for y in 0..rh {
        for x in 0..rw {
            let i = (ry0 + y) as usize * objs.w as usize + (rx0 + x) as usize;
            pic[(y * rw + x) as usize] = objs.of.get(i).is_some_and(|o| set.contains(o));
        }
    }
    let picture_body = body(&blobs(objs, &ink.ids));
    let families: Vec<TextFontFamily> = TextFontFamily::all()
        .iter()
        .filter(|f| {
            let n = f.name().to_ascii_lowercase();
            !NOT_LETTERS.iter().any(|x| n.contains(x))
        })
        .filter(|f| iai_text::text::covers(f, words))
        .cloned()
        .collect();
    let mut scored: Vec<(String, f32)> = families
        .par_iter()
        .filter_map(|family| {
            let mut td = TextData {
                content: words.to_string(),
                font_px: (th / 0.9).max(4.0),
                font_family: family.clone(),
                bold,
                ..TextData::default()
            };
            fit_size(&mut td, &picture_body, th);
            let r = ink_of(&td, (0, 0))?;
            if r.w < 0.5 {
                return None;
            }
            let k = tw / r.w;
            td.stretch_x = k.clamp(0.85, 1.15);
            let at = ink_of(&td, (0, 0))?;
            let foot = body(&glyph_boxes(&td, (0, 0))).map(|(_, f)| f);
            let dy = match (&picture_body, foot) {
                (Some((_, pf)), Some(f)) => pf - f,
                _ => iy0 as f32 + (th - at.h) / 2.0 - at.y,
            };
            let origin = (
                (ix0 as f32 + (tw - at.w) / 2.0 - at.x).round() as i32,
                dy.round() as i32,
            );
            let (raster, delta) = iai_text::text::rasterize_placed(&td)?;
            let (ox, oy) = (origin.0 + delta.0, origin.1 + delta.1);
            let (mut both, mut either) = (0u32, 0u32);
            for y in 0..rh as i32 {
                for x in 0..rw as i32 {
                    let (cx, cy) = (rx0 as i32 + x, ry0 as i32 + y);
                    let (lx, ly) = (cx - ox, cy - oy);
                    let ours = lx >= 0
                        && ly >= 0
                        && (lx as u32) < raster.width
                        && (ly as u32) < raster.height
                        && raster
                            .rgba
                            .get(((ly as u32 * raster.width + lx as u32) * 4 + 3) as usize)
                            .is_some_and(|a| *a >= 128);
                    let theirs = pic[(y as u32 * rw + x as u32) as usize];
                    if ours && theirs {
                        both += 1;
                    }
                    if ours || theirs {
                        either += 1;
                    }
                }
            }
            let iou = both as f32 / either.max(1) as f32;
            let score = iou * (-(k.ln().abs()) * 1.5).exp();
            Some((family.name().to_string(), (score * 1000.0).round() / 1000.0))
        })
        .collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1));
    scored.dedup_by(|a, b| a.0 == b.0);
    scored.truncate(top);
    scored
}

/// `td` sized so its letters' bodies are as tall as `picture_body` (or its
/// whole ink as tall as `th`, when there is no body to tell).
fn fit_size(td: &mut TextData, picture_body: &Option<(Vec<f32>, f32)>, th: f32) {
    for _ in 0..3 {
        let ours = body(&glyph_boxes(td, (0, 0)));
        let k = match (picture_body, &ours) {
            (Some((ph, _)), Some((oh, _))) if scale(ph, oh).is_some() => {
                scale(ph, oh).unwrap_or(1.0)
            }
            _ => {
                let Some(r) = ink_of(td, (0, 0)) else { break };
                if r.h < 0.5 {
                    break;
                }
                th / r.h
            }
        };
        let size = (td.font_px * k).clamp(2.0, 4000.0);
        for g in &mut td.glyph_styles {
            g.font_px = size;
        }
        td.font_px = size;
        if (k - 1.0).abs() < 0.01 {
            break;
        }
    }
}

/// Where the ink of `td` lies with its upright anchor at `origin`.
fn ink_of(td: &TextData, origin: (i32, i32)) -> Option<Rect> {
    let delta = iai_text::text::rasterize_placed(td).map_or((0, 0), |(_, d)| d);
    let offset = (origin.0 + delta.0, origin.1 + delta.1);
    iai_text::text::text_to_curves(td, offset)
        .iter()
        .filter_map(|g| iai_doc::vector::flatten::tight_bounds(&g.path, 0.5))
        .reduce(|a, b| a.union(b))
}

/// The ink of the line in `area`: every piece lying wholly in the box let
/// out for the marks over and under the letters, and the colour of most of
/// it.
struct Ink {
    rect: (u32, u32, u32, u32),
    ids: Vec<u32>,
    /// The letters' strokes over their height (bold is thicker).
    stroke: f32,
}

fn measure(objs: &Objects, a: RectPx) -> Option<Ink> {
    let h = a.h as f32;
    let x0 = (a.x as f32 - 0.2 * h).max(0.0) as u32;
    let y0 = (a.y as f32 - 0.45 * h).max(0.0) as u32;
    let x1 = (a.x as f32 + a.w as f32 + 0.2 * h) as u32;
    let y1 = (a.y as f32 + h * 1.3) as u32;
    let ids: Vec<u32> = objs
        .objects
        .iter()
        .filter(|o| {
            let (ow, oh) = (o.bounds.2 - o.bounds.0, o.bounds.3 - o.bounds.1);
            // A frame's dash or a rule under the words is not their ink
            // (a hyphen goes too: it does not change the size).
            let rule = ow >= 3 * oh && (oh as f32) <= 0.25 * h;
            o.area >= 3
                && !rule
                && o.bounds.0 >= x0
                && o.bounds.1 >= y0
                && o.bounds.2 <= x1
                && o.bounds.3 <= y1
        })
        .map(|o| o.id)
        .collect();
    // The ground the words stand on when it is a shape of its own (a
    // yellow label): the object outside the box the letters touch most.
    // The insides of their o, a, e are pieces of it, not ink (09/11).
    let mut touched: Vec<(u32, u32)> = Vec::new();
    for o in ids.iter().filter_map(|i| objs.get(*i)) {
        for t in o.touches.iter().filter(|t| !ids.contains(t)) {
            match touched.iter_mut().find(|e| e.0 == *t) {
                Some(e) => e.1 += 1,
                None => touched.push((*t, 1)),
            }
        }
    }
    let ground = touched
        .iter()
        .max_by_key(|e| e.1)
        .filter(|e| e.1 >= 3)
        .and_then(|e| objs.get(e.0))
        .map(|o| o.rgb);
    let near = |a: [u8; 3], b: [u8; 3]| {
        (0..3)
            .map(|k| (f32::from(a[k]) - f32::from(b[k])).powi(2))
            .sum::<f32>()
            .sqrt()
            <= 60.0
    };
    let ids: Vec<u32> = match ground {
        Some(g) => ids
            .into_iter()
            .filter(|i| objs.get(*i).is_some_and(|o| !near(o.rgb, g)))
            .collect(),
        None => ids,
    };
    let rect = objs.bounds(&ids)?;
    let tall = ids
        .iter()
        .filter_map(|i| objs.get(*i))
        .map(|o| (o.bounds.3 - o.bounds.1) as f32)
        .fold(0.0f32, f32::max);
    let mut strokes: Vec<f32> = ids
        .iter()
        .filter_map(|i| objs.get(*i))
        .filter(|o| (o.bounds.3 - o.bounds.1) as f32 >= 0.6 * tall)
        .map(|o| o.width / (o.bounds.3 - o.bounds.1).max(1) as f32)
        .collect();
    strokes.sort_by(f32::total_cmp);
    let stroke = strokes.get(strokes.len() / 2).copied().unwrap_or(0.1);
    Some(Ink { rect, ids, stroke })
}

/// The colour of most of the ink of `ids` whose middle is across
/// `x0..x1`.
fn colour_of(objs: &Objects, ids: &[u32], x0: f32, x1: f32) -> Option<[u8; 3]> {
    let mut by: Vec<([u8; 3], u32)> = Vec::new();
    for o in ids.iter().filter_map(|i| objs.get(*i)) {
        let cx = (o.bounds.0 + o.bounds.2) as f32 / 2.0;
        if cx < x0 || cx >= x1 {
            continue;
        }
        match by.iter_mut().find(|(c, _)| *c == o.rgb) {
            Some(e) => e.1 += o.area,
            None => by.push((o.rgb, o.area)),
        }
    }
    by.into_iter().max_by_key(|e| e.1).map(|e| e.0)
}

fn rgba(c: [u8; 3]) -> [u8; 4] {
    [c[0], c[1], c[2], 255]
}

impl Command for TextLineCmd {
    type Params = TextLineParams;
    type Output = TextLineSet;
    fn meta(&self) -> &'static CommandMeta {
        &TEXT_LINE
    }
    fn plan(&self, s: &mut Session<'_>, p: TextLineParams) -> Result<Plan<TextLineSet>, CmdError> {
        let h = p.area.h as i32;
        let around = RectPx {
            x: p.area.x - h,
            y: p.area.y - h,
            w: p.area.w + 2 * p.area.h,
            h: 3 * p.area.h,
        };
        let (doc, source, _, objs) = cut(
            s,
            &Picture {
                doc: p.doc,
                rect: Some(around),
                ..Picture::default()
            },
        )?;
        let ink = measure(&objs, p.area).ok_or_else(|| {
            CmdError::new(ErrorCode::NotFound, "no ink in that box")
                .vi("Không thấy chữ nào trong hộp đó")
        })?;
        let (ix0, iy0, ix1, iy1) = ink.rect;
        let (tw, th) = ((ix1 - ix0) as f32, (iy1 - iy0) as f32);
        let words = p.words();
        // The pieces and their colours: given, or read where each piece is
        // along the line (by its share of the letters).
        let runs: Vec<(String, Option<String>)> = match &p.runs {
            Some(runs) => runs
                .iter()
                .map(|r| (r.text.clone(), r.color.clone()))
                .collect(),
            None => vec![(words.clone(), p.color.clone())],
        };
        let total = words.chars().filter(|c| !c.is_whitespace()).count().max(1) as f32;
        let mut seen = 0.0f32;
        let mut colours: Vec<[u8; 4]> = Vec::new();
        for (text, colour) in &runs {
            let n = text.chars().filter(|c| !c.is_whitespace()).count() as f32;
            let (a, b) = (
                ix0 as f32 + tw * seen / total,
                ix0 as f32 + tw * (seen + n) / total,
            );
            seen += n;
            colours.push(match colour {
                Some(c) => parse_color("color", c)?,
                None => rgba(colour_of(&objs, &ink.ids, a, b).unwrap_or([0, 0, 0])),
            });
        }
        let bold = p.bold.unwrap_or(ink.stroke > 0.14);
        let font = match p.font.as_deref() {
            Some("auto") => match_fonts(&objs, &ink, &words, bold, 1)
                .into_iter()
                .next()
                .map_or_else(|| "Arial".to_string(), |(f, _)| f),
            Some(f) => f.to_string(),
            None => "Arial".to_string(),
        };
        let mut td = TextData {
            content: words.clone(),
            font_px: (th / 0.9).max(4.0),
            color: colours.first().copied().unwrap_or([0, 0, 0, 255]),
            font_family: TextFontFamily::from_storage_name(&format!("System:{font}")),
            bold,
            italic: p.italic,
            ..TextData::default()
        };
        if runs.len() > 1 {
            td.glyph_styles = Vec::new();
            td.ensure_glyph_styles();
            let mut i = 0;
            for ((text, _), colour) in runs.iter().zip(&colours) {
                for _ in text.chars() {
                    if let Some(g) = td.glyph_styles.get_mut(i) {
                        *g = GlyphStyle {
                            color: *colour,
                            ..g.clone()
                        };
                    }
                    i += 1;
                }
            }
            td.compact_glyph_styles();
        }
        // The size: the letters' bodies as tall as the picture's (or, when
        // there are none to tell, the whole ink), read both ways the
        // picture's letters can be told apart; the one that leaves the
        // words their natural width is right.
        let fit = |mut td: TextData, picture_body: &Option<(Vec<f32>, f32)>| {
            fit_size(&mut td, picture_body, th);
            let k = ink_of(&td, (0, 0)).map_or(f32::MAX, |r| {
                if r.w > 0.5 {
                    (tw / r.w).ln().abs()
                } else {
                    f32::MAX
                }
            });
            (td, k)
        };
        let (by_blobs, by_pieces) = (
            body(&blobs(&objs, &ink.ids)),
            body(&letters(&objs, &ink.ids)),
        );
        let (a, b) = (fit(td.clone(), &by_blobs), fit(td, &by_pieces));
        let (mut td, picture_body) = if a.1 <= b.1 {
            (a.0, by_blobs)
        } else {
            (b.0, by_pieces)
        };
        // The width: widened or narrowed (a little), the rest by spacing.
        let mut warn = None;
        if let Some(r) = ink_of(&td, (0, 0))
            && r.w > 0.5
        {
            let k = tw / r.w;
            if !(0.75..=1.3).contains(&k) {
                warn = Some(format!(
                    "the words set run {:.0} % of the ink's width: check the words read (none                      left out or added) and the box (one line, all of it), or try another font",
                    100.0 / k
                ));
            }
            td.stretch_x = k.clamp(0.85, 1.15);
            let gaps = words.chars().count().saturating_sub(1).max(1) as f32;
            let left = tw - r.w * td.stretch_x;
            if (k - td.stretch_x).abs() > 0.005 {
                td.tracking_px = left / gaps / td.stretch_x;
            }
        }
        // The place: its ink's corner on the picture's.
        let at = ink_of(&td, (0, 0)).ok_or_else(|| {
            CmdError::new(
                ErrorCode::NotFound,
                "the font draws nothing for these words",
            )
            .vi("Font này không vẽ được chữ đó")
        })?;
        // Across: the ink's ends on the picture's. Down: on its baseline
        // (the letters' middle foot), else the ink's middle.
        let foot = body(&glyph_boxes(&td, (0, 0))).map(|(_, f)| f);
        let dy = match (&picture_body, foot) {
            (Some((_, pf)), Some(f)) => pf - f,
            _ => iy0 as f32 + (th - at.h) / 2.0 - at.y,
        };
        let origin = (
            (ix0 as f32 + (tw - at.w) / 2.0 - at.x).round() as i32,
            dy.round() as i32,
        );
        let placed = ink_of(&td, origin).unwrap_or(at);
        let placed_foot = body(&glyph_boxes(&td, origin)).map(|(_, f)| f);
        let off = [
            (placed.x - ix0 as f32).abs(),
            (placed.x + placed.w - ix1 as f32).abs(),
            match (&picture_body, placed_foot) {
                (Some((_, pf)), Some(f)) => (f - pf).abs(),
                _ => (placed.y - iy0 as f32).abs(),
            },
        ]
        .into_iter()
        .fold(0.0f32, f32::max);
        let name = p.name.clone().unwrap_or_else(|| {
            let first: String = words.trim().chars().take(24).collect();
            format!("Chữ · {first}")
        });
        let (size, stretch, tracking) = (td.font_px, td.stretch_x, td.tracking_px);
        let group = p.group.clone();
        let layer = change(s, doc, "Gõ lại dòng chữ", |canvas| {
            let (cw, ch) = (canvas.width, canvas.height);
            let idx = canvas.layer_stack.add_layer(cw, ch);
            rasterize_into_layer(canvas, idx, origin, td);
            let l = canvas
                .layer_stack
                .layers
                .get_mut(idx)
                .ok_or_else(|| CmdError::internal("new layer"))?;
            l.name = name;
            let id = l.id;
            if group.is_some() {
                let stack = &mut canvas.layer_stack;
                let g = target_group(stack, None, group.as_deref(), source, cw, ch)?;
                let at = stack
                    .layers
                    .iter()
                    .position(|l| l.id == id)
                    .ok_or_else(|| CmdError::internal("new layer"))?;
                let l = stack.layers.remove(at);
                put_in(stack, l, g);
            }
            Ok(id)
        })?;
        let rect = |x: f32, y: f32, w: f32, h: f32| RectPx {
            x: x.round() as i32,
            y: y.round() as i32,
            w: w.round().max(1.0) as u32,
            h: h.round().max(1.0) as u32,
        };
        s.notice(
            format!("AI gõ chữ: {}", words.trim()),
            "Text line set".to_string(),
        );
        Ok(Plan::Done(TextLineSet {
            layer,
            ink: rect(ix0 as f32, iy0 as f32, tw, th),
            placed: rect(placed.x, placed.y, placed.w, placed.h),
            off_px: (off * 10.0).round() / 10.0,
            size_px: (size * 10.0).round() / 10.0,
            stretch_x: (stretch * 1000.0).round() / 1000.0,
            tracking_px: (tracking * 10.0).round() / 10.0,
            bold,
            font,
            colors: colours.iter().map(|c| hex([c[0], c[1], c[2]])).collect(),
            warn,
        }))
    }
}

// ---- vector.match_font ------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MatchFontParams {
    pub doc: Option<u32>,
    /// A line's box on the picture (as for vector.text_line).
    #[serde(rename = "box")]
    pub area: RectPx,
    /// Its words as read, every Vietnamese mark in.
    #[schemars(length(min = 1, max = 2000))]
    pub text: String,
    /// How many fonts to answer, 1 to 10 (3 when omitted).
    #[schemars(range(min = 1, max = 10))]
    pub top: Option<usize>,
    /// Bold faces; measured off the strokes when omitted.
    pub bold: Option<bool>,
}

impl Validate for MatchFontParams {
    fn validate(&self) -> Result<(), CmdError> {
        if self.area.w < 2 || self.area.h < 3 || self.text.trim().is_empty() {
            return Err(CmdError::bad_param("box", "a line's box and its words"));
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FontMatch {
    pub font: String,
    /// How alike, 0..1 (0.85 and up: the same type).
    pub score: f32,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FontsMatched {
    pub fonts: Vec<FontMatch>,
    pub bold: bool,
}

static MATCH_FONT: CommandMeta = CommandMeta {
    id: "vector.match_font",
    label_vi: "Tìm font khớp chữ trên ảnh",
    label_en: "Match Font",
    doc: "The installed fonts most like the letters of one line on the picture (its box and           the words read there): each font that draws all of them is set over the ink at the           same size and width and scored by how much the two cover each other. Answers the           best few; use the first for that line and the lines that look like it           (vector.text_line font). Changes nothing.",
    effects: &[Effect::Query, Effect::Edit],
    featured: false,
};

pub struct MatchFontCmd;

impl Command for MatchFontCmd {
    type Params = MatchFontParams;
    type Output = FontsMatched;
    fn meta(&self) -> &'static CommandMeta {
        &MATCH_FONT
    }
    fn plan(
        &self,
        s: &mut Session<'_>,
        p: MatchFontParams,
    ) -> Result<Plan<FontsMatched>, CmdError> {
        let h = p.area.h as i32;
        let around = RectPx {
            x: p.area.x - h,
            y: p.area.y - h,
            w: p.area.w + 2 * p.area.h,
            h: 3 * p.area.h,
        };
        // Every font drawn and compared: on a worker (the window held
        // 1.2 s, 10/11).
        let todo = super::vector_draw::cut_todo(
            s,
            &Picture {
                doc: p.doc,
                rect: Some(around),
                ..Picture::default()
            },
        )?;
        Ok(Plan::Job(iai_engine::Job {
            doc: Some(todo.doc),
            label_vi: "Đang tìm font khớp chữ".into(),
            work: Box::new(move |cx| {
                cx.progress(0.2, "Đang tìm font khớp chữ…");
                let objs = todo.objects()?;
                let ink = measure(&objs, p.area).ok_or_else(|| {
                    CmdError::new(ErrorCode::NotFound, "no ink in that box")
                        .vi("Không thấy chữ nào trong hộp đó")
                })?;
                let bold = p.bold.unwrap_or(ink.stroke > 0.14);
                let fonts = match_fonts(
                    &objs,
                    &ink,
                    p.text.trim(),
                    bold,
                    p.top.unwrap_or(3).clamp(1, 10),
                )
                .into_iter()
                .map(|(font, score)| FontMatch { font, score })
                .collect();
                Ok(Box::new(move |s: &mut Session<'_>| {
                    todo.remember(s, &objs);
                    Ok(FontsMatched { fonts, bold })
                }) as iai_engine::Apply<FontsMatched>)
            }),
        }))
    }
}

#[cfg(test)]
mod tests {
    use iai_engine::{CommandCall, Engine, HeadlessWorkspace, Policy, Reply, Source, Workspace};
    use serde_json::{Value, json};

    fn run(e: &mut Engine, ws: &mut HeadlessWorkspace, cmd: &str, args: Value) -> Value {
        match e.session(ws).execute(CommandCall::new(cmd, args)) {
            Ok(Reply::Done { result, .. }) => result,
            other => panic!("{cmd}: {other:?}"),
        }
    }

    /// Words drawn in Times New Roman: a Times comes first among the fonts
    /// installed.
    #[test]
    fn the_font_drawing_words_is_found_first() {
        let family =
            iai_doc::model::text::TextFontFamily::from_storage_name("System:Times New Roman");
        if !iai_text::text::covers(&family, "Bai hoc") {
            return;
        }
        let mut e = Engine::new(crate::pro::cmds::registry(), Source::Agent, Policy::agent());
        let mut ws = HeadlessWorkspace::new();
        run(
            &mut e,
            &mut ws,
            "file.new",
            json!({"widthPx": 360, "heightPx": 100}),
        );
        run(
            &mut e,
            &mut ws,
            "text.add",
            json!({"text": "Bai hoc dau tien", "x": 20, "y": 25, "sizePx": 40,
                "font": "Times New Roman", "color": "#101010"}),
        );
        run(&mut e, &mut ws, "layer.flatten", json!({}));
        let lines = run(&mut e, &mut ws, "vector.text_lines", json!({}));
        let b = lines["lines"][0]["bounds"].clone();
        let m = run(
            &mut e,
            &mut ws,
            "vector.match_font",
            json!({"box": b, "text": "Bai hoc dau tien", "top": 5, "bold": false}),
        );
        let fonts = m["fonts"].as_array().cloned().unwrap_or_default();
        assert!(!fonts.is_empty(), "{m}");
        // The same type may be installed twice (an «SVN-» copy), or as a
        // clone drawn after it (STIXGeneral on a Mac): a font that ties the
        // best within a hundredth counts as found first.
        let score = |font: &serde_json::Value| font["score"].as_f64().unwrap_or(0.0);
        let best = score(&fonts[0]);
        let times = fonts
            .iter()
            .take_while(|font| score(font) >= best - 0.01)
            .find(|font| font["font"].as_str().is_some_and(|f| f.contains("Times")));
        assert!(times.is_some_and(|font| score(font) >= 0.6), "{m}");
    }

    /// A line in two colours, drawn on a picture by text.add, set again by
    /// measure from a box around it: the same size and place, both colours.
    #[test]
    fn a_line_is_set_where_its_ink_is_in_its_colours() {
        let mut e = Engine::new(crate::pro::cmds::registry(), Source::Agent, Policy::agent());
        let mut ws = HeadlessWorkspace::new();
        run(
            &mut e,
            &mut ws,
            "file.new",
            json!({"widthPx": 420, "heightPx": 120}),
        );
        run(
            &mut e,
            &mut ws,
            "text.add",
            json!({"text": "Bai 1 dien", "x": 20, "y": 30, "sizePx": 40, "font": "Arial",
                "color": "#1050C0"}),
        );
        run(
            &mut e,
            &mut ws,
            "text.add",
            json!({"text": "TR", "x": 250, "y": 30, "sizePx": 40, "font": "Arial",
                "color": "#E02020"}),
        );
        run(&mut e, &mut ws, "layer.flatten", json!({}));
        let sheet = run(&mut e, &mut ws, "vector.sheet", json!({}));
        let doc = sheet["doc"].as_u64().unwrap_or(0) as u32;
        let (px, py) = (
            sheet["picture"]["x"].as_i64().unwrap_or(0),
            sheet["picture"]["y"].as_i64().unwrap_or(0),
        );
        let lines = run(&mut e, &mut ws, "vector.text_lines", json!({"doc": doc}));
        // The two colours are two lines to the finder: the box takes both.
        let found = lines["lines"].as_array().cloned().unwrap_or_default();
        assert_eq!(found.len(), 2, "{lines}");
        let edge = |k: &str, f: fn(i64, i64) -> i64| {
            f(
                found[0]["bounds"][k].as_i64().unwrap_or(0),
                found[1]["bounds"][k].as_i64().unwrap_or(0),
            )
        };
        let (x0, y0) = (edge("x", i64::min), edge("y", i64::min));
        let right = |l: &Value| {
            l["bounds"]["x"].as_i64().unwrap_or(0) + l["bounds"]["w"].as_i64().unwrap_or(0)
        };
        let bottom = |l: &Value| {
            l["bounds"]["y"].as_i64().unwrap_or(0) + l["bounds"]["h"].as_i64().unwrap_or(0)
        };
        let b = json!({"x": x0, "y": y0, "w": right(&found[0]).max(right(&found[1])) - x0,
            "h": bottom(&found[0]).max(bottom(&found[1])) - y0});
        let set = run(
            &mut e,
            &mut ws,
            "vector.text_line",
            json!({"doc": doc, "box": b, "font": "Arial", "runs": [
                {"text": "Bai 1 dien "}, {"text": "TR"}]}),
        );
        assert!(set["offPx"].as_f64().unwrap_or(99.0) <= 2.5, "{set}");
        let size = set["sizePx"].as_f64().unwrap_or(0.0);
        assert!((size - 40.0).abs() <= 4.0, "{set}");
        assert_eq!(set["colors"][0], "#1050C0", "{set}");
        assert_eq!(set["colors"][1], "#E02020", "{set}");
        assert_eq!(set["bold"], false, "{set}");
        // On the sheet it moved to the drawing, one layer.
        let d = ws.documents().iter().find(|d| d.id.0 == doc).unwrap();
        let l = d
            .canvas
            .layer_stack
            .layers
            .iter()
            .find(|l| l.name.starts_with("Chữ · Bai 1"))
            .unwrap();
        assert!(super::super::vector_beside::in_drawing(&d.canvas, l.id));
        let _ = (px, py);
    }
}

/// The lines Gemini set on the worksheet of 09/11 (third try), set again:
/// `IAI_TEXT_SAMPLE=<the worksheet> cargo test -p iai-pro --lib lines_of_a_sample -- --ignored --nocapture`.
#[cfg(test)]
#[test]
#[ignore]
fn lines_of_a_sample() {
    use iai_engine::{CommandCall, Engine, HeadlessWorkspace, Policy, Reply, Source};
    use serde_json::{Value, json};
    let Ok(path) = std::env::var("IAI_TEXT_SAMPLE") else {
        return;
    };
    let mut e = Engine::new(crate::pro::cmds::registry(), Source::Agent, Policy::agent());
    let mut ws = HeadlessWorkspace::new();
    let mut run =
        |cmd: &str, args: Value| match e.session(&mut ws).execute(CommandCall::new(cmd, args)) {
            Ok(Reply::Done { result, .. }) => result,
            other => panic!("{cmd}: {other:?}"),
        };
    run("file.open", json!({"path": path}));
    let sheet = run("vector.sheet", json!({}));
    let doc = sheet["doc"].clone();
    let lines: Vec<(i32, i32, i32, i32, &str)> = vec![
        (342, 158, 105, 28, "Họ tên :"),
        (924, 158, 90, 28, "Lớp: 1"),
        (241, 235, 62, 23, "Môn:"),
        (198, 281, 157, 29, "Tiếng Việt"),
        (466, 221, 186, 31, "Cô đánh giá"),
        (279, 625, 580, 32, "Bài 1: Điền tr / ch vào chỗ chấm. ?"),
        (
            290,
            690,
            710,
            32,
            "a.Khi em bị ốm mẹ hay nấu .......áo cho em ăn .",
        ),
        (236, 868, 219, 29, "Bài 2: Nối đúng"),
        (237, 1214, 114, 25, "cô giáo"),
        (527, 1208, 134, 25, "thước kẻ"),
        (185, 1358, 180, 35, "trò ch ....."),
        (930, 1475, 120, 32, "Hà N......"),
        (
            177,
            500,
            1030,
            31,
            "Lâm được học sinh giỏi. Chú vẹt có bộ long đủ màu sặc sỡ rất đẹp",
        ),
        (
            222,
            1275,
            750,
            35,
            "Bài 3: Nối tiếng có các vần oi / ôi / ơi cho phù hợp .",
        ),
    ];
    for (x, y, w, h, text) in lines {
        let r = run(
            "vector.text_line",
            json!({"doc": doc, "box": {"x": x, "y": y, "w": w, "h": h}, "text": text, "font": "Arial"}),
        );
        println!(
            "{text:<40} size {:>5} stretch {:>5} off {:>4} ink {} {}",
            r["sizePx"],
            r["stretchX"],
            r["offPx"],
            r["ink"],
            r.get("warn").map_or("", |_| "WARN")
        );
    }
}

/// The fonts most like the worksheet's lines of 09/11:
/// `IAI_TEXT_SAMPLE=<the worksheet> cargo test -p iai-pro --release --lib fonts_of_a_sample -- --ignored --nocapture`.
#[cfg(test)]
#[test]
#[ignore]
fn fonts_of_a_sample() {
    use iai_engine::{CommandCall, Engine, HeadlessWorkspace, Policy, Reply, Source};
    use serde_json::{Value, json};
    let Ok(path) = std::env::var("IAI_TEXT_SAMPLE") else {
        return;
    };
    let mut e = Engine::new(crate::pro::cmds::registry(), Source::Agent, Policy::agent());
    let mut ws = HeadlessWorkspace::new();
    let mut run =
        |cmd: &str, args: Value| match e.session(&mut ws).execute(CommandCall::new(cmd, args)) {
            Ok(Reply::Done { result, .. }) => result,
            other => panic!("{cmd}: {other:?}"),
        };
    run("file.open", json!({"path": path}));
    let sheet = run("vector.sheet", json!({}));
    let doc = sheet["doc"].clone();
    for (x, y, w, h, text) in [
        (
            177,
            500,
            1030,
            31,
            "Lâm được học sinh giỏi. Chú vẹt có bộ long đủ màu sặc sỡ rất đẹp",
        ),
        (237, 1214, 114, 25, "cô giáo"),
    ] {
        let t = std::time::Instant::now();
        let m = run(
            "vector.match_font",
            json!({"doc": doc, "box": {"x": x, "y": y, "w": w, "h": h}, "text": text, "top": 6}),
        );
        println!("{text}: {m} in {:?}", t.elapsed());
    }
}
