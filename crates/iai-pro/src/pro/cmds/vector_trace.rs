//! Redrawing a picture as vector shapes, for an agent to do as a designer
//! would ("Vẽ lại thành vector" in "Nhờ AI làm"):
//!
//! - `vector.trace` draws the ink of a picture layer (or a part of it) as
//!   editable vector layers in a new group, one per object; it says how
//!   symmetric each object is, so the agent can redraw it mirrored.
//! - `vector.check` measures a tracing against the picture: how much is
//!   right, where it is wrong, and (asked for) a tab showing it.
//! - `vector.nodes` reads and edits a vector layer's nodes: move, delete,
//!   corner or smooth, simplify.
//! - `vector.save` writes the vector layers as an SVG or a PDF.

use iai_doc::layer::{Layer, LayerType};
use iai_doc::vector::object::{VectorGeometry, VectorObjectData};
use iai_doc::vector::path::{Contour, Node, NodeKind, PathData};
use iai_doc::vector::style::VectorStyle;
use iai_engine::cmds::common::{Bounds, RectPx, parse_color};
use iai_engine::{
    CmdError, Command, CommandMeta, Effect, EngineEvent, ErrorCode, Plan, Session, Validate,
};
use iai_geom::geometry::Point;
use iai_geom::vector::affine::AffineTransform;
use iai_history::command::LayerStructureCommand;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::canvas::Canvas;
use crate::core::trace::{self, Mirror, TraceError, TraceOptions};

/// The group a tracing's layers are put in.
const GROUP_NAME: &str = "Vẽ lại vector";

fn bad(field: &str, en: &str, vi: &str) -> CmdError {
    CmdError::bad_param(field, en).vi(vi.to_string())
}

/// The picture layer to read: the one named, else the active one when it
/// holds pixels, else the lowest visible one that does.
pub(crate) fn source_index(canvas: &Canvas, source: Option<u32>) -> Result<usize, CmdError> {
    let stack = &canvas.layer_stack;
    let is_picture = |l: &Layer| l.is_raster() && !l.is_group();
    if let Some(id) = source {
        let idx = iai_engine::layer_index(canvas, Some(id))?;
        return match stack.layers.get(idx) {
            Some(l) if is_picture(l) => Ok(idx),
            _ => Err(bad(
                "source",
                "a picture layer (not a vector, text or group layer)",
                "Layer nguồn phải là layer ảnh (không phải vector, chữ hay nhóm)",
            )),
        };
    }
    // On a redraw sheet the original is always the picture read.
    if let Some(i) = super::vector_beside::sheet_picture(canvas) {
        return Ok(i);
    }
    if let Some(l) = stack.layers.get(stack.active_idx)
        && is_picture(l)
    {
        return Ok(stack.active_idx);
    }
    stack
        .layers
        .iter()
        .position(|l| is_picture(l) && l.visible)
        .ok_or_else(|| {
            CmdError::new(ErrorCode::NotFound, "no picture layer to trace")
                .vi("Không có layer ảnh nào để đồ thành vector")
        })
}

/// The source layer's pixels laid on the page (`width × height` RGBA,
/// transparent where it does not reach).
pub(crate) fn page_pixels(canvas: &Canvas, idx: usize) -> Vec<u8> {
    let (w, h) = (canvas.width as usize, canvas.height as usize);
    let mut page = vec![0u8; w * h * 4];
    let Some(layer) = canvas.layer_stack.layers.get(idx) else {
        return page;
    };
    let px = layer.flatten_tiles();
    let (lw, lh) = (layer.width as usize, layer.height as usize);
    let (ox, oy) = (layer.offset.0 as i64, layer.offset.1 as i64);
    for y in 0..lh {
        let py = oy + y as i64;
        if py < 0 || py >= h as i64 {
            continue;
        }
        for x in 0..lw {
            let pxx = ox + x as i64;
            if pxx < 0 || pxx >= w as i64 {
                continue;
            }
            let s = (y * lw + x) * 4;
            let d = (py as usize * w + pxx as usize) * 4;
            if let (Some(src), Some(dst)) = (px.get(s..s + 4), page.get_mut(d..d + 4)) {
                dst.copy_from_slice(src);
            }
        }
    }
    page
}

/// The part of the page to work on.
pub(crate) fn area(
    canvas: &Canvas,
    rect: Option<RectPx>,
) -> Result<(u32, u32, u32, u32), CmdError> {
    match rect {
        None => Ok((0, 0, canvas.width, canvas.height)),
        Some(r) => r.clipped(canvas.width, canvas.height).ok_or_else(|| {
            bad(
                "rect",
                "a rectangle on the page",
                "Vùng chọn nằm ngoài trang",
            )
        }),
    }
}

/// How symmetric an object is about its best axis.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Axis {
    /// The axis, in page pixels (an x for a vertical axis, a y for a
    /// horizontal one).
    pub at: f32,
    /// How well the two halves agree, 0 to 1; 0.8 and up is symmetric
    /// enough to redraw one half mirrored.
    pub score: f32,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Symmetry {
    /// Left and right mirrored.
    pub vertical: Option<Axis>,
    /// Top and bottom mirrored.
    pub horizontal: Option<Axis>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TracedObject {
    pub layer: u32,
    pub name: String,
    /// Its fill, "#RRGGBB".
    pub color: String,
    pub bounds: Bounds,
    pub nodes: usize,
    pub corners: usize,
    pub symmetry: Symmetry,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Traced {
    pub doc: u32,
    /// The group the vector layers are in.
    pub group: u32,
    /// The picture layer traced.
    pub source: u32,
    /// How it was traced: "ink" (one layer per object, dark on light) or
    /// "color" (one layer per colour, the largest at the bottom).
    pub mode: String,
    /// The colours found, the background first ("#RRGGBB"); colour mode.
    pub palette: Vec<String>,
    /// The ink level used (pass it to `vector.check`); ink mode.
    pub threshold: u8,
    /// Specks dropped (smaller than `minArea`); ink mode.
    pub specks: usize,
    pub objects: Vec<TracedObject>,
}

/// How a picture is traced.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TraceMode {
    /// Colour when the picture has colours (a logo), ink when it is dark on
    /// light (an ornament, a scan).
    #[default]
    Auto,
    /// Dark (or, with `invert`, light) ink: one layer per object.
    Ink,
    /// Its flat colours: one layer per colour.
    Color,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AxisKind {
    /// Left and right mirrored.
    Vertical,
    /// Top and bottom mirrored.
    Horizontal,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Keep {
    /// The left (or top) half is kept and mirrored onto the other.
    First,
    /// The right (or bottom) half.
    Second,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MirrorParams {
    pub axis: AxisKind,
    /// The axis in page pixels (as `vector.trace` reports it in `symmetry`).
    pub at: f32,
    #[serde(default = "first")]
    pub keep: Keep,
}

fn first() -> Keep {
    Keep::First
}

fn half() -> f32 {
    0.5
}

fn sixty() -> f32 {
    60.0
}

fn six() -> f32 {
    6.0
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TraceParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The picture layer to trace; the active one (or the lowest picture
    /// layer) when omitted.
    pub source: Option<u32>,
    /// Only this part of the page (to redraw one object again, with other
    /// settings). Ink outside it is not traced.
    pub rect: Option<RectPx>,
    /// Ink or colour; chosen from the picture when omitted.
    #[serde(default)]
    pub mode: TraceMode,
    /// Colour mode: the most colours to find besides the background, 2 to
    /// 16 (12 when omitted). Fewer merges near colours; more keeps shades
    /// apart.
    #[schemars(range(min = 2, max = 16))]
    pub colors: Option<u8>,
    /// Ink mode: the ink level of an edge, 1 to 254 (higher: thinner
    /// strokes); found from the picture when omitted.
    #[schemars(range(min = 1, max = 254))]
    pub threshold: Option<u8>,
    /// Light drawing on a dark ground.
    #[serde(default)]
    pub invert: bool,
    /// How far the curves may stray from the picture, in pixels: lower is
    /// closer and has more nodes.
    #[serde(default = "half")]
    #[schemars(range(min = 0.05, max = 10.0))]
    pub tolerance: f32,
    /// How much the outline is smoothed first, 0 to 1 (scans with ragged
    /// edges want more).
    #[serde(default = "half")]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub smooth: f32,
    /// A turn sharper than this many degrees is kept as a sharp corner:
    /// lower keeps more corners.
    #[serde(default = "sixty")]
    #[schemars(range(min = 20.0, max = 160.0))]
    pub corner_angle: f32,
    /// Specks and holes smaller than this (square pixels) are dropped.
    #[serde(default = "six")]
    #[schemars(range(min = 0.0, max = 100000.0))]
    pub min_area: f32,
    /// Pieces closer than this (pixels) make one object; 1.5 % of the
    /// area's diagonal when omitted.
    #[schemars(range(min = 0.0, max = 10000.0))]
    pub group_gap: Option<f32>,
    /// Faint thin lines are strengthened so they are not lost.
    #[serde(default = "yes")]
    pub hairlines: bool,
    /// Mirror one half over the other before tracing, for a symmetric
    /// drawing that should come out exactly symmetric.
    pub mirror: Option<MirrorParams>,
    /// Ink mode: the fill, "#RRGGBB"; the picture's own colour of each
    /// object when omitted (near black becomes black).
    pub fill: Option<String>,
    /// Put the layers into this group (a tracing's group, say) instead of a
    /// new one.
    pub into: Option<u32>,
    /// The layers' name, numbered; "Hình" when omitted.
    #[schemars(length(min = 1, max = 100))]
    pub name: Option<String>,
}

impl Validate for TraceParams {
    fn validate(&self) -> Result<(), CmdError> {
        if let Some(f) = &self.fill {
            parse_color("fill", f)?;
        }
        if let Some(m) = &self.mirror
            && !m.at.is_finite()
        {
            return Err(CmdError::bad_param("mirror.at", "a number"));
        }
        Ok(())
    }
}

static TRACE: CommandMeta = CommandMeta {
    id: "vector.trace",
    label_vi: "Vẽ lại thành vector",
    label_en: "Trace to Vector",
    doc: "Redraw a picture layer (a scan, a photo of a drawing, a logo) as editable vector \
          layers in a new group above it: sharp corners kept sharp, curves smooth, holes kept, \
          specks dropped. A picture of colours (a logo) is traced in colour, one layer per colour \
          stacked largest first; dark ink on light, one layer per object (`mode` says which was \
          used). Each layer says how symmetric it is (`symmetry`: an axis and a score; 0.8 and up \
          is symmetric): redraw a symmetric ornament with `rect` around it and `mirror`, after \
          deleting its first tracing. Judge the result with `vector.check`. One undo step.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct TraceCmd;

/// The colour of the ink inside `b` (page pixels), from the picture.
fn ink_colour(
    page: &[u8],
    field: &[u8],
    w: u32,
    b: (u32, u32, u32, u32),
    threshold: u8,
) -> [u8; 4] {
    let (mut r, mut g, mut bl, mut n) = (0u64, 0u64, 0u64, 0u64);
    for y in b.1..b.3 {
        for x in b.0..b.2 {
            let i = y as usize * w as usize + x as usize;
            if field.get(i).copied().unwrap_or(0) <= threshold {
                continue;
            }
            if let Some(p) = page.get(i * 4..i * 4 + 4) {
                r += u64::from(p[0]);
                g += u64::from(p[1]);
                bl += u64::from(p[2]);
                n += 1;
            }
        }
    }
    if n == 0 {
        return [0, 0, 0, 255];
    }
    let c = [(r / n) as u8, (g / n) as u8, (bl / n) as u8];
    let (hi, lo) = (
        c.iter().max().copied().unwrap_or(0),
        c.iter().min().copied().unwrap_or(0),
    );
    // Ink drawn black reads a little grey off a scan or a JPEG.
    if hi < 72 && hi - lo < 24 {
        [0, 0, 0, 255]
    } else {
        [c[0], c[1], c[2], 255]
    }
}

fn pixel_box(b: (f32, f32, f32, f32), w: u32, h: u32) -> (u32, u32, u32, u32) {
    let x0 = b.0.floor().max(0.0) as u32;
    let y0 = b.1.floor().max(0.0) as u32;
    let x1 = (b.2.ceil().max(0.0) as u32).min(w);
    let y1 = (b.3.ceil().max(0.0) as u32).min(h);
    (x0.min(x1), y0.min(y1), x1, y1)
}

/// The prepared ink of the source: the field `vector.trace` reads.
fn prepared_field(
    page: &[u8],
    w: u32,
    h: u32,
    scan: (u32, u32, u32, u32),
    invert: bool,
    hairlines: bool,
) -> Vec<u8> {
    let mut field = trace::ink_field(page, invert);
    if hairlines {
        trace::keep_hairlines(&mut field, w, h, scan, TraceOptions::default().hairlines);
    }
    field
}

/// A shape to lay as a layer: what both modes come to.
struct Piece {
    path: PathData,
    bounds: (f32, f32, f32, f32),
    nodes: usize,
    corners: usize,
    fill: [u8; 4],
    name: String,
    symmetry: [Option<(f32, f32)>; 2],
}

fn hex(c: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2])
}

fn trace_error(e: TraceError) -> CmdError {
    match e {
        TraceError::Nothing => CmdError::new(ErrorCode::NotFound, "no ink to trace there").vi(
            "Không thấy nét nào để đồ ở đó (thử đổi threshold, hoặc invert nếu nét sáng trên nền tối)",
        ),
        TraceError::TooMany(n) => CmdError::new(
            ErrorCode::TooLarge,
            format!(
                "{n} outlines: a photo or noise, not a drawing (raise minArea, clean the picture, \
                 or trace a smaller rect)"
            ),
        )
        .vi(format!(
            "{n} đường viền: ảnh chụp hoặc nhiễu chứ không phải hình vẽ (tăng minArea, làm sạch \
             ảnh, hoặc đồ từng vùng nhỏ)"
        )),
    }
}

/// What a tracing came to, before it is laid in the document.
struct Outcome {
    pieces: Vec<Piece>,
    colour: bool,
    palette: Vec<String>,
    threshold: u8,
    specks: usize,
    source_idx: usize,
}

/// What the tracing reads, copied out of the document.
struct Source {
    page: Vec<u8>,
    w: u32,
    h: u32,
    scan: (u32, u32, u32, u32),
    idx: usize,
}

fn read_source(canvas: &Canvas, p: &TraceParams) -> Result<Source, CmdError> {
    let idx = source_index(canvas, p.source)?;
    Ok(Source {
        scan: area(canvas, p.rect)?,
        w: canvas.width,
        h: canvas.height,
        page: page_pixels(canvas, idx),
        idx,
    })
}

fn trace_source(src: &Source, p: &TraceParams) -> Result<Outcome, CmdError> {
    let fill = p
        .fill
        .as_deref()
        .map(|f| parse_color("fill", f))
        .transpose()?;
    let (page, w, h, scan, idx) = (&src.page, src.w, src.h, src.scan, src.idx);
    let mirror = p.mirror.map(|m| Mirror {
        vertical: matches!(m.axis, AxisKind::Vertical),
        at: m.at,
        keep_first: matches!(m.keep, Keep::First),
    });
    let opts = TraceOptions {
        threshold: p.threshold,
        invert: p.invert,
        tolerance: p.tolerance,
        smooth: p.smooth,
        corner_angle: p.corner_angle,
        min_area: p.min_area,
        group_gap: p.group_gap,
        mirror,
        hairlines: if p.hairlines {
            TraceOptions::default().hairlines
        } else {
            1.0
        },
        ..TraceOptions::default()
    };
    let palette = match p.mode {
        TraceMode::Ink => None,
        TraceMode::Auto | TraceMode::Color => {
            let max = usize::from(p.colors.unwrap_or(12));
            trace::color::palette(page, w, scan, max)
                .filter(|pal| p.mode == TraceMode::Color || (!pal.is_ink() && !p.invert))
        }
    };
    if let Some(pal) = palette {
        let shapes = trace::trace_colours(page, w, h, scan, &opts, &pal).map_err(trace_error)?;
        let pieces = shapes
            .into_iter()
            .enumerate()
            .map(|(k, c)| Piece {
                name: format!(
                    "{} {} {}",
                    p.name.as_deref().unwrap_or("Màu"),
                    k + 1,
                    hex(c.rgb)
                ),
                fill: [c.rgb[0], c.rgb[1], c.rgb[2], 255],
                path: c.path,
                bounds: c.bounds,
                nodes: c.nodes,
                corners: c.corners,
                symmetry: c.symmetry,
            })
            .collect();
        return Ok(Outcome {
            pieces,
            colour: true,
            palette: pal.all().into_iter().map(hex).collect(),
            threshold: 0,
            specks: 0,
            source_idx: idx,
        });
    }
    let mut field = prepared_field(page, w, h, scan, p.invert, p.hairlines);
    let unmirrored = field.clone();
    if let Some(m) = mirror {
        trace::apply_mirror(&mut field, w, scan, m);
    }
    let traced = trace::trace(&field, w, h, scan, &opts).map_err(trace_error)?;
    let base = p.name.as_deref().unwrap_or("Hình");
    let pieces = traced
        .objects
        .into_iter()
        .enumerate()
        .map(|(k, o)| {
            let b = pixel_box(o.bounds, w, h);
            let pad = (
                b.0.saturating_sub(2),
                b.1.saturating_sub(2),
                (b.2 + 2).min(w),
                (b.3 + 2).min(h),
            );
            Piece {
                fill: fill.unwrap_or_else(|| ink_colour(page, &unmirrored, w, b, traced.threshold)),
                name: format!("{base} {}", k + 1),
                symmetry: [
                    trace::symmetry(&unmirrored, w, pad, true),
                    trace::symmetry(&unmirrored, w, pad, false),
                ],
                path: o.path,
                bounds: o.bounds,
                nodes: o.nodes,
                corners: o.corners,
            }
        })
        .collect();
    Ok(Outcome {
        pieces,
        colour: false,
        palette: Vec::new(),
        threshold: traced.threshold,
        specks: traced.specks,
        source_idx: idx,
    })
}

impl Command for TraceCmd {
    type Params = TraceParams;
    type Output = Traced;
    fn meta(&self) -> &'static CommandMeta {
        &TRACE
    }
    fn plan(&self, s: &mut Session<'_>, p: TraceParams) -> Result<Plan<Traced>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        let (src, source_id) = {
            let canvas = s.canvas(Some(doc))?;
            // On a redraw sheet the drawing is built, not traced: a colour
            // tracing of a star or a rainbow comes out jagged and in pieces.
            if !matches!(p.mode, TraceMode::Ink) && super::vector_beside::is_beside(canvas) {
                return Err(colour_trace_refused());
            }
            let src = read_source(canvas, &p)?;
            let id = canvas.layer_stack.layers.get(src.idx).map_or(0, |l| l.id);
            (src, id)
        };
        // Ink traced on a sheet: not over letters (G2).
        if s.source() == iai_engine::Source::Agent
            && super::vector_beside::is_beside(s.canvas(Some(doc))?)
        {
            let picture = super::vector_draw::Picture {
                doc: Some(doc),
                source: p.source,
                rect: None,
                colors: None,
            };
            if let Ok((_, _, _, objs)) = super::vector_draw::cut(s, &picture) {
                let area = match p.rect {
                    Some(r) => (
                        r.x.max(0) as u32,
                        r.y.max(0) as u32,
                        (r.x.max(0) as u32).saturating_add(r.w),
                        (r.y.max(0) as u32).saturating_add(r.h),
                    ),
                    None => (0, 0, objs.w, objs.h),
                };
                let ids = crate::core::trace::letters::objects_in(&objs, area);
                if let Some(e) = super::vector_guard::letters_refused(s, doc, &objs, &ids) {
                    return Err(e);
                }
            }
        }
        // A large logo in colour takes seconds: on a worker, the window
        // going on meanwhile.
        Ok(Plan::Job(iai_engine::Job {
            doc: Some(doc),
            label_vi: "Vẽ lại thành vector".to_string(),
            work: Box::new(move |cx| {
                cx.progress(0.1, "Đang vẽ lại thành vector…".to_string());
                let out = trace_source(&src, &p)?;
                Ok(Box::new(move |s: &mut Session<'_>| {
                    lay(s, doc, source_id, &p, out)
                }))
            }),
        }))
    }
}

fn colour_trace_refused() -> CmdError {
    CmdError::new(
        ErrorCode::BadParams,
        "colour tracing is off on a redraw sheet: build it instead. Run vector.objects, then \
         vector.fit on the objects: circles, rings, stars, polygons, rainbow bands (kind \"arc\") \
         → vector.build; a row of stars → build one, then vector.repeat / vector.grid / \
         vector.clone; colour that shades from one tone to another → vector.gradient (or \
         vector.freeform); outlined cartoon art → vector.outlined; a small detailed \
         illustration → generate a clean picture of it and vector.place_art. Only mode \"ink\" \
         (a black-and-white ornament, with mirror) may be traced here.",
    )
    .vi("Tờ vẽ lại không dò màu điểm ảnh: hãy dựng hình chuẩn".to_string())
}

/// Lay a tracing in the document: its layers in a new group above the
/// picture (or in `into`), one undo step.
fn lay(
    s: &mut Session<'_>,
    doc: u32,
    source_id: u32,
    p: &TraceParams,
    mut out: Outcome,
) -> Result<Traced, CmdError> {
    {
        let canvas = s.canvas_mut(Some(doc))?;
        let (cw, ch) = (canvas.width, canvas.height);
        out.source_idx = iai_engine::layer_index(canvas, Some(source_id))?;
        let into = match p.into {
            Some(g) => {
                let gi = iai_engine::layer_index(canvas, Some(g))?;
                if !canvas
                    .layer_stack
                    .layers
                    .get(gi)
                    .is_some_and(Layer::is_group)
                {
                    return Err(bad(
                        "into",
                        "a group layer",
                        "«into» phải là một nhóm layer",
                    ));
                }
                Some(g)
            }
            None => None,
        };
        let mut cmd =
            LayerStructureCommand::capture_before("Vẽ lại vector", &canvas.layer_stack, cw, ch);
        let stack = &mut canvas.layer_stack;
        stack.active_idx = out.source_idx;
        for l in stack.layers.iter_mut() {
            l.selected = false;
        }
        // Each new layer goes above the last: the first piece (the largest
        // colour) ends at the bottom.
        let mut made: Vec<(u32, &Piece)> = Vec::new();
        for piece in &out.pieces {
            let style = VectorStyle::from_shape_fields(true, piece.fill, 0.0, [0, 0, 0, 0]);
            let object =
                VectorObjectData::new(piece.path.clone(), style, AffineTransform::IDENTITY);
            let idx = stack.add_layer(cw, ch);
            let mut layer = stack.layers.remove(idx);
            iai_vector::command_vector::apply_object_to_layer(&mut layer, object);
            layer.name = piece.name.clone();
            let at = match into {
                Some(g) => {
                    // Inside the group, above what is there (or above the
                    // layer just added).
                    layer.parent_id = Some(g);
                    match made.last() {
                        Some((prev, _)) => stack
                            .layers
                            .iter()
                            .position(|l| l.id == *prev)
                            .map_or(idx.min(stack.layers.len()), |i| i + 1),
                        None => stack
                            .layers
                            .iter()
                            .position(|l| l.id == g)
                            .unwrap_or(idx.min(stack.layers.len())),
                    }
                }
                None => {
                    layer.selected = true;
                    idx.min(stack.layers.len())
                }
            };
            made.push((layer.id, piece));
            stack.layers.insert(at, layer);
            stack.active_idx = at;
        }
        let group = match into {
            Some(g) => g,
            None => {
                let gi = stack
                    .create_group_from_selected(cw, ch)
                    .ok_or_else(|| CmdError::internal("group"))?;
                let g = stack
                    .layers
                    .get_mut(gi)
                    .ok_or_else(|| CmdError::internal("group"))?;
                g.name = GROUP_NAME.to_string();
                g.id
            }
        };
        cmd.capture_after(&canvas.layer_stack, cw, ch);
        canvas.record(Box::new(cmd));
        canvas.layer_revision = canvas.layer_revision.saturating_add(1);
        canvas.flatten_full();
        let axis = |a: Option<(f32, f32)>| {
            a.map(|(at, score)| Axis {
                at: (at * 2.0).round() / 2.0,
                score: (score * 1000.0).round() / 1000.0,
            })
        };
        let objects = made
            .into_iter()
            .map(|(layer, piece)| {
                let b = pixel_box(piece.bounds, cw, ch);
                TracedObject {
                    layer,
                    name: piece.name.clone(),
                    color: hex([piece.fill[0], piece.fill[1], piece.fill[2]]),
                    bounds: Bounds {
                        x: b.0 as i32,
                        y: b.1 as i32,
                        w: b.2.saturating_sub(b.0).max(1),
                        h: b.3.saturating_sub(b.1).max(1),
                    },
                    nodes: piece.nodes,
                    corners: piece.corners,
                    symmetry: Symmetry {
                        vertical: axis(piece.symmetry[0]),
                        horizontal: axis(piece.symmetry[1]),
                    },
                }
            })
            .collect::<Vec<_>>();
        s.emit(EngineEvent::Structure { doc });
        let said = if out.colour {
            format!("Đã vẽ lại thành vector: {} màu", objects.len())
        } else {
            format!("Đã vẽ lại {} hình thành vector", objects.len())
        };
        s.notice(said, format!("Traced {} layers", objects.len()));
        Ok(Traced {
            doc,
            group,
            source: source_id,
            mode: if out.colour { "color" } else { "ink" }.to_string(),
            palette: out.palette,
            threshold: out.threshold,
            specks: out.specks,
            objects,
        })
    }
}

// ---- check -----------------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CheckParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The picture layer traced (as `vector.trace` reports it); as for
    /// `vector.trace` when omitted.
    pub source: Option<u32>,
    /// The tracing: a group (its vector layers) or vector layers; every
    /// visible vector layer when omitted.
    #[schemars(length(min = 1, max = 5000))]
    pub layers: Option<Vec<u32>>,
    /// Only this part of the page.
    pub rect: Option<RectPx>,
    /// The ink level the tracing used (`vector.trace` reports it).
    #[schemars(range(min = 1, max = 254))]
    pub threshold: Option<u8>,
    #[serde(default)]
    pub invert: bool,
    /// As `vector.trace` was told.
    #[serde(default = "yes")]
    pub hairlines: bool,
    /// Also open a tab showing where they differ, enlarged: the picture
    /// faded, and in red what the tracing misses, adds or colours wrong.
    /// Look at it with the preview, then close it (doc.close, discard).
    #[serde(default)]
    pub diff: bool,
}

impl Validate for CheckParams {}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Cell {
    pub bounds: Bounds,
    /// Pixels of ink the tracing misses there.
    pub missing: u64,
    /// Pixels it adds.
    pub extra: u64,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LayerScore {
    pub layer: u32,
    pub name: String,
    /// Percent right around this layer's object.
    pub percent: f32,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ColourFix {
    pub bounds: Bounds,
    /// The picture's colour where the two differ.
    pub picture: String,
    /// The drawing's colour there.
    pub drawing: String,
    /// The drawing's top layer there, if any.
    pub layer: Option<u32>,
    pub name: Option<String>,
}

/// The layers most to blame (kept to this many in the answer).
const LAYERS_SHOWN: usize = 20;
/// The colour cells explained.
const FIXES_SHOWN: usize = 8;

/// Where the colour of `cell` is wrong: the mean picture and drawing
/// colours over the pixels that differ, and the top layer drawn there.
fn colour_fix(
    names: &[(usize, u32, String)],
    page: &[u8],
    laid: &[u8],
    w: u32,
    cell: (u32, u32, u32),
    boxes: &[(usize, (u32, u32, u32, u32))],
) -> Option<ColourFix> {
    let (x0, y0, size) = cell;
    let h = (laid.len() / 3 / w.max(1) as usize) as u32;
    let (mut a, mut b, mut n) = ([0u64; 3], [0u64; 3], 0u64);
    for y in y0..(y0 + size).min(h) {
        for x in x0..(x0 + size).min(w) {
            let i = y as usize * w as usize + x as usize;
            let (Some(p), Some(q)) = (page.get(i * 4..i * 4 + 3), laid.get(i * 3..i * 3 + 3))
            else {
                continue;
            };
            let d: i32 = (0..3)
                .map(|k| (i32::from(p[k]) - i32::from(q[k])).pow(2))
                .sum();
            if d > 70 * 70 {
                for k in 0..3 {
                    a[k] += u64::from(p[k]);
                    b[k] += u64::from(q[k]);
                }
                n += 1;
            }
        }
    }
    if n == 0 {
        return None;
    }
    let hex = |c: [u64; 3]| format!("#{:02X}{:02X}{:02X}", c[0] / n, c[1] / n, c[2] / n);
    let (cx, cy) = (x0 + size / 2, y0 + size / 2);
    let top = boxes
        .iter()
        .filter(|(_, bx)| cx >= bx.0 && cx < bx.2 && cy >= bx.1 && cy < bx.3)
        .map(|(i, _)| *i)
        .max()
        .and_then(|i| names.iter().find(|n| n.0 == i));
    Some(ColourFix {
        bounds: Bounds {
            x: x0 as i32,
            y: y0 as i32,
            w: size,
            h: size,
        },
        picture: hex(a),
        drawing: hex(b),
        layer: top.map(|l| l.1),
        name: top.map(|l| l.2.clone()),
    })
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Checked {
    /// Percent of the ink drawn right (an edge a fraction of a pixel off
    /// does not count against it): 99 and up is close, below 97 has pieces
    /// missing or added.
    pub percent: f32,
    /// Pixel-strict agreement, percent (edges count): telling only on a
    /// large, sharp picture.
    pub strict_percent: f32,
    pub missing: u64,
    pub extra: u64,
    /// Pixels of ink in the picture.
    pub ink: u64,
    /// Percent of the coloured pixels (the picture's and the tracing's)
    /// that have the right colour within a pixel: below 97 a colour is
    /// missing, merged into another or wrong. Pay it no mind when the
    /// person asked for other colours.
    pub color_percent: f32,
    /// Where the colour is most wrong.
    pub color_worst: Vec<Cell>,
    /// Where the ink is most wrong.
    pub worst: Vec<Cell>,
    /// The layers, worst first: the 20 worst (a periodic table had 646,
    /// and the answer was cut off on its way to the agent, 09/11).
    pub layers: Vec<LayerScore>,
    /// How many layers were measured.
    pub layer_count: usize,
    /// On a redraw sheet, where the colour is most wrong: the picture's
    /// colour and the drawing's there, and the drawing's top layer there
    /// (none: nothing is drawn there yet). Fix those first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub color_fixes: Vec<ColourFix>,
    /// The tab showing the difference, when asked for.
    pub diff_doc: Option<u32>,
    /// On a redraw sheet: the places on the picture the drawing has not
    /// covered yet, worst first (build what is there).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub uncovered: Vec<Bounds>,
    /// What to do next, in a word.
    pub verdict: String,
}

static CHECK: CommandMeta = CommandMeta {
    id: "vector.check",
    label_vi: "So vector với ảnh gốc",
    label_en: "Check Tracing",
    doc: "Measure a tracing (vector layers) against the picture it was traced from: the percent \
          of ink drawn right and of colour right, the cells most wrong, each layer's own score, \
          and (with `diff`) a tab showing what is wrong in red over the picture, enlarged (a new \
          tab, behind). Changes nothing in the document.",
    effects: &[Effect::Query, Effect::Edit],
    featured: false,
};

pub struct CheckCmd;

/// The vector layers named (a group: its vector layers), or every visible
/// vector layer; on a redraw sheet its text and placed pictures too.
pub(crate) fn tracing_layers(canvas: &Canvas, ids: Option<&[u32]>) -> Result<Vec<usize>, CmdError> {
    let stack = &canvas.layer_stack;
    let sheet = super::vector_beside::is_beside(canvas);
    let is_vector = |l: &Layer| {
        matches!(l.layer_type, LayerType::Vector(_))
            || (sheet
                && (matches!(l.layer_type, LayerType::Text(_))
                    || super::vector_beside::is_placed_art(l)))
    };
    let mut out = Vec::new();
    match ids {
        None => {
            for (i, l) in stack.layers.iter().enumerate() {
                if is_vector(l) && stack.is_effectively_visible(i) {
                    out.push(i);
                }
            }
        }
        Some(ids) => {
            for &id in ids {
                let idx = iai_engine::layer_index(canvas, Some(id))?;
                let Some(l) = stack.layers.get(idx) else {
                    continue;
                };
                if l.is_group() {
                    for c in stack.group_member_range(idx) {
                        if stack.layers.get(c).is_some_and(&is_vector) {
                            out.push(c);
                        }
                    }
                } else if is_vector(l) {
                    out.push(idx);
                }
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    if out.is_empty() {
        return Err(
            CmdError::new(ErrorCode::NotFound, "no vector layers to check")
                .vi("Không có layer vector nào để so"),
        );
    }
    Ok(out)
}

/// The drawing's layers copied off the page (their pixels, and where they
/// lie over the picture they redraw), so what is measured of them can be
/// worked out off the window's thread.
pub(crate) struct Laid {
    w: u32,
    h: u32,
    /// Each layer: its index in the stack, pixels, size and place.
    layers: Vec<(usize, Vec<u8>, u32, u32, i64, i64)>,
}

impl Laid {
    pub(crate) fn of(canvas: &Canvas, layers: &[usize]) -> Self {
        Self {
            w: canvas.width,
            h: canvas.height,
            layers: layers
                .iter()
                .filter_map(|&i| {
                    let l = canvas.layer_stack.layers.get(i)?;
                    // A layer of the drawing is laid over the picture it
                    // redraws.
                    let back = super::vector_beside::drawing_shift(canvas, l.id) as i64;
                    Some((
                        i,
                        l.flatten_tiles(),
                        l.width,
                        l.height,
                        i64::from(l.offset.0) - back,
                        i64::from(l.offset.1),
                    ))
                })
                .collect(),
        }
    }

    /// Their coverage over the page (alpha, the most of them), and each
    /// one's box where it has pixels.
    pub(crate) fn coverage(&self) -> (Vec<u8>, Vec<(usize, (u32, u32, u32, u32))>) {
        let (w, h) = (self.w, self.h);
        let mut cov = vec![0u8; w as usize * h as usize];
        let mut boxes = Vec::new();
        for (i, px, lw, lh, ox, oy) in &self.layers {
            let (lw, lh) = (i64::from(*lw), i64::from(*lh));
            let mut b = (u32::MAX, u32::MAX, 0u32, 0u32);
            for y in 0..lh {
                let py = oy + y;
                if py < 0 || py >= i64::from(h) {
                    continue;
                }
                for x in 0..lw {
                    let pxx = ox + x;
                    if pxx < 0 || pxx >= i64::from(w) {
                        continue;
                    }
                    let a = px
                        .get(((y * lw + x) * 4 + 3) as usize)
                        .copied()
                        .unwrap_or(0);
                    if a == 0 {
                        continue;
                    }
                    let d = py as usize * w as usize + pxx as usize;
                    if let Some(c) = cov.get_mut(d) {
                        *c = (*c).max(a);
                    }
                    let (px_, py_) = (pxx as u32, py as u32);
                    b = (
                        b.0.min(px_),
                        b.1.min(py_),
                        b.2.max(px_ + 1),
                        b.3.max(py_ + 1),
                    );
                }
            }
            if b.2 > b.0 {
                boxes.push((*i, b));
            }
        }
        (cov, boxes)
    }

    /// Them laid in their order (the lowest first) on the background
    /// colour: RGB, the whole page.
    pub(crate) fn colours(&self, background: [u8; 3]) -> Vec<u8> {
        let (w, h) = (self.w as usize, self.h as usize);
        let mut page: Vec<f32> = (0..w * h).flat_map(|_| background.map(f32::from)).collect();
        for (_, px, lw, lh, ox, oy) in &self.layers {
            let (lw, lh) = (i64::from(*lw), i64::from(*lh));
            for y in 0..lh {
                let py = oy + y;
                if py < 0 || py >= h as i64 {
                    continue;
                }
                for x in 0..lw {
                    let pxx = ox + x;
                    if pxx < 0 || pxx >= w as i64 {
                        continue;
                    }
                    let s = ((y * lw + x) * 4) as usize;
                    let Some(src) = px.get(s..s + 4) else {
                        continue;
                    };
                    let a = f32::from(src[3]) / 255.0;
                    if a <= 0.0 {
                        continue;
                    }
                    let d = (py as usize * w + pxx as usize) * 3;
                    if let Some(dst) = page.get_mut(d..d + 3) {
                        for k in 0..3 {
                            dst[k] = dst[k] * (1.0 - a) + f32::from(src[k]) * a;
                        }
                    }
                }
            }
        }
        page.into_iter()
            .map(|v| v.round().clamp(0.0, 255.0) as u8)
            .collect()
    }
}

fn percent(v: f32) -> f32 {
    (v * 1000.0).round() / 10.0
}

impl Command for CheckCmd {
    type Params = CheckParams;
    type Output = Checked;
    fn meta(&self) -> &'static CommandMeta {
        &CHECK
    }
    fn plan(&self, s: &mut Session<'_>, p: CheckParams) -> Result<Plan<Checked>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        // Copied off the page here; measured on a worker (the window held
        // 0.3 s each time on a busy sheet, 10/11).
        let (page, laid_layers, names, sheet, asked, w, h) = {
            let canvas = s.canvas(Some(doc))?;
            let src = source_index(canvas, p.source)?;
            let layers = tracing_layers(canvas, p.layers.as_deref())?;
            let names: Vec<(usize, u32, String)> = layers
                .iter()
                .filter_map(|&i| {
                    canvas
                        .layer_stack
                        .layers
                        .get(i)
                        .map(|l| (i, l.id, l.name.clone()))
                })
                .collect();
            let asked = match p.rect {
                Some(_) => Some(area(canvas, p.rect)?),
                None => None,
            };
            (
                page_pixels(canvas, src),
                Laid::of(canvas, &layers),
                names,
                super::vector_beside::layout(canvas),
                asked,
                canvas.width,
                canvas.height,
            )
        };
        Ok(Plan::Job(iai_engine::Job {
            doc: Some(doc),
            label_vi: "Đang so vector với ảnh gốc".into(),
            work: Box::new(move |cx| {
                cx.progress(0.1, "Đang so vector với ảnh gốc…");
                let (drawn, boxes) = laid_layers.coverage();
                let scan = match (asked, sheet) {
                    (Some(a), _) => a,
                    // On a sheet: the whole picture, drawn or not.
                    (None, Some(at)) => (
                        at.x.max(0) as u32,
                        at.y.max(0) as u32,
                        ((at.x + at.w as i32).max(0) as u32).min(w),
                        ((at.y + at.h as i32).max(0) as u32).min(h),
                    ),
                    (None, None) => {
                        // Where the tracing is, and a little around it.
                        let b = boxes.iter().fold((u32::MAX, u32::MAX, 0, 0), |a, (_, b)| {
                            (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3))
                        });
                        if b.2 <= b.0 {
                            (0, 0, w, h)
                        } else {
                            (
                                b.0.saturating_sub(8),
                                b.1.saturating_sub(8),
                                (b.2 + 8).min(w),
                                (b.3 + 8).min(h),
                            )
                        }
                    }
                };
                let field = prepared_field(&page, w, h, scan, p.invert, p.hairlines);
                let threshold = p.threshold.unwrap_or_else(|| trace::otsu(&field, w, scan));
                let all = trace::check(&field, &drawn, w, scan, threshold);
                let background = trace::color::palette(&page, w, scan, 12)
                    .map_or([255, 255, 255], |pal| pal.background.rgb);
                let laid = laid_layers.colours(background);
                let colour = trace::color::agreement(&page, &laid, w, scan, background, p.diff);
                let mut scores: Vec<LayerScore> = boxes
                    .iter()
                    .map(|&(i, b)| {
                        let pad = (
                            b.0.saturating_sub(2),
                            b.1.saturating_sub(2),
                            (b.2 + 2).min(w),
                            (b.3 + 2).min(h),
                        );
                        let one = trace::check(&field, &drawn, w, pad, threshold);
                        let l = names.iter().find(|n| n.0 == i);
                        LayerScore {
                            layer: l.map_or(0, |l| l.1),
                            name: l.map(|l| l.2.clone()).unwrap_or_default(),
                            percent: percent(one.score),
                        }
                    })
                    .collect();
                scores.sort_by(|a, b| a.percent.total_cmp(&b.percent));
                let layer_count = scores.len();
                scores.truncate(LAYERS_SHOWN);
                let color_fixes: Vec<ColourFix> = if sheet.is_some() {
                    colour
                        .worst
                        .iter()
                        .take(FIXES_SHOWN)
                        .filter_map(|&(x, y, size, _)| {
                            colour_fix(&names, &page, &laid, w, (x, y, size), &boxes)
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                let pct = percent(all.score);
                let colour_pct = percent(colour.score);
                let verdict = if sheet.is_some() {
                    if pct.min(colour_pct) >= 97.0 {
                        "Khớp tốt. Close to the picture."
                    } else if pct >= 97.0 {
                        "Đủ hình nhưng sai màu: xem «colorFixes» (màu ảnh gốc, màu bản vẽ, lớp đang phủ ở từng ô). Shapes are in but colours are wrong: for each of colorFixes, the layer named there has the drawing's colour where the picture has the other; rebuild it (or what is missing on top of it) in the picture's colour."
                    } else {
                        "Còn chỗ chưa vẽ / sai màu: dựng phần ở «uncovered» bằng lệnh hợp với nó (hình: vector.build / vector.fit; chữ: vector.text_line; chuyển màu: vector.gradient; minh họa: vector.art_sample rồi vector.place_art; ảnh chụp: vector.keep). Build what is at the uncovered places with the command that fits it."
                    }
                } else if colour_pct < 90.0 {
                    "Sai màu nhiều: ảnh có màu thì đồ lại với \"mode\": \"color\" (thêm \"colors\" nếu màu bị gộp). Colours wrong: retrace in colour mode."
                } else if pct.min(colour_pct) >= 98.0 {
                    "Khớp tốt. Close to the picture."
                } else if pct.min(colour_pct) >= 95.0 {
                    "Khá khớp: xem các ô «worst» / «colorWorst». Mostly right: look at the worst cells."
                } else {
                    "Còn thiếu / thừa / sai màu: đồ lại vùng đó (rect) với thông số khác. Pieces or colours wrong: retrace those areas."
                };
                let cells = |v: &[(u32, u32, u32, u64)]| -> Vec<Cell> {
                    v.iter()
                        .map(|&(x, y, size, n)| Cell {
                            bounds: Bounds {
                                x: x as i32,
                                y: y as i32,
                                w: size,
                                h: size,
                            },
                            missing: n,
                            extra: 0,
                        })
                        .collect()
                };
                let out = Checked {
                    percent: pct,
                    strict_percent: percent(all.strict),
                    missing: all.missing,
                    extra: all.extra,
                    ink: all.ink,
                    color_percent: colour_pct,
                    color_worst: cells(&colour.worst),
                    worst: all
                        .worst
                        .iter()
                        .map(|&(x, y, size, missing, extra)| Cell {
                            bounds: Bounds {
                                x: x as i32,
                                y: y as i32,
                                w: size,
                                h: size,
                            },
                            missing,
                            extra,
                        })
                        .collect(),
                    layers: scores,
                    layer_count,
                    color_fixes,
                    diff_doc: None,
                    verdict: verdict.to_string(),
                    uncovered: if sheet.is_some() {
                        all.worst
                            .iter()
                            .filter(|c| c.3 > 0)
                            .take(12)
                            .map(|&(x, y, size, ..)| Bounds {
                                x: x as i32,
                                y: y as i32,
                                w: size,
                                h: size,
                            })
                            .collect()
                    } else {
                        Vec::new()
                    },
                };
                let diff = colour
                    .mask
                    .as_ref()
                    .map(|mask| diff_picture(&page, mask, w, scan));
                let _ = h;
                Ok(Box::new(move |s: &mut Session<'_>| {
                    let mut out = out;
                    if let Some((rgba, dw, dh)) = diff {
                        let canvas = Canvas::from_rgba(rgba, dw, dh);
                        let id = s.new_document_id();
                        let mut d = iai_canvas::document::Document::from_canvas(id, canvas, None);
                        d.title = "Chỗ lệch".to_string();
                        d.mark_saved();
                        out.diff_doc = Some(s.add_document_behind(d));
                    }
                    Ok(out)
                }) as iai_engine::Apply<Checked>)
            }),
        }))
    }
}

/// What is wrong, in red over the picture faded; enlarged so the longer
/// side is about 1200 pixels (at most eight times).
fn diff_picture(
    page: &[u8],
    wrong: &[bool],
    w: u32,
    scan: (u32, u32, u32, u32),
) -> (Vec<u8>, u32, u32) {
    let (x0, y0, x1, y1) = scan;
    let (sw, sh) = (x1 - x0, y1 - y0);
    let k = (1200 / sw.max(sh).max(1)).clamp(1, 8);
    let (dw, dh) = (sw * k, sh * k);
    let mut rgba = vec![255u8; (dw * dh * 4) as usize];
    for y in 0..dh {
        for x in 0..dw {
            let i = (y0 + y / k) as usize * w as usize + (x0 + x / k) as usize;
            let c = if wrong.get(i).copied().unwrap_or(false) {
                [230, 0, 0]
            } else {
                let p = page.get(i * 4..i * 4 + 4).unwrap_or(&[255, 255, 255, 0]);
                let a = f32::from(p[3]) / 255.0;
                let fade = |c: u8| (255.0 - (255.0 - f32::from(c)) * a * 0.4) as u8;
                [fade(p[0]), fade(p[1]), fade(p[2])]
            };
            let o = ((y * dw + x) * 4) as usize;
            if let Some(px) = rgba.get_mut(o..o + 3) {
                px.copy_from_slice(&c);
            }
        }
    }
    (rgba, dw, dh)
}

// ---- nodes -----------------------------------------------------------------

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NodeLook {
    /// A sharp corner: the handles turn freely.
    Corner,
    /// A smooth node: the handles in a line.
    Smooth,
    /// No handles: straight segments on both sides.
    Line,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum NodeEdit {
    /// Move a node (its handles with it) to a page point.
    Move {
        contour: usize,
        node: usize,
        x: f32,
        y: f32,
    },
    /// Delete a node; the curve joins its neighbours.
    Delete { contour: usize, node: usize },
    /// Make a node a corner, smooth, or straight.
    Kind {
        contour: usize,
        node: usize,
        kind: NodeLook,
    },
    /// Delete a whole outline (a hole, a speck).
    DeleteContour { contour: usize },
    /// Refit every outline with fewer nodes, the corners kept: the curves
    /// stay within `tolerance` pixels of where they were.
    Simplify {
        #[schemars(range(min = 0.05, max = 50.0))]
        tolerance: f32,
    },
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct NodesParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// A vector path layer; the active layer when omitted.
    pub layer: Option<u32>,
    /// What to change, in order; nothing when omitted (to read the nodes).
    /// All of them are one undo step.
    #[serde(default)]
    #[schemars(length(max = 500))]
    pub edits: Vec<NodeEdit>,
    /// List every node (the outlines are always counted): when the layer has
    /// at most 400 nodes, unless told.
    pub list: Option<bool>,
}

impl Validate for NodesParams {}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NodeOut {
    pub x: f32,
    pub y: f32,
    /// "corner", "smooth" or "line".
    pub kind: &'static str,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ContourOut {
    pub closed: bool,
    pub count: usize,
    /// Its nodes in page pixels, when listed.
    pub nodes: Option<Vec<NodeOut>>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Nodes {
    pub doc: u32,
    pub layer: u32,
    pub total: usize,
    pub contours: Vec<ContourOut>,
    pub bounds: Bounds,
}

static NODES: CommandMeta = CommandMeta {
    id: "vector.nodes",
    label_vi: "Sửa điểm neo",
    label_en: "Edit Nodes",
    doc: "Read a vector path layer's outlines and nodes (page pixels), and change them: move or \
          delete a node, make it a corner, smooth or straight, delete an outline, or simplify \
          the whole path with fewer nodes. Edits run in order (indices as they are when each \
          runs) as one undo step.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct NodesCmd;

fn node_look(n: &Node) -> &'static str {
    match (n.in_handle, n.out_handle, n.kind) {
        (None, None, _) => "line",
        (_, _, NodeKind::Cusp) => "corner",
        _ => "smooth",
    }
}

fn get_node(path: &mut PathData, c: usize, n: usize) -> Result<&mut Node, CmdError> {
    path.contours
        .get_mut(c)
        .and_then(|k| k.nodes.get_mut(n))
        .ok_or_else(|| {
            bad(
                "edits",
                &format!("contour {c} node {n}"),
                &format!("Không có điểm neo {n} ở đường {c}"),
            )
        })
}

/// Refit a closed contour with fewer nodes, its corner nodes kept.
fn simplify(c: &Contour, tol: f32) -> Option<Contour> {
    let n = c.nodes.len();
    if !c.closed || n < 3 {
        return None;
    }
    // The outline as points, each node's place in it.
    let mut pts: Vec<Point> = Vec::new();
    let mut at: Vec<usize> = Vec::with_capacity(n);
    for i in 0..c.segment_count() {
        let (p0, p1, p2, p3) = c.segment(i)?;
        at.push(pts.len());
        let seg = iai_doc::vector::flatten::flatten_cubic(p0, p1, p2, p3, (tol * 0.2).max(0.02));
        pts.extend_from_slice(&seg[..seg.len().saturating_sub(1)]);
    }
    let m = pts.len();
    if m < 3 {
        return None;
    }
    // A corner is a node the outline really turns at, whatever it is
    // called: a straight piece meeting a curve smoothly is no corner.
    let corners: Vec<usize> = (0..n)
        .filter(|&i| {
            let node = &c.nodes[i];
            let prev = &c.nodes[(i + n - 1) % n];
            let next = &c.nodes[(i + 1) % n];
            let from = node.in_handle.unwrap_or(prev.anchor);
            let to = node.out_handle.unwrap_or(next.anchor);
            let a = trace::fit::unit(trace::fit::sub(node.anchor, from));
            let b = trace::fit::unit(trace::fit::sub(to, node.anchor));
            trace::fit::dot(a, b) < 25f32.to_radians().cos()
        })
        .map(|i| at[i])
        .collect();
    let dir = |from: usize, ahead: bool| -> Point {
        let here = pts[from];
        let mut k = from;
        for _ in 0..m {
            k = if ahead { (k + 1) % m } else { (k + m - 1) % m };
            if pts[k].distance_to(here) >= 1.0 || k == from {
                break;
            }
        }
        trace::fit::unit(trace::fit::sub(pts[k], here))
    };
    let mut cubics = Vec::new();
    let mut corner_start = Vec::new();
    if corners.is_empty() {
        let run: Vec<Point> = (0..=m).map(|k| pts[k % m]).collect();
        let t = trace::fit::unit(trace::fit::sub(dir(0, true), dir(0, false)));
        trace::fit::fit_run(&run, t, trace::fit::mul(t, -1.0), tol, &mut cubics);
        corner_start = vec![false; cubics.len()];
    } else {
        for (ci, &start) in corners.iter().enumerate() {
            let end = corners[(ci + 1) % corners.len()];
            let mut run = Vec::new();
            let mut k = start;
            loop {
                run.push(pts[k]);
                if k == end && run.len() > 1 {
                    break;
                }
                k = (k + 1) % m;
                if run.len() > m + 1 {
                    break;
                }
            }
            let first = cubics.len();
            trace::fit::fit_run(&run, dir(start, true), dir(end, false), tol, &mut cubics);
            for i in first..cubics.len() {
                corner_start.push(i == first);
            }
        }
    }
    trace::contour_of(&cubics, &corner_start, tol)
}

fn edit(path: &mut PathData, to_local: &AffineTransform, e: &NodeEdit) -> Result<(), CmdError> {
    match *e {
        NodeEdit::Move {
            contour,
            node,
            x,
            y,
        } => {
            let target = to_local.apply_point(Point::new(x, y));
            let n = get_node(path, contour, node)?;
            let (dx, dy) = (target.x - n.anchor.x, target.y - n.anchor.y);
            let shift = |p: Point| Point::new(p.x + dx, p.y + dy);
            n.anchor = target;
            n.in_handle = n.in_handle.map(shift);
            n.out_handle = n.out_handle.map(shift);
        }
        NodeEdit::Delete { contour, node } => {
            let c = path
                .contours
                .get_mut(contour)
                .ok_or_else(|| bad("edits", "a contour", "Không có đường đó"))?;
            if node >= c.nodes.len() {
                return Err(bad("edits", "a node", "Không có điểm neo đó"));
            }
            if c.nodes.len() <= 3 {
                return Err(bad(
                    "edits",
                    "an outline of more than three nodes (delete the outline instead)",
                    "Đường này chỉ còn 3 điểm: xóa cả đường thay vì xóa điểm",
                ));
            }
            c.nodes.remove(node);
        }
        NodeEdit::Kind {
            contour,
            node,
            kind,
        } => {
            let n = get_node(path, contour, node)?;
            match kind {
                NodeLook::Corner => n.kind = NodeKind::Cusp,
                NodeLook::Line => {
                    n.in_handle = None;
                    n.out_handle = None;
                    n.kind = NodeKind::Cusp;
                }
                NodeLook::Smooth => {
                    let a = n.anchor;
                    let (ih, oh) = (n.in_handle, n.out_handle);
                    let li = ih.map_or(0.0, |h| h.distance_to(a));
                    let lo = oh.map_or(0.0, |h| h.distance_to(a));
                    let through = match (ih, oh) {
                        (Some(i), Some(o)) => trace::fit::sub(o, i),
                        (Some(i), None) => trace::fit::sub(a, i),
                        (None, Some(o)) => trace::fit::sub(o, a),
                        (None, None) => Point::new(0.0, 0.0),
                    };
                    let t = trace::fit::unit(through);
                    if trace::fit::len(t) > 0.0 {
                        let li = if li > 0.0 { li } else { lo.max(1.0) };
                        let lo = if lo > 0.0 { lo } else { li };
                        n.in_handle = Some(trace::fit::sub(a, trace::fit::mul(t, li)));
                        n.out_handle = Some(trace::fit::add(a, trace::fit::mul(t, lo)));
                    }
                    n.kind = NodeKind::Smooth;
                }
            }
        }
        NodeEdit::DeleteContour { contour } => {
            if contour >= path.contours.len() {
                return Err(bad("edits", "a contour", "Không có đường đó"));
            }
            if path.contours.len() == 1 {
                return Err(bad(
                    "edits",
                    "a path keeps one outline at least (delete the layer instead)",
                    "Hình chỉ còn một đường: xóa layer thay vì xóa đường",
                ));
            }
            path.contours.remove(contour);
        }
        NodeEdit::Simplify { tolerance } => {
            for c in &mut path.contours {
                if let Some(s) = simplify(c, tolerance) {
                    *c = s;
                }
            }
        }
    }
    Ok(())
}

impl Command for NodesCmd {
    type Params = NodesParams;
    type Output = Nodes;
    fn meta(&self) -> &'static CommandMeta {
        &NODES
    }
    fn plan(&self, s: &mut Session<'_>, p: NodesParams) -> Result<Plan<Nodes>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        let canvas = s.canvas_mut(Some(doc))?;
        let idx = iai_engine::layer_index(canvas, p.layer)?;
        // Part of the drawing beside the picture: its nodes are said, and
        // moved, by the picture's places.
        let sx = canvas
            .layer_stack
            .layers
            .get(idx)
            .map_or(0.0, |l| super::vector_beside::drawing_shift(canvas, l.id));
        let mut p = p;
        for e in &mut p.edits {
            if let NodeEdit::Move { x, .. } = e
                && sx != 0.0
                && *x < sx
            {
                *x += sx;
            }
        }
        let not_path = || {
            bad(
                "layer",
                "a vector path layer (a shape: vector.to_curves first)",
                "Layer này không phải đường vector (hình cơ bản thì chuyển thành đường cong trước)",
            )
        };
        if !matches!(
            canvas.layer_stack.layers.get(idx).map(|l| &l.layer_type),
            Some(LayerType::Vector(VectorGeometry::Path(_)))
        ) {
            return Err(not_path());
        }
        if !p.edits.is_empty() {
            let (cw, ch) = (canvas.width, canvas.height);
            let mut cmd =
                LayerStructureCommand::capture_before("Sửa điểm neo", &canvas.layer_stack, cw, ch);
            let layer = canvas
                .layer_stack
                .layers
                .get_mut(idx)
                .ok_or_else(not_path)?;
            iai_vector::command_vector::fold_offset_into_model(layer);
            let LayerType::Vector(VectorGeometry::Path(obj)) = &layer.layer_type else {
                return Err(not_path());
            };
            let mut obj = obj.clone();
            let to_local = obj.transform.inverse().ok_or_else(|| {
                bad(
                    "layer",
                    "a layer that is not squashed flat",
                    "Layer bị bóp dẹt, không sửa được",
                )
            })?;
            for e in &p.edits {
                edit(&mut obj.path, &to_local, e)?;
            }
            obj.path.validate().map_err(|e| {
                bad(
                    "edits",
                    &format!("a drawable path ({e})"),
                    "Sau khi sửa, hình không vẽ được",
                )
            })?;
            iai_vector::command_vector::apply_object_to_layer(layer, obj);
            cmd.capture_after(&canvas.layer_stack, cw, ch);
            canvas.record(Box::new(cmd));
            canvas.layer_revision = canvas.layer_revision.saturating_add(1);
            canvas.flatten_full();
        }
        let layer = canvas.layer_stack.layers.get(idx).ok_or_else(not_path)?;
        let LayerType::Vector(VectorGeometry::Path(obj)) = &layer.layer_type else {
            return Err(not_path());
        };
        let total: usize = obj.path.contours.iter().map(|c| c.nodes.len()).sum();
        let list = p.list.unwrap_or(total <= 400);
        let contours = obj
            .path
            .contours
            .iter()
            .map(|c| ContourOut {
                closed: c.closed,
                count: c.nodes.len(),
                nodes: list.then(|| {
                    c.nodes
                        .iter()
                        .map(|n| {
                            let q = obj.transform.apply_point(n.anchor);
                            NodeOut {
                                x: ((q.x - sx) * 10.0).round() / 10.0,
                                y: (q.y * 10.0).round() / 10.0,
                                kind: node_look(n),
                            }
                        })
                        .collect()
                }),
            })
            .collect();
        let out = Nodes {
            doc,
            layer: layer.id,
            total,
            contours,
            bounds: Bounds {
                x: layer.offset.0,
                y: layer.offset.1,
                w: layer.width,
                h: layer.height,
            },
        };
        if !p.edits.is_empty() {
            s.emit(EngineEvent::Structure { doc });
        }
        Ok(Plan::Done(out))
    }
}

// ---- save ------------------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SaveParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// Where to write: a file ending in .svg (for the web, cutters and other
    /// design programs) or .pdf (for print).
    #[schemars(length(min = 1, max = 4096))]
    pub path: String,
    /// Only the vector layers go in the file (the picture traced and every
    /// other pixel layer are left out); off writes the page as it shows.
    #[serde(default = "yes")]
    pub only_vectors: bool,
    /// An .eps in process CMYK colours (for the print shop); RGB when off.
    #[serde(default)]
    pub cmyk: bool,
    /// Print it on this paper instead (fitted the way the drawing is
    /// turned); the size the sheet was made for when nothing is said.
    pub paper: Option<super::vector_note::Paper>,
    /// Or this wide, millimetres.
    pub width_mm: Option<f32>,
    /// Or this tall, millimetres.
    pub height_mm: Option<f32>,
    /// With an .svg: also «<name>-chu-that.svg», its words as real text
    /// (`<text>`) to edit in another design program, the fonts needed on
    /// the computer that opens it.
    #[serde(default)]
    pub live_text: bool,
    /// With a .pdf for a print shop: this many millimetres of bleed round
    /// the page (2 to 3 is usual), what touches the page's edge carried out
    /// to it, and crop marks at the trim.
    #[schemars(range(min = 0.0, max = 10.0))]
    pub bleed_mm: Option<f32>,
}

impl Validate for SaveParams {
    fn validate(&self) -> Result<(), CmdError> {
        let ext = std::path::Path::new(&self.path)
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        if !matches!(ext.as_deref(), Some("svg" | "pdf" | "dxf" | "eps")) {
            return Err(CmdError::bad_param(
                "path",
                "a file ending in .svg, .pdf, .dxf or .eps",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SavedVector {
    pub path: String,
    pub bytes: u64,
    /// Vector layers written.
    pub vectors: usize,
    /// Its printed size, millimetres.
    pub width_mm: f32,
    pub height_mm: f32,
    /// On a redraw not yet finished (regions left, no review passed): why;
    /// the file's name then ends in «-chua-dat».
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub not_ready: Vec<String>,
    /// `liveText`: the file with the words as real text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_text_path: Option<String>,
}

/// `path` with «-chua-dat» before its extension.
fn not_ready_path(path: &std::path::Path) -> std::path::PathBuf {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("ve_lai");
    let name = match path.extension().and_then(|e| e.to_str()) {
        Some(ext) => format!("{stem}-chua-dat.{ext}"),
        None => format!("{stem}-chua-dat"),
    };
    path.with_file_name(name)
}

static SAVE: CommandMeta = CommandMeta {
    id: "vector.save",
    label_vi: "Lưu file vector",
    label_en: "Save Vector File",
    doc: "Write the page's vector layers as a vector file for the customer: .svg (web, cutters, \
          other design programs), .pdf (print) or .dxf (cutting plotters, laser, CNC, CAD: the \
          outlines in millimetres) or .eps (print shops and older programs; `cmyk`: process \
          colours), crisp at any size. The picture traced is left \
          out unless `onlyVectors` is off. The document is not changed.",
    effects: &[Effect::WriteFiles],
    featured: false,
};

pub struct SaveCmd;

impl Command for SaveCmd {
    type Params = SaveParams;
    type Output = SavedVector;
    fn meta(&self) -> &'static CommandMeta {
        &SAVE
    }
    fn plan(&self, s: &mut Session<'_>, p: SaveParams) -> Result<Plan<SavedVector>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        // G5 (plan §8.3): an agent's redraw not finished is still written,
        // but under a name that says so.
        let guided = s
            .canvas(Some(doc))
            .ok()
            .and_then(super::vector_note::read)
            .is_some_and(|n| !n.regions.is_empty());
        // Copied off the sheet here; scored on the worker with the file.
        let to_score = if guided && s.source() == iai_engine::Source::Agent {
            super::vector_next::score_inputs(s, doc).ok()
        } else {
            None
        };
        let source = s.canvas(Some(doc))?;
        let mut canvas = source.export_snapshot();
        // PDF and EPS write a gradient as a shading fill, not as a line:
        // a gradient outline goes in as a filled shape of its own.
        let ext_now = std::path::Path::new(&p.path)
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if ext_now == "pdf" || ext_now == "eps" {
            expand_gradient_outlines(&mut canvas);
        }
        // A picture placed into the drawing (vector.place_art) goes in the
        // file too, embedded.
        let is_vector = |l: &Layer| {
            matches!(l.layer_type, LayerType::Vector(_) | LayerType::Text(_))
                || super::vector_beside::is_placed_art(l)
        };
        let vectors = canvas
            .layer_stack
            .layers
            .iter()
            .filter(|l| is_vector(l) && l.visible)
            .count();
        if vectors == 0 {
            return Err(
                CmdError::new(ErrorCode::NotFound, "no vector layers to save")
                    .vi("Chưa có layer vector nào để lưu"),
            );
        }
        // The drawing beside its picture: the file holds the drawing alone,
        // at the picture's size.
        super::vector_beside::cut_to_drawing(&mut canvas);
        if p.paper.is_some() || p.width_mm.is_some() || p.height_mm.is_some() {
            let (_, ppi) = super::vector_note::print_size(
                canvas.width,
                canvas.height,
                p.paper,
                p.width_mm,
                p.height_mm,
            )?;
            canvas.metadata.resolution_ppi = ppi;
        }
        let ppi = canvas.metadata.resolution_ppi.max(1.0);
        let bleed_mm = p
            .bleed_mm
            .filter(|b| *b > 0.0 && p.path.to_ascii_lowercase().ends_with(".pdf"))
            .map(|b| b.clamp(0.0, 10.0));
        // The size printed: the page as it is trimmed, bleed not counted.
        let (width_mm, height_mm) = (
            (canvas.width as f32 / ppi * 254.0).round() / 10.0,
            (canvas.height as f32 / ppi * 254.0).round() / 10.0,
        );
        if let Some(b) = bleed_mm {
            let px = (b / 25.4 * ppi).round().max(1.0) as u32;
            add_bleed(&mut canvas, px);
        }
        if p.only_vectors {
            for l in canvas.layer_stack.layers.iter_mut() {
                if !is_vector(l) && !l.is_group() {
                    l.visible = false;
                }
            }
            canvas.flatten_full();
        }
        // Scoring and writing the file on a worker: a sheet of a hundred
        // layers and its PDF are seconds, and the window stays live.
        Ok(Plan::Job(iai_engine::Job {
            doc: Some(doc),
            label_vi: "Đang lưu file vector".into(),
            work: Box::new(move |cx| {
                cx.progress(0.1, "Đang lưu file vector…");
                let not_ready: Vec<String> = match to_score.map(|i| i.score()) {
                    Some(sc) if !sc.ready => sc.reasons,
                    _ => Vec::new(),
                };
                let out = write_vector_file(&canvas, &p, not_ready, vectors, width_mm, height_mm)?;
                Ok(Box::new(move |s: &mut Session<'_>| {
                    if guided {
                        super::vector_next::mark_saved(s, doc, &out.path, out.not_ready.is_empty());
                    }
                    Ok(out)
                }) as iai_engine::Apply<SavedVector>)
            }),
        }))
    }
}

/// Write `canvas`'s drawing to `p.path` (under a "not finished" name when
/// `not_ready` says why).
fn write_vector_file(
    canvas: &crate::core::canvas::Canvas,
    p: &SaveParams,
    not_ready: Vec<String>,
    vectors: usize,
    width_mm: f32,
    height_mm: f32,
) -> Result<SavedVector, CmdError> {
    {
        let path = std::path::PathBuf::from(&p.path);
        let path = if not_ready.is_empty() {
            path
        } else {
            not_ready_path(&path)
        };
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)
                .map_err(|e| CmdError::new(ErrorCode::Io, e.to_string()))?;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        let svg = ext == "svg";
        let mut live_written: Option<String> = None;
        let written = if ext == "eps" {
            iai_platform::atomic_file::write_bytes_atomic(
                &path,
                crate::core::eps::build_eps(canvas, p.cmyk).as_bytes(),
            )
        } else if ext == "dxf" {
            iai_platform::atomic_file::write_bytes_atomic(
                &path,
                crate::core::dxf::build_dxf(canvas).as_bytes(),
            )
        } else if svg {
            iai_formats::svg::build_svg(canvas)
                .and_then(|text| {
                    iai_platform::atomic_file::write_bytes_atomic(&path, text.as_bytes())
                })
                .and_then(|()| {
                    if !p.live_text {
                        return Ok(());
                    }
                    let live = live_text_path(&path);
                    live_text_svg(canvas)
                        .and_then(|text| {
                            iai_platform::atomic_file::write_bytes_atomic(&live, text.as_bytes())
                        })
                        .map(|()| live_written = Some(live.display().to_string()))
                })
        } else {
            iai_formats::FormatRegistry::new().export(
                canvas,
                &path,
                &iai_formats::ExportOptions {
                    pdf_marks: match p.bleed_mm.filter(|b| *b > 0.0) {
                        Some(b) => iai_canvas::print::PrintMarks {
                            bleed_mm: b.clamp(0.0, 10.0),
                            crop_marks: true,
                            registration_marks: false,
                        },
                        None => iai_canvas::print::PrintMarks::none(),
                    },
                    ..iai_formats::ExportOptions::default()
                },
            )
        };
        written.map_err(|e| {
            CmdError::new(
                ErrorCode::Io,
                format!("could not write {}: {e}", path.display()),
            )
            .vi(format!("Không ghi được {}: {e}", path.display()))
        })?;
        let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        Ok(SavedVector {
            path: path.display().to_string(),
            bytes,
            vectors,
            width_mm,
            height_mm,
            not_ready,
            live_text_path: live_written,
        })
    }
}

/// Each vector layer outlined with a gradient (a solid line of it) made two:
/// its fill, and just above it the line as a filled shape painted with the
/// gradient (plan M4.3.2: PDF shadings fill, they do not stroke). Dashed
/// lines are left as they are.
fn expand_gradient_outlines(canvas: &mut Canvas) {
    use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
    use iai_doc::vector::style::Paint;
    let (w, h) = (canvas.width, canvas.height);
    let mut i = 0;
    while i < canvas.layer_stack.layers.len() {
        let l = &canvas.layer_stack.layers[i];
        let LayerType::Vector(iai_doc::vector::object::VectorGeometry::Path(o)) = &l.layer_type
        else {
            i += 1;
            continue;
        };
        let Paint::Gradient(g) = o.style.stroke else {
            i += 1;
            continue;
        };
        if !o.style.stroke_style.dash.is_solid() || o.style.effective_stroke_width() <= 0.0 {
            i += 1;
            continue;
        }
        let tol = 0.25;
        let polys = iai_doc::vector::flatten::flatten_path(&o.path, tol);
        let closed: Vec<bool> = o.path.contours.iter().map(|c| c.closed).collect();
        let ss = o.style.stroke_style;
        let rings = iai_vector::vector::stroke::stroke_outline_contours(
            &polys,
            &closed,
            o.style.effective_stroke_width() / 2.0,
            ss.cap,
            ss.join,
            ss.miter_limit,
            tol,
        );
        if rings.is_empty() {
            i += 1;
            continue;
        }
        let outline = PathData::new(
            rings
                .into_iter()
                .map(|pts| Contour::new(pts.into_iter().map(Node::sharp).collect(), true))
                .collect(),
            FillRule::NonZero,
        );
        let mut line = o.clone();
        line.path = outline;
        line.style.fill = Paint::Gradient(g);
        line.style.stroke = Paint::None;
        let mut fill = o.clone();
        fill.style.stroke = Paint::None;
        let (name, parent, opacity, visible) = (l.name.clone(), l.parent_id, l.opacity, l.visible);
        let filled = !matches!(fill.style.fill, Paint::None);
        {
            let layer = &mut canvas.layer_stack.layers[i];
            if filled {
                iai_vector::command_vector::apply_object_to_layer(layer, fill);
            } else {
                layer.visible = false;
            }
        }
        let stack = &mut canvas.layer_stack;
        let at = stack.add_layer(w, h);
        let mut new = stack.layers.remove(at);
        new.name = format!("{name} (nét)");
        new.parent_id = parent;
        new.opacity = opacity;
        new.visible = visible;
        iai_vector::command_vector::apply_object_to_layer(&mut new, line);
        stack.layers.insert(i + 1, new);
        i += 2;
    }
    canvas.flatten_full();
}

/// The page grown by `px` on every side for a print shop's bleed, and what
/// touched the page's edge (a background, a band) carried out to the new
/// edge: the nodes of vector shapes lying on an edge are moved out with it.
fn add_bleed(canvas: &mut Canvas, px: u32) {
    use iai_doc::vector::object::VectorGeometry;
    let (w, h) = (canvas.width, canvas.height);
    let p = px as i32;
    if !canvas.crop_with_background(-p, -p, w + 2 * px, h + 2 * px, true, [255, 255, 255, 255]) {
        return;
    }
    let (x0, y0) = (px as f32, px as f32);
    let (x1, y1) = ((w + px) as f32, (h + px) as f32);
    let d = px as f32;
    for l in canvas.layer_stack.layers.iter_mut() {
        let LayerType::Vector(VectorGeometry::Path(o)) = &l.layer_type else {
            continue;
        };
        let mut o = o.clone();
        let t = o.transform;
        let Some(inv) = t.inverse() else {
            continue;
        };
        let mut moved = false;
        let mut out = |q: iai_geom::geometry::Point| {
            let mut r = t.apply_point(q);
            let before = r;
            if r.x <= x0 + 1.5 {
                r.x -= d;
            } else if r.x >= x1 - 1.5 {
                r.x += d;
            }
            if r.y <= y0 + 1.5 {
                r.y -= d;
            } else if r.y >= y1 - 1.5 {
                r.y += d;
            }
            if r != before {
                moved = true;
            }
            inv.apply_point(r)
        };
        for c in o.path.contours.iter_mut() {
            for n in c.nodes.iter_mut() {
                n.anchor = out(n.anchor);
                n.in_handle = n.in_handle.map(&mut out);
                n.out_handle = n.out_handle.map(&mut out);
            }
        }
        if moved {
            iai_vector::command_vector::apply_object_to_layer(l, o);
        }
    }
    canvas.flatten_full();
}

/// `path` with «-chu-that» before its extension.
fn live_text_path(path: &std::path::Path) -> std::path::PathBuf {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("ve_lai");
    path.with_file_name(format!("{stem}-chu-that.svg"))
}

/// Text for XML.
fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The drawing as SVG with its words as real text (`<text>`, one
/// `<tspan>` a line), the rest as in the file saved: to edit the words in
/// another design program.
fn live_text_svg(canvas: &Canvas) -> Result<String, String> {
    use iai_doc::model::text::TextAlign;
    let mut bare = canvas.export_snapshot();
    for l in bare.layer_stack.layers.iter_mut() {
        if matches!(l.layer_type, LayerType::Text(_)) {
            l.visible = false;
        }
    }
    bare.flatten_full();
    let svg = iai_formats::svg::build_svg(&bare)?;
    let mut texts = String::new();
    let mut defs = String::new();
    for (i, l) in canvas.layer_stack.layers.iter().enumerate() {
        let LayerType::Text(td) = &l.layer_type else {
            continue;
        };
        if !canvas.layer_stack.is_effectively_visible(i) || td.content.trim().is_empty() {
            continue;
        }
        let delta = iai_text::text::rasterize_placed(td).map_or((0, 0), |(_, d)| d);
        let (ox, oy) = ((l.offset.0 - delta.0) as f32, (l.offset.1 - delta.1) as f32);
        let px = td.font_px;
        let base = oy + iai_text::text::ascent_px(&td.font_family, px);
        let (anchor, x) = match td.align {
            TextAlign::Left => ("start", ox),
            TextAlign::Center => ("middle", l.offset.0 as f32 + l.width as f32 / 2.0),
            TextAlign::Right => ("end", (l.offset.0 + l.width as i32) as f32),
        };
        let style = td.font_family.style_name().to_lowercase();
        let weight = if td.bold || style.contains("bold") || style.contains("black") {
            "bold"
        } else {
            "normal"
        };
        let slant = if td.italic || style.contains("italic") || style.contains("oblique") {
            "italic"
        } else {
            "normal"
        };
        let paint = match &td.fill {
            Some(fill) if fill.stops.len() >= 2 => {
                let id = format!("IaiTextFill{i}");
                let (s, c) = fill.angle_deg.to_radians().sin_cos();
                defs.push_str(&format!(
                    "    <linearGradient id=\"{id}\" x1=\"{:.3}\" y1=\"{:.3}\" x2=\"{:.3}\" y2=\"{:.3}\">",
                    0.5 - c / 2.0,
                    0.5 - s / 2.0,
                    0.5 + c / 2.0,
                    0.5 + s / 2.0
                ));
                for (rgba, at) in &fill.stops {
                    defs.push_str(&format!(
                        "<stop offset=\"{at:.3}\" stop-color=\"#{:02X}{:02X}{:02X}\"/>",
                        rgba[0], rgba[1], rgba[2]
                    ));
                }
                defs.push_str("</linearGradient>\n");
                format!("url(#{id})")
            }
            _ => format!("#{:02X}{:02X}{:02X}", td.color[0], td.color[1], td.color[2]),
        };
        let alpha = f32::from(td.color[3]) / 255.0 * td.opacity.clamp(0.0, 1.0);
        let mut transform = String::new();
        if (td.stretch_x - 1.0).abs() > 1e-3 {
            transform.push_str(&format!(
                "translate({ox:.2} 0) scale({:.4} 1) translate({:.2} 0) ",
                td.stretch_x, -ox
            ));
        }
        if td.rotation_deg.abs() > 1e-3 {
            transform.push_str(&format!("rotate({:.2} {ox:.2} {oy:.2})", td.rotation_deg));
        }
        texts.push_str(&format!(
            "  <text x=\"{x:.2}\" y=\"{base:.2}\" font-family=\"{}\" font-size=\"{px:.2}\" \
             font-weight=\"{weight}\" font-style=\"{slant}\" fill=\"{paint}\" \
             fill-opacity=\"{alpha:.3}\" letter-spacing=\"{:.2}\" text-anchor=\"{anchor}\"{}>",
            xml(td.font_family.name()),
            td.tracking_px,
            if transform.is_empty() {
                String::new()
            } else {
                format!(" transform=\"{}\"", transform.trim())
            }
        ));
        // The lines as laid out: a paragraph box's wrapped lines too.
        for (k, line) in iai_text::text::laid_lines(td).iter().enumerate() {
            let dy = if k == 0 { 0.0 } else { px * td.line_height };
            texts.push_str(&format!(
                "<tspan x=\"{x:.2}\" dy=\"{dy:.2}\">{}</tspan>",
                xml(line)
            ));
        }
        texts.push_str("</text>\n");
    }
    let Some(end) = svg.rfind("</svg>") else {
        return Err("SVG without its end".into());
    };
    let mut out = String::with_capacity(svg.len() + texts.len() + defs.len() + 32);
    out.push_str(&svg[..end]);
    if !defs.is_empty() {
        out.push_str("  <defs>\n");
        out.push_str(&defs);
        out.push_str("  </defs>\n");
    }
    out.push_str(&texts);
    out.push_str("</svg>\n");
    Ok(out)
}

#[cfg(test)]
mod tests;
