//! Drawing as a designer builds a drawing, for the agent's redraw:
//!
//! - `vector.outlined`: line art (patches of colour parted by an outline of
//!   one colour, a bamboo shoot, petals, scales) as a stack of whole
//!   pieces, each filled and stroked, the front ones over the back ones —
//!   not a block of colour with lines on it.
//! - `vector.build`: a true shape from its measures (a circle, a ring
//!   drawn as a stroked circle, an ellipse, a rounded rectangle, a regular
//!   polygon, a star, a gear with its teeth and hole), worked out by maths,
//!   not traced.
//! - `vector.repeat`: a layer copied round a centre (petals, spokes, the
//!   teeth of a pattern), evenly.
//!
//! Overlapping shapes are then welded, trimmed or intersected with
//! `vector.shaping`.

use iai_doc::layer::LayerType;
use iai_doc::model::text::{TextData, TextFontFamily};
use iai_doc::vector::object::{VectorGeometry, VectorObjectData};
use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
use iai_doc::vector::style::{LineCap, LineJoin, VectorStyle};
use iai_engine::cmds::common::{Bounds, RectPx, parse_color};
use iai_engine::{CmdError, Command, CommandMeta, Effect, ErrorCode, Plan, Session, Validate};
use iai_geom::geometry::Point;
use iai_geom::vector::affine::AffineTransform;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::trace::objects::{self, Shape};
use crate::core::trace::outlined::{self, OutlinedError, OutlinedOptions};

use super::vector_draw::{Picture, bad, change, cut, group_index, hex, put_in, r1, target_group};

/// A vector layer of `object`, named.
fn layer_of(
    stack: &mut iai_doc::layer::LayerStack,
    object: VectorObjectData,
    name: &str,
    w: u32,
    h: u32,
) -> iai_doc::layer::Layer {
    let idx = stack.add_layer(w, h);
    let mut layer = stack.layers.remove(idx);
    iai_vector::command_vector::apply_object_to_layer(&mut layer, object);
    layer.name = name.to_string();
    layer
}

fn bounds_of_layer(l: &iai_doc::layer::Layer) -> Bounds {
    Bounds {
        x: l.offset.0,
        y: l.offset.1,
        w: l.width,
        h: l.height,
    }
}

/// Fill and stroke, the stroke's corners and ends round (what a designer
/// sets for outlined art: no spikes at sharp tips).
fn style(fill: Option<[u8; 4]>, stroke: Option<([u8; 4], f32)>) -> VectorStyle {
    let (sc, sw) = stroke.unwrap_or(([0, 0, 0, 0], 0.0));
    let mut st = VectorStyle::from_shape_fields(fill.is_some(), fill.unwrap_or([0; 4]), sw, sc);
    st.stroke_style.join = LineJoin::Round;
    st.stroke_style.cap = LineCap::Round;
    st
}

// ---- vector.outlined -----------------------------------------------------------

fn one() -> f32 {
    1.0
}

fn smooth_default() -> f32 {
    0.8
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct OutlinedParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The picture layer; as for vector.objects when omitted.
    pub source: Option<u32>,
    /// Only this part of the page (the same on every command of one redraw).
    pub rect: Option<RectPx>,
    /// The most colours to tell apart, 2 to 16 (12 when omitted); the same
    /// on every command of one redraw.
    #[schemars(range(min = 2, max = 16))]
    pub colors: Option<u8>,
    /// The outline object (from vector.objects); found when omitted (the
    /// thin object most patches touch).
    pub line: Option<u32>,
    /// The patches of colour the outline parts (object numbers); when
    /// omitted, every object the outline touches that is wider than it.
    /// Give them to draw one part of the picture (one bamboo shoot).
    #[serde(default)]
    pub cells: Vec<u32>,
    /// Who is in front where you know better than the measure: pairs
    /// [front, back] of patch numbers.
    #[serde(default)]
    pub front: Vec<[u32; 2]>,
    /// The group the pieces go in ("Búp măng phải"), inside the redraw's
    /// group (or `into`).
    #[schemars(length(min = 1, max = 100))]
    pub name: String,
    /// Each piece's name, numbered back to front ("Bẹ" → "Bẹ 1", "Bẹ 2");
    /// "Mảnh" when omitted.
    #[schemars(length(min = 1, max = 60))]
    pub piece_name: Option<String>,
    /// The group to put it in; «Vẽ lại vector» above the picture when
    /// omitted.
    pub into: Option<u32>,
    /// How far the curves may stray from the pixels (1 when omitted; 1.5–2
    /// for a small, jagged picture).
    #[serde(default = "one")]
    #[schemars(range(min = 0.2, max = 6.0))]
    pub tolerance: f32,
    /// Smoothing first, 0 to 1 (0.8 when omitted).
    #[serde(default = "smooth_default")]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub smooth: f32,
}

impl Validate for OutlinedParams {}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PieceMade {
    pub layer: u32,
    pub name: String,
    /// The patch it was drawn from.
    pub object: u32,
    /// Pixels of it drawn on unseen under the pieces in front (its hidden
    /// part, carried on): 0 for a piece nothing covers.
    pub hidden: u32,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OverlapOut {
    pub front: u32,
    pub back: u32,
    /// Measured (the line goes straight on past the back piece's corner,
    /// or bulges into it); false: guessed, the lower one in front — check
    /// it with vector.look, and give `front` to correct it.
    pub sure: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OutlinedOut {
    pub doc: u32,
    pub group: u32,
    /// The outline object and its width and colour, every piece's stroke.
    pub line: u32,
    pub stroke_width: f32,
    pub stroke_color: String,
    /// Back to front.
    pub pieces: Vec<PieceMade>,
    pub overlaps: Vec<OverlapOut>,
    /// The bits of outline no piece's edge draws (veins, a line ending
    /// inside a patch), one layer on top, when there are any.
    pub loose_layer: Option<u32>,
}

static OUTLINED: CommandMeta = CommandMeta {
    id: "vector.outlined",
    label_vi: "Vẽ hình có viền thành mảnh chồng",
    label_en: "Draw Outlined Pieces",
    doc: "Draw line art the way a designer does: where patches of colour are parted by an \
          outline of one colour and width (a bamboo shoot of bracts, petals, scales, leaves, a \
          cartoon), each patch becomes a whole closed piece, filled with its colour and stroked \
          with the outline (one layer each, in a new group), stacked back to front: who is in \
          front is read from where lines meet (at a T the line going straight on is the front \
          piece's edge) or how a shared edge bulges, and a piece behind is carried on under the \
          ones in front so moving or recolouring one shows no hole. Lines no edge draws (veins) \
          come as one more layer on top. Use it instead of drawing the fill and the lines apart. \
          Takes a few seconds; one undo step.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct OutlinedCmd;

impl Command for OutlinedCmd {
    type Params = OutlinedParams;
    type Output = OutlinedOut;
    fn meta(&self) -> &'static CommandMeta {
        &OUTLINED
    }
    fn plan(&self, s: &mut Session<'_>, p: OutlinedParams) -> Result<Plan<OutlinedOut>, CmdError> {
        let picture = Picture {
            doc: p.doc,
            source: p.source,
            rect: p.rect,
            colors: p.colors,
        };
        let (doc, src_idx, _, objs) = cut(s, &picture)?;
        let all: Vec<u32> = p.cells.iter().chain(p.line.iter()).copied().collect();
        if let Some(e) = super::vector_guard::letters_refused(s, doc, &objs, &all) {
            return Err(e);
        }
        for id in p.cells.iter().chain(p.line.iter()) {
            if objs.get(*id).is_none() {
                return Err(bad(
                    "cells",
                    &format!("object numbers from vector.objects (no {id})"),
                    &format!("Không có đối tượng số {id}"),
                ));
            }
        }
        let source_id = s
            .canvas(Some(doc))?
            .layer_stack
            .layers
            .get(src_idx)
            .map_or(0, |l| l.id);
        let opts = OutlinedOptions {
            line: p.line,
            cells: p.cells.clone(),
            front: p.front.iter().map(|f| (f[0], f[1])).collect(),
            tolerance: p.tolerance,
            smooth: p.smooth,
        };
        Ok(Plan::Job(iai_engine::Job {
            doc: Some(doc),
            label_vi: "Vẽ hình có viền".to_string(),
            work: Box::new(move |cx| {
                cx.progress(0.1, "Đang tách các mảnh có viền…".to_string());
                let out = outlined::analyse(&objs, &opts).map_err(|e| match e {
                    OutlinedError::NoLine => CmdError::new(
                        ErrorCode::NotFound,
                        "no outline here: no thin object touches two patches (give `line`)",
                    )
                    .vi("Không thấy nét viền chung; hãy chỉ «line»"),
                    OutlinedError::NoCells => CmdError::new(
                        ErrorCode::NotFound,
                        "no patches inside that outline (give `cells`)",
                    )
                    .vi("Không thấy mảng màu nào trong viền; hãy chỉ «cells»"),
                })?;
                let (w, h) = (objs.w, objs.h);
                Ok(Box::new(move |s: &mut Session<'_>| {
                    lay(s, doc, source_id, &p, out, w, h)
                }))
            }),
        }))
    }
}

fn lay(
    s: &mut Session<'_>,
    doc: u32,
    source_id: u32,
    p: &OutlinedParams,
    out: outlined::Outlined,
    w: u32,
    h: u32,
) -> Result<OutlinedOut, CmdError> {
    let stroke_rgba = [out.stroke_rgb[0], out.stroke_rgb[1], out.stroke_rgb[2], 255];
    let piece_name = p.piece_name.clone().unwrap_or_else(|| "Mảnh".to_string());
    let (group, pieces, loose_layer) = change(s, doc, "Vẽ hình có viền", |canvas| {
        let src_idx = iai_engine::layer_index(canvas, Some(source_id))?;
        let stack = &mut canvas.layer_stack;
        let main = target_group(stack, p.into, None, src_idx, w, h)?;
        let gi = group_index(stack, &p.name, Some(main), src_idx, w, h);
        let g = stack.layers[gi].id;
        let mut made = Vec::new();
        for (k, pc) in out.pieces.iter().enumerate() {
            let name = format!("{piece_name} {}", k + 1);
            let object = VectorObjectData::new(
                pc.path.clone(),
                style(
                    Some([pc.fill[0], pc.fill[1], pc.fill[2], 255]),
                    Some((stroke_rgba, out.stroke)),
                ),
                AffineTransform::IDENTITY,
            );
            let layer = layer_of(stack, object, &name, w, h);
            let id = layer.id;
            put_in(stack, layer, g);
            made.push(PieceMade {
                layer: id,
                name,
                object: pc.cell,
                hidden: pc.hidden,
            });
        }
        let loose = match &out.loose {
            Some(path) => {
                let object = VectorObjectData::new(
                    path.clone(),
                    style(Some(stroke_rgba), None),
                    AffineTransform::IDENTITY,
                );
                let layer = layer_of(stack, object, "Nét trang trí", w, h);
                let id = layer.id;
                put_in(stack, layer, g);
                Some(id)
            }
            None => None,
        };
        Ok((g, made, loose))
    })?;
    s.notice(format!("AI vẽ: {}", p.name), format!("Drew {}", p.name));
    Ok(OutlinedOut {
        doc,
        group,
        line: out.line,
        stroke_width: r1(out.stroke),
        stroke_color: hex(out.stroke_rgb),
        pieces,
        overlaps: out
            .overlaps
            .iter()
            .map(|o| OverlapOut {
                front: o.front,
                back: o.back,
                sure: o.sure,
            })
            .collect(),
        loose_layer,
    })
}

// ---- vector.build --------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BuildKind {
    /// `r`.
    Circle,
    /// A circle drawn with a line: `r` to the line's middle, `width` its
    /// thickness (a stroked circle, no fill).
    Ring,
    /// `rx`, `ry`, `angleDeg`.
    Ellipse,
    /// `w`, `h` about the centre, `corner` rounding, `angleDeg`.
    Rect,
    /// `sides` sides, corners at radius `r`, the first at `angleDeg`.
    Polygon,
    /// `sides` points at radius `r`, notches at `inner`, the first point
    /// at `angleDeg`.
    Star,
    /// `sides` teeth, tips at `r`, roots at `inner`, `top` and `base` the
    /// tooth's width at its tip and its root as shares of the pitch, a
    /// hole of radius `hole`, the first tooth at `angleDeg` (vector.fit
    /// gives them all for a gear in the picture).
    Gear,
    /// A band along a circle (one stripe of a rainbow, a gauge): outer
    /// radius `r`, inner radius `inner`, from `angleDeg` (0 = right, 90 =
    /// down, 180 = left, 270 = top) turning clockwise by `sweepDeg`;
    /// filled with `fill`.
    Arc,
    /// A straight line from the corner `x`, `y` to `x + w`, `y + h` (`h`
    /// 0: across, `w` 0: up and down); drawn with `stroke`.
    Line,
    /// Ruled lines in one layer (an exercise book's ô ly, a table's
    /// lines): across the box `x`, `y`, `w`, `h` at each of `rows` (y),
    /// and down it at each of `columns` (x); drawn with `stroke`.
    Grid,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BuildParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    pub kind: BuildKind,
    /// The centre, document pixels (or give a box by `x`, `y`, `w`, `h`).
    #[serde(default = "unset")]
    pub cx: f32,
    #[serde(default = "unset")]
    pub cy: f32,
    /// A box's top-left corner, instead of its centre (`w`, `h` with it).
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub r: Option<f32>,
    pub inner: Option<f32>,
    pub rx: Option<f32>,
    pub ry: Option<f32>,
    pub w: Option<f32>,
    pub h: Option<f32>,
    pub corner: Option<f32>,
    pub width: Option<f32>,
    #[schemars(range(min = 3, max = 200))]
    pub sides: Option<u32>,
    #[schemars(range(min = 0.02, max = 0.95))]
    pub top: Option<f32>,
    #[schemars(range(min = 0.05, max = 0.98))]
    pub base: Option<f32>,
    pub hole: Option<f32>,
    #[serde(default)]
    pub angle_deg: f32,
    /// An arc's sweep, degrees clockwise from `angleDeg` (a rainbow: 180
    /// from 180, over the top).
    pub sweep_deg: Option<f32>,
    /// Fill "#RRGGBB"; none when omitted (a ring is never filled).
    pub fill: Option<String>,
    /// Outline colour; none when omitted (a ring: its line's colour,
    /// `fill`'s when omitted).
    pub stroke: Option<String>,
    /// Outline width, pixels.
    pub stroke_width: Option<f32>,
    /// A dashed outline: dash and gap lengths, pixels ([8, 5]; a dotted
    /// line: [1, 6] with round dots). Measure them on the picture.
    pub dash: Option<Vec<f32>>,
    /// A grid's lines across, their y (document pixels).
    pub rows: Option<Vec<f32>>,
    /// A grid's lines down, their x.
    pub columns: Option<Vec<f32>>,
    /// The layer's name ("Bánh răng", "Vòng viền ngoài").
    #[schemars(length(min = 1, max = 100))]
    pub name: String,
    /// The group to put it in; «Vẽ lại vector» above the picture when
    /// omitted (a document with no picture: the top of the stack).
    pub into: Option<u32>,
    /// A group inside that one, by name, made when missing.
    #[schemars(length(min = 1, max = 100))]
    pub group: Option<String>,
}

/// A centre left out (the box is given by its corner).
fn unset() -> f32 {
    f32::NAN
}

impl BuildParams {
    /// The centre, from `cx`, `cy` or from the corner `x`, `y` and `w`, `h`.
    fn centred(mut self) -> Self {
        if self.cx.is_nan()
            && let Some(x) = self.x
        {
            self.cx = x + self.w.unwrap_or(0.0) / 2.0;
        }
        if self.cy.is_nan()
            && let Some(y) = self.y
        {
            self.cy = y + self.h.unwrap_or(0.0) / 2.0;
        }
        self
    }
}

impl Validate for BuildParams {
    fn validate(&self) -> Result<(), CmdError> {
        for (c, corner, name) in [(self.cx, self.x, "cx"), (self.cy, self.y, "cy")] {
            if c.is_nan() && corner.is_none() {
                return Err(CmdError::bad_param(
                    name,
                    "the centre (cx, cy), or a box's top-left corner (x, y) with w, h",
                ));
            }
        }
        for (f, v) in [("fill", &self.fill), ("stroke", &self.stroke)] {
            if let Some(c) = v {
                parse_color(f, c)?;
            }
        }
        let pos = |name: &str, v: Option<f32>| -> Result<f32, CmdError> {
            match v {
                Some(x) if x.is_finite() && x > 0.0 && x < 100_000.0 => Ok(x),
                _ => Err(CmdError::bad_param(name, "a size above 0")),
            }
        };
        match self.kind {
            BuildKind::Circle | BuildKind::Polygon => {
                pos("r", self.r)?;
            }
            BuildKind::Ring => {
                pos("r", self.r)?;
                pos("width", self.width)?;
            }
            BuildKind::Ellipse => {
                pos("rx", self.rx)?;
                pos("ry", self.ry)?;
            }
            BuildKind::Rect => {
                pos("w", self.w)?;
                pos("h", self.h)?;
            }
            BuildKind::Line | BuildKind::Grid => {
                let (w, h) = (self.w.unwrap_or(0.0), self.h.unwrap_or(0.0));
                if !(w.is_finite() && h.is_finite() && w.abs() + h.abs() > 0.0)
                    || w.abs().max(h.abs()) >= 100_000.0
                {
                    return Err(CmdError::bad_param("w", "a length (w across, h down)"));
                }
                if self.stroke.is_none() {
                    return Err(CmdError::bad_param("stroke", "the line's colour"));
                }
                if self.kind == BuildKind::Grid {
                    let n = self.rows.as_ref().map_or(0, Vec::len)
                        + self.columns.as_ref().map_or(0, Vec::len);
                    let finite = self
                        .rows
                        .iter()
                        .chain(self.columns.iter())
                        .flatten()
                        .all(|v| v.is_finite());
                    if n == 0 || n > 2000 || !finite {
                        return Err(CmdError::bad_param(
                            "rows",
                            "the grid's lines: rows (y) and / or columns (x), 2000 at most",
                        ));
                    }
                }
            }
            BuildKind::Star | BuildKind::Gear | BuildKind::Arc => {
                let r = pos("r", self.r)?;
                let i = pos("inner", self.inner)?;
                if i >= r {
                    return Err(CmdError::bad_param("inner", "smaller than r"));
                }
            }
        }
        if self.kind == BuildKind::Arc
            && !self
                .sweep_deg
                .is_some_and(|d| d.is_finite() && d.abs() > 0.1 && d.abs() <= 360.0)
        {
            return Err(CmdError::bad_param(
                "sweepDeg",
                "a sweep of 0.1 to 360 degrees",
            ));
        }
        if self.fill.is_none() && self.stroke.is_none() && self.kind != BuildKind::Ring {
            return Err(CmdError::bad_param("fill", "a fill or a stroke"));
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Built {
    pub doc: u32,
    pub layer: u32,
    pub group: u32,
    pub bounds: Bounds,
    pub nodes: usize,
}

static BUILD: CommandMeta = CommandMeta {
    id: "vector.build",
    label_vi: "Dựng hình chuẩn",
    label_en: "Build Shape",
    doc: "Draw a true shape from its measures, worked out exactly rather than traced: circle, \
          ring (a stroked circle), arc (a band along a circle: a rainbow is a few arcs, one per \
          colour, same centre), ellipse, rounded rectangle, regular polygon, star, gear \
          (teeth, tip and root radii, tooth widths, hole), a straight line, a grid of ruled \
          lines. Take the measures from vector.fit (frames and rules: vector.frames). \
          Overlap simple shapes and weld / trim / intersect them with vector.shaping to make \
          the rest, as a designer would. One new layer, named; one undo step.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct BuildCmd;

/// A rectangle `w × h` about `(cx, cy)`, corners rounded by `corner`
/// (true quarter arcs), turned by `angle`.
fn rect_path(cx: f32, cy: f32, w: f32, h: f32, corner: f32, angle: f32) -> PathData {
    use std::f32::consts::FRAC_PI_2;
    let (hw, hh) = (w / 2.0, h / 2.0);
    let r = corner.clamp(0.0, hw.min(hh));
    let mut nodes = Vec::new();
    // Corners clockwise from the top right, each with its arc's centre and
    // where the arc starts.
    let corners = [
        (hw - r, -hh + r, -FRAC_PI_2),
        (hw - r, hh - r, 0.0),
        (-hw + r, hh - r, FRAC_PI_2),
        (-hw + r, -hh + r, std::f32::consts::PI),
    ];
    for (x, y, a) in corners {
        if r < 0.01 {
            nodes.push(Node::sharp(Point::new(
                x + if x > 0.0 { r } else { -r },
                y + if y > 0.0 { r } else { -r },
            )));
            continue;
        }
        let arc = objects::arc_handles(x, y, r, a, a + FRAC_PI_2);
        let mut start = Node::sharp(arc[0]);
        start.out_handle = Some(arc[1]);
        let mut end = Node::sharp(arc[3]);
        end.in_handle = Some(arc[2]);
        nodes.push(start);
        nodes.push(end);
    }
    let mut path = PathData::new(vec![Contour::new(nodes, true)], FillRule::EvenOdd);
    path.transform(&AffineTransform::translate(cx, cy).then(&AffineTransform::rotate(angle)));
    path
}

/// A band between radii `inner` and `r` about `(cx, cy)`, from `a0` turning
/// by `sweep` (radians), each side split in arcs of at most a quarter turn.
fn arc_band_path(cx: f32, cy: f32, r: f32, inner: f32, a0: f32, sweep: f32) -> PathData {
    let steps = (sweep.abs() / std::f32::consts::FRAC_PI_2).ceil().max(1.0) as usize;
    let side = |rad: f32, from: f32, by: f32| -> Vec<Node> {
        let mut nodes: Vec<Node> = Vec::new();
        for k in 0..steps {
            let a = from + by * k as f32 / steps as f32;
            let b = from + by * (k + 1) as f32 / steps as f32;
            let h = objects::arc_handles(cx, cy, rad, a, b);
            match nodes.last_mut() {
                Some(last) => last.out_handle = Some(h[1]),
                None => {
                    let mut n = Node::sharp(h[0]);
                    n.out_handle = Some(h[1]);
                    nodes.push(n);
                }
            }
            let mut end = Node::sharp(h[3]);
            end.in_handle = Some(h[2]);
            nodes.push(end);
        }
        nodes
    };
    let full = sweep.abs() >= std::f32::consts::TAU - 1e-3;
    if full {
        // A whole band is a ring: two circles, the inner one a hole.
        return PathData::new(
            vec![
                objects::circle_contour(cx, cy, r),
                objects::circle_contour(cx, cy, inner),
            ],
            FillRule::EvenOdd,
        );
    }
    let mut nodes = side(r, a0, sweep);
    nodes.extend(side(inner, a0 + sweep, -sweep));
    PathData::new(vec![Contour::new(nodes, true)], FillRule::EvenOdd)
}

/// A straight line `w` across and `h` down about `(cx, cy)`, turned by
/// `angle`.
fn line_path(cx: f32, cy: f32, w: f32, h: f32, angle: f32) -> PathData {
    let nodes = vec![
        Node::sharp(Point::new(-w / 2.0, -h / 2.0)),
        Node::sharp(Point::new(w / 2.0, h / 2.0)),
    ];
    let mut path = PathData::new(vec![Contour::new(nodes, false)], FillRule::NonZero);
    path.transform(&AffineTransform::translate(cx, cy).then(&AffineTransform::rotate(angle)));
    path
}

/// Lines across the box `(x0, y0)` `w × h` at each of `rows` and down it at
/// each of `columns`, as one path.
fn grid_path(x0: f32, y0: f32, w: f32, h: f32, rows: &[f32], columns: &[f32]) -> PathData {
    let line = |a: Point, b: Point| Contour::new(vec![Node::sharp(a), Node::sharp(b)], false);
    let mut contours: Vec<Contour> = rows
        .iter()
        .map(|y| line(Point::new(x0, *y), Point::new(x0 + w, *y)))
        .collect();
    contours.extend(
        columns
            .iter()
            .map(|x| line(Point::new(*x, y0), Point::new(*x, y0 + h))),
    );
    PathData::new(contours, FillRule::NonZero)
}

fn polygon_path(cx: f32, cy: f32, r: f32, sides: u32, angle: f32) -> PathData {
    let n = sides.max(3);
    let nodes = (0..n)
        .map(|k| {
            let a = angle + std::f32::consts::TAU * k as f32 / n as f32;
            Node::sharp(Point::new(cx + r * a.cos(), cy + r * a.sin()))
        })
        .collect();
    PathData::new(vec![Contour::new(nodes, true)], FillRule::EvenOdd)
}

impl Command for BuildCmd {
    type Params = BuildParams;
    type Output = Built;
    fn meta(&self) -> &'static CommandMeta {
        &BUILD
    }
    fn plan(&self, s: &mut Session<'_>, p: BuildParams) -> Result<Plan<Built>, CmdError> {
        let p = p.centred();
        let doc = s.doc_id(p.doc)?;
        let angle = p.angle_deg.to_radians();
        let f = |v: Option<f32>| v.unwrap_or(0.0);
        let path = match p.kind {
            BuildKind::Circle | BuildKind::Ring => PathData::new(
                vec![objects::circle_contour(p.cx, p.cy, f(p.r))],
                FillRule::EvenOdd,
            ),
            BuildKind::Ellipse => Shape::Ellipse {
                cx: p.cx,
                cy: p.cy,
                rx: f(p.rx),
                ry: f(p.ry),
                angle,
            }
            .path(),
            BuildKind::Rect => rect_path(p.cx, p.cy, f(p.w), f(p.h), f(p.corner), angle),
            BuildKind::Line => line_path(p.cx, p.cy, f(p.w), f(p.h), angle),
            BuildKind::Grid => grid_path(
                p.cx - f(p.w) / 2.0,
                p.cy - f(p.h) / 2.0,
                f(p.w),
                f(p.h),
                p.rows.as_deref().unwrap_or(&[]),
                p.columns.as_deref().unwrap_or(&[]),
            ),
            BuildKind::Polygon => polygon_path(p.cx, p.cy, f(p.r), p.sides.unwrap_or(6), angle),
            BuildKind::Star => Shape::Star {
                cx: p.cx,
                cy: p.cy,
                outer: f(p.r),
                inner: f(p.inner),
                points: p.sides.unwrap_or(5),
                angle,
            }
            .path(),
            BuildKind::Arc => arc_band_path(
                p.cx,
                p.cy,
                f(p.r),
                f(p.inner),
                angle,
                p.sweep_deg.unwrap_or(180.0).to_radians(),
            ),
            BuildKind::Gear => objects::gear_path(
                p.cx,
                p.cy,
                f(p.r),
                f(p.inner),
                p.sides.unwrap_or(12),
                p.top.unwrap_or(0.35),
                p.base.unwrap_or(0.55),
                angle,
                f(p.hole),
            ),
        };
        let fill = p
            .fill
            .as_deref()
            .map(|c| parse_color("fill", c))
            .transpose()?;
        let stroke_colour = p
            .stroke
            .as_deref()
            .map(|c| parse_color("stroke", c))
            .transpose()?;
        let st = if p.kind == BuildKind::Ring {
            let c = stroke_colour.or(fill).unwrap_or([0, 0, 0, 255]);
            style(None, Some((c, f(p.width))))
        } else {
            style(
                fill,
                stroke_colour.map(|c| (c, p.stroke_width.unwrap_or(2.0))),
            )
        };
        let mut st = st;
        if let Some(d) = p.dash.as_deref().filter(|d| !d.is_empty()) {
            if d.iter().any(|v| !v.is_finite() || *v <= 0.0) || d.len() > 8 {
                return Err(bad(
                    "dash",
                    "up to 8 lengths above 0, pixels",
                    "«dash» là độ dài nét và khoảng hở, lớn hơn 0",
                ));
            }
            st.stroke_style.dash = iai_doc::vector::style::DashPattern::from_slice(d, 0.0);
            // Dots are round; dashes end square, as drawn.
            let dots = d.first().is_some_and(|v| *v <= 1.5);
            st.stroke_style.cap = if dots { LineCap::Round } else { LineCap::Butt };
        }
        let nodes = path.total_nodes();
        let object = VectorObjectData::new(path, st, AffineTransform::IDENTITY);
        let (layer, group, bounds) = change(s, doc, "Dựng hình chuẩn", |canvas| {
            let (w, h) = (canvas.width, canvas.height);
            // Above the picture when there is one, else at the top.
            let src_idx = super::vector_trace::source_index(canvas, None)
                .unwrap_or(canvas.layer_stack.layers.len().saturating_sub(1));
            let stack = &mut canvas.layer_stack;
            let g = target_group(stack, p.into, p.group.as_deref(), src_idx, w, h)?;
            let layer = layer_of(stack, object, &p.name, w, h);
            let id = layer.id;
            let b = bounds_of_layer(&layer);
            put_in(stack, layer, g);
            Ok((id, g, b))
        })?;
        s.notice(format!("AI vẽ: {}", p.name), format!("Drew {}", p.name));
        Ok(Plan::Done(Built {
            doc,
            layer,
            group,
            bounds,
            nodes,
        }))
    }
}

// ---- vector.repeat ---------------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RepeatParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The vector layer to copy round.
    pub layer: u32,
    /// How many in all, the layer itself counted (8: seven copies).
    #[schemars(range(min = 2, max = 360))]
    pub count: u32,
    /// The centre to turn round, document pixels.
    pub cx: f32,
    pub cy: f32,
    /// The turn from one to the next, degrees; 360 / count when omitted.
    pub step_deg: Option<f32>,
    /// The copies' name, numbered from 2 ("Cánh hoa" → "Cánh hoa 2"…).
    #[schemars(length(min = 1, max = 100))]
    pub name: String,
}

impl Validate for RepeatParams {}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Repeated {
    pub layers: Vec<u32>,
}

static REPEAT: CommandMeta = CommandMeta {
    id: "vector.repeat",
    label_vi: "Nhân xoay quanh tâm",
    label_en: "Repeat Around",
    doc: "Copy a vector layer round a centre, evenly (petals of a flower, spokes, rays, the \
          same motif round a ring): count in all, each turned a step further, in the same group \
          just above it. Draw one well, then repeat it. One undo step.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct RepeatCmd;

impl Command for RepeatCmd {
    type Params = RepeatParams;
    type Output = Repeated;
    fn meta(&self) -> &'static CommandMeta {
        &REPEAT
    }
    fn plan(&self, s: &mut Session<'_>, p: RepeatParams) -> Result<Plan<Repeated>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        let mut p = p;
        [p.cx, p.cy] =
            super::vector_beside::page_point(s.canvas(Some(doc))?, p.layer, [p.cx, p.cy]);
        let (object, parent) = {
            let canvas = s.canvas(Some(doc))?;
            let idx = iai_engine::layer_index(canvas, Some(p.layer))?;
            let l = canvas
                .layer_stack
                .layers
                .get(idx)
                .ok_or_else(|| CmdError::internal("layer"))?;
            let object = match &l.layer_type {
                LayerType::Vector(VectorGeometry::Path(o)) => o.clone(),
                LayerType::Vector(VectorGeometry::Primitive(shape)) => {
                    shape.to_vector_object(l.offset)
                }
                _ => {
                    return Err(bad(
                        "layer",
                        "a vector layer",
                        "Layer này không phải layer vector",
                    ));
                }
            };
            (object, l.parent_id)
        };
        let step = p.step_deg.unwrap_or(360.0 / p.count as f32).to_radians();
        let made = change(s, doc, "Nhân xoay quanh tâm", |canvas| {
            let (w, h) = (canvas.width, canvas.height);
            let stack = &mut canvas.layer_stack;
            let mut out = Vec::new();
            let mut above = p.layer;
            for k in 1..p.count {
                let turn = AffineTransform::translate(p.cx, p.cy)
                    .then(&AffineTransform::rotate(step * k as f32))
                    .then(&AffineTransform::translate(-p.cx, -p.cy));
                let mut o = object.clone();
                o.transform = turn.then(&object.transform);
                let mut layer = layer_of(stack, o, &format!("{} {}", p.name, k + 1), w, h);
                layer.parent_id = parent;
                let id = layer.id;
                // Just above the last one.
                let at = stack
                    .layers
                    .iter()
                    .position(|l| l.id == above)
                    .map_or(stack.layers.len(), |i| i + 1);
                stack.layers.insert(at, layer);
                stack.active_idx = at;
                above = id;
                out.push(id);
            }
            Ok(out)
        })?;
        s.notice(
            format!("AI nhân xoay: {}", p.name),
            format!("Repeated {}", p.name),
        );
        Ok(Plan::Done(Repeated { layers: made }))
    }
}

// ---- vector.import -----------------------------------------------------------------

fn dpi_default() -> f32 {
    150.0
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ImportParams {
    /// A .pdf or .svg file.
    pub path: String,
    /// The PDF's page, from 1 (1 when omitted).
    #[schemars(range(min = 1, max = 10000))]
    pub page: Option<u32>,
    /// Pixels to the inch for a PDF page (150 when omitted).
    #[serde(default = "dpi_default")]
    #[schemars(range(min = 36.0, max = 600.0))]
    pub dpi: f32,
}

impl Validate for ImportParams {}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TextLineOut {
    pub text: String,
    pub layer: u32,
    pub bounds: Bounds,
    /// The letters' size, pixels (text.add's sizePx).
    pub size_px: f32,
    pub color: String,
    /// The font as the PDF names it ("TimesNewRomanPS-BoldMT").
    pub font: Option<String>,
    /// The font family to give text.add, guessed from that name ("Times
    /// New Roman").
    pub font_family: Option<String>,
    pub bold: bool,
    pub italic: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Imported {
    /// The new tab.
    pub doc: u32,
    pub width: u32,
    pub height: u32,
    /// The group holding it all.
    pub group: u32,
    /// Shape layers made (shapes of one look in a row share a layer when
    /// there are very many).
    pub shape_layers: usize,
    /// Each line of text, as outlines in its own layer, with the words:
    /// to make it real, editable text, text.add those words at those
    /// bounds and delete the outline layer.
    pub text: Vec<TextLineOut>,
    /// Pictures placed in the page.
    pub images: usize,
    /// Of them, the ones taken at their own resolution, each a picture
    /// layer at its place (in the group «Ảnh trong file», under the
    /// vectors).
    pub picture_layers: Vec<u32>,
    /// Gradient / pattern paints, drawn in one colour.
    pub patterns: usize,
    /// Clips, not applied: what they hid shows.
    pub clips: usize,
}

static IMPORT: CommandMeta = CommandMeta {
    id: "vector.import",
    label_vi: "Lấy nét vector từ PDF / SVG",
    label_en: "Import Vectors",
    doc: "Open the drawing inside a PDF page or an SVG as editable vector layers in a new tab \
          (not the page as a picture): every path with its fill and stroke, every line of text \
          as outlines in its own layer with the words it spells. A designer's PDF (a logo, a \
          sign, a print file) often holds the vectors already: try this before redrawing. \
          Pictures placed in a PDF come as picture layers at their own resolution, under the \
          vectors; each text line says its font.",
    effects: &[Effect::Edit, Effect::ReadFiles],
    featured: false,
};

pub struct ImportCmd;

type Shapes = Vec<crate::core::pdf_vectors::PdfShape>;

/// Shapes into layers: one each, or runs of one look together when there
/// are more than `most`.
fn batches(shapes: Shapes, most: usize) -> Vec<Shapes> {
    if shapes.len() <= most {
        return shapes.into_iter().map(|s| vec![s]).collect();
    }
    let mut out: Vec<Shapes> = Vec::new();
    for s in shapes {
        match out.last_mut() {
            Some(run) if run[0].fill == s.fill && run[0].stroke == s.stroke => run.push(s),
            _ => out.push(vec![s]),
        }
    }
    while out.len() > most {
        let per = out.len().div_ceil(most);
        out = out
            .chunks(per)
            .map(|c| c.iter().flatten().cloned().collect())
            .collect();
    }
    out
}

impl Command for ImportCmd {
    type Params = ImportParams;
    type Output = Imported;
    fn meta(&self) -> &'static CommandMeta {
        &IMPORT
    }
    fn plan(&self, _s: &mut Session<'_>, p: ImportParams) -> Result<Plan<Imported>, CmdError> {
        let path = std::path::PathBuf::from(&p.path);
        let size = std::fs::metadata(&path)
            .map_err(|e| CmdError::new(ErrorCode::NotFound, format!("{}: {e}", p.path)))?
            .len();
        if size > 300 * 1024 * 1024 {
            return Err(CmdError::new(
                ErrorCode::TooLarge,
                "the file is over 300 MB",
            ));
        }
        let svg = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("svg") || e.eq_ignore_ascii_case("svgz"));
        let page = p.page.unwrap_or(1).saturating_sub(1) as usize;
        let dpi = p.dpi;
        let title = path
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "vector".to_string());
        Ok(Plan::Job(iai_engine::Job {
            doc: None,
            label_vi: "Lấy nét vector".to_string(),
            work: Box::new(move |cx| {
                cx.progress(0.1, "Đang đọc nét vector…".to_string());
                let bytes = std::fs::read(&path)
                    .map_err(|e| CmdError::new(ErrorCode::Io, e.to_string()))?;
                let v = if svg {
                    crate::core::pdf_vectors::read_svg(&bytes)
                } else {
                    crate::core::pdf_vectors::read_page(bytes, page, dpi)
                }
                .map_err(|e| {
                    CmdError::new(ErrorCode::BadParams, e.clone())
                        .vi(format!("Không đọc được nét vector: {e}"))
                })?;
                let from = path.display().to_string();
                Ok(Box::new(move |s: &mut Session<'_>| {
                    let out = open_vectors(s, v, &title)?;
                    // A redraw sheet made from this file: its vectors are in.
                    for d in s.workspace_mut().documents_mut() {
                        if let Some(mut note) = super::vector_note::read(&d.canvas)
                            && note.source_file.as_deref() == Some(from.as_str())
                        {
                            note.imported = Some(out.doc);
                            super::vector_note::write(&mut d.canvas, &note);
                        }
                    }
                    Ok(out)
                }))
            }),
        }))
    }
}

fn hex4(c: [u8; 4]) -> String {
    hex([c[0], c[1], c[2]])
}

fn open_vectors(
    s: &mut Session<'_>,
    v: crate::core::pdf_vectors::PdfPageVectors,
    title: &str,
) -> Result<Imported, CmdError> {
    let (w, h) = (v.width, v.height);
    let mut canvas =
        crate::core::canvas::Canvas::from_rgba(vec![255u8; (w * h * 4) as usize], w, h);
    let (images, patterns, clips) = (v.images, v.patterns, v.clips);
    let stack = &mut canvas.layer_stack;
    if let Some(bg) = stack.layers.first_mut() {
        bg.name = "Nền trắng".to_string();
    }
    let gi = group_index(stack, "Nét vector", None, 0, w, h);
    let g = stack.layers[gi].id;
    let runs = batches(v.shapes, 400);
    let shape_layers = runs.len();
    for (k, run) in runs.into_iter().enumerate() {
        let first = &run[0];
        let st = style(first.fill, first.stroke);
        let mut path = PathData::new(Vec::new(), first.path.fill_rule);
        for sh in &run {
            path.contours.extend(sh.path.contours.iter().cloned());
        }
        if path.contours.is_empty() {
            continue;
        }
        let object = VectorObjectData::new(path, st, AffineTransform::IDENTITY);
        let layer = layer_of(stack, object, &format!("Hình {}", k + 1), w, h);
        put_in(stack, layer, g);
    }
    let mut text = Vec::new();
    for line in v.text {
        let name: String = line.text.chars().take(40).collect();
        let object = VectorObjectData::new(
            line.path,
            style(Some(line.color), None),
            AffineTransform::IDENTITY,
        );
        let layer = layer_of(stack, object, &format!("Chữ: {name}"), w, h);
        let id = layer.id;
        put_in(stack, layer, g);
        let b = line.bounds;
        let font_family = line.font.as_deref().map(font_family_of);
        text.push(TextLineOut {
            text: line.text,
            layer: id,
            bounds: Bounds {
                x: b.0.floor() as i32,
                y: b.1.floor() as i32,
                w: (b.2 - b.0).ceil().max(1.0) as u32,
                h: (b.3 - b.1).ceil().max(1.0) as u32,
            },
            size_px: r1(line.size),
            color: hex4(line.color),
            font: line.font,
            font_family,
            bold: line.bold,
            italic: line.italic,
        });
    }
    let picture_layers = place_pictures(&mut canvas, &v.pictures);
    canvas.flatten_full();
    let id = s.new_document_id();
    let mut d = iai_canvas::document::Document::from_canvas(id, canvas, None);
    d.title = format!("{title} (vector)");
    let doc = s.add_document(d);
    s.notice(
        format!("Đã lấy nét vector: {title}"),
        format!("Imported vectors: {title}"),
    );
    Ok(Imported {
        doc,
        width: w,
        height: h,
        group: g,
        shape_layers,
        text,
        images,
        picture_layers,
        patterns,
        clips,
    })
}

/// A font family from a PDF font's PostScript name: the subset tag and the
/// style dropped, words spaced ("ABCDEF+TimesNewRomanPS-BoldMT" → "Times
/// New Roman").
pub fn font_family_of(name: &str) -> String {
    let name = name.split_once('+').map_or(name, |(tag, rest)| {
        if tag.len() == 6 && tag.chars().all(|c| c.is_ascii_uppercase()) {
            rest
        } else {
            name
        }
    });
    let base = name.split(['-', ',']).next().unwrap_or(name);
    let base = base
        .trim_end_matches("MT")
        .trim_end_matches("PS")
        .trim_end_matches("PSMT");
    let mut out = String::new();
    let chars: Vec<char> = base.chars().collect();
    for (i, c) in chars.iter().enumerate() {
        let next_lower = chars.get(i + 1).is_some_and(|n| n.is_lowercase());
        let prev = i.checked_sub(1).and_then(|j| chars.get(j));
        if i > 0
            && c.is_uppercase()
            && (prev.is_some_and(|p| p.is_lowercase())
                || next_lower && prev.is_some_and(|p| p.is_uppercase()))
        {
            out.push(' ');
        }
        out.push(*c);
    }
    out.trim().to_string()
}

/// The PDF's pictures as picture layers at their places, bottom of the
/// stack above the background, in a group «Ảnh trong file».
fn place_pictures(
    canvas: &mut crate::core::canvas::Canvas,
    pictures: &[crate::core::pdf_vectors::PdfPicture],
) -> Vec<u32> {
    if pictures.is_empty() {
        return Vec::new();
    }
    let (w, h) = (canvas.width, canvas.height);
    let mut made = Vec::new();
    let mut layers = Vec::new();
    for (k, p) in pictures.iter().enumerate() {
        let [a, b, c, d, e, f] = p.transform;
        let det = a * d - b * c;
        if det.abs() < 1e-12 {
            continue;
        }
        // Its box on the page.
        let corners = [
            (0.0, 0.0),
            (p.width as f64, 0.0),
            (0.0, p.height as f64),
            (p.width as f64, p.height as f64),
        ]
        .map(|(x, y)| (a * x + c * y + e, b * x + d * y + f));
        let x0 = corners
            .iter()
            .map(|q| q.0)
            .fold(f64::INFINITY, f64::min)
            .floor()
            .max(0.0) as i64;
        let y0 = corners
            .iter()
            .map(|q| q.1)
            .fold(f64::INFINITY, f64::min)
            .floor()
            .max(0.0) as i64;
        let x1 = corners
            .iter()
            .map(|q| q.0)
            .fold(f64::NEG_INFINITY, f64::max)
            .ceil()
            .min(f64::from(w)) as i64;
        let y1 = corners
            .iter()
            .map(|q| q.1)
            .fold(f64::NEG_INFINITY, f64::max)
            .ceil()
            .min(f64::from(h)) as i64;
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        let (bw, bh) = ((x1 - x0) as usize, (y1 - y0) as usize);
        let mut rgba = vec![0u8; bw * bh * 4];
        // Each page pixel back into the picture (bilinear).
        let (ia, ib, ic, id) = (d / det, -b / det, -c / det, a / det);
        let (pw, ph) = (p.width as i64, p.height as i64);
        let at = |x: i64, y: i64| {
            let o = ((y.clamp(0, ph - 1) * pw + x.clamp(0, pw - 1)) * 4) as usize;
            p.rgba.get(o..o + 4).map_or([0.0f64; 4], |q| {
                [
                    f64::from(q[0]),
                    f64::from(q[1]),
                    f64::from(q[2]),
                    f64::from(q[3]),
                ]
            })
        };
        for yy in 0..bh {
            for xx in 0..bw {
                let (gx, gy) = (
                    (x0 + xx as i64) as f64 + 0.5 - e,
                    (y0 + yy as i64) as f64 + 0.5 - f,
                );
                let u = ia * gx + ic * gy - 0.5;
                let v = ib * gx + id * gy - 0.5;
                if u < -0.5 || v < -0.5 || u > p.width as f64 - 0.5 || v > p.height as f64 - 0.5 {
                    continue;
                }
                let (u0, v0) = (u.floor(), v.floor());
                let (tu, tv) = (u - u0, v - v0);
                let (u0, v0) = (u0 as i64, v0 as i64);
                let q00 = at(u0, v0);
                let q10 = at(u0 + 1, v0);
                let q01 = at(u0, v0 + 1);
                let q11 = at(u0 + 1, v0 + 1);
                let o = (yy * bw + xx) * 4;
                for ch in 0..4 {
                    let top = q00[ch] + (q10[ch] - q00[ch]) * tu;
                    let bot = q01[ch] + (q11[ch] - q01[ch]) * tu;
                    rgba[o + ch] = (top + (bot - top) * tv).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
        let stack = &mut canvas.layer_stack;
        let lid = stack.next_id();
        stack.set_next_id(lid + 1);
        let mut layer = iai_doc::layer::Layer::from_rgba(
            lid,
            &format!("Ảnh {}", k + 1),
            rgba,
            bw as u32,
            bh as u32,
        );
        layer.offset = (x0 as i32, y0 as i32);
        layers.push(layer);
        made.push(lid);
    }
    if layers.is_empty() {
        return made;
    }
    let stack = &mut canvas.layer_stack;
    let gid = stack.next_id();
    stack.set_next_id(gid + 1);
    let group = iai_doc::layer::Layer::new_group(gid, "Ảnh trong file", w, h);
    // Just above the background: pictures, then their folder.
    let at = usize::from(stack.layers.first().is_some_and(|l| l.is_background));
    for (i, mut l) in layers.into_iter().enumerate() {
        l.parent_id = Some(gid);
        stack.layers.insert(at + i, l);
    }
    let n = made.len();
    stack.layers.insert(at + n, group);
    made
}

// ---- vector.lettering ----------------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LetteringParams {
    /// The redraw sheet; the document shown when omitted.
    pub doc: Option<u32>,
    /// The lettering's box on the picture.
    #[serde(rename = "box")]
    pub area: RectPx,
    /// Its words as read (they name the layer: «Chữ kiểu · …»).
    #[schemars(length(min = 1, max = 200))]
    pub text: String,
    /// Its colour; the ink's own when omitted.
    pub color: Option<String>,
    /// Shaded down the letters (chrome, gold): a gradient read off the
    /// picture top to bottom instead of one colour.
    #[serde(default)]
    pub gradient: bool,
    /// The group (inside the drawing) it goes in.
    #[schemars(length(min = 1, max = 100))]
    pub group: Option<String>,
}

impl Validate for LetteringParams {
    fn validate(&self) -> Result<(), CmdError> {
        if self.area.w < 4 || self.area.h < 4 {
            return Err(CmdError::bad_param("box", "the lettering's box"));
        }
        if let Some(c) = &self.color {
            parse_color("color", c)?;
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Lettered {
    pub layer: u32,
    pub bounds: Bounds,
    pub nodes: usize,
    /// The colours used (one, or the gradient's top to bottom).
    pub colors: Vec<String>,
}

static LETTERING: CommandMeta = CommandMeta {
    id: "vector.lettering",
    label_vi: "Vẽ chữ kiểu thành nét",
    label_en: "Lettering as Outlines",
    doc: "Lettering no installed font draws (a logo's letters, hand lettering, letters joined \
          or chrome): the ink in the box drawn as clean smooth outlines, filled with its colour \
          or a gradient read down the letters, as one layer «Chữ kiểu · words». The only way \
          to draw letters as shapes: ordinary words and prices are always real text \
          (vector.text_line); use this when vector.match_font finds nothing alike (best score \
          under 0.5). One undo step.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct LetteringCmd;

impl Command for LetteringCmd {
    type Params = LetteringParams;
    type Output = Lettered;
    fn meta(&self) -> &'static CommandMeta {
        &LETTERING
    }
    fn plan(&self, s: &mut Session<'_>, p: LetteringParams) -> Result<Plan<Lettered>, CmdError> {
        use iai_doc::vector::color::ColorValue;
        use iai_doc::vector::style::{Gradient, GradientKind, GradientStop, Paint};
        let a = p.area;
        let fixed = match &p.color {
            Some(c) => Some(parse_color("color", c)?),
            None => None,
        };
        // Cut and outlined on a worker (the window held 0.3 s, 10/11).
        let todo = super::vector_draw::cut_todo(
            s,
            &Picture {
                doc: p.doc,
                ..Picture::default()
            },
        )?;
        let doc = todo.doc;
        Ok(Plan::Job(iai_engine::Job {
            doc: Some(doc),
            label_vi: "Đang vẽ chữ kiểu thành nét".into(),
            work: Box::new(move |cx| {
                cx.progress(0.2, "Đang vẽ chữ kiểu thành nét…");
                let objs = todo.objects()?;
                let page = &todo.page;
                // The ink: every object wholly in the box, but the ground the
                // letters stand on (the object round them they touch most).
                let (bx0, by0) = (a.x.max(0) as u32, a.y.max(0) as u32);
                let (bx1, by1) = (bx0 + a.w, by0 + a.h);
                let inside: Vec<&objects::Object> = objs
                    .objects
                    .iter()
                    .filter(|o| {
                        o.bounds.0 >= bx0
                            && o.bounds.1 >= by0
                            && o.bounds.2 <= bx1
                            && o.bounds.3 <= by1
                    })
                    .collect();
                let ids: Vec<u32> = inside.iter().map(|o| o.id).collect();
                let mut touched: Vec<(u32, u32)> = Vec::new();
                for o in &inside {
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
                    .and_then(|e| objs.get(e.0))
                    .map(|o| o.rgb);
                let near = |a: [u8; 3], b: [u8; 3]| {
                    (0..3)
                        .map(|k| (i32::from(a[k]) - i32::from(b[k])).pow(2))
                        .sum::<i32>()
                        < 50 * 50
                };
                let ids: Vec<u32> = inside
                    .iter()
                    .filter(|o| ground.is_none_or(|g| !near(o.rgb, g)))
                    .map(|o| o.id)
                    .collect();
                if ids.is_empty() {
                    return Err(CmdError::new(ErrorCode::NotFound, "no letters in that box")
                        .vi("Không thấy chữ trong hộp đó"));
                }
                let (w, h) = (objs.w, objs.h);
                let b = objs.bounds(&ids).unwrap_or((bx0, by0, bx1, by1));
                let mask = objs.mask_in(&ids, b);
                // The ink read off the pixels themselves, by how far each is from
                // the ground towards the ink: the hairlines joining hand-written
                // letters are paler than the letters and too thin to be objects of
                // their own (10/11, «hanxawm» came out in broken pieces).
                let ground_rgb = ground.unwrap_or_else(|| {
                    crate::core::trace::frames::paper(page, w, (bx0, by0, bx1.min(w), by1.min(h)))
                });
                let ink_rgb = {
                    let (mut sum, mut n) = ([0u64; 3], 0u64);
                    for (i, m) in mask.iter().enumerate() {
                        if *m > 0
                            && let Some(q) = page.get(i * 4..i * 4 + 3)
                        {
                            for k in 0..3 {
                                sum[k] += u64::from(q[k]);
                            }
                            n += 1;
                        }
                    }
                    [
                        (sum[0] / n.max(1)) as u8,
                        (sum[1] / n.max(1)) as u8,
                        (sum[2] / n.max(1)) as u8,
                    ]
                };
                let span: f32 = (0..3)
                    .map(|k| (f32::from(ink_rgb[k]) - f32::from(ground_rgb[k])).powi(2))
                    .sum::<f32>()
                    .sqrt()
                    .max(20.0);
                let mut field = vec![0u8; (w * h) as usize];
                let (fx0, fy0) = (bx0.saturating_sub(2), by0.saturating_sub(2));
                let (fx1, fy1) = ((bx1 + 2).min(w), (by1 + 2).min(h));
                for y in fy0..fy1 {
                    for x in fx0..fx1 {
                        let i = (y * w + x) as usize;
                        let Some(q) = page.get(i * 4..i * 4 + 3) else {
                            continue;
                        };
                        let d = (0..3)
                            .map(|k| (f32::from(q[k]) - f32::from(ground_rgb[k])).powi(2))
                            .sum::<f32>()
                            .sqrt();
                        field[i] = ((d / span) * 255.0).clamp(0.0, 255.0) as u8;
                    }
                }
                let scan = (fx0, fy0, fx1, fy1);
                crate::core::trace::keep_hairlines(&mut field, w, h, scan, 2.5);
                let opts = crate::core::trace::TraceOptions {
                    threshold: Some(100),
                    tolerance: 0.6,
                    smooth: 0.5,
                    corner_angle: 70.0,
                    min_area: 4.0,
                    group_gap: Some(f32::MAX),
                    hairlines: 1.0,
                    // Lettering is drawn smooth: a jagged picture's ripples go.
                    reach: 4.0,
                    ..crate::core::trace::TraceOptions::default()
                };
                let traced =
                    crate::core::trace::trace(&field, w, h, scan, &opts).map_err(|_| {
                        CmdError::new(ErrorCode::NotFound, "the letters could not be outlined")
                            .vi("Không dựng được nét chữ")
                    })?;
                let contours: Vec<Contour> = traced
                    .objects
                    .into_iter()
                    .flat_map(|o| o.path.contours)
                    .collect();
                let path = PathData::new(contours, FillRule::EvenOdd);
                // The colours: given, the ink's own, or three read down the letters.
                let ink_rows = |y0: u32, y1: u32| -> Option<[u8; 4]> {
                    let (mut sum, mut n) = ([0u64; 3], 0u64);
                    for y in y0..y1 {
                        for x in b.0..b.2 {
                            let i = y as usize * w as usize + x as usize;
                            if mask.get(i).is_some_and(|m| *m > 0)
                                && let Some(q) = page.get(i * 4..i * 4 + 3)
                            {
                                for k in 0..3 {
                                    sum[k] += u64::from(q[k]);
                                }
                                n += 1;
                            }
                        }
                    }
                    (n > 0).then(|| {
                        [
                            (sum[0] / n) as u8,
                            (sum[1] / n) as u8,
                            (sum[2] / n) as u8,
                            255,
                        ]
                    })
                };
                let tall = b.3 - b.1;
                let colours: Vec<[u8; 4]> = match (fixed, p.gradient) {
                    (Some(c), _) => vec![c],
                    (None, true) => (0..3)
                        .filter_map(|k| {
                            let y0 = b.1 + tall * k / 3;
                            ink_rows(y0, (y0 + tall / 3).max(y0 + 1))
                        })
                        .collect(),
                    (None, false) => ink_rows(b.1, b.3).into_iter().collect(),
                };
                let first = colours.first().copied().unwrap_or([0, 0, 0, 255]);
                let mut st = style(Some(first), None);
                if colours.len() >= 2 {
                    let n = colours.len();
                    let (cx, top, bottom) = ((b.0 + b.2) as f32 / 2.0, b.1 as f32, b.3 as f32);
                    let mut g = Gradient::two_color(
                        GradientKind::Linear,
                        ColorValue::from_rgba8(colours[0]),
                        ColorValue::from_rgba8(colours[n - 1]),
                        AffineTransform {
                            a: 0.0,
                            b: bottom - top,
                            c: -(bottom - top),
                            d: 0.0,
                            e: cx,
                            f: top,
                        },
                    );
                    for (k, c) in colours.iter().enumerate() {
                        g.stops[k] = GradientStop {
                            offset: k as f32 / (n - 1) as f32,
                            color: ColorValue::from_rgba8(*c),
                        };
                    }
                    g.stop_count = n as u8;
                    st.fill = Paint::Gradient(g);
                }
                let nodes = path.total_nodes();
                let object = VectorObjectData::new(path, st, AffineTransform::IDENTITY);
                let name = format!("Chữ kiểu · {}", p.text.trim());
                Ok(Box::new(move |s: &mut Session<'_>| {
                    todo.remember(s, &objs);
                    let (layer, bounds) =
                        change(s, doc, "Vẽ chữ kiểu thành nét", |canvas| {
                            let (cw, ch) = (canvas.width, canvas.height);
                            let src_idx = super::vector_trace::source_index(canvas, None)
                                .unwrap_or(canvas.layer_stack.layers.len().saturating_sub(1));
                            let stack = &mut canvas.layer_stack;
                            let g = target_group(stack, None, p.group.as_deref(), src_idx, cw, ch)?;
                            let layer = layer_of(stack, object, &name, cw, ch);
                            let id = layer.id;
                            let bounds = bounds_of_layer(&layer);
                            put_in(stack, layer, g);
                            Ok((id, bounds))
                        })?;
                    Ok(Lettered {
                        layer,
                        bounds,
                        nodes,
                        colors: colours.iter().map(|c| hex([c[0], c[1], c[2]])).collect(),
                    })
                }) as iai_engine::Apply<Lettered>)
            }),
        }))
    }
}

// ---- vector.text_lines --------------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TextLinesParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The picture layer; as for vector.objects when omitted.
    pub source: Option<u32>,
    /// Only this part of the page (the same on every command of one redraw).
    pub rect: Option<RectPx>,
    /// The most colours to tell apart, 2 to 16 (12 when omitted).
    #[schemars(range(min = 2, max = 16))]
    pub colors: Option<u8>,
}

impl Validate for TextLinesParams {}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TextLineFound {
    pub bounds: Bounds,
    pub color: String,
    /// The letters' typical height, pixels (capitals and tall letters).
    pub letter_height: f32,
    /// text.add's sizePx to match it (the height over 0.72).
    pub size_px: f32,
    /// The objects that are its letters.
    pub objects: Vec<u32>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TextLinesOut {
    /// Top to bottom, left to right. Read the words on the picture
    /// yourself (vector.look on `bounds`); these give where and how big.
    pub lines: Vec<TextLineFound>,
}

static TEXT_LINES: CommandMeta = CommandMeta {
    id: "vector.text_lines",
    label_vi: "Đo các dòng chữ",
    label_en: "Find Text Lines",
    doc: "Find the lines of letters on a picture (a sign, a price list, a poster): each line's \
          bounds, colour, letter height, with the objects that are its letters. Read the words \
          yourself; set each line as real text with vector.text_line on its bounds. Changes \
          nothing.",
    effects: &[Effect::Query, Effect::Edit],
    featured: false,
};

pub struct TextLinesCmd;

impl Command for TextLinesCmd {
    type Params = TextLinesParams;
    type Output = TextLinesOut;
    fn meta(&self) -> &'static CommandMeta {
        &TEXT_LINES
    }
    fn plan(
        &self,
        s: &mut Session<'_>,
        p: TextLinesParams,
    ) -> Result<Plan<TextLinesOut>, CmdError> {
        let picture = Picture {
            doc: p.doc,
            source: p.source,
            rect: p.rect,
            colors: p.colors,
        };
        // On a worker: the lines in doubt are read by the OCR model (the
        // window held 0.3 s, 10/11).
        let todo = super::vector_draw::cut_todo(s, &picture)?;
        Ok(Plan::Job(iai_engine::Job {
            doc: Some(todo.doc),
            label_vi: "Đang đo các dòng chữ".into(),
            work: Box::new(move |cx| {
                cx.progress(0.2, "Đang đo các dòng chữ…");
                let objs = todo.objects()?;
                let found: Vec<TextLineFound> = super::vector_guard::word_lines(&objs)
                    .into_iter()
                    .map(|l| TextLineFound {
                        bounds: super::vector_draw::bounds_of(l.bounds),
                        color: hex(l.rgb),
                        letter_height: r1(l.tall),
                        size_px: r1(l.tall / 0.72),
                        objects: l.ids,
                    })
                    .collect();
                Ok(Box::new(move |s: &mut Session<'_>| {
                    todo.remember(s, &objs);
                    Ok(TextLinesOut { lines: found })
                }) as iai_engine::Apply<TextLinesOut>)
            }),
        }))
    }
}

// ---- vector.gradient / vector.glow: light ------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GradientShape {
    /// Along a line from `from` to `to`.
    #[default]
    Linear,
    /// Round about `from`, reaching `to`.
    Radial,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GradientParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The vector layer to paint.
    pub layer: u32,
    #[serde(default)]
    pub kind: GradientShape,
    /// Where the first colour is (document pixels) — for a radial one, the
    /// centre. With `to` left out: across the shape's box, left to right
    /// (radial: from its centre to its right side).
    #[serde(default)]
    pub from: Option<[f32; 2]>,
    /// Where the last colour is — for a radial one, a point on its rim.
    #[serde(default)]
    pub to: Option<[f32; 2]>,
    /// The colours from `from` to `to`, "#RRGGBB" or "#RRGGBBAA" (2 to 8),
    /// evenly spaced. When this, `stops` and `sample` are all omitted they
    /// are read off the picture under the layer along the line (4 of them).
    pub colors: Option<Vec<String>>,
    /// Or colours at their own places along the line, 0 at `from` to 1 at
    /// `to` (2 to 8).
    pub stops: Option<Vec<StopIn>>,
    /// Or read this many colours off the picture along the line (8 to 64;
    /// on a text layer: under the letters themselves) and keep the fewest
    /// stops, up to 8, that follow them within ΔE 3 (gold with its bright
    /// streak, a sunset). The answer gives `fitDeltaE`, how far the
    /// gradient strays from the picture at worst.
    #[schemars(range(min = 8, max = 64))]
    pub sample: Option<u32>,
    /// Paint the outline rather than the fill.
    #[serde(default)]
    pub stroke: bool,
}

/// A gradient's colour at its place.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StopIn {
    /// 0 at `from` to 1 at `to`.
    #[schemars(range(min = 0.0, max = 1.0))]
    pub offset: f32,
    /// "#RRGGBB" or "#RRGGBBAA".
    pub color: String,
}

impl Validate for GradientParams {
    fn validate(&self) -> Result<(), CmdError> {
        let given = [
            self.colors.is_some(),
            self.stops.is_some(),
            self.sample.is_some(),
        ];
        if given.iter().filter(|g| **g).count() > 1 {
            return Err(CmdError::bad_param(
                "colors",
                "one of colors, stops or sample, not two",
            ));
        }
        if let Some(c) = &self.colors {
            if !(2..=8).contains(&c.len()) {
                return Err(CmdError::bad_param("colors", "2 to 8 colours"));
            }
            for v in c {
                parse_color("colors", v)?;
            }
        }
        if let Some(st) = &self.stops {
            if !(2..=8).contains(&st.len()) {
                return Err(CmdError::bad_param("stops", "2 to 8 stops"));
            }
            for v in st {
                parse_color("stops", &v.color)?;
                if !(0.0..=1.0).contains(&v.offset) {
                    return Err(CmdError::bad_param("stops", "offsets from 0 to 1"));
                }
            }
        }
        if let Some(n) = self.sample
            && !(8..=64).contains(&n)
        {
            return Err(CmdError::bad_param("sample", "8 to 64 colours"));
        }
        Ok(())
    }
}

/// The colours to fill with, at their places (0 to 1), and how far the
/// gradient strays from the picture at worst when read off it (`sample`).
type Stops = (Vec<(f32, [u8; 4])>, Option<f32>);

/// The gradient's stops, from `colors` / `stops`, or read off the picture
/// along the line by `read` (`t` from 0 to 1): `sample` of them reduced to
/// the fewest that follow, else `plain` evenly.
fn gradient_stops(
    p: &GradientParams,
    plain: u32,
    read: &dyn Fn(f32) -> Option<[u8; 4]>,
) -> Result<Stops, CmdError> {
    if let Some(st) = &p.stops {
        let mut out: Vec<(f32, [u8; 4])> = st
            .iter()
            .map(|v| Ok((v.offset.clamp(0.0, 1.0), parse_color("stops", &v.color)?)))
            .collect::<Result<_, CmdError>>()?;
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        return Ok((out, None));
    }
    if let Some(c) = &p.colors {
        let n = c.len().max(2);
        let out = c
            .iter()
            .enumerate()
            .map(|(k, v)| Ok((k as f32 / (n - 1) as f32, parse_color("colors", v)?)))
            .collect::<Result<_, CmdError>>()?;
        return Ok((out, None));
    }
    let n = p.sample.unwrap_or(plain).max(2);
    let read: Vec<(f32, [u8; 4])> = (0..n)
        .filter_map(|k| {
            let t = k as f32 / (n - 1) as f32;
            read(t).map(|c| (t, c))
        })
        .collect();
    if p.sample.is_none() || read.len() < 3 {
        return Ok((read, None));
    }
    let (kept, worst) = fewest_stops(&read, 8, 3.0);
    Ok((kept, Some(worst)))
}

/// CIE76 ΔE between two colours.
fn delta_e(a: [u8; 4], b: [u8; 4]) -> f32 {
    let (la, lb) = (
        iai_doc::selection::rgb_to_lab(a[0], a[1], a[2]),
        iai_doc::selection::rgb_to_lab(b[0], b[1], b[2]),
    );
    ((la[0] - lb[0]).powi(2) + (la[1] - lb[1]).powi(2) + (la[2] - lb[2]).powi(2)).sqrt()
}

/// The colour a gradient of `stops` paints at `t` (straight between stops,
/// as it is drawn).
fn colour_at(stops: &[(f32, [u8; 4])], t: f32) -> [u8; 4] {
    let Some(first) = stops.first() else {
        return [0, 0, 0, 255];
    };
    if t <= first.0 {
        return first.1;
    }
    for pair in stops.windows(2) {
        let ((t0, c0), (t1, c1)) = (pair[0], pair[1]);
        if t <= t1 {
            let k = if t1 > t0 { (t - t0) / (t1 - t0) } else { 1.0 };
            return std::array::from_fn(|i| {
                (f32::from(c0[i]) + (f32::from(c1[i]) - f32::from(c0[i])) * k).round() as u8
            });
        }
    }
    stops.last().map_or(first.1, |l| l.1)
}

/// The fewest stops, up to `most`, taken from `read` (the first and last
/// always), that follow every colour read within `within` ΔE; the stop
/// added each time is the colour the gradient misses most. Returns them
/// and how far it strays at worst.
fn fewest_stops(read: &[(f32, [u8; 4])], most: usize, within: f32) -> (Vec<(f32, [u8; 4])>, f32) {
    let mut keep = vec![0, read.len() - 1];
    loop {
        let stops: Vec<(f32, [u8; 4])> = keep.iter().map(|&i| read[i]).collect();
        let (worst_at, worst) = read
            .iter()
            .enumerate()
            .map(|(i, (t, c))| (i, delta_e(*c, colour_at(&stops, *t))))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap_or((0, 0.0));
        if worst <= within || keep.len() >= most || keep.contains(&worst_at) {
            return (stops, (worst * 10.0).round() / 10.0);
        }
        keep.push(worst_at);
        keep.sort_unstable();
    }
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Painted {
    pub layer: u32,
    /// The colours used, first to last.
    pub colors: Vec<String>,
    /// Their places along the line, 0 to 1, when not evenly spaced.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offsets: Option<Vec<f64>>,
    /// With `sample`: how far the gradient strays from the picture at
    /// worst (ΔE; 3 or less is not seen).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fit_delta_e: Option<f32>,
}

static GRADIENT: CommandMeta = CommandMeta {
    id: "vector.gradient",
    label_vi: "Tô chuyển màu",
    label_en: "Gradient Fill",
    doc: "Fill a vector layer (or its outline) with a gradient: linear from `from` to `to`, or \
          radial about `from` reaching `to` — the light and shade of the picture (a glossy \
          button, a lit sphere, a sky). Give the colours, or leave them out to read them off \
          the picture along that line. On a text layer (gold or metallic lettering) the \
          gradient goes in the text, which stays editable: colours read under the letters \
          themselves (`from` top to `to` bottom for gold shading down the letters). One undo \
          step.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct GradientCmd;

/// The picture's colour at a point, from the lowest visible picture layer
/// (the one being redrawn).
fn picture_colour(canvas: &crate::core::canvas::Canvas, x: f32, y: f32) -> Option<[u8; 4]> {
    // The picture read by every drawing command: on a redraw sheet the
    // original, not the sheet's white paper below it (08/11).
    let idx = super::vector_trace::source_index(canvas, None).ok()?;
    let page = super::vector_trace::page_pixels(canvas, idx);
    let (w, h) = (canvas.width as i64, canvas.height as i64);
    let (xi, yi) = (x.round() as i64, y.round() as i64);
    if xi < 0 || yi < 0 || xi >= w || yi >= h {
        return None;
    }
    // A 3 × 3 average, so one noisy pixel does not set the colour.
    let mut sum = [0u32; 4];
    let mut n = 0u32;
    for dy in -1..=1i64 {
        for dx in -1..=1i64 {
            let (px, py) = ((xi + dx).clamp(0, w - 1), (yi + dy).clamp(0, h - 1));
            let i = ((py * w + px) * 4) as usize;
            if let Some(p) = page.get(i..i + 4) {
                for k in 0..4 {
                    sum[k] += u32::from(p[k]);
                }
                n += 1;
            }
        }
    }
    (n > 0).then(|| {
        [
            (sum[0] / n) as u8,
            (sum[1] / n) as u8,
            (sum[2] / n) as u8,
            255,
        ]
    })
}

impl Command for GradientCmd {
    type Params = GradientParams;
    type Output = Painted;
    fn meta(&self) -> &'static CommandMeta {
        &GRADIENT
    }
    fn plan(&self, s: &mut Session<'_>, p: GradientParams) -> Result<Plan<Painted>, CmdError> {
        use iai_doc::vector::color::ColorValue;
        use iai_doc::vector::style::{Gradient, GradientKind, GradientStop, Paint};
        let doc = s.doc_id(p.doc)?;
        let (from, to) = line_over(
            s.canvas(Some(doc))?,
            p.layer,
            p.from,
            p.to,
            false,
            matches!(p.kind, GradientShape::Radial),
        )?;
        // Lettering (gold on a price list): the gradient goes in the text
        // itself, which stays editable (plan M3.3).
        let is_text = {
            let canvas = s.canvas(Some(doc))?;
            let idx = iai_engine::layer_index(canvas, Some(p.layer))?;
            matches!(
                canvas.layer_stack.layers[idx].layer_type,
                LayerType::Text(_)
            )
        };
        if is_text {
            return text_gradient(s, doc, &p, from, to).map(Plan::Done);
        }
        let (stops, fit) = {
            let canvas = s.canvas(Some(doc))?;
            gradient_stops(&p, 4, &|t| {
                // The line lies on the drawing: read the picture under it.
                let [x, y] = super::vector_beside::picture_point(
                    canvas,
                    [
                        from[0] + (to[0] - from[0]) * t,
                        from[1] + (to[1] - from[1]) * t,
                    ],
                );
                picture_colour(canvas, x, y)
            })?
        };
        let colours: Vec<[u8; 4]> = stops.iter().map(|s| s.1).collect();
        if colours.len() < 2 {
            return Err(bad(
                "colors",
                "colours, or a line over the picture to read them from",
                "Cần màu, hoặc đường nằm trên ảnh để đọc màu",
            ));
        }
        let changed = change(s, doc, "Tô chuyển màu", |canvas| {
            let idx = iai_engine::layer_index(canvas, Some(p.layer))?;
            let layer = &mut canvas.layer_stack.layers[idx];
            let LayerType::Vector(VectorGeometry::Path(object)) = &layer.layer_type else {
                return Err(bad(
                    "layer",
                    "a vector path layer (vector.draw / build / import make them)",
                    "Layer này không phải đường vector",
                ));
            };
            let mut object = object.clone();
            // The gradient lives in the object's own space.
            let inv = object
                .transform
                .inverse()
                .ok_or_else(|| CmdError::internal("transform"))?;
            let a = inv.apply_point(Point::new(from[0], from[1]));
            let b = inv.apply_point(Point::new(to[0], to[1]));
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            // Unit x along the line (radial: the radius), unit y across it.
            let t = AffineTransform {
                a: dx,
                b: dy,
                c: -dy,
                d: dx,
                e: a.x,
                f: a.y,
            };
            let n = colours.len();
            let mut g = Gradient::two_color(
                match p.kind {
                    GradientShape::Linear => GradientKind::Linear,
                    GradientShape::Radial => GradientKind::Radial,
                },
                ColorValue::from_rgba8(colours[0]),
                ColorValue::from_rgba8(colours[n - 1]),
                t,
            );
            for (k, (at, c)) in stops.iter().enumerate().take(g.stops.len()) {
                g.stops[k] = GradientStop {
                    offset: *at,
                    color: ColorValue::from_rgba8(*c),
                };
            }
            g.stop_count = n.min(g.stops.len()) as u8;
            if p.stroke {
                object.style.stroke = Paint::Gradient(g);
            } else {
                object.style.fill = Paint::Gradient(g);
            }
            iai_vector::command_vector::apply_object_to_layer(layer, object);
            Ok(layer.id)
        })?;
        Ok(Plan::Done(painted(changed, &stops, fit)))
    }
}

/// The answer of a gradient: its colours, and their places when not even.
fn painted(layer: u32, stops: &[(f32, [u8; 4])], fit: Option<f32>) -> Painted {
    let n = stops.len().max(2);
    let even = stops
        .iter()
        .enumerate()
        .all(|(k, (t, _))| (t - k as f32 / (n - 1) as f32).abs() < 1e-3);
    Painted {
        layer,
        colors: stops.iter().map(|(_, c)| hex([c[0], c[1], c[2]])).collect(),
        offsets: (!even).then(|| {
            stops
                .iter()
                .map(|(t, _)| (f64::from(*t) * 1000.0).round() / 1000.0)
                .collect()
        }),
        fit_delta_e: fit,
    }
}

/// A text layer filled with a gradient from `from` to `to` (the drawing's
/// places): the colours given, or read off the picture under the letters
/// themselves at five places along the line (a pixel between two letters
/// is the background, not the gold).
fn text_gradient(
    s: &mut Session<'_>,
    doc: u32,
    p: &GradientParams,
    from: [f32; 2],
    to: [f32; 2],
) -> Result<Painted, CmdError> {
    let (stops, fit) = {
        let canvas = s.canvas(Some(doc))?;
        let idx = iai_engine::layer_index(canvas, Some(p.layer))?;
        let l = &canvas.layer_stack.layers[idx];
        let src = super::vector_trace::source_index(canvas, None)?;
        let page = super::vector_trace::page_pixels(canvas, src);
        let letters = l.flatten_tiles();
        let back = super::vector_beside::drawing_shift(canvas, l.id).round() as i64;
        let (cw, ch) = (i64::from(canvas.width), i64::from(canvas.height));
        let tall = shape_box(canvas, p.layer).map_or(20.0, |b| (b.3 - b.1).max(4.0));
        // Many samples: each reads a thinner slice across the letters.
        let r = if p.sample.is_some() {
            (tall / 16.0).max(1.0) as i64
        } else {
            (tall / 4.0).max(3.0) as i64
        };
        gradient_stops(p, 5, &|t| {
            let (px, py) = (
                (from[0] + (to[0] - from[0]) * t).round() as i64,
                (from[1] + (to[1] - from[1]) * t).round() as i64,
            );
            let (mut sum, mut n) = ([0u64; 3], 0u64);
            for dy in -r..=r {
                for dx in -r..=r {
                    let (x, y) = (px + dx, py + dy);
                    let (lx, ly) = (x - i64::from(l.offset.0), y - i64::from(l.offset.1));
                    if lx < 0 || ly < 0 || lx >= i64::from(l.width) || ly >= i64::from(l.height) {
                        continue;
                    }
                    let a = letters
                        .get(((ly * i64::from(l.width) + lx) * 4 + 3) as usize)
                        .copied()
                        .unwrap_or(0);
                    let (qx, qy) = (x - back, y);
                    if a < 160 || qx < 0 || qy < 0 || qx >= cw || qy >= ch {
                        continue;
                    }
                    let i = ((qy * cw + qx) * 4) as usize;
                    if let Some(q) = page.get(i..i + 3) {
                        for c in 0..3 {
                            sum[c] += u64::from(q[c]);
                        }
                        n += 1;
                    }
                }
            }
            if n == 0 {
                let [x, y] = super::vector_beside::picture_point(canvas, [px as f32, py as f32]);
                return picture_colour(canvas, x, y);
            }
            Some([
                (sum[0] / n) as u8,
                (sum[1] / n) as u8,
                (sum[2] / n) as u8,
                255,
            ])
        })?
    };
    let colours: Vec<[u8; 4]> = stops.iter().map(|s| s.1).collect();
    if colours.len() < 2 {
        return Err(bad(
            "colors",
            "colours, or a line over the letters to read them from",
            "Cần màu, hoặc đường đi qua chữ để đọc màu",
        ));
    }
    let fill = iai_text::text::TextFill {
        stops: stops.iter().map(|(t, c)| (*c, *t)).collect(),
        angle_deg: (to[1] - from[1]).atan2(to[0] - from[0]).to_degrees(),
    };
    let layer = change(s, doc, "Tô chuyển màu chữ", |canvas| {
        let idx = iai_engine::layer_index(canvas, Some(p.layer))?;
        let l = &canvas.layer_stack.layers[idx];
        let LayerType::Text(td) = &l.layer_type else {
            return Err(CmdError::internal("text layer"));
        };
        let mut td = td.clone();
        // The upright anchor the letters were set at.
        let delta = iai_text::text::rasterize_placed(&td).map_or((0, 0), |(_, d)| d);
        let origin = (l.offset.0 - delta.0, l.offset.1 - delta.1);
        let id = l.id;
        td.fill = Some(fill.clone());
        iai_canvas::canvas::text_layer::rasterize_into_layer(canvas, idx, origin, td);
        Ok(id)
    })?;
    Ok(painted(layer, &stops, fit))
}

// A soft edge in pure vectors, the way CorelDRAW's Contour and Illustrator's
// Blend build it: copies of the outline, each a little wider, stacked widest
// at the bottom. A point `t` (0 at the edge, 1 at the far end of the light)
// is covered by every ring at least that wide, so its brightness is what
// those rings add up to. Each ring's opacity is solved from the falloff we
// want, so the sum follows a smooth bell curve and no step shows.

/// How bright the light is at `t` of its reach, 1 at the edge and 0 at the
/// end: a bell curve, the shape of real light spreading out (and of a
/// Gaussian blur in Photoshop).
fn falloff(t: f32) -> f32 {
    let end = (-4.0f32).exp();
    (((-4.0 * t * t).exp() - end) / (1.0 - end)).clamp(0.0, 1.0)
}

/// The opacity of each ring, narrowest first, so that `n` stacked rings
/// add up to `strength` at the edge and fall off along `falloff`.
fn halo_alphas(n: u32, strength: f32) -> Vec<f32> {
    let n = n.max(1) as usize;
    // Wanted brightness in band j (between ring j-1 and ring j), covered by
    // rings j..n.
    let want: Vec<f32> = (0..n)
        .map(|j| (strength * falloff(j as f32 / n as f32)).clamp(0.0, 0.999))
        .collect();
    (0..n)
        .map(|j| {
            let next = want.get(j + 1).copied().unwrap_or(0.0);
            (1.0 - (1.0 - want[j]) / (1.0 - next)).clamp(0.0, 1.0)
        })
        .collect()
}

/// Rings enough for `size` pixels of light that no step shows (one every
/// 1.5 pixels, 6 to 32).
fn auto_steps(size: f32) -> u32 {
    ((size / 1.5).round() as u32).clamp(6, 32)
}

/// The letters of a text layer at `offset` as one outline (page pixels),
/// and the colour of the first of them.
fn text_outline(td: &TextData, offset: (i32, i32)) -> Option<(PathData, [u8; 4])> {
    let mut contours = Vec::new();
    let mut colour = None;
    for g in iai_text::text::text_to_curves(td, offset) {
        colour.get_or_insert(g.color);
        contours.extend(g.path.contours);
    }
    Some((PathData::new(contours, FillRule::NonZero), colour?))
}

/// Whether a page has words with light or a shadow made from them.
pub fn has_word_halos(canvas: &crate::core::canvas::Canvas) -> bool {
    canvas.layer_stack.layers.iter().any(|l| {
        l.name.starts_with("Ánh sáng: ")
            || l.name.starts_with("Bóng đổ: ")
            || l.name.starts_with("Viền chữ: ")
            || l.name.starts_with("Sáng trong ")
    })
}

/// The light and shadows made from words follow the words (plan M3.4):
/// after an edit, each ring of «Ánh sáng: X» / «Bóng đổ: X» (next to the
/// text layer X) and each «Sáng trong k: X» cut by it takes the letters'
/// outline again when the words changed; its colour, width, softness and
/// offset stay as they were made. A text layer is named by its words, so
/// edited it is renamed: a group no text of its name has any more goes to
/// the text beside it it lies over, and takes its new name.
pub fn follow_word_halos(canvas: &mut crate::core::canvas::Canvas) {
    const KINDS: [&str; 3] = ["Ánh sáng: ", "Bóng đổ: ", "Viền chữ: "];
    let stack = &canvas.layer_stack;
    let boxed = |l: &iai_doc::layer::Layer| {
        (
            l.offset.0,
            l.offset.1,
            l.offset.0 + l.width as i32,
            l.offset.1 + l.height as i32,
        )
    };
    // The text layers that may have light: id, parent, name, box.
    let texts: Vec<(u32, Option<u32>, String, (i32, i32, i32, i32))> = stack
        .layers
        .iter()
        .filter(|l| matches!(l.layer_type, LayerType::Text(_)))
        .map(|l| (l.id, l.parent_id, l.name.clone(), boxed(l)))
        .collect();
    // Each light's group: its id, kind, the text it is of.
    let mut links: Vec<(u32, &str, u32)> = Vec::new();
    for g in stack.layers.iter().filter(|g| g.is_group()) {
        let Some(kind) = KINDS.iter().find(|k| g.name.starts_with(**k)) else {
            continue;
        };
        let of = &g.name[kind.len()..];
        let named = texts.iter().find(|t| t.1 == g.parent_id && t.2 == of);
        let text = match named {
            Some(t) => Some(t.0),
            None => {
                // Where its rings lie.
                let rings = stack
                    .layers
                    .iter()
                    .filter(|l| l.parent_id == Some(g.id))
                    .map(boxed)
                    .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)));
                rings.and_then(|r| {
                    texts
                        .iter()
                        .filter(|t| t.1 == g.parent_id)
                        .filter(|t| {
                            // Not one that has its own light of this kind.
                            !stack.layers.iter().any(|o| {
                                o.is_group()
                                    && o.parent_id == g.parent_id
                                    && o.name == format!("{kind}{}", t.2)
                            })
                        })
                        .map(|t| {
                            let b = t.3;
                            let ix = (r.2.min(b.2) - r.0.max(b.0)).max(0) as i64;
                            let iy = (r.3.min(b.3) - r.1.max(b.1)).max(0) as i64;
                            (t.0, ix * iy)
                        })
                        .filter(|(_, a)| *a > 0)
                        .max_by_key(|(_, a)| *a)
                        .map(|(id, _)| id)
                })
            }
        };
        if let Some(t) = text {
            links.push((g.id, kind, t));
        }
    }
    if links.is_empty()
        && !stack
            .layers
            .iter()
            .any(|l| l.name.starts_with("Sáng trong ") && l.clip_parent_id.is_some())
    {
        return;
    }
    let mut changed = false;
    for (id, _, name, _) in &texts {
        let groups: Vec<(u32, &str)> = links
            .iter()
            .filter(|l| l.2 == *id)
            .map(|l| (l.0, l.1))
            .collect();
        let inner = canvas
            .layer_stack
            .layers
            .iter()
            .any(|l| l.clip_parent_id == Some(*id) && l.name.starts_with("Sáng trong "));
        if groups.is_empty() && !inner {
            continue;
        }
        let Some((outline, _)) = canvas
            .layer_stack
            .layers
            .iter()
            .find(|l| l.id == *id)
            .and_then(|l| match &l.layer_type {
                LayerType::Text(td) => text_outline(td, l.offset),
                _ => None,
            })
        else {
            continue;
        };
        let ids: Vec<u32> = groups.iter().map(|g| g.0).collect();
        for l in canvas.layer_stack.layers.iter_mut() {
            if let Some((_, kind)) = groups.iter().find(|g| g.0 == l.id) {
                let named = format!("{kind}{name}");
                if l.name != named {
                    l.name = named;
                    changed = true;
                }
                continue;
            }
            let inner_ring = l.clip_parent_id == Some(*id) && l.name.starts_with("Sáng trong ");
            if inner_ring && let Some((head, _)) = l.name.split_once(": ") {
                let named = format!("{head}: {name}");
                if l.name != named {
                    l.name = named;
                    changed = true;
                }
            }
            let ring = l.parent_id.is_some_and(|p| ids.contains(&p)) || inner_ring;
            if !ring {
                continue;
            }
            let LayerType::Vector(VectorGeometry::Path(o)) = &l.layer_type else {
                continue;
            };
            if o.path == outline {
                continue;
            }
            let mut o = o.clone();
            o.path = outline.clone();
            iai_vector::command_vector::apply_object_to_layer(l, o);
            changed = true;
        }
    }
    if changed {
        canvas.refresh_clip_masks();
        canvas.layer_revision = canvas.layer_revision.saturating_add(1);
    }
}

/// What a shape to make light or shadow from is: its outline, its parent
/// group and its name.
fn halo_source(
    canvas: &crate::core::canvas::Canvas,
    layer: u32,
) -> Result<(VectorObjectData, Option<u32>, String), CmdError> {
    let idx = iai_engine::layer_index(canvas, Some(layer))?;
    let l = &canvas.layer_stack.layers[idx];
    let object = match &l.layer_type {
        LayerType::Vector(VectorGeometry::Path(o)) => o.clone(),
        LayerType::Vector(VectorGeometry::Primitive(shape)) => shape.to_vector_object(l.offset),
        // Words (gold lettering with its glow, a title's shadow): the
        // letters' outlines; the text stays editable (plan M3.4).
        LayerType::Text(td) => {
            let (path, colour) = text_outline(td, l.offset)
                .ok_or_else(|| bad("layer", "a text with letters", "Chữ trống"))?;
            VectorObjectData::new(
                path,
                VectorStyle::filled(iai_doc::vector::color::ColorValue::from_rgba8(colour)),
                AffineTransform::IDENTITY,
            )
        }
        _ => {
            return Err(bad(
                "layer",
                "a vector or text layer",
                "Layer này không phải layer vector hay chữ",
            ));
        }
    };
    Ok((object, l.parent_id, l.name.clone()))
}

/// Stack `rings` (widest first) in a new group named `group_name`, just
/// under `under`. Returns the group and the ring layers.
fn halo_group(
    canvas: &mut crate::core::canvas::Canvas,
    under: u32,
    parent: Option<u32>,
    group_name: &str,
    ring_name: &str,
    rings: Vec<VectorObjectData>,
) -> (u32, Vec<u32>) {
    let (w, h) = (canvas.width, canvas.height);
    let stack = &mut canvas.layer_stack;
    // Words' light or shadow made again after the words changed: it takes
    // the place of the one made before, not a second one over it.
    let of_text = stack
        .layers
        .iter()
        .any(|l| l.id == under && matches!(l.layer_type, LayerType::Text(_)));
    if of_text
        && let Some(old) = stack
            .layers
            .iter()
            .find(|l| l.is_group() && l.name == group_name && l.parent_id == parent)
            .map(|l| l.id)
    {
        stack
            .layers
            .retain(|l| l.id != old && l.parent_id != Some(old));
    }
    let tmp = stack.add_layer(w, h);
    let gid = stack.layers.remove(tmp).id;
    let mut group = iai_doc::layer::Layer::new_group(gid, group_name, w, h);
    group.parent_id = parent;
    let at = stack.layers.iter().position(|l| l.id == under).unwrap_or(0);
    stack.layers.insert(at, group);
    let mut made = Vec::new();
    let n = rings.len();
    for (k, o) in rings.into_iter().enumerate() {
        let name = if n == 1 {
            ring_name.to_string()
        } else {
            format!("{ring_name} {}", k + 1)
        };
        let mut layer = layer_of(stack, o, &name, w, h);
        layer.parent_id = Some(gid);
        let id = layer.id;
        // Each one goes in just under the group row: above the ones before.
        let gi = stack.layers.iter().position(|l| l.id == gid).unwrap_or(0);
        stack.layers.insert(gi, layer);
        made.push(id);
    }
    (gid, made)
}

fn glow_strength() -> f32 {
    0.8
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GlowParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The vector layer that glows.
    pub layer: u32,
    /// The glow's colour, "#RRGGBB" (the light of a neon sign).
    pub color: String,
    /// How far it spreads past the shape, pixels.
    #[schemars(range(min = 1.0, max = 500.0))]
    pub size: f32,
    /// How bright at the shape's edge, 0 to 1 (0.8 when omitted).
    #[serde(default = "glow_strength")]
    #[schemars(range(min = 0.05, max = 1.0))]
    pub strength: f32,
    /// Rings of light; leave it out — enough are chosen for the size that
    /// it fades smoothly (6 to 32).
    #[schemars(range(min = 2, max = 48))]
    pub steps: Option<u32>,
    /// Inner glow: the light inside the shape, fading inward from its edge
    /// (a lit button, a glowing letter), cut by the shape (PowerClip).
    #[serde(default)]
    pub inner: bool,
}

impl Validate for GlowParams {
    fn validate(&self) -> Result<(), CmdError> {
        parse_color("color", &self.color).map(|_| ())
    }
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Glowed {
    /// The group the light went in, under the layer (an inner glow has
    /// none: its rings sit just above the shape, cut by it; this is the
    /// shape then).
    pub group: u32,
    pub layers: Vec<u32>,
}

static GLOW: CommandMeta = CommandMeta {
    id: "vector.glow",
    label_vi: "Phát sáng",
    label_en: "Outer Glow",
    doc: "Make a vector or text layer glow (neon, a lit line, a halo): light that hugs the shape's own \
          outline and fades smoothly outward like a blur, in a group «Ánh sáng: …» just under \
          it. Built as stacked outline rings (CorelDRAW Contour) whose opacities add up to a \
          bell curve, so it stays pure vectors in SVG, PDF and cutters. `inner: true`: the \
          light inside the shape instead, fading inward (cut by the shape). On a text layer \
          the letters glow and stay text, and the light follows the words when they are \
          edited. One undo step.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct GlowCmd;

impl Command for GlowCmd {
    type Params = GlowParams;
    type Output = Glowed;
    fn meta(&self) -> &'static CommandMeta {
        &GLOW
    }
    fn plan(&self, s: &mut Session<'_>, p: GlowParams) -> Result<Plan<Glowed>, CmdError> {
        use iai_doc::vector::style::Paint;
        let doc = s.doc_id(p.doc)?;
        let colour = parse_color("color", &p.color)?;
        let out = change(s, doc, "Phát sáng", |canvas| {
            let (object, parent, name) = halo_source(canvas, p.layer)?;
            // The line it already has, so the light starts at its edge.
            let base = if matches!(object.style.stroke, Paint::None) {
                0.0
            } else {
                object.style.stroke_style.width
            };
            let n = p.steps.unwrap_or_else(|| auto_steps(p.size)).clamp(2, 48);
            let alphas = halo_alphas(n, p.strength);
            // Widest and faintest first, so the bright core is on top.
            let rings = (0..n as usize)
                .rev()
                .map(|k| {
                    let mut o = object.clone();
                    o.style.fill = Paint::None;
                    o.style.stroke =
                        Paint::Solid(iai_doc::vector::color::ColorValue::from_rgba8(colour));
                    o.style.stroke_style.width = base + 2.0 * p.size * (k + 1) as f32 / n as f32;
                    o.style.stroke_style.join = LineJoin::Round;
                    o.style.stroke_style.cap = LineCap::Round;
                    o.style.opacity = alphas[k].max(0.004);
                    o
                })
                .collect();
            if p.inner {
                return Ok(inner_rings(canvas, p.layer, parent, &name, rings));
            }
            let (group, layers) = halo_group(
                canvas,
                p.layer,
                parent,
                &format!("Ánh sáng: {name}"),
                "Ánh sáng",
                rings,
            );
            Ok(Glowed { group, layers })
        })?;
        Ok(Plan::Done(out))
    }
}

/// An inner glow's rings (widest first) just above `shape`, each cut by it
/// (PowerClip): only their inner halves show.
fn inner_rings(
    canvas: &mut crate::core::canvas::Canvas,
    shape: u32,
    parent: Option<u32>,
    name: &str,
    rings: Vec<VectorObjectData>,
) -> Glowed {
    let (w, h) = (canvas.width, canvas.height);
    let mut layers = Vec::new();
    for (k, o) in rings.into_iter().enumerate() {
        let stack = &mut canvas.layer_stack;
        let mut layer = layer_of(stack, o, &format!("Sáng trong {}: {name}", k + 1), w, h);
        layer.parent_id = parent;
        layer.clip_parent_id = Some(shape);
        let id = layer.id;
        // Above the shape and the rings before it.
        let at = layers.last().copied().unwrap_or(shape);
        let i = stack.layers.iter().position(|l| l.id == at).unwrap_or(0);
        stack.layers.insert(i + 1, layer);
        layers.push(id);
    }
    canvas.refresh_clip_masks();
    Glowed {
        group: shape,
        layers,
    }
}

// ---- vector.freeform ---------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ColourPoint {
    /// Where on the page (document pixels).
    pub x: f32,
    pub y: f32,
    /// The colour there ("#RRGGBB"); read off the picture under it when
    /// left out.
    pub color: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct FreeformParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The vector layer to fill (its own fill stays under the colours).
    pub layer: u32,
    /// The colour points, 1 to 24: each colour spreads round its point and
    /// fades into the others.
    #[schemars(length(min = 1, max = 24))]
    pub points: Vec<ColourPoint>,
    /// How far each colour reaches, pixels; about half the shape's size
    /// when left out.
    pub reach: Option<f32>,
    /// The picture layer the colours are read from; as for vector.objects.
    pub source: Option<u32>,
}

impl Validate for FreeformParams {
    fn validate(&self) -> Result<(), CmdError> {
        if self.points.is_empty() || self.points.len() > 24 {
            return Err(CmdError::bad_param("points", "1 to 24 colour points"));
        }
        if self.reach.is_some_and(|r| !(r.is_finite() && r > 0.5)) {
            return Err(CmdError::bad_param("reach", "a distance over half a pixel"));
        }
        Ok(())
    }
}

static FREEFORM: CommandMeta = CommandMeta {
    id: "vector.freeform",
    label_vi: "Chuyển màu tự do",
    label_en: "Freeform Gradient",
    doc: "Colour a shape with a freeform (mesh-like) gradient, as Illustrator's Freeform \
          gradient: colour points inside it, each colour spreading round its point and \
          fading smoothly into the others — the shading of a sphere, a drop of water, a \
          petal, skin. Built from see-through radial gradients cut by the shape (PowerClip), \
          so it stays vectors in SVG and PDF. Colours left out are read off the picture under \
          each point. One undo step.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct FreeformCmd;

impl Command for FreeformCmd {
    type Params = FreeformParams;
    type Output = Glowed;
    fn meta(&self) -> &'static CommandMeta {
        &FREEFORM
    }
    fn plan(&self, s: &mut Session<'_>, p: FreeformParams) -> Result<Plan<Glowed>, CmdError> {
        use iai_doc::vector::color::ColorValue;
        use iai_doc::vector::style::{Gradient, GradientKind, GradientStop, Paint};
        let doc = s.doc_id(p.doc)?;
        // The colours: given, or read off the picture.
        let colours: Vec<[u8; 4]> = {
            let canvas = s.canvas(Some(doc))?;
            let picture = super::vector_trace::source_index(canvas, p.source)
                .ok()
                .map(|i| super::vector_trace::page_pixels(canvas, i));
            let (w, h) = (canvas.width as i64, canvas.height as i64);
            p.points
                .iter()
                .map(|pt| match &pt.color {
                    Some(c) => parse_color("points.color", c),
                    None => {
                        let (x, y) = (pt.x.round() as i64, pt.y.round() as i64);
                        let at = (x.clamp(0, w - 1) + y.clamp(0, h - 1) * w) as usize * 4;
                        picture
                            .as_ref()
                            .and_then(|px| px.get(at..at + 4))
                            .map(|q| [q[0], q[1], q[2], 255])
                            .ok_or_else(|| {
                                bad(
                                    "points.color",
                                    "a colour (no picture to read it from)",
                                    "Thiếu màu (không có ảnh để lấy màu)",
                                )
                            })
                    }
                })
                .collect::<Result<_, _>>()?
        };
        let out = change(s, doc, "Chuyển màu tự do", |canvas| {
            let (object, parent, name) = halo_source(canvas, p.layer)?;
            let b = object
                .layer_bounds(0.5)
                .ok_or_else(|| bad("layer", "a shape with an outline", "Hình trống"))?;
            let reach = p.reach.unwrap_or(b.w.max(b.h) * 0.5).max(1.0);
            let blots = p
                .points
                .iter()
                .zip(&colours)
                .map(|(pt, c)| {
                    let (x0, y0, x1, y1) = (pt.x - reach, pt.y - reach, pt.x + reach, pt.y + reach);
                    let path = iai_doc::vector::from_shape::ellipse_path(x0, y0, x1, y1);
                    let solid = ColorValue::from_rgba8(*c);
                    let clear = ColorValue::from_rgba8([c[0], c[1], c[2], 0]);
                    // The unit circle onto the blot: full colour at its point,
                    // gone at its reach (a smooth fall-off, eased in the middle).
                    let unit = AffineTransform {
                        a: reach,
                        b: 0.0,
                        c: 0.0,
                        d: reach,
                        e: pt.x,
                        f: pt.y,
                    };
                    let mut g = Gradient::two_color(GradientKind::Radial, solid, clear, unit);
                    g.stops[1] = GradientStop {
                        offset: 0.45,
                        color: ColorValue::from_rgba8([c[0], c[1], c[2], 150]),
                    };
                    g.stops[2] = GradientStop {
                        offset: 1.0,
                        color: clear,
                    };
                    g.stop_count = 3;
                    let mut style = object.style;
                    style.fill = Paint::Gradient(g);
                    style.stroke = Paint::None;
                    style.opacity = 1.0;
                    VectorObjectData::new(path, style, AffineTransform::IDENTITY)
                })
                .collect();
            let made = inner_rings(canvas, p.layer, parent, &name, blots);
            // Named as colours, not as light.
            for (k, id) in made.layers.iter().enumerate() {
                if let Some(l) = canvas.layer_stack.layers.iter_mut().find(|l| l.id == *id) {
                    l.name = format!("Màu {}: {name}", k + 1);
                }
            }
            Ok(made)
        })?;
        Ok(Plan::Done(out))
    }
}

fn shadow_opacity() -> f32 {
    0.45
}

fn shadow_colour() -> String {
    "#000000".to_string()
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TextStrokeParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The text layer (or a vector layer) to put the outline round.
    pub layer: u32,
    /// How far the outline reaches out from the letters, pixels.
    #[schemars(range(min = 0.3, max = 200.0))]
    pub width: f32,
    /// "#RRGGBB" or "#RRGGBBAA".
    pub color: String,
}

impl Validate for TextStrokeParams {
    fn validate(&self) -> Result<(), CmdError> {
        parse_color("color", &self.color)?;
        if !(self.width.is_finite() && self.width > 0.0) {
            return Err(CmdError::bad_param("width", "above 0"));
        }
        Ok(())
    }
}

static TEXT_STROKE: CommandMeta = CommandMeta {
    id: "vector.text_stroke",
    label_vi: "Viền chữ",
    label_en: "Text Outline",
    doc: "Put a coloured outline round words (a sticker's white rim round its title, a dark \
          edge round yellow letters): an outline `width` pixels out from the letters, in \
          `color`, in a group «Viền chữ: …» just under the text. The words stay text and the \
          outline follows them when they are edited; pure vectors in SVG and PDF. Again on \
          the same words: the new outline takes the old one's place. One undo step.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct TextStrokeCmd;

impl Command for TextStrokeCmd {
    type Params = TextStrokeParams;
    type Output = Glowed;
    fn meta(&self) -> &'static CommandMeta {
        &TEXT_STROKE
    }
    fn plan(&self, s: &mut Session<'_>, p: TextStrokeParams) -> Result<Plan<Glowed>, CmdError> {
        use iai_doc::vector::style::Paint;
        let doc = s.doc_id(p.doc)?;
        let colour = parse_color("color", &p.color)?;
        let out = change(s, doc, "Viền chữ", |canvas| {
            let (object, parent, name) = halo_source(canvas, p.layer)?;
            // Centred on the letters' edge and under them: the half
            // outside shows, `width` wide; round at the corners.
            let mut ring = object.clone();
            ring.style.fill = Paint::None;
            ring.style.stroke =
                Paint::Solid(iai_doc::vector::color::ColorValue::from_rgba8(colour));
            ring.style.stroke_style.width = 2.0 * p.width;
            ring.style.stroke_style.join = LineJoin::Round;
            ring.style.stroke_style.cap = LineCap::Round;
            let (group, layers) = halo_group(
                canvas,
                p.layer,
                parent,
                &format!("Viền chữ: {name}"),
                "Viền",
                vec![ring],
            );
            Ok(Glowed { group, layers })
        })?;
        Ok(Plan::Done(out))
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ShadowParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The vector layer that casts the shadow.
    pub layer: u32,
    /// Where the shadow falls from the shape, [dx, dy] pixels (down-right
    /// is positive).
    pub offset: [f32; 2],
    /// How soft its edge is, pixels (0 = a hard shadow, a flat copy).
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 300.0))]
    pub blur: f32,
    /// The shadow's colour, "#RRGGBB" (black when omitted).
    #[serde(default = "shadow_colour")]
    pub color: String,
    /// How dark, 0 to 1 (0.45 when omitted).
    #[serde(default = "shadow_opacity")]
    #[schemars(range(min = 0.05, max = 1.0))]
    pub opacity: f32,
}

impl Validate for ShadowParams {
    fn validate(&self) -> Result<(), CmdError> {
        parse_color("color", &self.color).map(|_| ())
    }
}

static SHADOW: CommandMeta = CommandMeta {
    id: "vector.shadow",
    label_vi: "Đổ bóng",
    label_en: "Drop Shadow",
    doc: "Give a vector or text layer a drop shadow: a copy of its shape moved by `offset`, in the \
          shadow's colour, its edge softened over `blur` pixels, in a group «Bóng đổ: …» just \
          under it. Pure vectors (stacked filled contours whose opacities add up to a blur), \
          so it stays in SVG and PDF. A text layer too (the letters' shadow, following the words when \
          they are edited; the words stay text). One undo step.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct ShadowCmd;

impl Command for ShadowCmd {
    type Params = ShadowParams;
    type Output = Glowed;
    fn meta(&self) -> &'static CommandMeta {
        &SHADOW
    }
    fn plan(&self, s: &mut Session<'_>, p: ShadowParams) -> Result<Plan<Glowed>, CmdError> {
        use iai_doc::vector::color::ColorValue;
        use iai_doc::vector::style::Paint;
        let doc = s.doc_id(p.doc)?;
        let colour = parse_color("color", &p.color)?;
        let out = change(s, doc, "Đổ bóng", |canvas| {
            let (mut object, parent, name) = halo_source(canvas, p.layer)?;
            object.transform.e += p.offset[0];
            object.transform.f += p.offset[1];
            let filled = !matches!(object.style.fill, Paint::None);
            let base = if matches!(object.style.stroke, Paint::None) {
                0.0
            } else {
                object.style.stroke_style.width
            };
            let paint = Paint::Solid(ColorValue::from_rgba8(colour));
            let n = if p.blur < 0.5 { 1 } else { auto_steps(p.blur) };
            // A filled ring covers the whole inside as well, so the inside
            // gets every ring: exactly `opacity` there, fading outside.
            let alphas = halo_alphas(n, p.opacity);
            let rings = (0..n as usize)
                .rev()
                .map(|k| {
                    let mut o = object.clone();
                    if filled {
                        o.style.fill = paint;
                    }
                    let spread = if n == 1 {
                        0.0
                    } else {
                        2.0 * p.blur * (k + 1) as f32 / n as f32
                    };
                    let width = base + spread;
                    if width > 0.0 {
                        o.style.stroke = paint;
                        o.style.stroke_style.width = width;
                        o.style.stroke_style.join = LineJoin::Round;
                        o.style.stroke_style.cap = LineCap::Round;
                    } else {
                        o.style.stroke = Paint::None;
                    }
                    o.style.opacity = if n == 1 {
                        p.opacity
                    } else {
                        alphas[k].max(0.004)
                    };
                    o
                })
                .collect();
            let (group, layers) = halo_group(
                canvas,
                p.layer,
                parent,
                &format!("Bóng đổ: {name}"),
                "Bóng",
                rings,
            );
            Ok(Glowed { group, layers })
        })?;
        Ok(Plan::Done(out))
    }
}

#[cfg(test)]
mod halo_tests {
    use super::*;

    /// What stacked rings add up to in each band, narrowest band first.
    fn bands(alphas: &[f32]) -> Vec<f32> {
        (0..alphas.len())
            .map(|j| 1.0 - alphas[j..].iter().map(|a| 1.0 - a).product::<f32>())
            .collect()
    }

    #[test]
    fn stacked_rings_add_up_to_a_smooth_falloff() {
        for n in [6u32, 12, 32] {
            let b = bands(&halo_alphas(n, 0.8));
            assert!(
                (b[0] - 0.8).abs() < 1e-3,
                "full strength at the edge: {b:?}"
            );
            for k in 1..b.len() {
                assert!(b[k] < b[k - 1], "it only fades outward: {b:?}");
                assert!(
                    b[k - 1] - b[k] < 0.8 * 2.6 / n as f32,
                    "no step stands out: {b:?}"
                );
                let want = 0.8 * falloff(k as f32 / n as f32);
                assert!((b[k] - want).abs() < 1e-3, "{k}: {} vs {want}", b[k]);
            }
        }
    }
}

// ---- vector.fade / blend / extrude / grid ----------------------------------

/// A vector layer's shape in canvas space with its style.
/// The box a vector layer's outline covers: (x0, y0, x1, y1).
fn shape_box(
    canvas: &crate::core::canvas::Canvas,
    layer: u32,
) -> Result<(f32, f32, f32, f32), CmdError> {
    let (path, _, _, _) = shape_of(canvas, layer)?;
    let b = iai_vector::vector::flatten::flatten_path(&path, 0.5)
        .iter()
        .flatten()
        .fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |b, q| {
            (b.0.min(q.x), b.1.min(q.y), b.2.max(q.x), b.3.max(q.y))
        });
    if b.0 > b.2 {
        return Err(bad("layer", "a shape with an outline", "Hình trống"));
    }
    Ok(b)
}

/// `from` and `to` as given, or a line over the shape's box when either is
/// left out: through its middle, `down` (top to bottom) or across (left to
/// right); `radial` starts it at the centre.
fn line_over(
    canvas: &crate::core::canvas::Canvas,
    layer: u32,
    from: Option<[f32; 2]>,
    to: Option<[f32; 2]>,
    down: bool,
    radial: bool,
) -> Result<([f32; 2], [f32; 2]), CmdError> {
    if let (Some(a), Some(b)) = (from, to) {
        // Places on the picture are the drawing's same places.
        use super::vector_beside::page_point;
        return Ok((page_point(canvas, layer, a), page_point(canvas, layer, b)));
    }
    let (x0, y0, x1, y1) = shape_box(canvas, layer)?;
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    Ok(match (down, radial) {
        (true, false) => ([cx, y0], [cx, y1]),
        (false, false) => ([x0, cy], [x1, cy]),
        (true, true) => ([cx, cy], [cx, y1]),
        (false, true) => ([cx, cy], [x1, cy]),
    })
}

fn shape_of(
    canvas: &crate::core::canvas::Canvas,
    layer: u32,
) -> Result<(PathData, VectorStyle, Option<u32>, String), CmdError> {
    let idx = iai_engine::layer_index(canvas, Some(layer))?;
    let l = &canvas.layer_stack.layers[idx];
    if let LayerType::Text(td) = &l.layer_type {
        // Lettering: its letters as one filled path in its colour.
        let groups = iai_text::text::text_to_curves(td, l.offset);
        let colour = groups
            .first()
            .map(|g| g.color)
            .ok_or_else(|| bad("layer", "text with letters", "Lớp chữ trống"))?;
        let contours = groups.into_iter().flat_map(|g| g.path.contours).collect();
        let style = VectorStyle::filled(iai_doc::vector::color::ColorValue::from_rgba8(colour));
        return Ok((
            PathData::new(contours, FillRule::NonZero),
            style,
            l.parent_id,
            l.name.clone(),
        ));
    }
    let (path, style) = iai_canvas::shaping::layer_canvas_path(l).ok_or_else(|| {
        bad(
            "layer",
            "a vector layer",
            "Layer này không phải layer vector",
        )
    })?;
    Ok((path, style, l.parent_id, l.name.clone()))
}

fn solid_rgba(p: &iai_doc::vector::style::Paint) -> Option<[u8; 4]> {
    match p {
        iai_doc::vector::style::Paint::Solid(c) => Some(c.to_rgba8()),
        _ => None,
    }
}

/// "#RRGGBBAA", the alpha kept.
fn hex_rgba(c: [u8; 4]) -> String {
    format!("#{:02X}{:02X}{:02X}{:02X}", c[0], c[1], c[2], c[3])
}

fn one_f() -> f32 {
    1.0
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct FadeParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The vector layer (its fill, a solid colour, fades).
    pub layer: u32,
    #[serde(default)]
    pub kind: GradientShape,
    /// Where it is most solid (radial: the centre). With `to` left out:
    /// down the shape's box, top to bottom (radial: centre to its side).
    #[serde(default)]
    pub from: Option<[f32; 2]>,
    /// Where it has faded (radial: a point on the rim).
    #[serde(default)]
    pub to: Option<[f32; 2]>,
    /// Opacity at `from`, 0 to 1 (1 when omitted).
    #[serde(default = "one_f")]
    pub from_opacity: f32,
    /// Opacity at `to` (0 when omitted).
    #[serde(default)]
    pub to_opacity: f32,
}

impl Validate for FadeParams {}

static FADE: CommandMeta = CommandMeta {
    id: "vector.fade",
    label_vi: "Mờ dần (trong suốt chuyển)",
    label_en: "Transparency Gradient",
    doc: "CorelDRAW's Transparency (fountain) / Illustrator's opacity gradient: a vector \
          layer's fill fades from `fromOpacity` at `from` to `toOpacity` at `to`, linear or \
          radial — a reflection, a shine, a shape melting into the background. Pure vectors. \
          One undo step.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct FadeCmd;

impl Command for FadeCmd {
    type Params = FadeParams;
    type Output = Painted;
    fn meta(&self) -> &'static CommandMeta {
        &FADE
    }
    fn plan(&self, s: &mut Session<'_>, p: FadeParams) -> Result<Plan<Painted>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        let (from, to) = line_over(
            s.canvas(Some(doc))?,
            p.layer,
            p.from,
            p.to,
            true,
            matches!(p.kind, GradientShape::Radial),
        )?;
        let fill = {
            let canvas = s.canvas(Some(doc))?;
            let (_, style, _, _) = shape_of(canvas, p.layer)?;
            solid_rgba(&style.fill)
                .or_else(|| solid_rgba(&style.stroke))
                .ok_or_else(|| {
                    bad(
                        "layer",
                        "a layer filled with one colour",
                        "Layer cần tô một màu để làm mờ dần",
                    )
                })?
        };
        let at = |o: f32| {
            let mut c = fill;
            c[3] = (f32::from(fill[3]) * o.clamp(0.0, 1.0)).round() as u8;
            hex_rgba(c)
        };
        GradientCmd.plan(
            s,
            GradientParams {
                doc: Some(doc),
                layer: p.layer,
                kind: p.kind,
                from: Some(from),
                to: Some(to),
                colors: Some(vec![at(p.from_opacity), at(p.to_opacity)]),
                stops: None,
                sample: None,
                stroke: false,
            },
        )
    }
}

fn five_steps() -> u32 {
    5
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BlendParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The shape it starts from.
    pub from: u32,
    /// The shape it turns into.
    pub to: u32,
    /// Shapes in between (5 when omitted).
    #[serde(default = "five_steps")]
    #[schemars(range(min = 1, max = 200))]
    pub steps: u32,
    /// The group's name; «Chuyển dần» when omitted.
    pub name: Option<String>,
}

impl Validate for BlendParams {}

static BLEND: CommandMeta = CommandMeta {
    id: "vector.blend",
    label_vi: "Chuyển dần hai hình (Blend)",
    label_en: "Blend",
    doc: "CorelDRAW's / Illustrator's Blend: `steps` shapes between two vector layers, their \
          outline, colour and outline width changing evenly from one to the other (a band of \
          colour steps, a shape morphing, lines fanning out, 3D-looking letters). In a group \
          between the two. One undo step.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct BlendCmd;

impl Command for BlendCmd {
    type Params = BlendParams;
    type Output = Glowed;
    fn meta(&self) -> &'static CommandMeta {
        &BLEND
    }
    fn plan(&self, s: &mut Session<'_>, p: BlendParams) -> Result<Plan<Glowed>, CmdError> {
        use iai_doc::vector::color::ColorValue;
        use iai_doc::vector::style::Paint;
        let doc = s.doc_id(p.doc)?;
        let out = change(s, doc, "Chuyển dần", |canvas| {
            let (pa, sa, parent, na) = shape_of(canvas, p.from)?;
            let (pb, sb, _, nb) = shape_of(canvas, p.to)?;
            let shapes = iai_vector::vector::contour::blend(&pa, &pb, p.steps as usize);
            if shapes.is_empty() {
                return Err(bad(
                    "from",
                    "two filled shapes",
                    "Cần hai hình có tô để chuyển dần",
                ));
            }
            let n = shapes.len();
            let mix = |a: &Paint, b: &Paint, t: f32| -> Paint {
                match (solid_rgba(a), solid_rgba(b)) {
                    (Some(x), Some(y)) => {
                        let m = |i: usize| {
                            (f32::from(x[i]) + (f32::from(y[i]) - f32::from(x[i])) * t).round()
                                as u8
                        };
                        Paint::Solid(ColorValue::from_rgba8([m(0), m(1), m(2), m(3)]))
                    }
                    _ if t < 0.5 => *a,
                    _ => *b,
                }
            };
            let rings: Vec<VectorObjectData> = shapes
                .into_iter()
                .enumerate()
                .map(|(k, path)| {
                    let t = (k + 1) as f32 / (n + 1) as f32;
                    let mut st = sa;
                    st.fill = mix(&sa.fill, &sb.fill, t);
                    st.stroke = mix(&sa.stroke, &sb.stroke, t);
                    st.stroke_style.width =
                        sa.stroke_style.width + (sb.stroke_style.width - sa.stroke_style.width) * t;
                    st.opacity = sa.opacity + (sb.opacity - sa.opacity) * t;
                    VectorObjectData::new(path, st, AffineTransform::IDENTITY)
                })
                .collect();
            // Under the upper of the two, the step nearest it on top.
            let (ia, ib) = (
                iai_engine::layer_index(canvas, Some(p.from))?,
                iai_engine::layer_index(canvas, Some(p.to))?,
            );
            let (under, rings) = if ib > ia {
                (p.to, rings)
            } else {
                (p.from, rings.into_iter().rev().collect())
            };
            let name = p
                .name
                .clone()
                .unwrap_or_else(|| format!("Chuyển dần: {na} → {nb}"));
            let (group, layers) = halo_group(canvas, under, parent, &name, "Bước", rings);
            Ok(Glowed { group, layers })
        })?;
        Ok(Plan::Done(out))
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ExtrudeParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The vector layer (a letter, a logo shape).
    pub layer: u32,
    /// Which way and how deep the side goes, [dx, dy] pixels (e.g. [6, 8]:
    /// down and to the right).
    pub depth: [f32; 2],
    /// The side's colour, "#RRGGBB"; the fill darkened when omitted.
    pub color: Option<String>,
    /// The side also fades darker towards the back.
    #[serde(default)]
    pub shade: bool,
}

impl Validate for ExtrudeParams {
    fn validate(&self) -> Result<(), CmdError> {
        if let Some(c) = &self.color {
            parse_color("color", c)?;
        }
        Ok(())
    }
}

static EXTRUDE: CommandMeta = CommandMeta {
    id: "vector.extrude",
    label_vi: "Nổi khối (Extrude)",
    label_en: "Extrude",
    doc: "CorelDRAW's Extrude: a vector layer stands out as a solid block — its side, the \
          area the shape sweeps going `depth` back, as one filled layer just under it (3D \
          letters, a raised badge). Pure vectors. One undo step.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct ExtrudeCmd;

impl Command for ExtrudeCmd {
    type Params = ExtrudeParams;
    type Output = Glowed;
    fn meta(&self) -> &'static CommandMeta {
        &EXTRUDE
    }
    fn plan(&self, s: &mut Session<'_>, p: ExtrudeParams) -> Result<Plan<Glowed>, CmdError> {
        use iai_doc::vector::color::ColorValue;
        use iai_doc::vector::style::Paint;
        let doc = s.doc_id(p.doc)?;
        let side_colour = p
            .color
            .as_deref()
            .map(|c| parse_color("color", c))
            .transpose()?;
        let out = change(s, doc, "Nổi khối", |canvas| {
            let (path, style, parent, name) = shape_of(canvas, p.layer)?;
            let side = iai_vector::vector::contour::sweep(&path, p.depth[0], p.depth[1])
                .ok_or_else(|| bad("layer", "a filled shape", "Layer cần có hình tô"))?;
            let base = solid_rgba(&style.fill)
                .or_else(|| solid_rgba(&style.stroke))
                .unwrap_or([80, 80, 80, 255]);
            let dark = side_colour.unwrap_or([
                (f32::from(base[0]) * 0.55) as u8,
                (f32::from(base[1]) * 0.55) as u8,
                (f32::from(base[2]) * 0.55) as u8,
                255,
            ]);
            let mut st = VectorStyle {
                fill: Paint::Solid(ColorValue::from_rgba8(dark)),
                ..VectorStyle::default()
            };
            st.stroke = Paint::None;
            let object = VectorObjectData::new(side, st, AffineTransform::IDENTITY);
            let (group, layers) = halo_group(
                canvas,
                p.layer,
                parent,
                &format!("Khối: {name}"),
                "Mặt bên",
                vec![object],
            );
            Ok(Glowed { group, layers })
        })?;
        if p.shade {
            // Darker towards the back: a fade across the side.
            let (canvas_from, canvas_to) = {
                let canvas = s.canvas(Some(doc))?;
                let (path, _, _, _) = shape_of(canvas, p.layer)?;
                let b = iai_doc::vector::flatten::flatten_path(&path, 0.5)
                    .iter()
                    .flatten()
                    .fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |b, q| {
                        (b.0.min(q.x), b.1.min(q.y), b.2.max(q.x), b.3.max(q.y))
                    });
                let c = ((b.0 + b.2) / 2.0, (b.1 + b.3) / 2.0);
                ([c.0, c.1], [c.0 + p.depth[0], c.1 + p.depth[1]])
            };
            if let Some(&side) = out.layers.first() {
                let canvas = s.canvas(Some(doc))?;
                let (_, st, _, _) = shape_of(canvas, side)?;
                if let Some(c) = solid_rgba(&st.fill) {
                    let back = [c[0] / 2, c[1] / 2, c[2] / 2, 255];
                    GradientCmd.plan(
                        s,
                        GradientParams {
                            doc: Some(doc),
                            layer: side,
                            kind: GradientShape::Linear,
                            from: Some(canvas_from),
                            to: Some(canvas_to),
                            colors: Some(vec![hex_rgba(c), hex_rgba(back)]),
                            stops: None,
                            sample: None,
                            stroke: false,
                        },
                    )?;
                }
            }
        }
        Ok(Plan::Done(out))
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GridParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The vector layer to repeat (it stays as the first copy).
    pub layer: u32,
    #[schemars(range(min = 1, max = 200))]
    pub columns: u32,
    #[schemars(range(min = 1, max = 200))]
    pub rows: u32,
    /// Step from one column to the next, pixels.
    pub dx: f32,
    /// Step from one row to the next, pixels.
    pub dy: f32,
    /// Every other row moved half a step across (a brick or honeycomb
    /// pattern).
    #[serde(default)]
    pub stagger: bool,
    /// The group's name; the layer's name when omitted.
    pub name: Option<String>,
}

impl Validate for GridParams {}

static GRID: CommandMeta = CommandMeta {
    id: "vector.grid",
    label_vi: "Nhân theo lưới",
    label_en: "Step and Repeat (grid)",
    doc: "Repeat a vector layer in columns and rows `dx` / `dy` apart (a pattern, a sheet of \
          stickers, dots, tiles), optionally staggered; the copies in a group with it. One undo \
          step.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct GridCmd;

impl Command for GridCmd {
    type Params = GridParams;
    type Output = Glowed;
    fn meta(&self) -> &'static CommandMeta {
        &GRID
    }
    fn plan(&self, s: &mut Session<'_>, p: GridParams) -> Result<Plan<Glowed>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        if p.columns * p.rows > 5000 {
            return Err(CmdError::bad_param("rows", "at most 5000 copies"));
        }
        let out = change(s, doc, "Nhân theo lưới", |canvas| {
            let (path, style, parent, name) = shape_of(canvas, p.layer)?;
            let mut copies = Vec::new();
            for r in 0..p.rows {
                for c in 0..p.columns {
                    if r == 0 && c == 0 {
                        continue;
                    }
                    let shift = if p.stagger && r % 2 == 1 {
                        p.dx / 2.0
                    } else {
                        0.0
                    };
                    let mut q = path.clone();
                    q.transform(&AffineTransform::translate(
                        c as f32 * p.dx + shift,
                        r as f32 * p.dy,
                    ));
                    copies.push(VectorObjectData::new(q, style, AffineTransform::IDENTITY));
                }
            }
            let gname = p.name.clone().unwrap_or_else(|| format!("Lưới: {name}"));
            // Copies go in under the layer, in reading order.
            let copies: Vec<_> = copies.into_iter().rev().collect();
            let (group, layers) = halo_group(canvas, p.layer, parent, &gname, &name, copies);
            Ok(Glowed { group, layers })
        })?;
        Ok(Plan::Done(out))
    }
}

// ---- vector.scatter ----------------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ScatterParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The motif to copy (a vector layer or lettering).
    pub layer: u32,
    /// The line or shape the copies sit along (its first outline).
    pub along: u32,
    /// How many copies, evenly spaced from end to end (round a closed
    /// shape: evenly all round).
    #[schemars(range(min = 2, max = 2000))]
    pub count: u32,
    /// Turn each copy to run with the line (beads on a string) instead of
    /// keeping it upright.
    #[serde(default)]
    pub rotate: bool,
    /// The group's name; "Rải: <motif>" when omitted.
    pub name: Option<String>,
}

impl Validate for ScatterParams {}

static SCATTER: CommandMeta = CommandMeta {
    id: "vector.scatter",
    label_vi: "Rải hình theo đường",
    label_en: "Scatter Along Path",
    doc: "Copy a motif `count` times evenly along another layer's line or shape outline \
          (beads, a dotted border, flowers along a vine, stars round a ring), each centred on \
          the line and optionally turned with it; the copies in a group with the motif. One \
          undo step.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct ScatterCmd;

/// `count` points evenly spaced by length along the polyline, with the
/// direction there (radians). Closed: no copy doubled at the seam.
fn spaced_along(pts: &[[f32; 2]], closed: bool, count: u32) -> Vec<([f32; 2], f32)> {
    let mut pts = pts.to_vec();
    if pts.len() < 2 {
        return Vec::new();
    }
    if closed && pts.first() != pts.last() {
        pts.push(pts[0]);
    }
    let seg: Vec<f32> = pts
        .windows(2)
        .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
        .collect();
    let total: f32 = seg.iter().sum();
    if total <= 1e-3 || count == 0 {
        return Vec::new();
    }
    let gaps = if closed { count } else { (count - 1).max(1) };
    let step = total / gaps as f32;
    let (mut out, mut i, mut walked) = (Vec::new(), 0usize, 0.0f32);
    for k in 0..count {
        let want = (k as f32 * step).min(total);
        while i + 1 < seg.len() && walked + seg[i] < want {
            walked += seg[i];
            i += 1;
        }
        let (a, b) = (pts[i], pts[i + 1]);
        let t = if seg[i] > 1e-6 {
            ((want - walked) / seg[i]).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let at = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
        out.push((at, (b[1] - a[1]).atan2(b[0] - a[0])));
    }
    out
}

impl Command for ScatterCmd {
    type Params = ScatterParams;
    type Output = Glowed;
    fn meta(&self) -> &'static CommandMeta {
        &SCATTER
    }
    fn plan(&self, s: &mut Session<'_>, p: ScatterParams) -> Result<Plan<Glowed>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        if p.layer == p.along {
            return Err(bad(
                "along",
                "another layer",
                "Chọn một đường khác với hình mẫu",
            ));
        }
        let out = change(s, doc, "Rải hình theo đường", |canvas| {
            let (path, style, parent, name) = shape_of(canvas, p.layer)?;
            let (x0, y0, x1, y1) = shape_box(canvas, p.layer)?;
            let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
            let idx = iai_engine::layer_index(canvas, Some(p.along))?;
            let (line, closed) =
                iai_canvas::text_follow::text_path_points(&canvas.layer_stack.layers[idx])
                    .ok_or_else(|| bad("along", "a line or shape", "Lớp đó không có đường"))?;
            let copies: Vec<_> = spaced_along(&line, closed, p.count)
                .into_iter()
                .map(|(at, dir)| {
                    let turn = if p.rotate { dir } else { 0.0 };
                    let t = AffineTransform::translate(at[0], at[1])
                        .then(&AffineTransform::rotate(turn))
                        .then(&AffineTransform::translate(-cx, -cy));
                    let mut q = path.clone();
                    q.transform(&t);
                    VectorObjectData::new(q, style, AffineTransform::IDENTITY)
                })
                .rev()
                .collect();
            let gname = p.name.clone().unwrap_or_else(|| format!("Rải: {name}"));
            let (group, layers) = halo_group(canvas, p.layer, parent, &gname, &name, copies);
            Ok(Glowed { group, layers })
        })?;
        Ok(Plan::Done(out))
    }
}

// ---- vector.knife / round_corners / table ----------------------------------

/// The page-sized half of the plane left of the line a → b (y down: "left"
/// as you look along it), as a polygon.
fn half_plane(a: [f32; 2], b: [f32; 2], reach: f32) -> PathData {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l = dx.hypot(dy).max(1e-6);
    let (ux, uy) = (dx / l * reach, dy / l * reach);
    // Left normal on screen.
    let (nx, ny) = (uy, -ux);
    let p = |x: f32, y: f32| Node::sharp(Point::new(x, y));
    PathData::new(
        vec![Contour::new(
            vec![
                p(a[0] - ux, a[1] - uy),
                p(a[0] + ux, a[1] + uy),
                p(a[0] + ux + nx, a[1] + uy + ny),
                p(a[0] - ux + nx, a[1] - uy + ny),
            ],
            true,
        )],
        FillRule::NonZero,
    )
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct KnifeParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The vector layer to cut.
    pub layer: u32,
    /// Two points of the cutting line (it runs on past them). Left out:
    /// across the middle of the shape, level (`vertical`: up and down).
    #[serde(default)]
    pub from: Option<[f32; 2]>,
    #[serde(default)]
    pub to: Option<[f32; 2]>,
    /// With no points: cut the shape down its middle rather than across.
    #[serde(default)]
    pub vertical: bool,
    /// Pull the two halves apart by this many pixels (0: they stay touching).
    #[serde(default)]
    pub gap: f32,
}

impl Validate for KnifeParams {}

static KNIFE: CommandMeta = CommandMeta {
    id: "vector.knife",
    label_vi: "Dao cắt",
    label_en: "Knife",
    doc: "CorelDRAW's Knife: cut a vector layer in two along a straight line through `from` \
          and `to` (a split badge, a two-tone shape, a broken letter); each half its own layer \
          with the original's look, optionally pulled `gap` pixels apart. One undo step.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct KnifeCmd;

impl Command for KnifeCmd {
    type Params = KnifeParams;
    type Output = Glowed;
    fn meta(&self) -> &'static CommandMeta {
        &KNIFE
    }
    fn plan(&self, s: &mut Session<'_>, p: KnifeParams) -> Result<Plan<Glowed>, CmdError> {
        use iai_vector::vector::boolean::{BooleanOp, boolean};
        let doc = s.doc_id(p.doc)?;
        let out = change(s, doc, "Dao cắt", |canvas| {
            let reach = (canvas.width + canvas.height) as f32 * 4.0;
            let (from, to) = line_over(canvas, p.layer, p.from, p.to, p.vertical, false)?;
            let (path, style, parent, name) = shape_of(canvas, p.layer)?;
            let left = half_plane(from, to, reach);
            let right = half_plane(to, from, reach);
            let halves: Vec<PathData> = [left, right]
                .iter()
                .filter_map(|h| boolean(&path, h, BooleanOp::Intersect))
                .filter(|r| !r.contours.is_empty())
                .collect();
            if halves.len() < 2 {
                return Err(bad(
                    "from",
                    "a line across the shape",
                    "Đường cắt phải đi qua hình",
                ));
            }
            let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
            let l = dx.hypot(dy).max(1e-6);
            let (nx, ny) = (dy / l * p.gap / 2.0, -dx / l * p.gap / 2.0);
            let pieces: Vec<VectorObjectData> = halves
                .into_iter()
                .zip([1.0f32, -1.0])
                .map(|(mut h, side)| {
                    h.transform(&AffineTransform::translate(nx * side, ny * side));
                    VectorObjectData::new(h, style, AffineTransform::IDENTITY)
                })
                .collect();
            let (group, layers) = halo_group(
                canvas,
                p.layer,
                parent,
                &format!("Cắt: {name}"),
                &name,
                pieces,
            );
            // The cut replaces the whole.
            if let Ok(i) = iai_engine::layer_index(canvas, Some(p.layer)) {
                canvas.layer_stack.layers.remove(i);
            }
            Ok(Glowed { group, layers })
        })?;
        Ok(Plan::Done(out))
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RoundParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The vector layer.
    pub layer: u32,
    /// The corners' radius, pixels.
    #[schemars(range(min = 0.5, max = 2000.0))]
    pub radius: f32,
}

impl Validate for RoundParams {}

static ROUND: CommandMeta = CommandMeta {
    id: "vector.round_corners",
    label_vi: "Bo góc",
    label_en: "Fillet / Round Corners",
    doc: "Round every corner of any vector shape (a star, a badge, a traced shape — not only \
          rectangles) to `radius`, outer and inner corners alike: CorelDRAW's Fillet, \
          Illustrator's Round Corners. One undo step.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct RoundCornersCmd;

impl Command for RoundCornersCmd {
    type Params = RoundParams;
    type Output = Painted;
    fn meta(&self) -> &'static CommandMeta {
        &ROUND
    }
    fn plan(&self, s: &mut Session<'_>, p: RoundParams) -> Result<Plan<Painted>, CmdError> {
        use iai_vector::vector::contour::offset_path;
        let doc = s.doc_id(p.doc)?;
        let r = p.radius;
        let layer = change(s, doc, "Bo góc", |canvas| {
            let (path, style, _, _) = shape_of(canvas, p.layer)?;
            let round = LineJoin::Round;
            // Grow then shrink rounds the inner corners; shrink then grow
            // the outer ones.
            let rounded = offset_path(&path, r, round, 4.0)
                .and_then(|q| offset_path(&q, -r, round, 4.0))
                .and_then(|q| offset_path(&q, -r, round, 4.0))
                .and_then(|q| offset_path(&q, r, round, 4.0))
                .ok_or_else(|| {
                    bad(
                        "radius",
                        "a radius smaller than half the shape",
                        "Bán kính quá lớn so với hình",
                    )
                })?;
            let idx = iai_engine::layer_index(canvas, Some(p.layer))?;
            let object = VectorObjectData::new(rounded, style, AffineTransform::IDENTITY);
            iai_vector::command_vector::apply_object_to_layer(
                &mut canvas.layer_stack.layers[idx],
                object,
            );
            Ok(p.layer)
        })?;
        Ok(Plan::Done(Painted {
            layer,
            colors: Vec::new(),
            offsets: None,
            fit_delta_e: None,
        }))
    }
}

// ---- vector.envelope ---------------------------------------------------------

/// How `vector.envelope` bends a shape inside its box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EnvelopeKind {
    /// The whole shape bent up into an arch (down with a negative amount).
    Arch,
    /// The top bowed up and the bottom down, the middle swelling.
    Bulge,
    /// The middle pinched in (a bulge the other way).
    Squeeze,
    /// One wave across.
    Wave,
    /// A flag: the wave grows from the left edge.
    Flag,
    /// Only the top edge arched, the bottom kept straight.
    ArcTop,
    /// Only the bottom edge arched, the top kept straight.
    ArcBottom,
    /// Narrow at the top, full width at the bottom (a perspective).
    Taper,
}

fn envelope_amount() -> f32 {
    0.3
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct EnvelopeParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The vector or text layer to bend (text becomes curves).
    pub layer: u32,
    pub kind: EnvelopeKind,
    /// How strong, as a share of the shape's height (0.3 when omitted;
    /// negative bends the other way).
    #[serde(default = "envelope_amount")]
    #[schemars(range(min = -2.0, max = 2.0))]
    pub amount: f32,
}

impl Validate for EnvelopeParams {
    fn validate(&self) -> Result<(), CmdError> {
        if !self.amount.is_finite() || self.amount.abs() > 2.0 {
            return Err(CmdError::bad_param("amount", "a number from -2 to 2"));
        }
        Ok(())
    }
}

static ENVELOPE: CommandMeta = CommandMeta {
    id: "vector.envelope",
    label_vi: "Uốn theo khung (Envelope)",
    label_en: "Envelope",
    doc: "Bend a shape (or lettering, which becomes curves) inside its box, as CorelDRAW's \
          Envelope or Illustrator's Warp do: arch, bulge, squeeze, wave, flag, arc_top, \
          arc_bottom, taper; `amount` is a share of the height. The curves are bent smoothly \
          (each segment cut finer first). One undo step.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct EnvelopeCmd;

/// Where `p` goes, bent as `kind` says inside the box `(x0, y0, w, h)`.
pub fn envelope_point(kind: EnvelopeKind, amount: f32, b: (f32, f32, f32, f32), p: Point) -> Point {
    use std::f32::consts::PI;
    let (x0, y0, w, h) = b;
    let u = ((p.x - x0) / w.max(1e-3)).clamp(-0.5, 1.5);
    let v = ((p.y - y0) / h.max(1e-3)).clamp(-0.5, 1.5);
    let a = amount * h;
    let arc = (PI * u).sin();
    let dy = match kind {
        EnvelopeKind::Arch => -a * arc,
        EnvelopeKind::Bulge => a * arc * (2.0 * v - 1.0) * 0.5,
        EnvelopeKind::Squeeze => -a * arc * (2.0 * v - 1.0) * 0.5,
        EnvelopeKind::Wave => a * 0.5 * (2.0 * PI * u).sin(),
        EnvelopeKind::Flag => a * 0.5 * (2.0 * PI * u).sin() * u,
        EnvelopeKind::ArcTop => -a * arc * (1.0 - v),
        EnvelopeKind::ArcBottom => a * arc * v,
        EnvelopeKind::Taper => 0.0,
    };
    let x = match kind {
        // The top row is narrowed by `amount` about the middle.
        EnvelopeKind::Taper => {
            let k = 1.0 - amount.clamp(-1.0, 1.0) * (1.0 - v.clamp(0.0, 1.0));
            x0 + w * 0.5 + (p.x - x0 - w * 0.5) * k
        }
        _ => p.x,
    };
    Point::new(x, p.y + dy)
}

/// Cut every segment of `path` into `n` pieces (straight ones too, so they
/// can bend), keeping its shape exactly.
pub fn subdivide(path: &PathData, n: usize) -> PathData {
    let n = n.max(1);
    let lerp =
        |a: Point, b: Point, t: f32| Point::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
    // A cubic cut at t: the left piece and the rest.
    let split = |c: [Point; 4], t: f32| {
        let (q0, q1, q2) = (
            lerp(c[0], c[1], t),
            lerp(c[1], c[2], t),
            lerp(c[2], c[3], t),
        );
        let (r0, r1) = (lerp(q0, q1, t), lerp(q1, q2, t));
        let m = lerp(r0, r1, t);
        ([c[0], q0, r0, m], [m, r1, q2, c[3]])
    };
    let contours = path
        .contours
        .iter()
        .map(|c| {
            let count = c.nodes.len();
            let segments = if c.closed {
                count
            } else {
                count.saturating_sub(1)
            };
            if segments == 0 {
                return c.clone();
            }
            let mut pieces: Vec<[Point; 4]> = Vec::with_capacity(segments * n);
            for i in 0..segments {
                let a = &c.nodes[i];
                let b = &c.nodes[(i + 1) % count];
                let p0 = a.anchor;
                let p3 = b.anchor;
                let mut rest = [
                    p0,
                    a.out_handle.unwrap_or(p0),
                    b.in_handle.unwrap_or(p3),
                    p3,
                ];
                for k in 0..n {
                    if k + 1 == n {
                        pieces.push(rest);
                    } else {
                        let (left, right) = split(rest, 1.0 / (n - k) as f32);
                        pieces.push(left);
                        rest = right;
                    }
                }
            }
            let smooth = iai_doc::vector::path::NodeKind::Smooth;
            let mut nodes: Vec<Node> = pieces
                .iter()
                .enumerate()
                .map(|(j, piece)| {
                    // An original node keeps its kind (a corner stays one).
                    let kind = if j % n == 0 {
                        c.nodes[j / n].kind
                    } else {
                        smooth
                    };
                    let prev = match j {
                        0 if !c.closed => None,
                        0 => pieces.last().map(|q| q[2]),
                        _ => Some(pieces[j - 1][2]),
                    };
                    Node {
                        anchor: piece[0],
                        in_handle: prev,
                        out_handle: Some(piece[1]),
                        kind,
                    }
                })
                .collect();
            if !c.closed
                && let Some(last) = pieces.last()
            {
                nodes.push(Node {
                    anchor: last[3],
                    in_handle: Some(last[2]),
                    out_handle: None,
                    kind: c.nodes[count - 1].kind,
                });
            }
            Contour::new(nodes, c.closed)
        })
        .collect();
    PathData::new(contours, path.fill_rule)
}

/// `path` bent as `kind` says inside its own box.
pub fn envelope(path: &PathData, kind: EnvelopeKind, amount: f32) -> Option<PathData> {
    let b = iai_doc::vector::flatten::tight_bounds(path, 0.5)?;
    let bx = (b.x, b.y, b.w, b.h);
    let mut fine = subdivide(path, 8);
    let map = |p: Point| envelope_point(kind, amount, bx, p);
    for c in &mut fine.contours {
        for n in &mut c.nodes {
            n.anchor = map(n.anchor);
            n.in_handle = n.in_handle.map(map);
            n.out_handle = n.out_handle.map(map);
        }
    }
    Some(fine)
}

impl Command for EnvelopeCmd {
    type Params = EnvelopeParams;
    type Output = Painted;
    fn meta(&self) -> &'static CommandMeta {
        &ENVELOPE
    }
    fn plan(&self, s: &mut Session<'_>, p: EnvelopeParams) -> Result<Plan<Painted>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        let layer = change(s, doc, "Uốn theo khung", |canvas| {
            let (path, style, _, _) = shape_of(canvas, p.layer)?;
            let bent = envelope(&path, p.kind, p.amount)
                .ok_or_else(|| bad("layer", "a shape with an outline", "Hình trống"))?;
            let idx = iai_engine::layer_index(canvas, Some(p.layer))?;
            let object = VectorObjectData::new(bent, style, AffineTransform::IDENTITY);
            iai_vector::command_vector::apply_object_to_layer(
                &mut canvas.layer_stack.layers[idx],
                object,
            );
            Ok(p.layer)
        })?;
        Ok(Plan::Done(Painted {
            layer,
            colors: Vec::new(),
            offsets: None,
            fit_delta_e: None,
        }))
    }
}

fn table_stroke() -> f32 {
    2.0
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TableParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The table's box: top-left, width, height (document pixels).
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// The cells' text, row by row (the first row is the header when
    /// `headerFill` is given); its size sets the rows and columns.
    #[serde(default)]
    #[schemars(length(max = 200))]
    pub cells: Vec<Vec<String>>,
    /// Or read them from a spreadsheet: an Excel (.xlsx / .xls), .ods or
    /// .csv file's first sheet, its first row the header.
    pub file: Option<String>,
    /// Cells joined into one, each [row, column, rows, columns] from its
    /// top-left cell (0-based): [0, 0, 1, 3] makes the first row's three
    /// cells one title. The text is the top-left cell's; rules inside it
    /// are left out.
    pub merge: Option<Vec<[usize; 4]>>,
    /// Column widths as shares of the width (e.g. [3, 1, 1]); equal when
    /// omitted.
    pub columns: Option<Vec<f32>>,
    /// Rule colour "#RRGGBB" (none when omitted).
    pub rules: Option<String>,
    #[serde(default = "table_stroke")]
    pub rule_width: f32,
    /// The header row's background.
    pub header_fill: Option<String>,
    /// Every other body row's background (zebra stripes).
    pub stripe_fill: Option<String>,
    /// Text colour (black when omitted) and the header's.
    pub color: Option<String>,
    pub header_color: Option<String>,
    /// A font on this computer; Arial when omitted.
    pub font: Option<String>,
    /// Letter size; fitted to the rows when omitted.
    pub size_px: Option<f32>,
    /// Columns whose text is centred (0-based); the rest start left, numbers
    /// (last column by default) right.
    pub centered: Option<Vec<usize>>,
    /// The group's name; «Bảng» when omitted.
    pub name: Option<String>,
}

impl Validate for TableParams {
    fn validate(&self) -> Result<(), CmdError> {
        for c in [
            &self.rules,
            &self.header_fill,
            &self.stripe_fill,
            &self.color,
            &self.header_color,
        ]
        .into_iter()
        .flatten()
        {
            parse_color("color", c)?;
        }
        if self.cells.iter().any(|r| r.is_empty()) {
            return Err(CmdError::bad_param("cells", "rows with at least one cell"));
        }
        if self.cells.is_empty() == self.file.is_none() {
            return Err(CmdError::bad_param(
                "cells",
                "`cells` or a spreadsheet `file`",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Tabled {
    pub group: u32,
    /// The text layers, row by row.
    pub texts: Vec<Vec<u32>>,
}

static TABLE: CommandMeta = CommandMeta {
    id: "vector.table",
    label_vi: "Bảng",
    label_en: "Table",
    doc: "Lay out a table (a price list, a timetable, a menu): rows and columns in a box, the \
          header row and zebra stripes filled, rules drawn, each cell's text a real text layer \
          (left, centred, or right for prices), all in a group «Bảng». Change a cell later with \
          text.set on its layer. One undo step.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct TableCmd;

impl Command for TableCmd {
    type Params = TableParams;
    type Output = Tabled;
    fn meta(&self) -> &'static CommandMeta {
        &TABLE
    }
    fn plan(&self, s: &mut Session<'_>, p: TableParams) -> Result<Plan<Tabled>, CmdError> {
        use iai_doc::model::text::TextAlign;
        use iai_doc::vector::color::ColorValue;
        use iai_doc::vector::style::Paint;
        let doc = s.doc_id(p.doc)?;
        let mut p = p;
        if let Some(f) = &p.file {
            let t = iai_layout::mail_merge::read_data_file(std::path::Path::new(f))
                .map_err(|e| bad("file", "a spreadsheet that opens", &e))?;
            p.cells = std::iter::once(t.headers)
                .chain(t.rows)
                .filter(|r| r.iter().any(|c| !c.trim().is_empty()))
                .take(200)
                .collect();
            if p.cells.is_empty() {
                return Err(bad("file", "a sheet with rows", "Trang tính trống"));
            }
        }
        let rows = p.cells.len();
        let cols = p.cells.iter().map(Vec::len).max().unwrap_or(1);
        let spans = TableSpans::new(rows, cols, p.merge.as_deref().unwrap_or(&[]));
        let shares = p
            .columns
            .clone()
            .filter(|c| c.len() == cols && c.iter().all(|v| *v > 0.0))
            .unwrap_or_else(|| vec![1.0; cols]);
        let total: f32 = shares.iter().sum();
        let mut xs = vec![p.x];
        for sh in &shares {
            let last = *xs.last().unwrap_or(&p.x);
            xs.push(last + p.w * sh / total);
        }
        let row_h = p.h / rows as f32;
        let size = p.size_px.unwrap_or(row_h * 0.5).max(4.0);
        let colour = |c: &Option<String>, d: [u8; 4]| -> Result<[u8; 4], CmdError> {
            c.as_deref().map_or(Ok(d), |c| parse_color("color", c))
        };
        let text_c = colour(&p.color, [0, 0, 0, 255])?;
        let head_c = colour(&p.header_color, text_c)?;
        let family = TextFontFamily::from_storage_name(&format!(
            "System:{}",
            p.font.as_deref().unwrap_or("Arial")
        ));
        let rect = |x0: f32, y0: f32, x1: f32, y1: f32| {
            let n = |x: f32, y: f32| Node::sharp(Point::new(x, y));
            PathData::new(
                vec![Contour::new(
                    vec![n(x0, y0), n(x1, y0), n(x1, y1), n(x0, y1)],
                    true,
                )],
                FillRule::NonZero,
            )
        };
        let solid = |c: [u8; 4]| VectorStyle::filled(ColorValue::from_rgba8(c));
        let mut shapes: Vec<(VectorObjectData, String)> = Vec::new();
        if let Some(c) = &p.header_fill {
            let c = parse_color("headerFill", c)?;
            shapes.push((
                VectorObjectData::new(
                    rect(p.x, p.y, p.x + p.w, p.y + row_h),
                    solid(c),
                    AffineTransform::IDENTITY,
                ),
                "Nền tiêu đề".into(),
            ));
        }
        if let Some(c) = &p.stripe_fill {
            let c = parse_color("stripeFill", c)?;
            let first = usize::from(p.header_fill.is_some());
            for r in (first..rows).filter(|r| (r - first) % 2 == 1) {
                let y = p.y + row_h * r as f32;
                shapes.push((
                    VectorObjectData::new(
                        rect(p.x, y, p.x + p.w, y + row_h),
                        solid(c),
                        AffineTransform::IDENTITY,
                    ),
                    format!("Nền dòng {}", r + 1),
                ));
            }
        }
        if let Some(c) = &p.rules {
            let c = parse_color("rules", c)?;
            let mut st = VectorStyle {
                fill: Paint::None,
                ..VectorStyle::default()
            };
            st.stroke = Paint::Solid(ColorValue::from_rgba8(c));
            st.stroke_style.width = p.rule_width.max(0.1);
            let line = |a: (f32, f32), b: (f32, f32)| {
                PathData::new(
                    vec![Contour::new(
                        vec![
                            Node::sharp(Point::new(a.0, a.1)),
                            Node::sharp(Point::new(b.0, b.1)),
                        ],
                        false,
                    )],
                    FillRule::NonZero,
                )
            };
            let mut contours = Vec::new();
            for r in 0..=rows {
                let y = p.y + row_h * r as f32;
                for (c0, c1) in runs(cols, |c| spans.rule_across(r, c)) {
                    contours.extend(line((xs[c0], y), (xs[c1], y)).contours);
                }
            }
            for (k, x) in xs.iter().enumerate() {
                for (r0, r1) in runs(rows, |r| spans.rule_down(r, k)) {
                    let (y0, y1) = (p.y + row_h * r0 as f32, p.y + row_h * r1 as f32);
                    contours.extend(line((*x, y0), (*x, y1)).contours);
                }
            }
            shapes.push((
                VectorObjectData::new(
                    PathData::new(contours, FillRule::NonZero),
                    st,
                    AffineTransform::IDENTITY,
                ),
                "Đường kẻ".into(),
            ));
        }
        let centered = p.centered.clone().unwrap_or_default();
        let name = p.name.clone().unwrap_or_else(|| "Bảng".to_string());
        let out = change(s, doc, "Bảng", |canvas| {
            let (cw, ch) = (canvas.width, canvas.height);
            let stack = &mut canvas.layer_stack;
            let tmp = stack.add_layer(cw, ch);
            let gid = stack.layers.remove(tmp).id;
            let group = iai_doc::layer::Layer::new_group(gid, &name, cw, ch);
            stack.layers.push(group);
            for (o, n) in shapes {
                let mut l = layer_of(stack, o, &n, cw, ch);
                l.parent_id = Some(gid);
                let gi = stack.layers.iter().position(|l| l.id == gid).unwrap_or(0);
                stack.layers.insert(gi, l);
            }
            let pad = (row_h * 0.15).max(2.0);
            let mut texts = Vec::new();
            for (r, row) in p.cells.iter().enumerate() {
                let mut ids = Vec::new();
                for (c, cell) in row.iter().enumerate() {
                    let Some((rs, cs)) = spans.span_at(r, c) else {
                        continue;
                    };
                    if cell.trim().is_empty() || c + cs >= xs.len() {
                        continue;
                    }
                    let is_head = r == 0 && p.header_fill.is_some();
                    let align = if centered.contains(&c) || is_head {
                        TextAlign::Center
                    } else if c + 1 == cols && cols > 1 {
                        TextAlign::Right
                    } else {
                        TextAlign::Left
                    };
                    let td = TextData {
                        content: cell.clone(),
                        font_px: size,
                        color: if is_head { head_c } else { text_c },
                        font_family: family.clone(),
                        bold: is_head,
                        align,
                        ..TextData::default()
                    };
                    let Some((raster, delta)) = iai_text::text::rasterize_placed(&td) else {
                        continue;
                    };
                    let (x0, x1) = (xs[c] + pad, xs[c + cs] - pad);
                    let left = match align {
                        TextAlign::Left => x0,
                        TextAlign::Center => (x0 + x1 - raster.width as f32) / 2.0,
                        TextAlign::Right => x1 - raster.width as f32,
                    };
                    let span_h = row_h * rs as f32;
                    let top = p.y + row_h * r as f32 + (span_h - raster.height as f32) / 2.0;
                    let origin = (left.round() as i32 - delta.0, top.round() as i32 - delta.1);
                    let idx = canvas.layer_stack.add_layer(cw, ch);
                    iai_canvas::canvas::text_layer::rasterize_into_layer(canvas, idx, origin, td);
                    let mut l = canvas.layer_stack.layers.remove(idx);
                    l.parent_id = Some(gid);
                    let id = l.id;
                    let stack = &mut canvas.layer_stack;
                    let gi = stack.layers.iter().position(|l| l.id == gid).unwrap_or(0);
                    stack.layers.insert(gi, l);
                    ids.push(id);
                }
                texts.push(ids);
            }
            Ok(Tabled { group: gid, texts })
        })?;
        Ok(Plan::Done(out))
    }
}

/// Which cells of a table are joined (`TableParams::merge`).
struct TableSpans {
    rows: usize,
    cols: usize,
    /// Each cell's region: the cells of one merge share it.
    owner: Vec<usize>,
    /// The top-left cell of each merge: (rows, columns).
    heads: std::collections::HashMap<(usize, usize), (usize, usize)>,
}

impl TableSpans {
    fn new(rows: usize, cols: usize, merges: &[[usize; 4]]) -> Self {
        let mut owner: Vec<usize> = (0..rows * cols).collect();
        let mut heads = std::collections::HashMap::new();
        for m in merges {
            let [r, c, rs, cs] = *m;
            if r >= rows || c >= cols {
                continue;
            }
            let (rs, cs) = (rs.clamp(1, rows - r), cs.clamp(1, cols - c));
            // A merge over cells another merge took is skipped.
            let free =
                (r..r + rs).all(|y| (c..c + cs).all(|x| owner[y * cols + x] == y * cols + x));
            if !free || rs * cs == 1 {
                continue;
            }
            for y in r..r + rs {
                for x in c..c + cs {
                    owner[y * cols + x] = r * cols + c;
                }
            }
            heads.insert((r, c), (rs, cs));
        }
        Self {
            rows,
            cols,
            owner,
            heads,
        }
    }

    fn own(&self, r: usize, c: usize) -> usize {
        self.owner[r * self.cols + c]
    }

    /// The span of the cell whose text is drawn at (r, c); `None` inside
    /// a merge.
    fn span_at(&self, r: usize, c: usize) -> Option<(usize, usize)> {
        if r >= self.rows || c >= self.cols {
            return None;
        }
        if let Some(s) = self.heads.get(&(r, c)) {
            return Some(*s);
        }
        (self.own(r, c) == r * self.cols + c).then_some((1, 1))
    }

    /// Whether the rule above row `r` (the bottom edge when `r` is the
    /// row count) is drawn over column `c`.
    fn rule_across(&self, r: usize, c: usize) -> bool {
        r == 0 || r == self.rows || self.own(r - 1, c) != self.own(r, c)
    }

    /// Whether the rule left of column `k` (the right edge when `k` is the
    /// column count) is drawn beside row `r`.
    fn rule_down(&self, r: usize, k: usize) -> bool {
        k == 0 || k == self.cols || self.own(r, k - 1) != self.own(r, k)
    }
}

/// Runs of `0..n` where `on` holds, as (start, end) edges.
fn runs(n: usize, on: impl Fn(usize) -> bool) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut at: Option<usize> = None;
    for i in 0..=n {
        match (i < n && on(i), at) {
            (true, None) => at = Some(i),
            (false, Some(a)) => {
                out.push((a, i));
                at = None;
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests;
