//! Redrawing a picture object by object, as a person would ("Vẽ lại thành
//! vector" in "Nhờ AI làm"): the agent looks, decides what each thing is,
//! draws it the way that suits it, checks it, and goes on to the next; the
//! person watches the layers come one by one.
//!
//! - `vector.objects`: the picture cut into numbered objects (a tab shows
//!   the numbers), each with its colour, size, width and what it looks
//!   like (a star, a ring, …).
//! - `vector.look`: a part of the page enlarged, the picture beside the
//!   drawing so far.
//! - `vector.fit`: what shapes the objects make (disc, ring, ellipse,
//!   star, polygon), with their measures and how well each fits; for text
//!   on a circle, the circle and the angles it spans.
//! - `vector.draw`: one object (or several, or every piece of a colour)
//!   drawn as one layer: a true shape when it is one, else a smooth curve
//!   that ignores the jagged pixels.
//! - `vector.clone`: an object drawn once, copied onto the others like it.
//! - `vector.text_arc`: real, editable letters set along a circle.
//! - `vector.plan`: the list of things to draw, shown to the person.

use iai_canvas::canvas::text_layer::rasterize_into_layer;
use iai_doc::layer::{Layer, LayerType};
use iai_doc::model::text::{TextData, TextFontFamily, TextPath};
use iai_doc::vector::object::{VectorGeometry, VectorObjectData};
use iai_doc::vector::path::{FillRule, PathData};
use iai_doc::vector::style::VectorStyle;
use iai_engine::cmds::common::{Bounds, RectPx, parse_color};
use iai_engine::{
    CmdError, Command, CommandMeta, Effect, EngineEvent, ErrorCode, Plan, Session, Validate,
};
use iai_geom::vector::affine::AffineTransform;
use iai_history::command::LayerStructureCommand;
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::canvas::Canvas;
use crate::core::trace::objects::{self, Objects, Shape};
use crate::core::trace::{self, TraceOptions};

use super::vector_trace::{area, page_pixels, source_index};

/// The group the drawing goes in.
const GROUP_NAME: &str = "Vẽ lại vector";

pub(super) fn bad(field: &str, en: &str, vi: &str) -> CmdError {
    CmdError::bad_param(field, en).vi(vi.to_string())
}

pub(super) fn hex(c: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2])
}

pub(super) fn r1(v: f32) -> f32 {
    (v * 10.0).round() / 10.0
}

// ---- the objects, kept between commands ------------------------------------

/// The last cut, kept so each object's number means the same thing from
/// one command to the next.
struct Cut {
    doc: u32,
    source: u32,
    rect: Option<RectPx>,
    colors: u8,
    /// A sample of the picture's pixels, to tell it was not changed.
    print: u64,
    objs: Objects,
}

fn print_of(page: &[u8]) -> u64 {
    page.iter()
        .step_by(97)
        .fold(0xcbf2_9ce4_8422_2325u64, |h, &b| {
            (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
        })
}

/// Where to cut, as every command names it.
#[derive(Debug, Clone, Default)]
pub struct Picture {
    pub doc: Option<u32>,
    pub source: Option<u32>,
    pub rect: Option<RectPx>,
    pub colors: Option<u8>,
}

/// A cut to make off the session's thread (a job's work): the picture's
/// pixels and settings, and the objects when the last cut was of the same.
pub(super) struct CutTodo {
    pub doc: u32,
    pub page: Vec<u8>,
    pub w: u32,
    pub h: u32,
    pub scan: (u32, u32, u32, u32),
    source: u32,
    rect: Option<RectPx>,
    colors: u8,
    print: u64,
    pub known: Option<Objects>,
}

impl CutTodo {
    /// The objects: known, or cut now (the long part).
    pub fn objects(&self) -> Result<Objects, CmdError> {
        if let Some(o) = &self.known {
            return Ok(o.clone());
        }
        let palette =
            trace::color::palette(&self.page, self.w, self.scan, usize::from(self.colors))
                .ok_or_else(|| {
                    CmdError::new(ErrorCode::NotFound, "nothing to cut there")
                        .vi("Không có gì để tách ở đó")
                })?;
        Ok(objects::find(
            &self.page, self.w, self.h, self.scan, &palette,
        ))
    }

    /// Keep `objs` as the last cut (on the session's thread, after).
    pub fn remember(&self, s: &mut Session<'_>, objs: &Objects) {
        s.stash_put(Cut {
            doc: self.doc,
            source: self.source,
            rect: self.rect,
            colors: self.colors,
            print: self.print,
            objs: objs.clone(),
        });
    }
}

/// What [`CutTodo::objects`] needs, read off the session now.
pub(super) fn cut_todo(s: &mut Session<'_>, p: &Picture) -> Result<CutTodo, CmdError> {
    let doc = s.doc_id(p.doc)?;
    let colors = p.colors.unwrap_or(12).clamp(2, 16);
    let (source, page, scan, w, h) = {
        let canvas = s.canvas(Some(doc))?;
        let idx = source_index(canvas, p.source)?;
        let source = canvas.layer_stack.layers.get(idx).map_or(0, |l| l.id);
        (
            source,
            page_pixels(canvas, idx),
            area(canvas, p.rect)?,
            canvas.width,
            canvas.height,
        )
    };
    let print = print_of(&page);
    let known = match s.stash_take::<Cut>() {
        Some(c)
            if c.doc == doc
                && c.source == source
                && c.rect == p.rect
                && c.colors == colors
                && c.print == print =>
        {
            let objs = c.objs.clone();
            s.stash_put(c);
            Some(objs)
        }
        Some(c) => {
            s.stash_put(c);
            None
        }
        None => None,
    };
    Ok(CutTodo {
        doc,
        page,
        w,
        h,
        scan,
        source,
        rect: p.rect,
        colors,
        print,
        known,
    })
}

/// The picture's objects: the last cut when it is the same picture and
/// settings, else cut again. Returns the document, the source's index and
/// pixels too.
pub(super) fn cut(
    s: &mut Session<'_>,
    p: &Picture,
) -> Result<(u32, usize, Vec<u8>, Objects), CmdError> {
    let doc = s.doc_id(p.doc)?;
    let colors = p.colors.unwrap_or(12).clamp(2, 16);
    let (idx, source, page, scan, w, h) = {
        let canvas = s.canvas(Some(doc))?;
        let idx = source_index(canvas, p.source)?;
        let source = canvas.layer_stack.layers.get(idx).map_or(0, |l| l.id);
        (
            idx,
            source,
            page_pixels(canvas, idx),
            area(canvas, p.rect)?,
            canvas.width,
            canvas.height,
        )
    };
    let print = print_of(&page);
    if let Some(c) = s.stash_take::<Cut>()
        && c.doc == doc
        && c.source == source
        && c.rect == p.rect
        && c.colors == colors
        && c.print == print
    {
        let objs = c.objs.clone();
        s.stash_put(c);
        return Ok((doc, idx, page, objs));
    }
    let palette = trace::color::palette(&page, w, scan, usize::from(colors)).ok_or_else(|| {
        CmdError::new(ErrorCode::NotFound, "nothing to cut there").vi("Không có gì để tách ở đó")
    })?;
    let objs = objects::find(&page, w, h, scan, &palette);
    s.stash_put(Cut {
        doc,
        source,
        rect: p.rect,
        colors,
        print,
        objs: objs.clone(),
    });
    Ok((doc, idx, page, objs))
}

pub(super) fn bounds_of(b: (u32, u32, u32, u32)) -> Bounds {
    Bounds {
        x: b.0 as i32,
        y: b.1 as i32,
        w: b.2.saturating_sub(b.0).max(1),
        h: b.3.saturating_sub(b.1).max(1),
    }
}

/// A shape, as the agent reads it.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ShapeOut {
    /// "disc", "ring", "ellipse", "star", "gear", "polygon", "roundRect"
    /// or "triangle".
    pub kind: String,
    /// How much of the object it covers and nothing else (IoU), 0 to 1:
    /// 0.9 and up, the object is that shape.
    pub score: f32,
    /// Its measures: cx, cy, r, width (ring), rx, ry, angleDeg (ellipse),
    /// outer, inner, points, angleDeg (star), outer, root, teeth, top, base
    /// (shares of the pitch at the tip and at the root), angleDeg, hole
    /// (gear), corners (polygon, triangle), cx, cy, w, h, r (corner
    /// radius, 0: square), angleDeg (roundRect).
    pub measures: serde_json::Value,
}

pub(super) fn shape_out(s: &Shape, score: f32) -> ShapeOut {
    use serde_json::json;
    let (kind, measures) = match s {
        Shape::Disc { cx, cy, r } => ("disc", json!({"cx": r1(*cx), "cy": r1(*cy), "r": r1(*r)})),
        Shape::Ring { cx, cy, r, width } => (
            "ring",
            json!({"cx": r1(*cx), "cy": r1(*cy), "r": r1(*r), "width": r1(*width)}),
        ),
        Shape::Ellipse {
            cx,
            cy,
            rx,
            ry,
            angle,
        } => (
            "ellipse",
            json!({"cx": r1(*cx), "cy": r1(*cy), "rx": r1(*rx), "ry": r1(*ry), "angleDeg": r1(angle.to_degrees())}),
        ),
        Shape::Star {
            cx,
            cy,
            outer,
            inner,
            points,
            angle,
        } => (
            "star",
            json!({"cx": r1(*cx), "cy": r1(*cy), "outer": r1(*outer), "inner": r1(*inner), "points": points, "angleDeg": r1(angle.to_degrees())}),
        ),
        Shape::Gear {
            cx,
            cy,
            outer,
            root,
            teeth,
            top,
            base,
            angle,
            hole,
        } => (
            "gear",
            json!({"cx": r1(*cx), "cy": r1(*cy), "outer": r1(*outer), "root": r1(*root), "teeth": teeth, "top": (top * 100.0).round() / 100.0, "base": (base * 100.0).round() / 100.0, "angleDeg": r1(angle.to_degrees()), "hole": r1(*hole)}),
        ),
        Shape::Polygon { corners } => (
            "polygon",
            json!({"corners": corners.iter().map(|c| [r1(c[0]), r1(c[1])]).collect::<Vec<_>>()}),
        ),
        Shape::RoundRect {
            cx,
            cy,
            w,
            h,
            r,
            angle,
        } => (
            "roundRect",
            json!({"cx": r1(*cx), "cy": r1(*cy), "w": r1(*w), "h": r1(*h), "r": r1(*r), "angleDeg": r1(angle.to_degrees())}),
        ),
        Shape::Triangle { corners } => (
            "triangle",
            json!({"corners": corners.iter().map(|c| [r1(c[0]), r1(c[1])]).collect::<Vec<_>>()}),
        ),
    };
    ShapeOut {
        kind: kind.to_string(),
        score: (score * 1000.0).round() / 1000.0,
        measures,
    }
}

/// The objects asked for: `objects` by number, or every piece of `color`.
pub(super) fn chosen(
    objs: &Objects,
    ids: &[u32],
    color: Option<&str>,
) -> Result<Vec<u32>, CmdError> {
    let mut out: Vec<u32> = Vec::new();
    for &id in ids {
        if objs.get(id).is_none() {
            return Err(bad(
                "objects",
                &format!("object numbers from vector.objects (no {id})"),
                &format!("Không có đối tượng số {id}"),
            ));
        }
        out.push(id);
    }
    if let Some(c) = color {
        let want = parse_color("color", c)?;
        let near = |o: &objects::Object| {
            (0..3)
                .map(|k| (i32::from(o.rgb[k]) - i32::from(want[k])).pow(2))
                .sum::<i32>()
                < 30 * 30
        };
        out.extend(objs.objects.iter().filter(|o| near(o)).map(|o| o.id));
    }
    out.sort_unstable();
    out.dedup();
    if out.is_empty() {
        return Err(bad(
            "objects",
            "one object or more",
            "Chưa chọn đối tượng nào",
        ));
    }
    Ok(out)
}

/// Outlines that part patches of colour (line art): each thin object that
/// three or more wider objects touch, with those objects.
pub(super) fn outline_groups(objs: &Objects) -> Vec<(u32, Vec<u32>)> {
    objs.objects
        .iter()
        // Long enough to be a drawn line, not a halo or a speck.
        .filter(|o| o.width >= 0.8 && o.area as f32 >= 40.0 * o.width.max(1.0))
        .filter_map(|o| {
            let cells: Vec<u32> = o
                .touches
                .iter()
                .copied()
                .filter(|t| objs.get(*t).is_some_and(|c| c.width > o.width * 1.5))
                .collect();
            (cells.len() >= 3).then_some((o.id, cells))
        })
        .collect()
}

// ---- vector.objects ----------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ObjectsParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The picture layer; the active one (or the lowest picture layer)
    /// when omitted.
    pub source: Option<u32>,
    /// Only this part of the page (give the same on every command of one
    /// redraw).
    pub rect: Option<RectPx>,
    /// The most colours to tell apart besides the background, 2 to 16 (12
    /// when omitted). Give the same on every command of one redraw.
    #[schemars(range(min = 2, max = 16))]
    pub colors: Option<u8>,
    /// Open a tab with the numbers on the picture, enlarged (default on).
    /// Look at it with the preview, then close it (doc.close, discard).
    #[serde(default = "yes")]
    pub numbered: bool,
}

fn yes() -> bool {
    true
}

impl ObjectsParams {
    fn picture(&self) -> Picture {
        Picture {
            doc: self.doc,
            source: self.source,
            rect: self.rect,
            colors: self.colors,
        }
    }
}

impl Validate for ObjectsParams {}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ObjectOut {
    pub id: u32,
    pub color: String,
    pub bounds: Bounds,
    pub area: u32,
    /// Mean width in pixels: 1–2 is a thin line.
    pub width: f32,
    /// Objects it touches.
    pub touches: Vec<u32>,
    /// The shape it looks most like, and how well ("star 0.91"); below
    /// 0.85 it is a free shape.
    pub looks: String,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ObjectsOut {
    pub doc: u32,
    pub source: u32,
    /// The background colour, then the others.
    pub palette: Vec<String>,
    pub objects: Vec<ObjectOut>,
    /// The tab with the numbers, when asked for.
    pub numbered_doc: Option<u32>,
    /// Outlines that part patches of colour (line art): draw those with
    /// vector.outlined, as stacked filled-and-stroked pieces.
    pub outline_hints: Vec<String>,
}

static OBJECTS: CommandMeta = CommandMeta {
    id: "vector.objects",
    label_vi: "Tách đối tượng",
    label_en: "Find Objects",
    doc: "Cut a picture of flat colours (a logo, a sign) into its objects, numbered in reading \
          order: each piece of one colour that hangs together (a letter, a star, one grain of \
          wheat), the thin halos of a sharpened or JPEG picture given to the object they cling \
          to. Each object comes with its colour, bounds, area, mean width (1–2: a thin line) and \
          the shape it looks like. With `numbered` a tab shows the numbers on the picture. The \
          numbers hold for vector.fit / draw / clone while the picture and `colors` stay the \
          same.",
    effects: &[Effect::Query, Effect::Edit],
    featured: false,
};

pub struct ObjectsCmd;

impl Command for ObjectsCmd {
    type Params = ObjectsParams;
    type Output = ObjectsOut;
    fn meta(&self) -> &'static CommandMeta {
        &OBJECTS
    }
    fn plan(&self, s: &mut Session<'_>, p: ObjectsParams) -> Result<Plan<ObjectsOut>, CmdError> {
        let todo = cut_todo(s, &p.picture())?;
        let doc = todo.doc;
        let source = {
            let canvas = s.canvas(Some(doc))?;
            let idx = source_index(canvas, p.source)?;
            canvas.layer_stack.layers.get(idx).map_or(0, |l| l.id)
        };
        let scan = todo.scan;
        let numbered = p.numbered;
        // The long part on a worker: the periodic table held the window for
        // 75 s, then 5 s (09/11); the window stays live now.
        Ok(Plan::Job(iai_engine::Job {
            doc: Some(doc),
            label_vi: "Đang tách đối tượng".into(),
            work: Box::new(move |cx| {
                cx.progress(0.1, "Đang tách đối tượng…");
                let objs = todo.objects()?;
                let (w, h) = (objs.w, objs.h);
                cx.progress(0.5, "Đang đo từng đối tượng…");
                // Each object on its own bounds, side by side.
                let list = objs
                    .objects
                    .par_iter()
                    .map(|o| {
                        let mask = objs.mask_in(&[o.id], o.bounds);
                        let outline = objects::outline_of(&mask, w, h, o.bounds);
                        let looks = objects::fits(&mask, w, o.bounds, outline.as_ref())
                            .first()
                            .map(|(sh, score)| {
                                format!("{} {:.2}", shape_out(sh, *score).kind, score)
                            })
                            .unwrap_or_default();
                        ObjectOut {
                            id: o.id,
                            color: hex(o.rgb),
                            bounds: bounds_of(o.bounds),
                            area: o.area,
                            width: r1(o.width),
                            touches: o.touches.clone(),
                            looks,
                        }
                    })
                    .collect();
                let outline_hints = outline_groups(&objs)
                    .into_iter()
                    .map(|(line, cells)| {
                        let o = objs.get(line);
                        format!(
                            "object {line} ({}, {:.1} px) outlines objects {cells:?}: line art — \
                             draw it with vector.outlined {{\"line\": {line}, \"cells\": [the \
                             patches of one thing]}}, never with vector.draw",
                            o.map_or(String::new(), |o| hex(o.rgb)),
                            o.map_or(0.0, |o| o.width),
                        )
                    })
                    .collect();
                let picture = numbered.then(|| {
                    let long = (scan.2 - scan.0).max(scan.3 - scan.1).max(1);
                    let k = (1400 / long).clamp(1, 6);
                    objects::numbered(&todo.page, &objs, scan, k)
                });
                let out = ObjectsOut {
                    doc,
                    source,
                    palette: objs.palette.all().into_iter().map(hex).collect(),
                    objects: list,
                    numbered_doc: None,
                    outline_hints,
                };
                Ok(Box::new(move |s: &mut Session<'_>| {
                    todo.remember(s, &objs);
                    let mut out = out;
                    if let Some((px, dw, dh)) = picture {
                        out.numbered_doc = Some(open_tab(s, px, dw, dh, "Đối tượng (đánh số)"));
                    }
                    Ok(out)
                }) as iai_engine::Apply<ObjectsOut>)
            }),
        }))
    }
}

/// A picture as a new tab behind the one shown.
pub(super) fn open_tab(s: &mut Session<'_>, rgba: Vec<u8>, w: u32, h: u32, title: &str) -> u32 {
    let canvas = Canvas::from_rgba(rgba, w, h);
    let id = s.new_document_id();
    let mut d = iai_canvas::document::Document::from_canvas(id, canvas, None);
    d.title = title.to_string();
    d.mark_saved();
    s.add_document_behind(d)
}

// ---- vector.look -------------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LookParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The picture layer; as for vector.objects when omitted.
    pub source: Option<u32>,
    /// The part to look at; the whole page when omitted.
    pub rect: Option<RectPx>,
}

impl Validate for LookParams {}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Looked {
    /// The tab: the picture on the left, the drawing so far (the picture
    /// hidden) on the right, both enlarged. Look at it with the preview,
    /// then close it (doc.close, discard).
    pub doc: u32,
    /// How many times enlarged.
    pub zoom: u32,
}

static LOOK: CommandMeta = CommandMeta {
    id: "vector.look",
    label_vi: "Xem gần",
    label_en: "Look Closely",
    doc: "Open a tab (behind) with a part of the page enlarged: the picture on the left, the \
          drawing so far on the right (every layer but the picture), to compare by eye. Changes \
          nothing in the document.",
    effects: &[Effect::Query, Effect::Edit],
    featured: false,
};

pub struct LookCmd;

impl Command for LookCmd {
    type Params = LookParams;
    type Output = Looked;
    fn meta(&self) -> &'static CommandMeta {
        &LOOK
    }
    fn plan(&self, s: &mut Session<'_>, p: LookParams) -> Result<Plan<Looked>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        let (left, right, scan, w) = {
            let canvas = s.canvas(Some(doc))?;
            let idx = source_index(canvas, p.source)?;
            let scan = area(canvas, p.rect)?;
            let left = page_pixels(canvas, idx);
            let mut copy = canvas.export_snapshot();
            if let Some(l) = copy.layer_stack.layers.get_mut(idx) {
                l.visible = false;
            }
            // Beside the picture: the drawing brought over it, to compare.
            if let Some(at) = super::vector_beside::layout(canvas) {
                copy.shift_editable_layers(-at.dx, 0, None, "Xem gần");
            }
            copy.flatten_full();
            (left, copy.flatten_for_export(), scan, canvas.width)
        };
        let (sw, sh) = (scan.2 - scan.0, scan.3 - scan.1);
        let k = (700 / sw.max(sh).max(1)).clamp(1, 8);
        let gap = 12u32;
        let (dw, dh) = (sw * k * 2 + gap, sh * k);
        let mut out = vec![255u8; (dw * dh * 4) as usize];
        for y in 0..dh {
            for x in 0..dw {
                let (from, xx) = if x < sw * k {
                    (&left, x)
                } else if x >= sw * k + gap {
                    (&right, x - sw * k - gap)
                } else {
                    let o = ((y * dw + x) * 4) as usize;
                    out[o..o + 3].copy_from_slice(&[180, 180, 180]);
                    continue;
                };
                let i = (scan.1 + y / k) as usize * w as usize + (scan.0 + xx / k) as usize;
                let q = from.get(i * 4..i * 4 + 4).unwrap_or(&[255, 255, 255, 0]);
                let a = u32::from(q[3]);
                let on_white = |c: u8| ((u32::from(c) * a + 255 * (255 - a)) / 255) as u8;
                let o = ((y * dw + x) * 4) as usize;
                out[o..o + 3].copy_from_slice(&[on_white(q[0]), on_white(q[1]), on_white(q[2])]);
            }
        }
        let tab = open_tab(s, out, dw, dh, "Xem gần");
        Ok(Plan::Done(Looked { doc: tab, zoom: k }))
    }
}

// ---- vector.fit --------------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct FitParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The picture layer; the active one (or the lowest picture layer)
    /// when omitted.
    pub source: Option<u32>,
    /// Only this part of the page (give the same on every command of one
    /// redraw).
    pub rect: Option<RectPx>,
    /// The most colours to tell apart besides the background, 2 to 16 (12
    /// when omitted). Give the same on every command of one redraw.
    #[schemars(range(min = 2, max = 16))]
    pub colors: Option<u8>,
    /// Object numbers (from vector.objects), taken together.
    #[serde(default)]
    pub objects: Vec<u32>,
    /// Or every object of this colour ("#RRGGBB", as vector.objects gives
    /// it), with `objects` or alone.
    pub color: Option<String>,
}

impl FitParams {
    fn picture(&self) -> Picture {
        Picture {
            doc: self.doc,
            source: self.source,
            rect: self.rect,
            colors: self.colors,
        }
    }
}

impl Validate for FitParams {}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Arc {
    pub cx: f32,
    pub cy: f32,
    /// The radius through the middle of the objects.
    pub r: f32,
    /// How thick the band of objects is (for letters: their height).
    pub thickness: f32,
    /// Where they begin and end around the circle, degrees (0 to the
    /// right, 90 down), going clockwise from `fromDeg` to `toDeg`.
    pub from_deg: f32,
    pub to_deg: f32,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Fitted {
    pub bounds: Bounds,
    /// The shapes they make, the best first.
    pub shapes: Vec<ShapeOut>,
    /// The circle they lie along (text on a circle), when they do.
    pub arc: Option<Arc>,
}

static FIT: CommandMeta = CommandMeta {
    id: "vector.fit",
    label_vi: "Đo hình",
    label_en: "Fit Shapes",
    doc: "Measure objects (by number, or every object of a colour) as true shapes: disc, ring \
          (a circle drawn with a line), ellipse, star, polygon, each with its measures and how \
          well it fits (0.9 and up: it is that shape). For objects set along a circle (the \
          letters of a round logo) it gives the circle, the band's thickness and the angles \
          they span: what vector.text_arc needs. Changes nothing.",
    effects: &[Effect::Query],
    featured: false,
};

pub struct FitCmd;

/// The circle the objects lie along, if they lie along one.
fn arc_of(mask: &[u8], w: u32, b: (u32, u32, u32, u32)) -> Option<Arc> {
    let shapes = objects::fits(mask, w, b, None);
    let (cx, cy, r) = shapes.iter().find_map(|(s, _)| match s {
        Shape::Ring { cx, cy, r, .. } => Some((*cx, *cy, *r)),
        _ => None,
    })?;
    let mut seen = [false; 360];
    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
    for y in b.1..b.3 {
        for x in b.0..b.2 {
            if mask[y as usize * w as usize + x as usize] > 127 {
                let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
                let d = (dx * dx + dy * dy).sqrt();
                lo = lo.min(d);
                hi = hi.max(d);
                let a = dy.atan2(dx).to_degrees().rem_euclid(360.0) as usize % 360;
                seen[a] = true;
            }
        }
    }
    // The span: the circle less its largest empty gap.
    let (mut best_len, mut best_end) = (0usize, 0usize);
    let mut run = 0usize;
    for k in 0..720 {
        if seen[k % 360] {
            run = 0;
        } else {
            run += 1;
            if run > best_len {
                best_len = run;
                best_end = k % 360;
            }
        }
    }
    if best_len >= 360 {
        return None;
    }
    let from = (best_end + 1) % 360;
    let to = from as f32 + (360 - best_len) as f32;
    // A band thinner than its radius by far: letters along a circle.
    let thickness = (hi - lo).max(0.0);
    (thickness < r * 0.5).then(|| Arc {
        cx: r1(cx),
        cy: r1(cy),
        r: r1((hi + lo) / 2.0),
        thickness: r1(thickness),
        from_deg: from as f32,
        to_deg: to,
    })
}

impl Command for FitCmd {
    type Params = FitParams;
    type Output = Fitted;
    fn meta(&self) -> &'static CommandMeta {
        &FIT
    }
    fn plan(&self, s: &mut Session<'_>, p: FitParams) -> Result<Plan<Fitted>, CmdError> {
        let (_, _, _, objs) = cut(s, &p.picture())?;
        let ids = chosen(&objs, &p.objects, p.color.as_deref())?;
        let (w, h) = (objs.w, objs.h);
        let b = objs
            .bounds(&ids)
            .ok_or_else(|| CmdError::internal("bounds"))?;
        let mask = objs.mask_in(&ids, b);
        let outline = objects::outline_of(&mask, w, h, b);
        let shapes = objects::fits(&mask, w, b, outline.as_ref())
            .iter()
            .take(4)
            .map(|(sh, score)| shape_out(sh, *score))
            .collect();
        Ok(Plan::Done(Fitted {
            bounds: bounds_of(b),
            shapes,
            arc: arc_of(&mask, w, b),
        }))
    }
}

// ---- placing layers ----------------------------------------------------------

/// The group `name` inside `parent` (or at the top of the stack above the
/// picture at `above`), made when missing. Its index.
pub(super) fn group_index(
    stack: &mut iai_doc::layer::LayerStack,
    name: &str,
    parent: Option<u32>,
    above: usize,
    w: u32,
    h: u32,
) -> usize {
    if let Some(i) = stack
        .layers
        .iter()
        .position(|l| l.is_group() && l.name == name && l.parent_id == parent)
    {
        return i;
    }
    // A fresh id from the stack, through a layer made and taken back.
    let tmp = stack.add_layer(w, h);
    let id = stack.layers.remove(tmp).id;
    let mut g = Layer::new_group(id, name, w, h);
    g.parent_id = parent;
    let at = match parent.and_then(|p| stack.layers.iter().position(|l| l.id == p)) {
        // Inside the parent, on top of what is there.
        Some(pi) => pi,
        None => (above + 1).min(stack.layers.len()),
    };
    stack.layers.insert(at, g);
    at
}

/// Where a redraw's layers go: `into` when named, else the group «Vẽ lại
/// vector» above the picture; inside it the sub-group `group` when named.
/// The group's id.
pub(super) fn target_group(
    stack: &mut iai_doc::layer::LayerStack,
    into: Option<u32>,
    group: Option<&str>,
    source_idx: usize,
    w: u32,
    h: u32,
) -> Result<u32, CmdError> {
    let main = match into {
        Some(g) => {
            if !stack.layers.iter().any(|l| l.id == g && l.is_group()) {
                return Err(bad(
                    "into",
                    "a group layer",
                    "«into» phải là một nhóm layer",
                ));
            }
            g
        }
        // Found wherever it is: on a redraw sheet it moved into «Bản
        // vector» after the first call, and was made again on every call
        // after (09/11: 120 cells, 363 layers, a pair of folders each).
        None => match stack
            .layers
            .iter()
            .find(|l| l.is_group() && l.name == GROUP_NAME)
        {
            Some(g) => g.id,
            None => {
                let i = group_index(stack, GROUP_NAME, None, source_idx, w, h);
                stack.layers[i].id
            }
        },
    };
    Ok(match group {
        Some(name) => {
            let i = group_index(stack, name, Some(main), source_idx, w, h);
            stack.layers[i].id
        }
        None => main,
    })
}

/// Put `layer` in group `g`, on top of what is in it.
pub(super) fn put_in(stack: &mut iai_doc::layer::LayerStack, mut layer: Layer, g: u32) -> usize {
    layer.parent_id = Some(g);
    let at = stack
        .layers
        .iter()
        .position(|l| l.id == g)
        .unwrap_or(stack.layers.len());
    stack.layers.insert(at, layer);
    stack.active_idx = at;
    at
}

/// A new vector layer holding `path`, filled with `fill`.
fn vector_layer(
    stack: &mut iai_doc::layer::LayerStack,
    path: PathData,
    fill: [u8; 4],
    name: &str,
    w: u32,
    h: u32,
) -> Layer {
    let style = VectorStyle::from_shape_fields(true, fill, 0.0, [0, 0, 0, 0]);
    let object = VectorObjectData::new(path, style, AffineTransform::IDENTITY);
    let idx = stack.add_layer(w, h);
    let mut layer = stack.layers.remove(idx);
    iai_vector::command_vector::apply_object_to_layer(&mut layer, object);
    layer.name = name.to_string();
    layer
}

/// One undo step around `f`, and the window told.
pub(super) fn change<T>(
    s: &mut Session<'_>,
    doc: u32,
    label: &str,
    f: impl FnOnce(&mut Canvas) -> Result<T, CmdError>,
) -> Result<T, CmdError> {
    let canvas = s.canvas_mut(Some(doc))?;
    let (cw, ch) = (canvas.width, canvas.height);
    let mut cmd = LayerStructureCommand::capture_before(label, &canvas.layer_stack, cw, ch);
    let out = f(canvas)?;
    cmd.capture_after(&canvas.layer_stack, cw, ch);
    canvas.record(Box::new(cmd));
    canvas.layer_revision = canvas.layer_revision.saturating_add(1);
    canvas.flatten_full();
    s.emit(EngineEvent::Structure { doc });
    Ok(out)
}

// ---- vector.draw -------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DrawAs {
    /// The true shape when one fits well (0.9 and up), else a free curve.
    #[default]
    Auto,
    /// A smooth free shape, few nodes, the jagged pixels ignored.
    Curve,
    Disc,
    /// A circle drawn with a line (a thin round frame, even broken into
    /// dashes in the picture): one whole circle.
    Ring,
    Ellipse,
    Star,
    /// Teeth all round, drawn by its measures (see vector.fit).
    Gear,
    /// Straight sides through the corners.
    Polygon,
    /// A rectangle, its corners square or rounded (a frame, a button, a
    /// label), turned as the picture has it.
    RoundRect,
    Triangle,
}

fn half() -> f32 {
    0.8
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct DrawParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The picture layer; the active one (or the lowest picture layer)
    /// when omitted.
    pub source: Option<u32>,
    /// Only this part of the page (give the same on every command of one
    /// redraw).
    pub rect: Option<RectPx>,
    /// The most colours to tell apart besides the background, 2 to 16 (12
    /// when omitted). Give the same on every command of one redraw.
    #[schemars(range(min = 2, max = 16))]
    pub colors: Option<u8>,
    /// Object numbers (from vector.objects), drawn together as one layer.
    #[serde(default)]
    pub objects: Vec<u32>,
    /// Or every object of this colour ("#RRGGBB"), with `objects` or
    /// alone (the dashes of a thin frame).
    pub color: Option<String>,
    #[serde(default, rename = "as")]
    pub draw_as: DrawAs,
    /// The fill, "#RRGGBB"; the objects' own colour when omitted.
    pub fill: Option<String>,
    /// The layer's name, saying what it is ("Bông lúa trái 3").
    #[schemars(length(min = 1, max = 100))]
    pub name: String,
    /// The group to put it in; «Vẽ lại vector» above the picture when
    /// omitted.
    pub into: Option<u32>,
    /// A group inside that one, by name, made when missing ("Bông lúa
    /// trái").
    #[schemars(length(min = 1, max = 100))]
    pub group: Option<String>,
    /// Curve: how far it may stray from the pixels; more is smoother,
    /// fewer nodes (0.8 when omitted; 1.5–2.5 for a jagged, small picture).
    #[serde(default = "half")]
    #[schemars(range(min = 0.1, max = 8.0))]
    pub tolerance: f32,
    /// Curve: smoothing first, 0 to 1 (0.8 when omitted).
    #[serde(default = "half")]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub smooth: f32,
    /// Curve: a turn sharper than this many degrees stays a sharp corner.
    #[schemars(range(min = 20.0, max = 160.0))]
    pub corner_angle: Option<f32>,
    /// Draw it even though it is part of line art (an outline and the
    /// patches it parts), which vector.outlined draws as stacked pieces.
    #[serde(default)]
    pub force: bool,
    /// Curve: the scale, pixels, of the ripples ironed out (and of what
    /// counts as a corner) — 5 when omitted; 3 for fine detail, 8 for a
    /// big, rough picture.
    #[serde(default = "five_px")]
    #[schemars(range(min = 2.0, max = 16.0))]
    pub smoothness: f32,
}

fn five_px() -> f32 {
    5.0
}

impl DrawParams {
    fn picture(&self) -> Picture {
        Picture {
            doc: self.doc,
            source: self.source,
            rect: self.rect,
            colors: self.colors,
        }
    }
}

impl Validate for DrawParams {
    fn validate(&self) -> Result<(), CmdError> {
        if let Some(f) = &self.fill {
            parse_color("fill", f)?;
        }
        if self.objects.is_empty() && self.color.is_none() {
            return Err(CmdError::bad_param("objects", "object numbers or a color"));
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Drawn {
    pub doc: u32,
    pub layer: u32,
    /// The group it is in.
    pub group: u32,
    /// How it was drawn: a shape's kind, or "curve".
    pub drawn_as: String,
    /// How well the layer covers the objects (IoU), 0 to 1.
    pub score: f32,
    pub nodes: usize,
    pub bounds: Bounds,
    /// The shapes the objects make, the best first (to choose another).
    pub shapes: Vec<ShapeOut>,
}

static DRAW: CommandMeta = CommandMeta {
    id: "vector.draw",
    label_vi: "Vẽ đối tượng",
    label_en: "Draw Object",
    doc: "Draw objects of the picture (by number from vector.objects, or every object of a \
          colour) as one new vector layer, named, in the redraw's group (or a sub-group): as a \
          true shape (disc, ring, ellipse, star, polygon) or a smooth free curve with few nodes \
          that ignores jagged pixels; `as: auto` picks the shape when one fits (0.9 and up). Draw \
          back to front: each new layer goes on top. One undo step.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct DrawCmd;

/// A smooth free shape of a mask: every outline (holes kept), few nodes.
/// `thin`: the objects are lines a pixel or three wide (veins, outlines),
/// which the softening would rub out: traced closer, at a lower level.
fn curve(
    mask: &[u8],
    w: u32,
    h: u32,
    b: (u32, u32, u32, u32),
    p: &DrawParams,
    thin: bool,
) -> Option<PathData> {
    let field = objects::soft(mask, w, h);
    let scan = (
        b.0.saturating_sub(2),
        b.1.saturating_sub(2),
        (b.2 + 2).min(w),
        (b.3 + 2).min(h),
    );
    let opts = TraceOptions {
        threshold: Some(if thin { 40 } else { 110 }),
        tolerance: if thin {
            p.tolerance.min(0.5)
        } else {
            p.tolerance
        },
        smooth: if thin { p.smooth.min(0.4) } else { p.smooth },
        corner_angle: p.corner_angle.unwrap_or(70.0).max(55.0),
        min_area: 4.0,
        group_gap: Some(f32::MAX),
        hairlines: 1.0,
        // A redrawn object is smooth: ripples of a jagged picture shorter
        // than this are not its shape (thin lines are followed closer).
        reach: if thin { 3.0 } else { p.smoothness },
        ..TraceOptions::default()
    };
    let t = trace::trace(&field, w, h, scan, &opts).ok()?;
    let contours = t
        .objects
        .into_iter()
        .flat_map(|o| o.path.contours)
        .collect::<Vec<_>>();
    (!contours.is_empty()).then(|| PathData::new(contours, FillRule::EvenOdd))
}

/// The middle colour of the picture `page` (RGBA, the objects' page) under
/// the objects `ids`, channel by channel; `None` when none is there.
fn colour_under(objs: &Objects, ids: &[u32], page: &[u8]) -> Option<[u8; 3]> {
    let mut hist = [[0u32; 256]; 3];
    let mut n = 0u32;
    for (i, o) in objs.of.iter().enumerate() {
        if *o == 0 || !ids.contains(o) {
            continue;
        }
        let Some(p) = page.get(i * 4..i * 4 + 3) else {
            continue;
        };
        for k in 0..3 {
            hist[k][usize::from(p[k])] += 1;
        }
        n += 1;
    }
    if n == 0 {
        return None;
    }
    Some(std::array::from_fn(|k| {
        let mut seen = 0u32;
        let mut mid = 0u8;
        for (v, c) in hist[k].iter().enumerate() {
            seen += c;
            if seen * 2 >= n {
                mid = u8::try_from(v).unwrap_or(255);
                break;
            }
        }
        mid
    }))
}

impl Command for DrawCmd {
    type Params = DrawParams;
    type Output = Drawn;
    fn meta(&self) -> &'static CommandMeta {
        &DRAW
    }
    fn plan(&self, s: &mut Session<'_>, p: DrawParams) -> Result<Plan<Drawn>, CmdError> {
        let (doc, src_idx, _, objs) = cut(s, &p.picture())?;
        let ids = chosen(&objs, &p.objects, p.color.as_deref())?;
        if let Some(e) = super::vector_guard::letters_refused(s, doc, &objs, &ids) {
            return Err(e);
        }
        // Line art is drawn as stacked outlined pieces, not as a block and
        // a line laid on it: say how, unless told to go on.
        if !p.force
            && let Some((line, cells)) = outline_groups(&objs)
                .into_iter()
                .find(|(line, cells)| ids.contains(line) || ids.iter().any(|i| cells.contains(i)))
        {
            let mine: Vec<u32> = ids.iter().copied().filter(|i| cells.contains(i)).collect();
            let take = if mine.is_empty() { cells.clone() } else { mine };
            return Err(CmdError::new(
                ErrorCode::BadParams,
                format!(
                    "objects {ids:?} are line art: object {line} is an outline around {cells:?}. \
                     Draw them as stacked filled-and-stroked pieces with vector.outlined \
                     {{\"line\": {line}, \"cells\": {take:?}, \"name\": \"{}\"}} (cells: the \
                     patches of this one thing), not as a fill and a separate line. \
                     (\"force\": true draws them anyway.)",
                    p.name
                ),
            )
            .vi(format!(
                "Đây là hình có viền (nét {line} bao các mảng {cells:?}): vẽ bằng vector.outlined"
            )));
        }
        let (w, h) = (objs.w, objs.h);
        let b = objs
            .bounds(&ids)
            .ok_or_else(|| CmdError::internal("bounds"))?;
        let mask = objs.mask_in(&ids, b);
        let outline = objects::outline_of(&mask, w, h, b);
        let fits = objects::fits(&mask, w, b, outline.as_ref());
        // Mean width of the objects together.
        let thin = {
            let (a, o) =
                ids.iter()
                    .filter_map(|i| objs.get(*i))
                    .fold((0.0f32, 0.0f32), |acc, o| {
                        (
                            acc.0 + o.area as f32,
                            acc.1 + 2.0 * o.area as f32 / o.width.max(0.1),
                        )
                    });
            o > 0.0 && 2.0 * a / o < 3.5
        };
        let pick = |kind: &str| {
            fits.iter()
                .find(|(s, _)| shape_out(s, 0.0).kind == kind)
                .map(|(s, v)| (s.clone(), *v))
        };
        let shape = match p.draw_as {
            DrawAs::Auto => fits.first().filter(|(_, v)| *v >= 0.9).cloned(),
            DrawAs::Curve => None,
            DrawAs::Disc => pick("disc"),
            DrawAs::Ring => pick("ring"),
            DrawAs::Ellipse => pick("ellipse"),
            DrawAs::Star => pick("star"),
            DrawAs::Gear => pick("gear"),
            DrawAs::Polygon => pick("polygon"),
            DrawAs::RoundRect => pick("roundRect"),
            DrawAs::Triangle => pick("triangle"),
        };
        if shape.is_none() && !matches!(p.draw_as, DrawAs::Auto | DrawAs::Curve) {
            return Err(CmdError::new(
                ErrorCode::NotFound,
                "these objects make no such shape (see `shapes` of vector.fit)",
            )
            .vi("Các đối tượng này không thành hình đó; xem vector.fit"));
        }
        let (path, drawn_as) = match &shape {
            Some((sh, _)) => (sh.path(), shape_out(sh, 0.0).kind),
            None => (
                curve(&mask, w, h, b, &p, thin).ok_or_else(|| {
                    CmdError::new(ErrorCode::NotFound, "nothing to draw there")
                        .vi("Không vẽ được đối tượng này")
                })?,
                "curve".to_string(),
            ),
        };
        let score = objects::overlap(
            &path,
            &mask,
            w,
            (
                b.0.saturating_sub(3),
                b.1.saturating_sub(3),
                (b.2 + 3).min(w),
                (b.3 + 3).min(h),
            ),
        );
        let nodes = path.contours.iter().map(|c| c.nodes.len()).sum();
        let fill = match &p.fill {
            Some(f) => parse_color("fill", f)?,
            // The picture's own colour under the objects (the middle of
            // each channel): an object's palette colour can be far from it
            // (10/11: a yellow triangle drawn red, once the score compared
            // colours).
            None => {
                let page = page_pixels(s.canvas(Some(doc))?, src_idx);
                let c = colour_under(&objs, &ids, &page).unwrap_or_else(|| {
                    ids.iter()
                        .filter_map(|i| objs.get(*i))
                        .max_by_key(|o| o.area)
                        .map_or([0, 0, 0], |o| o.rgb)
                });
                [c[0], c[1], c[2], 255]
            }
        };
        let (layer, group, bounds) = change(s, doc, "Vẽ đối tượng", |canvas| {
            let stack = &mut canvas.layer_stack;
            let g = target_group(stack, p.into, p.group.as_deref(), src_idx, w, h)?;
            let layer = vector_layer(stack, path, fill, &p.name, w, h);
            let id = layer.id;
            let bounds = Bounds {
                x: layer.offset.0,
                y: layer.offset.1,
                w: layer.width,
                h: layer.height,
            };
            put_in(stack, layer, g);
            Ok((id, g, bounds))
        })?;
        s.notice(format!("AI vẽ: {}", p.name), format!("Drew {}", p.name));
        Ok(Plan::Done(Drawn {
            doc,
            layer,
            group,
            drawn_as,
            score: (score * 1000.0).round() / 1000.0,
            nodes,
            bounds,
            shapes: fits
                .iter()
                .take(3)
                .map(|(sh, v)| shape_out(sh, *v))
                .collect(),
        }))
    }
}

// ---- vector.clone ------------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CloneParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The picture layer; the active one (or the lowest picture layer)
    /// when omitted.
    pub source: Option<u32>,
    /// Only this part of the page (give the same on every command of one
    /// redraw).
    pub rect: Option<RectPx>,
    /// The most colours to tell apart besides the background, 2 to 16 (12
    /// when omitted). Give the same on every command of one redraw.
    #[schemars(range(min = 2, max = 16))]
    pub colors: Option<u8>,
    /// The layer drawn from object `from` (vector.draw's answer).
    pub layer: u32,
    /// The object that layer was drawn from.
    pub from: u32,
    /// The objects like it, each to get a copy.
    #[schemars(length(min = 1, max = 200))]
    pub to: Vec<u32>,
    /// The copies' name, numbered from `firstNumber` ("Bông lúa trái").
    #[schemars(length(min = 1, max = 100))]
    pub name: String,
    /// The first copy's number (2 when omitted: the drawn one is 1).
    pub first_number: Option<u32>,
}

impl CloneParams {
    fn picture(&self) -> Picture {
        Picture {
            doc: self.doc,
            source: self.source,
            rect: self.rect,
            colors: self.colors,
        }
    }
}

impl Validate for CloneParams {}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CopyMade {
    pub object: u32,
    pub layer: u32,
    pub name: String,
    /// How well the copy covers its object (IoU): below 0.8 it is not like
    /// enough; delete it and draw that object itself.
    pub score: f32,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Cloned {
    pub copies: Vec<CopyMade>,
}

static CLONE: CommandMeta = CommandMeta {
    id: "vector.clone",
    label_vi: "Nhân bản đối tượng",
    label_en: "Clone onto Objects",
    doc: "Copy a layer drawn from one object onto other objects like it (the grains of a wheat \
          ear, the petals of a flower): each copy turned, flipped and scaled to sit on its \
          object, in the same group, with how well it fits. Draw the best one carefully, then \
          clone it. One undo step.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct CloneCmd;

impl Command for CloneCmd {
    type Params = CloneParams;
    type Output = Cloned;
    fn meta(&self) -> &'static CommandMeta {
        &CLONE
    }
    fn plan(&self, s: &mut Session<'_>, p: CloneParams) -> Result<Plan<Cloned>, CmdError> {
        let (doc, _, _, objs) = cut(s, &p.picture())?;
        let from = chosen(&objs, &[p.from], None)?;
        let to = chosen(&objs, &p.to, None)?;
        let (w, h) = (objs.w, objs.h);
        let (object, fill, group) = {
            let canvas = s.canvas(Some(doc))?;
            let idx = iai_engine::layer_index(canvas, Some(p.layer))?;
            let l = canvas
                .layer_stack
                .layers
                .get(idx)
                .ok_or_else(|| CmdError::internal("layer"))?;
            let LayerType::Vector(VectorGeometry::Path(o)) = &l.layer_type else {
                return Err(bad(
                    "layer",
                    "a vector layer drawn by vector.draw",
                    "Layer này không phải layer vector",
                ));
            };
            // Part of the drawing, beside the picture: matched against the
            // picture where it was drawn (the copies land there and move
            // across with the rest).
            let mut o = o.clone();
            let sx = super::vector_beside::drawing_shift(canvas, p.layer);
            if sx != 0.0 {
                o.transform = AffineTransform::translate(-sx, 0.0).then(&o.transform);
            }
            let style = o.style;
            (o, style, l.parent_id)
        };
        let fa = objs
            .bounds(&from)
            .ok_or_else(|| CmdError::internal("bounds"))?;
        let from_mask = objs.mask(&from);
        let mut copies: Vec<(u32, PathData, f32)> = Vec::new();
        for &t in &to {
            let tb = objs
                .bounds(&[t])
                .ok_or_else(|| CmdError::internal("bounds"))?;
            let to_mask = objs.mask(&[t]);
            let around = (
                tb.0.saturating_sub(3),
                tb.1.saturating_sub(3),
                (tb.2 + 3).min(w),
                (tb.3 + 3).min(h),
            );
            let best = objects::similarity(&from_mask, fa, &to_mask, tb, w)
                .into_iter()
                .map(|m| {
                    let mut path = object.path.clone();
                    let full = m.then(&object.transform);
                    for c in &mut path.contours {
                        for n in &mut c.nodes {
                            n.anchor = full.apply_point(n.anchor);
                            n.in_handle = n.in_handle.map(|q| full.apply_point(q));
                            n.out_handle = n.out_handle.map(|q| full.apply_point(q));
                        }
                    }
                    // A flip turns the outline's direction; even-odd fills
                    // it the same.
                    let score = objects::overlap(&path, &to_mask, w, around);
                    (path, score)
                })
                .max_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((path, score)) = best {
                copies.push((t, path, score));
            }
        }
        let first = p.first_number.unwrap_or(2);
        let made = change(s, doc, "Nhân bản đối tượng", |canvas| {
            let stack = &mut canvas.layer_stack;
            let mut out = Vec::new();
            for (k, (t, path, score)) in copies.into_iter().enumerate() {
                let name = format!("{} {}", p.name, first + k as u32);
                let idx = stack.add_layer(w, h);
                let mut layer = stack.layers.remove(idx);
                let obj = VectorObjectData::new(path, fill, AffineTransform::IDENTITY);
                iai_vector::command_vector::apply_object_to_layer(&mut layer, obj);
                layer.name = name.clone();
                let id = layer.id;
                match group {
                    Some(g) => {
                        put_in(stack, layer, g);
                    }
                    None => {
                        let at = (idx).min(stack.layers.len());
                        stack.layers.insert(at, layer);
                    }
                }
                out.push(CopyMade {
                    object: t,
                    layer: id,
                    name,
                    score: (score * 1000.0).round() / 1000.0,
                });
            }
            Ok(out)
        })?;
        s.notice(
            format!("AI nhân bản: {}", p.name),
            format!("Cloned {}", p.name),
        );
        Ok(Plan::Done(Cloned { copies: made }))
    }
}

// ---- vector.text_arc -----------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TextArcParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The picture layer (for where the group goes); as for vector.objects.
    pub source: Option<u32>,
    /// The words, as the picture shows them (with their accents).
    #[schemars(length(min = 1, max = 200))]
    pub text: String,
    /// A font installed on this computer ("Arial", "Arial Black", "Tahoma",
    /// "Times New Roman", …): the nearest to the picture's.
    pub font: String,
    #[serde(default)]
    pub bold: bool,
    /// One face of the font by its style name ("Bold", "Black",
    /// "Condensed"; `text.fonts` lists them); `bold` takes the font's own
    /// bold face when it has one.
    #[schemars(length(min = 1, max = 100))]
    pub face: Option<String>,
    /// "#RRGGBB".
    pub color: String,
    /// The circle (vector.fit's `arc`): centre, the radius through the
    /// middle of the letters.
    pub cx: f32,
    pub cy: f32,
    pub r: f32,
    /// Where the words begin and end, degrees (0 right, 90 down): from
    /// `fromDeg` to `toDeg` clockwise when `toDeg` is larger (letters'
    /// tops outward, as along the top of a round logo), anticlockwise when
    /// smaller (tops inward, along the bottom).
    pub from_deg: f32,
    pub to_deg: f32,
    /// The capital letters' height in pixels (vector.fit's `thickness` for
    /// capitals).
    #[schemars(range(min = 2.0, max = 2000.0))]
    pub cap_height: f32,
    /// The group's name; "Chữ" when omitted.
    pub name: Option<String>,
    /// The redraw's group to put it in; «Vẽ lại vector» when omitted.
    pub into: Option<u32>,
}

impl Validate for TextArcParams {
    fn validate(&self) -> Result<(), CmdError> {
        parse_color("color", &self.color)?;
        if !(self.r.is_finite() && self.r > 1.0 && self.cx.is_finite() && self.cy.is_finite()) {
            return Err(CmdError::bad_param("r", "a circle on the page"));
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TextArced {
    pub doc: u32,
    /// The text layer: one, editable, set along the circle.
    pub group: u32,
    pub letters: usize,
    /// The font was found on this computer; else Arial stood in.
    pub font_found: bool,
    pub font_px: f32,
}

static TEXT_ARC: CommandMeta = CommandMeta {
    id: "vector.text_arc",
    label_vi: "Chữ chạy theo vòng",
    label_en: "Text on a Circle",
    doc: "Set words along a circle as ONE real, editable text layer on the circle, named for \
          the words (text.fit_to_path moves it along, lifts it or turns it over later): the \
          font named (nearest to the picture's), capitals as tall as `capHeight`, spread evenly \
          from `fromDeg` to `toDeg`. Take the circle and \
          angles from vector.fit's `arc` on the letters' objects; check with vector.look and \
          adjust r, the angles or the size. One undo step.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct TextArcCmd;

/// The ink box of an RGBA raster: (x0, y0, x1, y1).
fn ink_box(rgba: &[u8], w: u32, h: u32) -> Option<(u32, u32, u32, u32)> {
    let mut b = (u32::MAX, u32::MAX, 0, 0);
    for y in 0..h {
        for x in 0..w {
            if rgba
                .get(((y * w + x) * 4 + 3) as usize)
                .copied()
                .unwrap_or(0)
                > 100
            {
                b = (b.0.min(x), b.1.min(y), b.2.max(x + 1), b.3.max(y + 1));
            }
        }
    }
    (b.2 > b.0).then_some(b)
}

impl Command for TextArcCmd {
    type Params = TextArcParams;
    type Output = TextArced;
    fn meta(&self) -> &'static CommandMeta {
        &TEXT_ARC
    }
    fn plan(&self, s: &mut Session<'_>, p: TextArcParams) -> Result<Plan<TextArced>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        let colour = parse_color("color", &p.color)?;
        let family = TextFontFamily::from_storage_name(&format!("System:{}", p.font.trim()));
        let font_found = iai_text::text::installed(&family);
        let family = if font_found {
            family
        } else {
            TextFontFamily::from_storage_name("System:Arial")
        };
        let (family, bold, _) =
            iai_engine::cmds::text::choose_face(family, p.face.as_deref(), p.bold, false)?;
        let td = |content: &str, px: f32| TextData {
            content: content.to_string(),
            font_px: px,
            color: colour,
            font_family: family.clone(),
            bold,
            ..TextData::default()
        };
        // The size: an "H" measured at 100 px.
        let font_px = {
            let probe = td("H", 100.0);
            let (r, _) = iai_text::text::rasterize_placed(&probe)
                .ok_or_else(|| CmdError::internal("font"))?;
            let b =
                ink_box(&r.rgba, r.width, r.height).ok_or_else(|| CmdError::internal("font"))?;
            100.0 * p.cap_height / (b.3 - b.1).max(1) as f32
        };
        // The words' length set straight, to spread them over the arc.
        let straight = td(&p.text, font_px);
        let n = p.text.chars().count();
        let width = match (
            iai_text::text::caret_rect(&straight, 0),
            iai_text::text::caret_rect(&straight, n),
        ) {
            (Some(a), Some(b)) => b.x - a.x,
            _ => font_px * 0.6 * n as f32,
        };
        let span = p.to_deg - p.from_deg;
        let arc_len = span.abs().to_radians() * p.r;
        let gaps = n.saturating_sub(1).max(1) as f32;
        let tracking = ((arc_len - width) / gaps).clamp(-font_px * 0.2, font_px * 4.0);
        // Centred on the arc's middle; going back (toDeg smaller) is along
        // the bottom, turned over so it reads the right way up.
        let mid = (p.from_deg + span / 2.0).rem_euclid(360.0);
        let flip = span < 0.0;
        let steps = ((p.r * std::f32::consts::TAU / 1.5).ceil() as usize).clamp(64, 4096);
        let path = TextPath {
            points: (0..steps)
                .map(|k| {
                    let a = k as f32 / steps as f32 * std::f32::consts::TAU;
                    [p.cx + p.r * a.cos(), p.cy + p.r * a.sin()]
                })
                .collect(),
            closed: true,
            start: mid / 360.0,
            // The capitals' middle on the circle.
            offset: -p.cap_height / 2.0,
            flip,
            source: None,
            source_sig: 0,
        };
        let text = TextData {
            align: iai_doc::model::text::TextAlign::Center,
            tracking_px: tracking,
            path: Some(path),
            ..straight
        };
        let src_idx = {
            let canvas = s.canvas(Some(doc))?;
            source_index(canvas, p.source).unwrap_or(0)
        };
        let name = p.name.clone().unwrap_or_else(|| format!("Chữ: {}", p.text));
        let layer = change(s, doc, "Chữ chạy theo vòng", |canvas| {
            let (cw, ch) = (canvas.width, canvas.height);
            let main = target_group(&mut canvas.layer_stack, p.into, None, src_idx, cw, ch)?;
            let idx = canvas.layer_stack.add_layer(cw, ch);
            // The path is in page space: the text's anchor is the page's
            // corner.
            rasterize_into_layer(canvas, idx, (0, 0), text);
            let mut layer = canvas.layer_stack.layers.remove(idx);
            layer.name = name.clone();
            let id = layer.id;
            put_in(&mut canvas.layer_stack, layer, main);
            Ok(id)
        })?;
        s.notice(
            format!("AI viết chữ: {}", p.text),
            format!("Set text {}", p.text),
        );
        Ok(Plan::Done(TextArced {
            doc,
            group: layer,
            letters: p.text.chars().filter(|c| !c.is_whitespace()).count(),
            font_found,
            font_px: r1(font_px),
        }))
    }
}

// ---- vector.plan ---------------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PlanParams {
    /// The document drawn on (only said back; the plan is the window's).
    pub doc: Option<u32>,
    /// What will be drawn, in order, in the names the layers will have
    /// ("Vòng tròn viền", "Dải lá xanh", "Bông lúa trái 1–7", "Chữ"…).
    #[schemars(length(min = 1, max = 200))]
    pub items: Vec<String>,
}

impl Validate for PlanParams {}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Planned {
    pub items: usize,
}

static PLAN: CommandMeta = CommandMeta {
    id: "vector.plan",
    label_vi: "Lập danh sách vẽ",
    label_en: "Drawing Plan",
    doc: "Tell the person what will be drawn, in order (shown as a checklist in Nhờ AI làm; an \
          item is ticked when a layer or group of that name is made). Changes nothing.",
    effects: &[Effect::Query],
    featured: false,
};

pub struct PlanCmd;

impl Command for PlanCmd {
    type Params = PlanParams;
    type Output = Planned;
    fn meta(&self) -> &'static CommandMeta {
        &PLAN
    }
    fn plan(&self, _: &mut Session<'_>, p: PlanParams) -> Result<Plan<Planned>, CmdError> {
        Ok(Plan::Done(Planned {
            items: p.items.len(),
        }))
    }
}

#[cfg(test)]
mod tests;
