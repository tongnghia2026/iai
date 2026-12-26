//! "Xếp ảnh in" as a command (`print.impose_sheet`): print sheets of ID
//! photos made from a document, or from a folder of photos.
//!
//! The photo's flattened composite is scaled once per photo size to the
//! exact cell (aspect-preserving cover crop), rotated if the layout says so,
//! and stamped into a NEW white 600dpi document: one layer per copy, one
//! group per size, so the user can move/delete/duplicate prints by hand.
//!
//! A sheet of one size prints the photo on the background it has. On the
//! mixed sheet a person cut out over a plain Background layer (as "Làm ảnh
//! thẻ" leaves the photo) is laid on each size's own backdrop. Photos on
//! white get small cutting marks at their corners.
//!
//! A folder holds one photo per person: each is printed a few times, the
//! prints of one person side by side, on as many sheets as that takes.

use std::path::{Path, PathBuf};

use crate::core::canvas::Canvas;
use crate::core::imposition::{
    self, Backdrop, FolderSheets, Paper, PhotoKind, SHEET_DPI, Sheet, SheetOptions,
};
use crate::core::layer::Layer;
use crate::core::tile::TileMap;
use iai_engine::{
    Apply, CmdError, Command, CommandMeta, Effect, ErrorCode, Job, Plan, Session, Validate,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A folder is refused past this many sheets: each is a document of its own.
const MAX_FOLDER_SHEETS: usize = 24;

/// The folder "Xếp ảnh in" lays out, and the photos found in it.
#[derive(Clone, Debug)]
pub struct PrintFolder {
    pub dir: PathBuf,
    pub photos: Vec<PathBuf>,
}

impl PrintFolder {
    pub fn read(dir: PathBuf) -> Self {
        let photos = folder_photos(&dir);
        Self { dir, photos }
    }

    pub fn name(&self) -> String {
        match self.dir.file_name() {
            Some(name) => name.to_string_lossy().into_owned(),
            None => self.dir.display().to_string(),
        }
    }
}

/// The photos in `dir` itself, in the order of their names.
fn folder_photos(dir: &Path) -> Vec<PathBuf> {
    let is_photo = |path: &Path| {
        matches!(
            path.extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .as_deref(),
            Some("png" | "jpg" | "jpeg" | "jfif" | "jpe" | "bmp" | "tif" | "tiff" | "webp")
        )
    };
    let mut photos: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && is_photo(path))
        .collect();
    let name = |path: &Path| {
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    photos.sort_by(|a, b| by_name(&name(a), &name(b)));
    photos
}

/// File names as a person reads them: letters without their case, a run of
/// digits by its value ("2" before "10").
fn by_name(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let number = |chars: &mut std::iter::Peekable<std::str::Chars>| {
        let mut value = 0u64;
        while let Some(digit) = chars.peek().and_then(|c| c.to_digit(10)) {
            value = value.saturating_mul(10).saturating_add(digit as u64);
            chars.next();
        }
        value
    };
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                match number(&mut a).cmp(&number(&mut b)) {
                    Ordering::Equal => {}
                    apart => return apart,
                }
            }
            (Some(x), Some(y)) => {
                match x.to_lowercase().cmp(y.to_lowercase()) {
                    Ordering::Equal => {}
                    apart => return apart,
                }
                a.next();
                b.next();
            }
        }
    }
}

/// The photo in `path` as opening it shows it, anything clear in it on white.
fn read_photo(path: &Path) -> Result<image::RgbaImage, String> {
    let canvas = crate::formats::FormatRegistry::new().import(path)?;
    let (w, h) = (canvas.width, canvas.height);
    let rgba = imposition::over_backdrop(&canvas.flatten_for_export(), Backdrop::White.rgb());
    image::RgbaImage::from_raw(w, h, rgba).ok_or_else(|| "ảnh rỗng".to_string())
}

/// The photo without its backdrop, as straight-alpha RGBA: when the bottom
/// layer is a Background of one flat colour and what lies above it is a
/// cut-out (part clear, part solid).
fn cut_out(canvas: &Canvas) -> Option<Vec<u8>> {
    let stack = &canvas.layer_stack;
    let background = stack
        .layers
        .first()
        .filter(|l| l.is_background && l.visible)?;
    let fill = background.flatten_tiles();
    let first = fill.get(0..4).filter(|px| px[3] == 255)?;
    if fill.chunks_exact(4).any(|px| px != first) {
        return None;
    }
    let mut above = stack.clone();
    above.layers[0].visible = false;
    let rgba = above.flatten(canvas.width, canvas.height);
    let clear = rgba.chunks_exact(4).any(|px| px[3] < 16);
    let solid = rgba.chunks_exact(4).any(|px| px[3] > 239);
    (clear && solid).then_some(rgba)
}

/// One size's print: its pixels as placed on the sheet, and how far they
/// reach past the photo on every side (the cutting marks).
pub(super) struct Stamp {
    tiles: TileMap,
    size: (u32, u32),
    pad: u32,
    /// The source's shape was off this size's: its sides or ends were cropped.
    pub(super) cropped: bool,
}

/// `photo` (opaque RGBA) as one print of `kind`: scaled to cover the cell and
/// centre-cropped, with cutting marks when it stands on white, turned
/// sideways when the layout is.
pub(super) fn stamp(
    photo: image::RgbaImage,
    kind: PhotoKind,
    on_white: Option<bool>,
    options: SheetOptions,
    rotated: bool,
) -> Stamp {
    stamp_marked(photo, kind, on_white, options, rotated, None)
}

/// [`stamp`], with a customer's number printed in the photo's bottom-right
/// corner (see [`super::photo_code`]), before it is turned.
pub(super) fn stamp_marked(
    photo: image::RgbaImage,
    kind: PhotoKind,
    on_white: Option<bool>,
    options: SheetOptions,
    rotated: bool,
    code: Option<&str>,
) -> Stamp {
    let (src_w, src_h) = photo.dimensions();
    let (cell_w, cell_h) = kind.cell_px();
    let src_ratio = src_w as f32 / src_h as f32;
    let cell_ratio = cell_w as f32 / cell_h as f32;
    let cropped = (src_ratio - cell_ratio).abs() / cell_ratio > 0.02;
    let s = (cell_w as f32 / src_w as f32).max(cell_h as f32 / src_h as f32);
    let (fw, fh) = (
        ((src_w as f32 * s).round() as u32).max(cell_w),
        ((src_h as f32 * s).round() as u32).max(cell_h),
    );
    // A photo already at the cell's scale gives its own pixels.
    let scaled = if (fw, fh) == (src_w, src_h) {
        photo
    } else {
        image::imageops::resize(&photo, fw, fh, image::imageops::FilterType::Lanczos3)
    };
    let img = if (fw, fh) == (cell_w, cell_h) {
        scaled
    } else {
        image::imageops::crop_imm(
            &scaled,
            (fw - cell_w) / 2,
            (fh - cell_h) / 2,
            cell_w,
            cell_h,
        )
        .to_image()
    };
    let mut rgba = img.into_raw();
    let (mut w, mut h, mut pad) = (cell_w, cell_h, 0);
    if let Some(code) = code {
        super::photo_code::draw(&mut rgba, w, h, SHEET_DPI, code);
    }
    if on_white.unwrap_or_else(|| imposition::rim_is_white(&rgba, w, h)) {
        // The marks lie in the cutting gap, clear of the photo, when the gap
        // has room for those of two photos.
        let line = options.line_px();
        if options.gap >= 2 * line {
            pad = line;
            (rgba, w, h) = imposition::framed(&rgba, w, h, pad);
        } else {
            imposition::outlined(&mut rgba, w, h, line);
        }
    }
    // `rgba` is `w`×`h` by construction; were it not, a blank cell, no crash.
    let img = image::RgbaImage::from_raw(w, h, rgba).unwrap_or_else(|| image::RgbaImage::new(w, h));
    let img = if rotated {
        image::imageops::rotate90(&img)
    } else {
        img
    };
    let size = img.dimensions();
    Stamp {
        tiles: TileMap::from_rgba(img.as_raw(), size.0, size.1),
        size,
        pad,
        cropped,
    }
}

/// One print on a sheet: its layer's name, its pixels, where the photo's
/// corner goes, and the portrait it was made of (to make it again).
pub(super) struct Print<'a> {
    pub(super) name: String,
    pub(super) stamp: &'a Stamp,
    pub(super) at: (u32, u32),
    pub(super) cut: Option<iai_doc::cut_source::CutSource>,
}

impl Stamp {
    /// Where the photo lies in its print's layer (the cutting marks round
    /// it), top-left round to bottom-left.
    pub(super) fn photo_corners(&self) -> [(f32, f32); 4] {
        let p = self.pad as f32;
        let (w, h) = (self.size.0 as f32 - p, self.size.1 as f32 - p);
        [(p, p), (w, p), (w, h), (p, h)]
    }
}

/// A white sheet of `paper` at [`SHEET_DPI`]: the Background, then group by
/// group one layer per print under the group's header. Children sit
/// contiguously below their header in the stack (same shape as LayerStack
/// group commands).
pub(super) fn sheet_canvas(paper: Paper, groups: &[(String, Vec<Print>)]) -> Canvas {
    let (paper_w, paper_h) = paper.size_px();
    // Flattened once, below, with the prints on it.
    let mut canvas = Canvas::new_unflattened(paper_w, paper_h);
    canvas.metadata.resolution_ppi = SHEET_DPI;
    let stack = &mut canvas.layer_stack;
    stack.layers[0].is_background = true;
    let mut next_id = 1u32;
    for (group_name, prints) in groups {
        let group_id = next_id + prints.len() as u32;
        for print in prints {
            let stamp = print.stamp;
            let pad = stamp.pad as i32;
            let mut layer = Layer::new(next_id, &print.name, stamp.size.0, stamp.size.1);
            layer.tiles = stamp.tiles.clone();
            layer.offset = (print.at.0 as i32 - pad, print.at.1 as i32 - pad);
            layer.parent_id = Some(group_id);
            layer.cut = print.cut.clone().map(std::sync::Arc::new);
            stack.layers.push(layer);
            next_id += 1;
        }
        stack
            .layers
            .push(Layer::new_group(group_id, group_name, paper_w, paper_h));
        next_id = group_id + 1;
    }
    let top = stack.layers.len() - 1;
    stack.layers[top].selected = true;
    stack.active_idx = top;
    stack.set_next_id(next_id);
    canvas.pixels_stale = true;
    canvas.ensure_pixels();
    canvas
}

/// Paper the sheet is printed on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum PaperSize {
    #[serde(rename = "10x15")]
    P10x15,
    #[serde(rename = "13x18")]
    P13x18,
}

impl PaperSize {
    pub(crate) fn core(self) -> Paper {
        match self {
            PaperSize::P10x15 => Paper::P10x15,
            PaperSize::P13x18 => Paper::P13x18,
        }
    }

    pub fn of(paper: Paper) -> Self {
        match paper {
            Paper::P10x15 => PaperSize::P10x15,
            Paper::P13x18 => PaperSize::P13x18,
        }
    }
}

/// An ID photo size, in centimetres (the 3×4 is cut 2.8×3.8, as shops do).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum PhotoSize {
    #[serde(rename = "2x3")]
    Id2x3,
    #[serde(rename = "3x4")]
    Id3x4,
    #[serde(rename = "4x6")]
    Id4x6,
    /// 3.3×4.8 cm.
    #[serde(rename = "33x48")]
    Id33x48,
    /// 3.5×4.5 cm.
    #[serde(rename = "35x45")]
    Id35x45,
    /// 5×5 cm.
    #[serde(rename = "5x5")]
    Id5x5,
}

impl PhotoSize {
    pub(crate) fn core(self) -> PhotoKind {
        match self {
            PhotoSize::Id2x3 => PhotoKind::Id2x3,
            PhotoSize::Id3x4 => PhotoKind::Id3x4,
            PhotoSize::Id4x6 => PhotoKind::Id4x6,
            PhotoSize::Id33x48 => PhotoKind::Id33x48,
            PhotoSize::Id35x45 => PhotoKind::Id35x45,
            PhotoSize::Id5x5 => PhotoKind::Id5x5,
        }
    }

    pub fn of(kind: PhotoKind) -> Self {
        match kind {
            PhotoKind::Id2x3 => PhotoSize::Id2x3,
            PhotoKind::Id3x4 => PhotoSize::Id3x4,
            PhotoKind::Id4x6 => PhotoSize::Id4x6,
            PhotoKind::Id33x48 => PhotoSize::Id33x48,
            PhotoKind::Id35x45 => PhotoSize::Id35x45,
            PhotoKind::Id5x5 => PhotoSize::Id5x5,
        }
    }
}

/// The plain colour behind a cut-out person.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BackdropColour {
    White,
    /// ID-photo blue, #0090FF.
    Blue,
}

impl BackdropColour {
    pub(crate) fn core(self) -> Backdrop {
        match self {
            BackdropColour::White => Backdrop::White,
            BackdropColour::Blue => Backdrop::Blue,
        }
    }

    pub fn of(backdrop: Backdrop) -> Self {
        match backdrop {
            Backdrop::White => BackdropColour::White,
            Backdrop::Blue => BackdropColour::Blue,
        }
    }
}

fn blue() -> BackdropColour {
    BackdropColour::Blue
}

fn white() -> BackdropColour {
    BackdropColour::White
}

/// Where the photos come from.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PhotoSource {
    /// A document, as its shown page looks (e.g. one made by `id_photo.make`).
    Document {
        /// Document id (see `doc.list`); the document shown when omitted.
        doc: Option<u32>,
    },
    /// Every photo in a folder, one person each, in the order of their names.
    Folder {
        #[schemars(length(min = 1, max = 4096))]
        path: String,
    },
}

/// What goes on a sheet.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SheetSpec {
    /// As many copies of one size as fit on the paper.
    Grid { paper: PaperSize, photo: PhotoSize },
    /// 13×18: six 3×4 over two 4×6. A person cut out over a plain background
    /// is laid on each size's own colour.
    Mixed {
        #[serde(rename = "backdrop3x4", default = "blue")]
        backdrop_3x4: BackdropColour,
        #[serde(rename = "backdrop4x6", default = "white")]
        backdrop_4x6: BackdropColour,
    },
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ImposeParams {
    pub source: PhotoSource,
    pub sheet: SheetSpec,
    /// Prints of each photo of a folder.
    #[serde(default = "two")]
    #[schemars(range(min = 1, max = 20))]
    pub copies: u32,
    /// Cutting gap between prints, in pixels at 600 dpi (10 px is about 0.42 mm).
    #[serde(default = "gap_10")]
    #[schemars(range(min = 0, max = 240))]
    pub gap_px: u32,
    /// Width of the corner cutting marks, in pixels at 600 dpi.
    #[serde(default = "one")]
    #[schemars(range(min = 1, max = 6))]
    pub cut_mark_px: u32,
    /// A walk-in customer's number (`yymmdd-nnn`), printed small in a corner
    /// of ONE print of a document's photo (the last of its first size), so
    /// the photo kept under that number is found when they come back. Not
    /// for a folder.
    #[serde(default)]
    pub code: Option<String>,
}

fn two() -> u32 {
    2
}

fn gap_10() -> u32 {
    SheetOptions::default().gap
}

fn one() -> u32 {
    1
}

impl Validate for ImposeParams {
    fn validate(&self) -> Result<(), CmdError> {
        if let Some(code) = &self.code {
            if !super::photo_code::is_code(code) {
                return Err(CmdError::bad_param("code", "yymmdd-nnn, e.g. 261221-007"));
            }
            if matches!(self.source, PhotoSource::Folder { .. }) {
                return Err(CmdError::bad_param("code", "only for a document's photo"));
            }
        }
        if matches!(self.source, PhotoSource::Folder { .. })
            && matches!(self.sheet, SheetSpec::Mixed { .. })
        {
            return Err(CmdError::bad_param(
                "sheet",
                "kind = grid for a folder (one size for every person)",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SheetInfo {
    pub doc: u32,
    pub title: String,
    pub width_px: u32,
    pub height_px: u32,
    pub dpi: f32,
    pub copies: usize,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Imposed {
    /// One new document per sheet, the first shown.
    pub sheets: Vec<SheetInfo>,
    pub copies_placed: usize,
    /// Cells of the last sheet left blank.
    pub spare_cells: usize,
    /// Sizes whose photo was of another shape and had its middle cut out.
    pub cropped: Vec<String>,
    /// The mixed sheet found no cut-out person, so every print keeps the
    /// photo's own background.
    pub kept_background: bool,
    /// Files of the folder that could not be read.
    pub unread: Vec<String>,
}

static IMPOSE: CommandMeta = CommandMeta {
    id: "print.impose_sheet",
    label_vi: "Xếp ảnh in",
    label_en: "Impose Print Sheet",
    doc: "Lay ID photos out on 10x15 or 13x18 cm photo paper at 600 dpi with corner cutting \
          marks, from a document or from every photo in a folder (two prints of each by \
          default). Each sheet opens as a new document, a layer per print, so prints can still \
          be moved by hand. Prints nothing: write the sheets with `export.pdf`.",
    effects: &[Effect::Edit, Effect::ReadFiles],
    featured: true,
};

pub struct ImposeSheet;

/// What the worker makes: the sheets, in order, and what to say.
struct Built {
    sheets: Vec<(Canvas, String, usize)>,
    out: Imposed,
    message: String,
}

fn nothing_fits() -> CmdError {
    not_enabled(
        "nothing fits on the paper: the cutting gap is too wide",
        "Không xếp được — khe cắt quá lớn",
    )
}

fn not_enabled(en: impl Into<String>, vi: impl Into<String>) -> CmdError {
    CmdError::new(ErrorCode::NotEnabled, en).vi(vi)
}

/// Sheets of `sheet` made from a photo, as "Xếp ảnh in" makes them from the
/// photo shown.
fn sheets_of_photo(
    sheet: Sheet,
    options: SheetOptions,
    (src_w, src_h): (u32, u32),
    flat: Vec<u8>,
    person: Option<Vec<u8>>,
    code: Option<String>,
) -> Result<Built, CmdError> {
    let gap = options.gap;
    let blocks = sheet.blocks(gap);
    let label = sheet.label(gap).ok_or_else(nothing_fits)?;
    let mixed = sheet == Sheet::Mixed;
    let mut stamps = Vec::with_capacity(blocks.len());
    // The print that carries the customer's number: the last of the first
    // size, a stamp of its own.
    let mut marked = None;
    for (b, block) in blocks.iter().enumerate() {
        let (rgba, on_white) = match &person {
            Some(person) => {
                let backdrop = options.backdrop(block.kind);
                (
                    imposition::over_backdrop(person, backdrop.rgb()),
                    Some(backdrop == Backdrop::White),
                )
            }
            None => (flat.clone(), None),
        };
        let photo = image::RgbaImage::from_raw(src_w, src_h, rgba).ok_or_else(|| {
            not_enabled("the photo could not be read", "Không đọc được ảnh nguồn")
        })?;
        if b == 0
            && let Some(code) = &code
            && !block.layout.placements.is_empty()
        {
            marked = Some(stamp_marked(
                photo.clone(),
                block.kind,
                on_white,
                options,
                block.layout.rotated,
                Some(code),
            ));
        }
        stamps.push(stamp(
            photo,
            block.kind,
            on_white,
            options,
            block.layout.rotated,
        ));
    }
    // One layer per copy, one group per size.
    let groups: Vec<(String, Vec<Print>)> = blocks
        .iter()
        .zip(&stamps)
        .enumerate()
        .map(|(b, (block, stamp))| {
            let last = block.layout.placements.len().saturating_sub(1);
            let prints = block
                .layout
                .placements
                .iter()
                .enumerate()
                .map(|(i, &at)| {
                    let name = format!("Ảnh {}", i + 1);
                    match (&marked, &code) {
                        (Some(marked), Some(code)) if b == 0 && i == last => Print {
                            name: super::photo_code::layer_name(&name, code),
                            stamp: marked,
                            at,
                            cut: None,
                        },
                        _ => Print {
                            name,
                            stamp,
                            at,
                            cut: None,
                        },
                    }
                })
                .collect();
            (format!("Ảnh thẻ {}", block.kind.label()), prints)
        })
        .collect();
    let count: usize = blocks.iter().map(|b| b.layout.placements.len()).sum();
    let canvas = sheet_canvas(sheet.paper(), &groups);

    let mut message = format!("Đã xếp trang {label}");
    let cropped: Vec<&str> = blocks
        .iter()
        .zip(&stamps)
        .filter(|(_, stamp)| stamp.cropped)
        .map(|(block, _)| block.kind.label())
        .collect();
    if !cropped.is_empty() {
        message.push_str(&format!(
            " — LƯU Ý: ảnh nguồn lệch tỷ lệ {}, đã cắt giữa cho vừa ô",
            cropped.join(" và ")
        ));
    }
    let kept_background = mixed && person.is_none();
    if kept_background {
        message.push_str(" — ảnh chưa tách nền nên giữ nguyên nền của ảnh");
    }
    Ok(Built {
        sheets: vec![(canvas, format!("Trang {label}"), count)],
        out: Imposed {
            sheets: Vec::new(),
            copies_placed: count,
            spare_cells: 0,
            cropped: cropped.iter().map(|s| s.to_string()).collect(),
            kept_background,
            unread: Vec::new(),
        },
        message,
    })
}

/// Sheets of `ask` made from the photos of `folder`.
fn sheets_of_folder(
    folder: &PrintFolder,
    ask: FolderSheets,
    options: SheetOptions,
) -> Result<Built, CmdError> {
    use rayon::prelude::*;
    let name = folder.name();
    let files = &folder.photos;
    if files.is_empty() {
        return Err(not_enabled(
            format!("the folder \"{name}\" holds no photo"),
            format!("Thư mục \"{name}\" không có ảnh nào"),
        ));
    }
    let gap = options.gap;
    let copies = ask.copies.clamp(1, imposition::MAX_FOLDER_COPIES) as usize;
    let ask = FolderSheets {
        copies: copies as u32,
        ..ask
    };
    let layout = imposition::layout(ask.paper, ask.kind, gap);
    let per_sheet = layout.placements.len();
    if per_sheet == 0 {
        return Err(nothing_fits());
    }
    let (paper, kind) = (ask.paper.label(), ask.kind.label());
    let wanted = ask.sheets(files.len(), gap);
    if wanted > MAX_FOLDER_SHEETS {
        return Err(not_enabled(
            format!("the folder needs {wanted} sheets; at most {MAX_FOLDER_SHEETS}"),
            format!(
                "Thư mục \"{name}\" cần {wanted} tờ {paper} — nhiều quá, hãy chia thành các thư mục dưới {MAX_FOLDER_SHEETS} tờ"
            ),
        ));
    }

    let read: Vec<Result<Stamp, String>> = files
        .par_iter()
        .map(|path| {
            read_photo(path).map(|photo| stamp(photo, ask.kind, None, options, layout.rotated))
        })
        .collect();
    let file_name = |path: &Path| {
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let mut prints: Vec<(String, &Stamp)> = Vec::new();
    let mut unread: Vec<String> = Vec::new();
    let (mut people, mut cropped) = (0usize, 0usize);
    for (path, stamp) in files.iter().zip(&read) {
        let Ok(stamp) = stamp else {
            unread.push(file_name(path));
            continue;
        };
        people += 1;
        cropped += stamp.cropped as usize;
        let person = path
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        for copy in 1..=copies {
            let layer = match copy {
                1 => person.clone(),
                _ => format!("{person} ({copy})"),
            };
            prints.push((layer, stamp));
        }
    }
    if prints.is_empty() {
        return Err(not_enabled(
            format!("no photo of the folder \"{name}\" could be read"),
            format!("Không đọc được ảnh nào trong thư mục \"{name}\""),
        ));
    }

    let order = imposition::fill_order(&layout, copies);
    let count = prints.len().div_ceil(per_sheet);
    let group = format!("Ảnh thẻ {kind}");
    let sheets: Vec<(Canvas, String, usize)> = prints
        .par_chunks(per_sheet)
        .enumerate()
        .map(|(i, on_sheet)| {
            let placed = on_sheet
                .iter()
                .zip(&order)
                .map(|((layer, stamp), &cell)| Print {
                    name: layer.clone(),
                    stamp,
                    at: layout.placements[cell],
                    cut: None,
                })
                .collect();
            let title = format!("{name} — tờ {}/{count} ({paper}, {kind})", i + 1);
            (
                sheet_canvas(ask.paper, &[(group.clone(), placed)]),
                title,
                on_sheet.len(),
            )
        })
        .collect();

    let mut message = format!(
        "Đã xếp {people} ảnh × {copies} = {} tấm {kind} lên {count} tờ {paper}",
        prints.len()
    );
    let spare = count * per_sheet - prints.len();
    if spare > 0 {
        message.push_str(&format!(" — tờ cuối còn trống {spare} ô"));
    }
    if cropped > 0 {
        message.push_str(&format!(
            " — LƯU Ý: {cropped} ảnh lệch tỷ lệ {kind}, đã cắt giữa cho vừa ô"
        ));
    }
    if !unread.is_empty() {
        message.push_str(&format!(
            " — BỎ QUA {} file không đọc được: {}",
            unread.len(),
            unread.join(", ")
        ));
    }
    Ok(Built {
        sheets,
        out: Imposed {
            sheets: Vec::new(),
            copies_placed: prints.len(),
            spare_cells: spare,
            cropped: (cropped > 0)
                .then(|| kind.to_string())
                .into_iter()
                .collect(),
            kept_background: false,
            unread,
        },
        message,
    })
}

/// Open the sheets built, each in a tab of its own, and show the first.
fn open_sheets(s: &mut Session<'_>, built: Built) -> Result<Imposed, CmdError> {
    let Built {
        sheets,
        mut out,
        message,
    } = built;
    let mut first = None;
    for (canvas, title, copies) in sheets {
        let id = s.new_document_id();
        let info = SheetInfo {
            doc: id.0,
            title: title.clone(),
            width_px: canvas.width,
            height_px: canvas.height,
            dpi: canvas.metadata.resolution_ppi,
            copies,
        };
        // `from_canvas`, not `new` then a swap: `new` builds and flattens a
        // blank page of the sheet's size only to have it replaced.
        let mut doc = crate::core::document::Document::from_canvas(id, canvas, None);
        doc.title = title;
        s.add_document(doc);
        first.get_or_insert(id.0);
        out.sheets.push(info);
    }
    if let Some(first) = first {
        s.show(first)?;
    }
    s.notice(message, "Print sheets laid out");
    Ok(out)
}

impl Command for ImposeSheet {
    type Params = ImposeParams;
    type Output = Imposed;

    fn meta(&self) -> &'static CommandMeta {
        &IMPOSE
    }

    fn plan(&self, s: &mut Session<'_>, p: ImposeParams) -> Result<Plan<Imposed>, CmdError> {
        let (backdrop_3x4, backdrop_4x6) = match &p.sheet {
            SheetSpec::Mixed {
                backdrop_3x4,
                backdrop_4x6,
            } => (backdrop_3x4.core(), backdrop_4x6.core()),
            SheetSpec::Grid { .. } => {
                let d = SheetOptions::default();
                (d.backdrop_3x4, d.backdrop_4x6)
            }
        };
        let options = SheetOptions {
            gap: p.gap_px,
            line: p.cut_mark_px,
            backdrop_3x4,
            backdrop_4x6,
            ..SheetOptions::default()
        };
        let work: Box<dyn FnOnce() -> Result<Built, CmdError> + Send> = match p.source {
            PhotoSource::Document { doc } => {
                let sheet = match p.sheet {
                    SheetSpec::Grid { paper, photo } => Sheet::Grid(paper.core(), photo.core()),
                    SheetSpec::Mixed { .. } => Sheet::Mixed,
                };
                if sheet.label(options.gap).is_none() {
                    return Err(nothing_fits());
                }
                let src = s.canvas(doc)?;
                let size = (src.width, src.height);
                if size.0 == 0 || size.1 == 0 {
                    return Err(not_enabled("the photo is empty", "Ảnh trống"));
                }
                let person = if sheet == Sheet::Mixed {
                    cut_out(src)
                } else {
                    None
                };
                let flat = src.flatten_for_export();
                let code = p.code.clone();
                Box::new(move || sheets_of_photo(sheet, options, size, flat, person, code))
            }
            PhotoSource::Folder { path } => {
                let SheetSpec::Grid { paper, photo } = p.sheet else {
                    return Err(CmdError::bad_param("sheet", "kind = grid for a folder"));
                };
                let dir = PathBuf::from(&path);
                if !dir.is_dir() {
                    return Err(CmdError::new(
                        ErrorCode::NotFound,
                        format!("no folder at {}", dir.display()),
                    )
                    .vi(format!("Không có thư mục {}", dir.display())));
                }
                let ask = FolderSheets {
                    paper: paper.core(),
                    kind: photo.core(),
                    copies: p.copies,
                };
                Box::new(move || sheets_of_folder(&PrintFolder::read(dir), ask, options))
            }
        };
        Ok(Plan::Job(Job {
            doc: None,
            label_vi: "Đang xếp ảnh in".into(),
            work: Box::new(move |cx| {
                cx.progress(0.1, "Đang xếp ảnh in…");
                let built = work()?;
                cx.check_cancelled()?;
                Ok(Box::new(move |s: &mut Session<'_>| open_sheets(s, built)) as Apply<Imposed>)
            }),
        }))
    }
}

/// A 3×4 photo as "Làm ảnh thẻ" leaves it: a white Background and the
/// person (a block from a third down, the middle half) cut out above it
/// (for tests, the app's among them).
#[doc(hidden)]
pub fn test_id_photo() -> Canvas {
    let (w, h) = crate::core::id_photo::PRINT_PX;
    let mut canvas = Canvas::new(w, h);
    canvas.metadata.resolution_ppi = crate::core::id_photo::PRINT_PPI;
    canvas.layer_stack.layers[0].is_background = true;
    let mut person = vec![0u8; (w * h * 4) as usize];
    for y in h / 3..h {
        for x in w / 4..3 * w / 4 {
            let o = ((y * w + x) * 4) as usize;
            person[o..o + 4].copy_from_slice(&[90, 80, 70, 255]);
        }
    }
    canvas
        .layer_stack
        .layers
        .push(Layer::from_rgba(1, "Layer 1", person, w, h));
    canvas
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::id_photo::PRINT_PX;
    use crate::core::imposition::BORDER_RGB;

    fn id_photo() -> Canvas {
        test_id_photo()
    }

    /// A walk-in customer's number goes on one print only, the last of the
    /// first size, and that print's layer says which number it carries.
    #[test]
    fn a_customer_number_is_printed_on_one_print_only() {
        let photo = id_photo();
        let size = (photo.width, photo.height);
        let flat = photo.flatten_for_export();
        let person = cut_out(&photo);
        let options = SheetOptions::default();
        for (sheet, person) in [
            (Sheet::Grid(Paper::P10x15, PhotoKind::Id3x4), None),
            (Sheet::Mixed, person),
        ] {
            let built = sheets_of_photo(
                sheet,
                options,
                size,
                flat.clone(),
                person.clone(),
                Some("261221-007".to_string()),
            )
            .expect("laid out");
            let (canvas, _, count) = &built.sheets[0];
            let prints: Vec<&Layer> = canvas
                .layer_stack
                .layers
                .iter()
                .filter(|l| l.name.starts_with("Ảnh ") && !l.is_group())
                .collect();
            assert_eq!(prints.len(), *count);
            let marked: Vec<&&Layer> = prints
                .iter()
                .filter(|l| super::super::photo_code::code_in_layer_name(&l.name).is_some())
                .collect();
            assert_eq!(marked.len(), 1, "{sheet:?}");
            // Its pixels differ from a plain print of the same size; the
            // others are all alike.
            let plain = prints
                .iter()
                .find(|l| l.parent_id == marked[0].parent_id && l.id != marked[0].id)
                .expect("a plain print of the same size");
            assert_ne!(plain.tiles.flatten(), marked[0].tiles.flatten());
            // Without a number, none is marked.
            let built =
                sheets_of_photo(sheet, options, size, flat.clone(), None, None).expect("laid out");
            assert!(
                built.sheets[0]
                    .0
                    .layer_stack
                    .layers
                    .iter()
                    .all(|l| { super::super::photo_code::code_in_layer_name(&l.name).is_none() })
            );
        }
    }

    #[test]
    fn only_a_person_over_a_plain_background_is_a_cut_out() {
        let canvas = id_photo();
        let (w, h) = (canvas.width, canvas.height);
        let person = cut_out(&canvas).expect("a cut-out");
        let alpha = |x: u32, y: u32| person[((y * w + x) * 4 + 3) as usize];
        assert_eq!((alpha(2, 2), alpha(w / 2, h - 2)), (0, 255));

        // A flat photo has nothing above its Background.
        let mut flat = Canvas::new(w, h);
        flat.layer_stack.layers[0].is_background = true;
        assert!(cut_out(&flat).is_none());

        // A photo as Background is no backdrop, whatever lies over it.
        let mut scene = id_photo();
        let mut pixels = vec![255u8; (w * h * 4) as usize];
        pixels[0] = 10;
        let mut background = Layer::from_rgba(0, "Background", pixels, w, h);
        background.is_background = true;
        scene.layer_stack.layers[0] = background;
        assert!(cut_out(&scene).is_none());
    }

    #[test]
    fn a_stamp_fits_its_cell_and_takes_cutting_marks_on_white() {
        let (w, h) = PhotoKind::Id3x4.cell_px();
        let white = image::RgbaImage::from_pixel(w, h, image::Rgba([255; 4]));
        let options = SheetOptions::default();
        // In the gap when there is one, sideways with the layout: one pixel
        // unless more is asked for.
        let lined = stamp(white.clone(), PhotoKind::Id3x4, Some(true), options, true);
        assert_eq!(
            (lined.size, lined.pad, lined.cropped),
            ((h + 2, w + 2), 1, false)
        );
        let wide = SheetOptions { line: 3, ..options };
        let heavy = stamp(white.clone(), PhotoKind::Id3x4, Some(true), wide, true);
        assert_eq!((heavy.size, heavy.pad), ((h + 6, w + 6), 3));
        // None on a colour; a 3×4 photo is cropped into a 4×6 cell.
        let plain = stamp(white.clone(), PhotoKind::Id4x6, Some(false), options, true);
        assert_eq!(
            (plain.size, plain.pad, plain.cropped),
            ((1417, 945), 0, true)
        );
        // A flat photo with a white rim is seen as one on white; without a
        // gap for two lines the line goes over its own edge.
        for narrow in [
            SheetOptions { gap: 0, ..options },
            SheetOptions { gap: 5, ..wide },
        ] {
            let tight = stamp(white.clone(), PhotoKind::Id3x4, None, narrow, false);
            assert_eq!((tight.size, tight.pad), ((w, h), 0));
            assert_eq!(&tight.tiles.flatten()[0..3], &BORDER_RGB);
        }
    }

    #[test]
    fn an_id_photo_gives_the_4x6_its_own_pixels_and_the_3x4_all_of_itself() {
        // Single-pixel detail, which any resampling would smear.
        let (w, h) = PRINT_PX;
        let fine = image::RgbaImage::from_fn(w, h, |x, y| {
            image::Rgba([
                (x % 251) as u8,
                (y % 241) as u8,
                ((x + y) % 2 * 255) as u8,
                255,
            ])
        });
        let (cell_w, cell_h) = PhotoKind::Id4x6.cell_px();
        let options = SheetOptions::default();
        let large = stamp(fine.clone(), PhotoKind::Id4x6, Some(false), options, false);
        assert_eq!((large.size, large.cropped), ((cell_w, cell_h), true));
        let middle = image::imageops::crop_imm(&fine, (w - cell_w) / 2, 0, cell_w, cell_h);
        assert!(large.tiles.flatten() == middle.to_image().into_raw());

        let small = stamp(fine, PhotoKind::Id3x4, Some(false), options, false);
        assert_eq!(
            (small.size, small.cropped),
            (PhotoKind::Id3x4.cell_px(), false)
        );
    }

    #[test]
    fn file_names_sort_as_a_person_reads_them() {
        let mut names = vec!["10.png", "Chi.png", "2.png", "bình.png", "1.png", "An.png"];
        names.sort_by(|a, b| by_name(a, b));
        assert_eq!(
            names,
            ["1.png", "2.png", "10.png", "An.png", "bình.png", "Chi.png"]
        );
        assert_eq!(by_name("a2", "A2"), std::cmp::Ordering::Equal);
        assert_eq!(by_name("a", "a1"), std::cmp::Ordering::Less);
    }
}
