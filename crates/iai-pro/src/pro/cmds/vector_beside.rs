//! The drawing beside the original ("Vẽ lại thành vector", stage 7): the
//! page is made twice as wide, the picture stays on the left and every
//! vector and text layer goes, in one group «Bản vector», the same place on
//! the right, so the two can be compared at a glance (and shown as a
//! before / after). `back` cuts the page back to the drawing alone.

use iai_doc::layer::{Layer, LayerType};
use iai_engine::{CmdError, Command, CommandMeta, Effect, ErrorCode, Plan, Session, Validate};
use iai_history::command::LayerStructureCommand;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::canvas::Canvas;

/// The group the drawing is gathered in.
pub const GROUP: &str = "Bản vector";

/// The space between the picture and the drawing.
pub fn gap(width: u32) -> u32 {
    (width / 25).max(16)
}

/// The width of the original page, if `wide` is a page made by `vector.beside`.
pub fn original_width(wide: u32) -> Option<u32> {
    let guess = (f64::from(wide) / 2.04) as u32;
    (guess.saturating_sub(20)..=guess.saturating_add(20).min(wide / 2))
        .find(|&w| w > 0 && 2 * w + gap(w) == wide)
}

/// The picture layer of a redraw sheet (see `vector.sheet`).
pub const SHEET_PICTURE: &str = "Ảnh gốc (vẽ lại)";

/// The name a picture placed into the drawing starts with
/// (`vector.place_art`): it belongs to the drawing, not to the original.
pub const ART_PREFIX: &str = "Ảnh ghép · ";

/// The name of a part of the original kept as it is in the drawing (a
/// photo copied across): it belongs to the drawing too.
pub const KEPT_PREFIX: &str = "Ảnh giữ · ";

/// A picture placed into the drawing (`vector.place_art`) or kept from the
/// original.
pub fn is_placed_art(l: &Layer) -> bool {
    l.is_raster()
        && !l.is_group()
        && (l.name.starts_with(ART_PREFIX) || l.name.starts_with(KEPT_PREFIX))
}

/// Where the picture and the drawing sit on a page made for comparing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    /// The picture's place on the page.
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    /// How far right of the picture the drawing is.
    pub dx: i32,
}

impl Layout {
    /// Whether the point lies on the picture.
    fn on_picture(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.w as i32 && py >= self.y && py < self.y + self.h as i32
    }
}

/// The picture layer of a redraw sheet, when the page is one.
pub fn sheet_picture(canvas: &Canvas) -> Option<usize> {
    let layers = &canvas.layer_stack.layers;
    // The sheet has its group too: a layer of that name alone is not one.
    layers
        .iter()
        .any(|l| l.is_group() && l.name == GROUP)
        .then(|| {
            layers
                .iter()
                .position(|l| l.name == SHEET_PICTURE && l.is_raster() && !l.is_group())
        })
        .flatten()
}

/// Where the picture and the drawing are, on a redraw sheet or on a page
/// made twice as wide by `vector.beside`.
pub fn layout(canvas: &Canvas) -> Option<Layout> {
    if let Some(i) = sheet_picture(canvas) {
        let l = &canvas.layer_stack.layers[i];
        return Some(Layout {
            x: l.offset.0,
            y: l.offset.1,
            w: l.width,
            h: l.height,
            dx: (l.width + gap(l.width)) as i32,
        });
    }
    let w = original_width(canvas.width)?;
    let grouped = canvas
        .layer_stack
        .layers
        .iter()
        .any(|l| l.is_group() && l.name == GROUP);
    grouped.then(|| Layout {
        x: 0,
        y: 0,
        w,
        h: canvas.height,
        dx: (w + gap(w)) as i32,
    })
}

/// Whether the page holds the drawing beside its picture.
pub fn is_beside(canvas: &Canvas) -> bool {
    layout(canvas).is_some()
}

// ---- one set of coordinates: the picture's ---------------------------------
//
// On a page laid out beside its picture, an agent says every place as it is
// on the picture (as vector.objects reports it), and is told places so: the
// app adds or takes off how far right the drawing is (plan 08/11, §1.4). A
// place given on the drawing's side already is taken as it is.

impl Layout {
    fn on_picture_f(&self, p: [f32; 2]) -> bool {
        p[0] >= self.x as f32
            && p[0] < (self.x + self.w as i32) as f32
            && p[1] >= self.y as f32
            && p[1] < (self.y + self.h as i32) as f32
    }
}

/// Whether layer `id` belongs to the drawing: inside «Bản vector», at any
/// depth.
pub fn in_drawing(canvas: &Canvas, id: u32) -> bool {
    let stack = &canvas.layer_stack;
    let Some(group) = stack
        .layers
        .iter()
        .find(|l| l.is_group() && l.name == GROUP)
        .map(|l| l.id)
    else {
        return false;
    };
    let parent = |id: u32| {
        stack
            .layers
            .iter()
            .find(|l| l.id == id)
            .and_then(|l| l.parent_id)
    };
    let mut at = parent(id);
    for _ in 0..64 {
        match at {
            Some(g) if g == group => return true,
            Some(g) => at = parent(g),
            None => return false,
        }
    }
    false
}

/// How far right of the picture layer `id` sits: the drawing's offset when
/// it is part of the drawing, else 0.
pub fn drawing_shift(canvas: &Canvas, id: u32) -> f32 {
    match layout(canvas) {
        Some(at) if in_drawing(canvas, id) => at.dx as f32,
        _ => 0.0,
    }
}

/// Where a place an agent gave on the picture is for layer `id`: on the
/// drawing's side when the layer is part of the drawing.
pub fn page_point(canvas: &Canvas, id: u32, p: [f32; 2]) -> [f32; 2] {
    match layout(canvas) {
        Some(at) if in_drawing(canvas, id) && at.on_picture_f(p) => [p[0] + at.dx as f32, p[1]],
        _ => p,
    }
}

/// The picture's place under a place of the page: a place on the drawing's
/// side moves back over the picture.
pub fn picture_point(canvas: &Canvas, p: [f32; 2]) -> [f32; 2] {
    match layout(canvas) {
        Some(at) if !at.on_picture_f(p) && at.on_picture_f([p[0] - at.dx as f32, p[1]]) => {
            [p[0] - at.dx as f32, p[1]]
        }
        _ => p,
    }
}

/// A box of layer `id` as an agent is told it: over the picture.
pub fn picture_rect(
    canvas: &Canvas,
    id: u32,
    r: iai_geom::geometry::Rect,
) -> iai_geom::geometry::Rect {
    let sx = drawing_shift(canvas, id);
    iai_geom::geometry::Rect::new(r.x - sx, r.y, r.w, r.h)
}

/// Where a layer's ink lies on the page.
/// By its outline: a shape cut by a frame elsewhere has no pixels of its
/// own yet (a colour blot of vector.freeform placed on the picture).
fn ink_box(l: &Layer) -> Option<iai_geom::geometry::Rect> {
    match &l.layer_type {
        LayerType::Text(td) => iai_text::text::text_to_curves(td, l.offset)
            .iter()
            .filter_map(|g| iai_doc::vector::flatten::tight_bounds(&g.path, 0.5))
            .reduce(|a, b| a.union(b)),
        _ => iai_canvas::shaping::layer_canvas_path(l)
            .and_then(|(path, _)| iai_doc::vector::flatten::tight_bounds(&path, 0.5)),
    }
    .or_else(|| {
        l.tiles.content_bounds().map(|(x0, y0, x1, y1)| {
            iai_geom::geometry::Rect::new(
                (l.offset.0 + x0) as f32,
                (l.offset.1 + y0) as f32,
                (x1 - x0) as f32,
                (y1 - y0) as f32,
            )
        })
    })
}

/// Where a layer's ink is centred on the page.
fn ink_centre(l: &Layer) -> Option<(i32, i32)> {
    ink_box(l).map(|b| {
        (
            (b.x + b.w * 0.5).round() as i32,
            (b.y + b.h * 0.5).round() as i32,
        )
    })
}

/// Where the ink of layer `id`, part of a drawing beside its picture, lies
/// over the picture (`doc.inspect`'s `onPicture`).
pub fn on_picture(canvas: &Canvas, id: u32) -> Option<(i32, i32, u32, u32)> {
    let at = layout(canvas)?;
    if !in_drawing(canvas, id) {
        return None;
    }
    let l = canvas.layer_stack.layers.iter().find(|l| l.id == id)?;
    if l.is_group() {
        return None;
    }
    let b = ink_box(l)?;
    Some((
        (b.x - at.dx as f32).floor() as i32,
        b.y.floor() as i32,
        b.w.ceil().max(0.0) as u32,
        b.h.ceil().max(0.0) as u32,
    ))
}

/// After each command on a page laid out for comparing: what was just drawn
/// over the picture moves the same place on the drawing's side and joins
/// «Bản vector», so the person sees the drawing grow beside the picture.
pub fn settle(canvas: &mut Canvas) {
    let Some(at) = layout(canvas) else {
        return;
    };
    let picks: Vec<u32> = canvas
        .layer_stack
        .layers
        .iter()
        .filter(|l| drawn(l) && l.visible)
        .filter(|l| ink_centre(l).is_some_and(|(x, y)| at.on_picture(x, y)))
        .map(|l| l.id)
        .collect();
    shift(canvas, &picks, at.dx);
    gather(canvas);
}

/// The picture of `canvas` and the drawing cut out: the drawing's part of
/// the page alone, at the picture's size, for saving.
pub fn cut_to_drawing(canvas: &mut Canvas) -> bool {
    let Some(at) = layout(canvas) else {
        return false;
    };
    let (cx, cy) = (at.x + at.dx, at.y);
    // Pictures placed finer than the page, and where they lie: the crop
    // rewrites the layers' pixels, and the files would lose them (09/11,
    // the giraffe: 242 px in the PDF instead of its 1024).
    let placed: Vec<(
        u32,
        std::sync::Arc<iai_doc::placed_image::PlacedImage>,
        [f32; 4],
    )> = canvas
        .layer_stack
        .layers
        .iter()
        .filter_map(|l| {
            let p = l.placed.as_ref().filter(|p| p.still_in(l))?;
            Some((l.id, p.clone(), p.on_page(l)))
        })
        .collect();
    let cut = canvas.crop(cx, cy, at.w, at.h, true);
    for (id, p, r) in placed {
        // Wholly on the drawing: its place again, the layer's pixels now.
        let inside = r[0] >= cx as f32
            && r[1] >= cy as f32
            && r[0] + r[2] <= (cx + at.w as i32) as f32
            && r[1] + r[3] <= (cy + at.h as i32) as f32;
        if let Some(l) = canvas.layer_stack.layers.iter_mut().find(|l| l.id == id)
            && inside
        {
            let rect = [
                r[0] - cx as f32 - l.offset.0 as f32,
                r[1] - cy as f32 - l.offset.1 as f32,
                r[2],
                r[3],
            ];
            let sig = iai_doc::placed_image::pixels_sig(&l.flatten_tiles(), l.width, l.height);
            l.placed = Some(std::sync::Arc::new(iai_doc::placed_image::PlacedImage {
                rect,
                sig,
                ..(*p).clone()
            }));
        }
    }
    cut
}

fn drawn(l: &Layer) -> bool {
    matches!(l.layer_type, LayerType::Vector(_) | LayerType::Text(_)) || is_placed_art(l)
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BesideParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// Cut the page back to the drawing alone (the picture is cut off).
    #[serde(default)]
    pub back: bool,
}
impl Validate for BesideParams {}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Beside {
    pub width: u32,
    pub height: u32,
    /// How far right of the picture the drawing is: add it to a place on
    /// the picture to find the same place in the drawing.
    pub vector_x: u32,
    /// Vector and text layers moved.
    pub moved: usize,
}

static BESIDE: CommandMeta = CommandMeta {
    id: "vector.beside",
    label_vi: "Đặt bản vector cạnh ảnh gốc",
    label_en: "Vector Beside Original",
    doc: "Make the page twice as wide (plus a small gap): the picture stays on the left, every \
          vector and text layer moves to the same place on the right, gathered in one group \
          «Bản vector», for comparing and for a before / after picture. From then on whatever \
          is drawn over the picture moves to the drawing by itself. vector.save writes only \
          the drawing. `back`: cut the page to the drawing alone. One undo step. (vector.sheet \
          does the same on a new A4 tab.)",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct BesideCmd;

impl Command for BesideCmd {
    type Params = BesideParams;
    type Output = Beside;
    fn meta(&self) -> &'static CommandMeta {
        &BESIDE
    }
    fn plan(&self, s: &mut Session<'_>, p: BesideParams) -> Result<Plan<Beside>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        let canvas = s.canvas_mut(Some(doc))?;
        let old = layout(canvas);
        if p.back {
            let at = old.ok_or_else(|| {
                CmdError::new(
                    ErrorCode::NotEnabled,
                    "the drawing is not beside its picture",
                )
                .vi("Bản vector chưa nằm cạnh ảnh gốc")
            })?;
            canvas.begin_undo_group("Chỉ giữ bản vector");
            let cut = cut_to_drawing(canvas);
            if cut {
                ungather(canvas);
            }
            canvas.end_undo_group();
            if !cut {
                return Err(CmdError::internal("crop"));
            }
            s.notice(
                "Đã cắt về cỡ cũ, chỉ giữ bản vector",
                "Cut back to the drawing",
            );
            return Ok(Plan::Done(Beside {
                width: at.w,
                height: at.h,
                vector_x: 0,
                moved: 0,
            }));
        }
        if let Some(at) = old {
            settle(canvas);
            let (w, h) = (canvas.width, canvas.height);
            return Ok(Plan::Done(Beside {
                width: w,
                height: h,
                vector_x: at.dx as u32,
                moved: 0,
            }));
        }
        let (w, h) = (canvas.width, canvas.height);
        canvas.begin_undo_group("Đặt cạnh ảnh gốc");
        let x = w + gap(w);
        if !canvas.resize(w + x, h) {
            canvas.end_undo_group();
            return Err(
                CmdError::new(ErrorCode::NotEnabled, "the page cannot be made wider")
                    .vi("Không nới trang được"),
            );
        }
        let picks: Vec<u32> = canvas
            .layer_stack
            .layers
            .iter()
            .filter(|l| drawn(l))
            .map(|l| l.id)
            .collect();
        let moved = shift(canvas, &picks, x as i32);
        gather(canvas);
        canvas.end_undo_group();
        s.notice(
            "Bản vector nằm bên phải ảnh gốc",
            "Drawing beside the original",
        );
        Ok(Plan::Done(Beside {
            width: w + x,
            height: h,
            vector_x: x,
            moved,
        }))
    }
}

// ---- vector.sheet ------------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SheetParams {
    /// The picture's document (see `doc.list`); the one shown when omitted.
    pub doc: Option<u32>,
    /// Redraw only this part of the picture (document pixels): the person
    /// chose it with a selection.
    pub rect: Option<iai_engine::cmds::common::RectPx>,
    /// The paper the drawing is printed on, fitted the way the picture is
    /// turned (A4 when nothing is said).
    pub paper: Option<super::vector_note::Paper>,
    /// Or the printed width, millimetres.
    pub width_mm: Option<f32>,
    /// Or the printed height, millimetres.
    pub height_mm: Option<f32>,
}
impl Validate for SheetParams {}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Sheet {
    /// The new tab: draw on it (every command takes this doc).
    pub doc: u32,
    pub width: u32,
    pub height: u32,
    /// The picture's place on the sheet.
    pub picture: iai_engine::cmds::common::RectPx,
    /// How far right of the picture the drawing appears.
    pub vector_x: u32,
    /// How large the drawing prints (vector.save writes it so).
    pub print: super::vector_note::Print,
}

static SHEET: CommandMeta = CommandMeta {
    id: "vector.sheet",
    label_vi: "Tờ vẽ lại A4",
    label_en: "Redraw Sheet",
    doc: "Open a new A4 (landscape) tab, shown, with the picture of `doc` pasted on the left as \
          the layer «Ảnh gốc» and room for the drawing on the right. Every drawing command on \
          this tab reads the picture and places its shapes by the picture's coordinates; what \
          lands over the picture moves at once to the same place on the right, into the group \
          «Bản vector», so the person watches the drawing grow beside the original. \
          vector.save writes only the drawing; vector.look compares the two.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct SheetCmd;

/// A4 landscape: the long side over the short.
const A4: f64 = 297.0 / 210.0;

impl Command for SheetCmd {
    type Params = SheetParams;
    type Output = Sheet;
    fn meta(&self) -> &'static CommandMeta {
        &SHEET
    }
    fn plan(&self, s: &mut Session<'_>, p: SheetParams) -> Result<Plan<Sheet>, CmdError> {
        let from = s.doc_id(p.doc)?;
        let title = s.document(Some(from))?.tab_title().to_string();
        // A customer's own vector file: its vectors are taken first.
        let source_file = s
            .document(Some(from))?
            .path
            .as_ref()
            .filter(|f| {
                f.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                    ["pdf", "svg", "svgz"].contains(&e.to_ascii_lowercase().as_str())
                })
            })
            .map(|f| f.display().to_string());
        let (rgba, w, h) = {
            let canvas = s.canvas(Some(from))?;
            let mut copy = canvas.export_snapshot();
            copy.flatten_full();
            let (rgba, w, h) = (copy.flatten_for_export(), canvas.width, canvas.height);
            match p.rect {
                Some(r) => cut_part(&rgba, w, h, r)?,
                None => (rgba, w, h),
            }
        };
        let (print, ppi) = super::vector_note::print_size(w, h, p.paper, p.width_mm, p.height_mm)?;
        let hash = super::vector_note::picture_hash(&rgba, w, h);
        let g = gap(w);
        let margin = g;
        let mut sw = 2 * w + g + 2 * margin;
        let mut sh = (f64::from(sw) / A4).round() as u32;
        if sh < h + 2 * margin {
            sh = h + 2 * margin;
            sw = (f64::from(sh) * A4).round() as u32;
        }
        if sw > 30000 || sh > 30000 {
            return Err(
                CmdError::new(ErrorCode::TooLarge, "the picture is too large")
                    .vi("Ảnh quá lớn để đặt lên tờ A4"),
            );
        }
        // The pair centred on the sheet.
        let x = ((sw - (2 * w + g)) / 2) as i32;
        let y = ((sh - h) / 2) as i32;
        let mut canvas = Canvas::from_rgba(vec![255u8; (sw * sh * 4) as usize], sw, sh);
        {
            let stack = &mut canvas.layer_stack;
            let idx = stack.add_layer(w, h);
            let l = &mut stack.layers[idx];
            l.name = SHEET_PICTURE.to_string();
            l.tiles = iai_raster::tile::TileMap::from_rgba(&rgba, w, h);
            l.width = w;
            l.height = h;
            l.offset = (x, y);
            l.locked = true;
            // The drawing's group, waiting above the picture.
            let gid = stack.next_id();
            stack.set_next_id(gid + 1);
            stack
                .layers
                .push(iai_doc::layer::Layer::new_group(gid, GROUP, sw, sh));
            stack.active_idx = idx;
        }
        canvas.flatten_full();
        // The drawing's pixels at its printed size: SVG, PDF, EPS and DXF
        // come out in those millimetres.
        canvas.metadata.resolution_ppi = ppi;
        let mut note = super::vector_note::RedrawNote::new(hash, print.clone());
        note.source_file = source_file;
        super::vector_note::write(&mut canvas, &note);
        let id = s.new_document_id();
        let mut d = iai_canvas::document::Document::from_canvas(id, canvas, None);
        d.title = format!("Vẽ lại – {title}");
        let doc = s.add_document(d);
        Ok(Plan::Done(Sheet {
            doc,
            width: sw,
            height: sh,
            picture: iai_engine::cmds::common::RectPx { x, y, w, h },
            vector_x: w + g,
            print,
        }))
    }
}

/// The part `r` of a `w` × `h` picture (clamped to it).
fn cut_part(
    rgba: &[u8],
    w: u32,
    h: u32,
    r: iai_engine::cmds::common::RectPx,
) -> Result<(Vec<u8>, u32, u32), CmdError> {
    let x0 = r.x.clamp(0, w as i32) as u32;
    let y0 = r.y.clamp(0, h as i32) as u32;
    let x1 = (r.x.saturating_add(r.w as i32)).clamp(0, w as i32) as u32;
    let y1 = (r.y.saturating_add(r.h as i32)).clamp(0, h as i32) as u32;
    if x1 <= x0 + 1 || y1 <= y0 + 1 {
        return Err(
            CmdError::bad_param("rect", "a part of the picture").vi("Vùng chọn nằm ngoài ảnh")
        );
    }
    let (cw, ch) = (x1 - x0, y1 - y0);
    let mut out = Vec::with_capacity((cw * ch * 4) as usize);
    for y in y0..y1 {
        let a = ((y * w + x0) * 4) as usize;
        let b = a + (cw * 4) as usize;
        out.extend_from_slice(rgba.get(a..b).ok_or_else(|| CmdError::internal("cut"))?);
    }
    Ok((out, cw, ch))
}

/// Move the layers `ids` across by `dx`, the others staying.
fn shift(canvas: &mut Canvas, ids: &[u32], dx: i32) -> usize {
    if ids.is_empty() {
        return 0;
    }
    // The canvas moves text and vector layers only; a picture kept or
    // placed in the drawing moves by its offset (09/11, second try: a part
    // copied and named «Ảnh giữ · …» joined the drawing but stayed over the
    // picture, and the agent deleted it). A copy of the locked picture is
    // locked too: it is the drawing's now, free to edit.
    let pictures: Vec<u32> = canvas
        .layer_stack
        .layers
        .iter()
        .filter(|l| ids.contains(&l.id) && is_placed_art(l))
        .map(|l| l.id)
        .collect();
    let mut moved = 0;
    if !pictures.is_empty() {
        let (cw, ch) = (canvas.width, canvas.height);
        let mut cmd = LayerStructureCommand::capture_before(
            "Dời ảnh sang bản vector",
            &canvas.layer_stack,
            cw,
            ch,
        );
        for l in canvas.layer_stack.layers.iter_mut() {
            if pictures.contains(&l.id) {
                l.offset.0 = l.offset.0.saturating_add(dx);
                l.locked = false;
                moved += 1;
            }
        }
        cmd.capture_after(&canvas.layer_stack, cw, ch);
        canvas.record(Box::new(cmd));
        canvas.layer_revision = canvas.layer_revision.saturating_add(1);
        canvas.flatten_full();
    }
    let rest: Vec<u32> = ids
        .iter()
        .copied()
        .filter(|i| !pictures.contains(i))
        .collect();
    if !rest.is_empty() {
        moved += canvas.shift_editable_layers(dx, 0, Some(&rest), "Dời bản vector");
    }
    moved
}

/// Take the drawing out of «Bản vector» (the folder goes): the page is no
/// longer one laid out for comparing.
fn ungather(canvas: &mut Canvas) {
    let (cw, ch) = (canvas.width, canvas.height);
    let Some(gi) = canvas
        .layer_stack
        .layers
        .iter()
        .position(|l| l.is_group() && l.name == GROUP)
    else {
        return;
    };
    let mut cmd =
        LayerStructureCommand::capture_before("Bỏ nhóm bản vector", &canvas.layer_stack, cw, ch);
    let stack = &mut canvas.layer_stack;
    let gid = stack.layers[gi].id;
    for l in stack.layers.iter_mut() {
        if l.parent_id == Some(gid) {
            l.parent_id = None;
        }
    }
    stack.layers.remove(gi);
    if let Some(pi) = stack
        .layers
        .iter()
        .position(|l| l.name == SHEET_PICTURE && l.is_raster() && !l.is_group())
    {
        stack.layers.remove(pi);
    }
    stack.active_idx = stack.active_idx.min(stack.layers.len().saturating_sub(1));
    cmd.capture_after(&canvas.layer_stack, cw, ch);
    canvas.record(Box::new(cmd));
    canvas.layer_revision = canvas.layer_revision.saturating_add(1);
    canvas.flatten_full();
}

/// Put every top-level drawing (a vector or text layer, or a folder of
/// them) in the group «Bản vector».
fn gather(canvas: &mut Canvas) {
    let (cw, ch) = (canvas.width, canvas.height);
    let stack = &canvas.layer_stack;
    let group = stack
        .layers
        .iter()
        .find(|l| l.is_group() && l.name == GROUP)
        .map(|l| l.id);
    let is_drawing = |i: usize| {
        let l = &stack.layers[i];
        if l.is_group() {
            let r = stack.group_member_range(i);
            !r.is_empty() && stack.layers[r].iter().all(|m| m.is_group() || drawn(m))
        } else {
            drawn(l)
        }
    };
    let loose: Vec<usize> = (0..stack.layers.len())
        .filter(|&i| {
            let l = &stack.layers[i];
            l.parent_id.is_none() && !l.is_background && Some(l.id) != group && is_drawing(i)
        })
        .collect();
    if loose.is_empty() {
        return;
    }
    let mut cmd = LayerStructureCommand::capture_before("Nhóm bản vector", stack, cw, ch);
    let stack = &mut canvas.layer_stack;
    for (i, l) in stack.layers.iter_mut().enumerate() {
        l.selected = loose.contains(&i) || Some(l.id) == group;
    }
    if let Some(gi) = stack.create_group_from_selected(cw, ch) {
        if let Some(g) = stack.layers.get_mut(gi) {
            g.name = GROUP.to_string();
        }
        // A folder «Bản vector» already there now sits inside the new one:
        // take its members out to the new one and drop the empty header.
        if let Some(old) = group {
            let new_id = stack.layers.get(gi).map(|g| g.id);
            for l in stack.layers.iter_mut() {
                if l.parent_id == Some(old) {
                    l.parent_id = new_id;
                }
            }
            if let Some(oi) = stack.layers.iter().position(|l| l.id == old) {
                stack.layers.remove(oi);
            }
            if let Some(ni) = stack.layers.iter().position(|l| Some(l.id) == new_id) {
                stack.active_idx = ni;
            }
        }
    }
    cmd.capture_after(&canvas.layer_stack, cw, ch);
    canvas.record(Box::new(cmd));
    canvas.layer_revision = canvas.layer_revision.saturating_add(1);
    canvas.flatten_full();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_width_round_trips() {
        for w in [10u32, 100, 399, 400, 1000, 1234, 4000, 7777] {
            assert_eq!(original_width(2 * w + gap(w)), Some(w), "w = {w}");
        }
        assert_eq!(original_width(1000), None);
    }

    use iai_engine::{CommandCall, Engine, HeadlessWorkspace, Policy, Reply, Source, Workspace};
    use serde_json::{Value, json};

    fn run(e: &mut Engine, ws: &mut HeadlessWorkspace, cmd: &str, args: Value) -> Value {
        match e.session(ws).execute(CommandCall::new(cmd, args)) {
            Ok(Reply::Done { result, .. }) => result,
            other => panic!("{cmd}: {other:?}"),
        }
    }

    /// Where the ink of the layer named `name` starts across the page.
    fn ink_x(ws: &mut HeadlessWorkspace, name: &str) -> i32 {
        let l = ws.documents_mut()[0]
            .canvas
            .layer_stack
            .layers
            .iter()
            .find(|l| l.name == name)
            .cloned()
            .unwrap_or_else(|| panic!("no layer {name}"));
        let (x0, ..) = l
            .tiles
            .content_bounds()
            .unwrap_or_else(|| panic!("{name} empty"));
        l.offset.0 + x0
    }

    #[test]
    fn cells_built_into_one_group_on_a_sheet_add_one_layer_each() {
        let mut e = Engine::new(crate::pro::cmds::registry(), Source::Test, Policy::all());
        let mut ws = HeadlessWorkspace::new();
        run(
            &mut e,
            &mut ws,
            "file.new",
            json!({"widthPx": 200, "heightPx": 100}),
        );
        run(&mut e, &mut ws, "vector.beside", json!({}));
        let count =
            |ws: &mut HeadlessWorkspace| ws.documents_mut()[0].canvas.layer_stack.layers.len();
        let mut counts = Vec::new();
        for k in 0..4 {
            run(
                &mut e,
                &mut ws,
                "vector.build",
                json!({"kind": "rect", "cx": 20 + k * 30, "cy": 50, "w": 20, "h": 20,
                    "fill": "#ff0000", "group": "Lưới ô", "name": format!("Ô {k}")}),
            );
            counts.push(count(&mut ws));
        }
        // 09/11: three more each time (the folders made again).
        assert_eq!(counts[3] - counts[1], 2, "{counts:?}");
        let stack = &ws.documents_mut()[0].canvas.layer_stack;
        let folders = stack
            .layers
            .iter()
            .filter(|l| l.is_group() && l.name == "Lưới ô")
            .count();
        assert_eq!(folders, 1);
    }

    #[test]
    fn drawing_goes_beside_the_picture_and_back() {
        let mut e = Engine::new(crate::pro::cmds::registry(), Source::Test, Policy::all());
        let mut ws = HeadlessWorkspace::new();
        run(
            &mut e,
            &mut ws,
            "file.new",
            json!({"widthPx": 200, "heightPx": 100}),
        );
        run(
            &mut e,
            &mut ws,
            "vector.build",
            json!({"kind": "circle", "cx": 50, "cy": 50, "r": 20, "fill": "#336699", "name": "Tròn"}),
        );
        let before = ink_x(&mut ws, "Tròn");
        let r = run(&mut e, &mut ws, "vector.beside", json!({}));
        let dx = 200 + gap(200) as i32;
        assert_eq!(r["width"], json!(2 * 200 + gap(200)));
        assert_eq!(r["vectorX"], json!(dx));
        assert!((ink_x(&mut ws, "Tròn") - (before + dx)).abs() <= 1);
        let canvas = &ws.documents_mut()[0].canvas;
        let group = canvas
            .layer_stack
            .layers
            .iter()
            .find(|l| l.name == GROUP)
            .map(|l| l.id);
        assert!(group.is_some());
        let i = canvas
            .layer_stack
            .layers
            .iter()
            .position(|l| l.name == "Tròn");
        let gi = canvas
            .layer_stack
            .layers
            .iter()
            .position(|l| Some(l.id) == group);
        let (Some(i), Some(gi)) = (i, gi) else {
            panic!("layers")
        };
        assert!(canvas.layer_stack.group_member_range(gi).contains(&i));
        // Something drawn later over the picture joins the drawing; the
        // first stays where it is.
        run(
            &mut e,
            &mut ws,
            "vector.build",
            json!({"kind": "rect", "cx": 150, "cy": 50, "w": 20, "h": 20, "fill": "#ff0000", "name": "Vuông"}),
        );
        // It moved over by itself, at once.
        assert!((ink_x(&mut ws, "Vuông") - (140 + dx)).abs() <= 1);
        run(&mut e, &mut ws, "vector.beside", json!({}));
        assert!((ink_x(&mut ws, "Vuông") - (140 + dx)).abs() <= 1);
        // Undo takes the square away whole (drawing and move are one step).
        run(&mut e, &mut ws, "edit.undo", json!({}));
        assert!(
            !ws.documents_mut()[0]
                .canvas
                .layer_stack
                .layers
                .iter()
                .any(|l| l.name == "Vuông")
        );
        assert!((ink_x(&mut ws, "Tròn") - (before + dx)).abs() <= 1);
        let n = ws.documents_mut()[0]
            .canvas
            .layer_stack
            .layers
            .iter()
            .filter(|l| l.name == GROUP)
            .count();
        assert_eq!(n, 1);
        run(&mut e, &mut ws, "vector.beside", json!({"back": true}));
        assert_eq!(ws.documents_mut()[0].canvas.width, 200);
        assert!((ink_x(&mut ws, "Tròn") - before).abs() <= 1);
    }

    #[test]
    fn sheet_shows_the_drawing_beside_the_picture_as_it_is_drawn() {
        let mut e = Engine::new(crate::pro::cmds::registry(), Source::Test, Policy::all());
        let mut ws = HeadlessWorkspace::new();
        run(
            &mut e,
            &mut ws,
            "file.new",
            json!({"widthPx": 200, "heightPx": 100}),
        );
        let r = run(&mut e, &mut ws, "vector.sheet", json!({}));
        let doc = r["doc"].as_u64().unwrap_or(0) as u32;
        let (px, py) = (
            r["picture"]["x"].as_i64().unwrap_or(0),
            r["picture"]["y"].as_i64().unwrap_or(0),
        );
        let dx = r["vectorX"].as_i64().unwrap_or(0);
        assert_eq!(dx, i64::from(200 + gap(200)));
        let (w, h) = (
            r["width"].as_u64().unwrap_or(0),
            r["height"].as_u64().unwrap_or(0),
        );
        assert!(w as i64 >= 2 * 200 + dx - 200 && (w as f64 / h as f64 - A4).abs() < 0.01);
        let i = ws
            .documents()
            .iter()
            .position(|d| d.id.0 == doc)
            .unwrap_or(9);
        assert_eq!(ws.active(), Some(i));
        // A circle placed by the picture's coordinates appears on the right.
        run(
            &mut e,
            &mut ws,
            "vector.build",
            json!({"doc": doc, "kind": "circle",
            "cx": px + 50, "cy": py + 50, "r": 20, "fill": "#336699", "name": "Tròn"}),
        );
        let c = &ws.documents()[i].canvas;
        let l = c
            .layer_stack
            .layers
            .iter()
            .find(|l| l.name == "Tròn")
            .cloned();
        let Some(l) = l else { panic!("no circle") };
        let (x0, ..) = l.tiles.content_bounds().unwrap_or_default();
        assert!(((l.offset.0 + x0) as i64 - (px + 30 + dx)).abs() <= 1);
        assert!(c.layer_stack.layers.iter().any(|l| l.name == GROUP));
        // vector.save writes the drawing alone, the picture's size.
        let dir = std::env::temp_dir().join("iai_sheet_test");
        let path = dir.join("a.svg");
        run(
            &mut e,
            &mut ws,
            "vector.save",
            json!({"doc": doc, "path": path.display().to_string()}),
        );
        let svg = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            svg.contains("width=\"200") || svg.contains("viewBox=\"0 0 200"),
            "{}",
            &svg[..svg.len().min(300)]
        );
        let _ = std::fs::remove_dir_all(dir);
        run(
            &mut e,
            &mut ws,
            "vector.beside",
            json!({"doc": doc, "back": true}),
        );
        let c = &ws.documents()[i].canvas;
        assert_eq!((c.width, c.height), (200, 100));
        assert!(layout(c).is_none());
        assert!(c.layer_stack.layers.iter().any(|l| l.name == "Tròn"));
    }

    #[test]
    fn a_sheet_builds_arcs_refuses_colour_tracing_and_saves_placed_art() {
        let mut e = Engine::new(crate::pro::cmds::registry(), Source::Test, Policy::all());
        let mut ws = HeadlessWorkspace::new();
        run(
            &mut e,
            &mut ws,
            "file.new",
            json!({"widthPx": 200, "heightPx": 100}),
        );
        let r = run(&mut e, &mut ws, "vector.sheet", json!({}));
        let doc = r["doc"].as_u64().unwrap_or(0) as u32;
        let (px, py) = (
            r["picture"]["x"].as_i64().unwrap_or(0),
            r["picture"]["y"].as_i64().unwrap_or(0),
        );
        // A rainbow band over the top.
        let arc = run(
            &mut e,
            &mut ws,
            "vector.build",
            json!({"doc": doc, "kind": "arc", "cx": px + 100, "cy": py + 90, "r": 60,
                "inner": 50, "angleDeg": 180, "sweepDeg": 180, "fill": "#E53935",
                "name": "Cầu vồng đỏ"}),
        );
        let b = &arc["bounds"];
        let bw = b["w"].as_f64().unwrap_or(0.0);
        let bh = b["h"].as_f64().unwrap_or(0.0);
        assert!(
            (bw - 120.0).abs() <= 4.0 && (bh - 60.0).abs() <= 4.0,
            "{arc}"
        );
        // Colour tracing is refused on the sheet.
        let mut s = e.session(&mut ws);
        let refused = s.execute(CommandCall::new(
            "vector.trace",
            json!({"doc": doc, "mode": "color"}),
        ));
        drop(s);
        let Err(err) = refused else {
            panic!("colour tracing should be refused")
        };
        assert!(format!("{err:?}").contains("vector.build"), "{err:?}");
        // A generated illustration on white goes in without its background,
        // and the saved SVG embeds it.
        let dir = std::env::temp_dir().join("iai_place_art_test");
        let _ = std::fs::create_dir_all(&dir);
        let png = dir.join("ong.png");
        let mut img = image::RgbaImage::from_pixel(300, 300, image::Rgba([255, 255, 255, 255]));
        for y in 100..200 {
            for x in 80..220 {
                img.put_pixel(x, y, image::Rgba([250, 200, 30, 255]));
            }
        }
        let _ = img.save(&png);
        let placed = run(
            &mut e,
            &mut ws,
            "vector.place_art",
            json!({"doc": doc, "path": png.display().to_string(),
                "box": {"x": px + 10, "y": py + 10, "w": 40, "h": 40}, "name": "Chú ong"}),
        );
        assert!(
            placed["backgroundRemoved"].as_f64().unwrap_or(0.0) > 0.5,
            "{placed}"
        );
        assert_eq!(placed["bounds"]["w"].as_u64(), Some(40), "{placed}");
        let i = ws
            .documents()
            .iter()
            .position(|d| d.id.0 == doc)
            .unwrap_or(9);
        let c = &ws.documents()[i].canvas;
        let art = c
            .layer_stack
            .layers
            .iter()
            .find(|l| l.name == "Ảnh ghép · Chú ong")
            .cloned();
        let Some(art) = art else {
            panic!("no placed art")
        };
        let dx = r["vectorX"].as_i64().unwrap_or(0);
        assert!(
            (i64::from(art.offset.0) - (px + 10 + dx)).abs() <= 1,
            "moved beside"
        );
        assert!(art.parent_id.is_some(), "in «Bản vector»");
        let path = dir.join("a.svg");
        run(
            &mut e,
            &mut ws,
            "vector.save",
            json!({"doc": doc, "path": path.display().to_string()}),
        );
        let svg = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(svg.contains("<image"), "placed art embedded");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A 200 × 100 picture, white with a red box at x 40–100, y 20–80, on
    /// its sheet: the sheet's doc, the picture's corner, the drawing's shift.
    fn red_box_sheet(e: &mut Engine, ws: &mut HeadlessWorkspace) -> (u32, i64, i64, i64) {
        run(e, ws, "file.new", json!({"widthPx": 200, "heightPx": 100}));
        run(
            e,
            ws,
            "select.rect",
            json!({"rect": {"x": 40, "y": 20, "w": 60, "h": 60}}),
        );
        run(e, ws, "edit.fill", json!({"color": "#D02020"}));
        run(e, ws, "select.none", json!({}));
        let r = run(e, ws, "vector.sheet", json!({}));
        (
            r["doc"].as_u64().unwrap_or(0) as u32,
            r["picture"]["x"].as_i64().unwrap_or(0),
            r["picture"]["y"].as_i64().unwrap_or(0),
            r["vectorX"].as_i64().unwrap_or(0),
        )
    }

    fn layer_named<'a>(ws: &'a HeadlessWorkspace, doc: u32, name: &str) -> &'a Layer {
        let d = ws.documents().iter().find(|d| d.id.0 == doc).unwrap();
        d.canvas
            .layer_stack
            .layers
            .iter()
            .find(|l| l.name == name)
            .unwrap()
    }

    /// 08/11: a gradient read the sheet's white paper, and places on the
    /// picture landed beside the drawing (plan M0.2).
    #[test]
    fn a_sheets_commands_take_and_tell_the_pictures_places() {
        let mut e = Engine::new(crate::pro::cmds::registry(), Source::Agent, Policy::agent());
        let mut ws = HeadlessWorkspace::new();
        let (doc, px, py, dx) = red_box_sheet(&mut e, &mut ws);
        // A box over the red one, by its corner (x, y): on the drawing.
        run(
            &mut e,
            &mut ws,
            "vector.build",
            json!({"doc": doc, "kind": "rect", "x": px + 40, "y": py + 20, "w": 60, "h": 60,
                "fill": "#000000", "name": "Hộp"}),
        );
        let id = layer_named(&ws, doc, "Hộp").id;
        // Its colours read off the picture, from places on the picture.
        let g = run(
            &mut e,
            &mut ws,
            "vector.gradient",
            json!({"doc": doc, "layer": id, "from": [px + 45, py + 50], "to": [px + 95, py + 50]}),
        );
        let colours = g["colors"].as_array().unwrap();
        assert!(
            colours
                .iter()
                .all(|c| c.as_str().unwrap().to_uppercase().starts_with("#D0")),
            "{g}"
        );
        // doc.inspect says where it is over the picture.
        let info = run(&mut e, &mut ws, "doc.inspect", json!({"doc": doc}));
        let it = info["layers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["name"] == "Hộp")
            .unwrap();
        let on = &it["onPicture"];
        assert!((on["x"].as_i64().unwrap() - (px + 40)).abs() <= 1, "{it}");
        assert!((on["y"].as_i64().unwrap() - (py + 20)).abs() <= 1, "{it}");
        // Copies turned round a centre on the picture stay on the drawing.
        let rep = run(
            &mut e,
            &mut ws,
            "vector.repeat",
            json!({"doc": doc, "layer": id, "count": 2, "cx": px + 70, "cy": py + 50,
                "stepDeg": 90, "name": "Hộp"}),
        );
        let copy = rep["layers"][0].as_u64().unwrap() as u32;
        let canvas = &ws
            .documents()
            .iter()
            .find(|d| d.id.0 == doc)
            .unwrap()
            .canvas;
        let c = on_picture(canvas, copy).unwrap();
        assert!((i64::from(c.0) - (px + 40)).abs() <= 2, "{c:?}");
        // Its nodes are said by the picture's places.
        let nodes = run(
            &mut e,
            &mut ws,
            "vector.nodes",
            json!({"doc": doc, "layer": id, "list": true}),
        );
        let xs: Vec<f64> = nodes["contours"][0]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n["x"].as_f64().unwrap())
            .collect();
        assert!(
            xs.iter()
                .all(|&x| x >= (px + 38) as f64 && x <= (px + 102) as f64),
            "{xs:?}"
        );
        // Moving the drawing by hand, by its shift, is refused.
        let refused = e.session(&mut ws).execute(CommandCall::new(
            "layer.free_transform",
            json!({"doc": doc, "layers": [id], "dx": dx}),
        ));
        let err = refused.unwrap_err();
        assert_eq!(err.hint.as_ref().unwrap()["gate"], "sheet_moves_itself");
    }

    /// 08/11: a command run in the background (as every agent's is) left
    /// its layers over the picture; the agent moved them by hand.
    #[test]
    fn a_background_job_on_a_sheet_lands_on_the_drawing_in_one_undo() {
        let mut e = Engine::new(crate::pro::cmds::registry(), Source::Agent, Policy::agent());
        let mut ws = HeadlessWorkspace::new();
        let (doc, px, _, dx) = red_box_sheet(&mut e, &mut ws);
        let count = |ws: &HeadlessWorkspace| {
            ws.documents()
                .iter()
                .find(|d| d.id.0 == doc)
                .unwrap()
                .canvas
                .layer_stack
                .layers
                .len()
        };
        let before = count(&ws);
        let mut call = CommandCall::new("vector.trace", json!({"doc": doc, "mode": "ink"}));
        call.background = true;
        let mut s = e.session(&mut ws);
        let Ok(Reply::Started { job }) = s.execute(call) else {
            panic!("not a job")
        };
        let state = s.wait(job, std::time::Duration::from_secs(60));
        drop(s);
        assert!(
            matches!(state, Some(iai_engine::JobState::Done { .. })),
            "{state:?}"
        );
        let canvas = &ws
            .documents()
            .iter()
            .find(|d| d.id.0 == doc)
            .unwrap()
            .canvas;
        let drawn: Vec<&Layer> = canvas
            .layer_stack
            .layers
            .iter()
            .filter(|l| matches!(l.layer_type, LayerType::Vector(_)))
            .collect();
        assert!(!drawn.is_empty());
        for l in &drawn {
            assert!(in_drawing(canvas, l.id), "{}", l.name);
            let (x, _) = ink_centre(l).unwrap();
            assert!(i64::from(x) > px + dx, "{} at {x}", l.name);
        }
        run(&mut e, &mut ws, "edit.undo", json!({"doc": doc}));
        assert_eq!(count(&ws), before);
    }

    #[test]
    fn a_sheet_of_a_part_holds_that_part() {
        let mut e = Engine::new(crate::pro::cmds::registry(), Source::Test, Policy::all());
        let mut ws = HeadlessWorkspace::new();
        run(
            &mut e,
            &mut ws,
            "file.new",
            json!({"widthPx": 200, "heightPx": 100}),
        );
        let r = run(
            &mut e,
            &mut ws,
            "vector.sheet",
            json!({"rect": {"x": 40, "y": 20, "w": 60, "h": 50}}),
        );
        assert_eq!(
            (r["picture"]["w"].as_u64(), r["picture"]["h"].as_u64()),
            (Some(60), Some(50))
        );
    }

    /// 08/11: a sheet was 72 ppi, so a poster saved 361 × 542 mm.
    #[test]
    fn a_sheet_prints_at_the_paper_size_asked() {
        let mut e = Engine::new(crate::pro::cmds::registry(), Source::Test, Policy::all());
        let mut ws = HeadlessWorkspace::new();
        run(
            &mut e,
            &mut ws,
            "file.new",
            json!({"widthPx": 200, "heightPx": 100}),
        );
        let r = run(&mut e, &mut ws, "vector.sheet", json!({"paper": "A3"}));
        assert_eq!(r["print"]["widthMm"].as_f64(), Some(420.0), "{r}");
        assert_eq!(r["print"]["heightMm"].as_f64(), Some(210.0), "{r}");
        let doc = r["doc"].as_u64().unwrap_or(0) as u32;
        let (px, py) = (
            r["picture"]["x"].as_i64().unwrap_or(0),
            r["picture"]["y"].as_i64().unwrap_or(0),
        );
        run(
            &mut e,
            &mut ws,
            "vector.build",
            json!({"doc": doc, "kind": "circle", "cx": px + 50, "cy": py + 50, "r": 20,
                "fill": "#336699", "name": "Tròn"}),
        );
        let dir = std::env::temp_dir().join(format!("iai_print_size_{}", std::process::id()));
        let svg = dir.join("a.svg");
        let saved = run(
            &mut e,
            &mut ws,
            "vector.save",
            json!({"doc": doc, "path": svg.display().to_string()}),
        );
        assert_eq!(saved["widthMm"].as_f64(), Some(420.0), "{saved}");
        let text = std::fs::read_to_string(&svg).unwrap_or_default();
        assert!(
            text.contains("width=\"420.000mm\""),
            "{}",
            &text[..text.len().min(300)]
        );
        // Another size at saving.
        let saved = run(
            &mut e,
            &mut ws,
            "vector.save",
            json!({"doc": doc, "path": dir.join("b.pdf").display().to_string(), "widthMm": 100}),
        );
        assert_eq!(saved["widthMm"].as_f64(), Some(100.0), "{saved}");
        // The notebook keeps the size.
        let d = ws.documents().iter().find(|d| d.id.0 == doc).unwrap();
        let note = crate::pro::cmds::vector_note::read(&d.canvas).unwrap();
        assert_eq!(note.print.width_mm, 420.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 09/11 (second try): a part of the picture copied with select.rect +
    /// layer.via_copy and named «Ảnh giữ · …» stayed over the picture.
    #[test]
    fn a_part_copied_and_named_kept_moves_to_the_drawing() {
        let mut e = Engine::new(crate::pro::cmds::registry(), Source::Agent, Policy::agent());
        let mut ws = HeadlessWorkspace::new();
        let (doc, px, py, dx) = red_box_sheet(&mut e, &mut ws);
        let pic = layer_named(&ws, doc, SHEET_PICTURE).id;
        run(
            &mut e,
            &mut ws,
            "select.rect",
            json!({"doc": doc, "rect": {"x": px + 30, "y": py + 10, "w": 80, "h": 80}}),
        );
        let c = run(
            &mut e,
            &mut ws,
            "layer.via_copy",
            json!({"doc": doc, "layer": pic}),
        );
        let id = c["layer"].as_u64().unwrap_or_else(|| panic!("{c}"));
        run(
            &mut e,
            &mut ws,
            "layer.set",
            json!({"doc": doc, "layer": id, "name": "Ảnh giữ · Hộp đỏ"}),
        );
        let d = ws.documents().iter().find(|d| d.id.0 == doc).unwrap();
        let l = layer_named(&ws, doc, "Ảnh giữ · Hộp đỏ");
        assert!(
            in_drawing(&d.canvas, l.id),
            "joined the drawing: {:?}",
            l.parent_id
        );
        let (x0, ..) = l.tiles.content_bounds().unwrap();
        assert!(
            l.offset.0 + x0 >= (px + dx) as i32,
            "moved right: {} {}",
            l.offset.0 + x0,
            px + dx
        );
    }
}
