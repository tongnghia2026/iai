//! Printing (Phase C) — cross-platform.
//!
//! The page is laid out into a **print-ready PDF** (hand-written PDF 1.4, no
//! extra crates): the flattened canvas is composited onto white, losslessly
//! compressed and embedded as a `FlateDecode` image XObject.
//! That PDF is the universal artifact for File ▸ Export ▸ PDF. Reaching a
//! printer is OS-specific:
//!   * Windows  → direct GDI (`super::print_gdi`), which keeps the image at its
//!     exact physical size; the shell "print" verb (default PDF handler) stays
//!     as the fallback. Printers and their paper geometry come straight from
//!     winspool + driver DCs (same ground truth the GDI path prints with).
//!   * Linux/macOS → CUPS `lp` with the PDF.

use std::io::Write;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrinterInfo {
    pub name: String,
    pub is_default: bool,
    pub paper_points: Option<(u32, u32)>,
    /// Printable area in PDF points `(x, y, w, h)`, with `(0, 0)` at the paper's
    /// bottom-left. Borderless driver presets should report an area close to the
    /// full paper size; normal presets report hardware margins.
    pub printable_rect_points: Option<(u32, u32, u32, u32)>,
}

/// ICC rendering intent for the colour-managed print path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderIntent {
    Perceptual,
    RelativeColorimetric,
    Saturation,
    AbsoluteColorimetric,
}

impl RenderIntent {
    pub fn all() -> &'static [RenderIntent] {
        &[
            RenderIntent::Perceptual,
            RenderIntent::RelativeColorimetric,
            RenderIntent::Saturation,
            RenderIntent::AbsoluteColorimetric,
        ]
    }
    pub fn label(self) -> &'static str {
        match self {
            RenderIntent::Perceptual => "Perceptual",
            RenderIntent::RelativeColorimetric => "Relative Colorimetric",
            RenderIntent::Saturation => "Saturation",
            RenderIntent::AbsoluteColorimetric => "Absolute Colorimetric",
        }
    }
    /// PDF `RenderingIntent` name (PDF spec spelling).
    pub fn pdf_name(self) -> &'static str {
        match self {
            RenderIntent::Perceptual => "Perceptual",
            RenderIntent::RelativeColorimetric => "RelativeColorimetric",
            RenderIntent::Saturation => "Saturation",
            RenderIntent::AbsoluteColorimetric => "AbsoluteColorimetric",
        }
    }
    pub fn to_lcms(self) -> lcms2::Intent {
        match self {
            RenderIntent::Perceptual => lcms2::Intent::Perceptual,
            RenderIntent::RelativeColorimetric => lcms2::Intent::RelativeColorimetric,
            RenderIntent::Saturation => lcms2::Intent::Saturation,
            RenderIntent::AbsoluteColorimetric => lcms2::Intent::AbsoluteColorimetric,
        }
    }
}

/// Press marks written around the artwork on a PDF page (File ▸ Export / Save
/// as PDF). The document canvas is the printed area (the **bleed box**); the
/// **trim box** is that rectangle inset by `bleed_mm` on every side — so a design
/// that already carries bleed is marked correctly without fabricating pixels.
/// Crop marks show the cut (trim), registration targets align the plates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PrintMarks {
    /// Distance the trim line sits inside the artwork edge, in millimetres.
    pub bleed_mm: f32,
    pub crop_marks: bool,
    pub registration_marks: bool,
}

impl Default for PrintMarks {
    fn default() -> Self {
        Self::none()
    }
}

impl PrintMarks {
    pub const fn none() -> Self {
        Self {
            bleed_mm: 0.0,
            crop_marks: false,
            registration_marks: false,
        }
    }

    /// Whether anything is drawn / any box overrides the plain page.
    pub fn is_active(&self) -> bool {
        self.crop_marks || self.registration_marks || self.bleed_mm > 0.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PrintLayout {
    pub page_points: Option<(f32, f32)>,
    pub printable_rect_points: Option<(f32, f32, f32, f32)>,
    pub margin_mm: f32,
    pub center: bool,
    /// ICC rendering intent for colour-managed printing (copies & printer device
    /// are tracked separately on the app — see `print_copies`/`print_selected_printer`).
    pub intent: RenderIntent,
    /// Crop / registration marks and bleed for a press-ready PDF.
    pub marks: PrintMarks,
}

impl Default for PrintLayout {
    fn default() -> Self {
        Self {
            page_points: None,
            printable_rect_points: None,
            margin_mm: 0.0,
            center: true,
            intent: RenderIntent::Perceptual,
            marks: PrintMarks::none(),
        }
    }
}

pub const A4_POINTS: (f32, f32) = (595.28, 841.89);

pub fn selected_printer_page_points(printers: &[PrinterInfo], selected_name: &str) -> (f32, f32) {
    printers
        .iter()
        .find(|p| p.name == selected_name)
        .or_else(|| printers.iter().find(|p| p.is_default))
        .or_else(|| printers.first())
        .and_then(|p| p.paper_points)
        .map(|(w, h)| (w as f32, h as f32))
        .unwrap_or(A4_POINTS)
}

pub fn selected_printer_printable_rect(
    printers: &[PrinterInfo],
    selected_name: &str,
) -> Option<(f32, f32, f32, f32)> {
    printers
        .iter()
        .find(|p| p.name == selected_name)
        .or_else(|| printers.iter().find(|p| p.is_default))
        .or_else(|| printers.first())
        .and_then(|p| p.printable_rect_points)
        .map(|(x, y, w, h)| (x as f32, y as f32, w as f32, h as f32))
}

pub fn layout_for_printer(
    mut layout: PrintLayout,
    printers: &[PrinterInfo],
    selected_name: &str,
) -> PrintLayout {
    layout.page_points = Some(selected_printer_page_points(printers, selected_name));
    layout.printable_rect_points = selected_printer_printable_rect(printers, selected_name);
    layout
}

/// Page size in PDF points, derived from the document pixel dimensions and DPI.
pub fn document_page_points(img_w: u32, img_h: u32, dpi: f32) -> (f32, f32) {
    let dpi = if dpi > 1.0 { dpi } else { 72.0 };
    let pw = img_w.max(1) as f32 / dpi * 72.0;
    let ph = img_h.max(1) as f32 / dpi * 72.0;
    (pw.max(1.0), ph.max(1.0))
}

/// Effective PDF page size. Export leaves `layout.page_points` empty so the page
/// matches the document; Print fills it from the selected printer paper.
pub fn page_points(layout: &PrintLayout, img_w: u32, img_h: u32, dpi: f32) -> (f32, f32) {
    layout
        .page_points
        .unwrap_or_else(|| document_page_points(img_w, img_h, dpi))
}

/// Extra page margin (PDF points) added around the artwork on export when press
/// marks are on. Crop / registration marks sit ~17 pt outside the artwork, so
/// without this the page (which on export equals the document size) would clip
/// them. On Print the printer paper is already larger than the artwork, so no
/// enlargement happens there.
pub const MARKS_PAGE_MARGIN_PT: f32 = 20.0;

/// Build the [`PrintLayout`] for a File ▸ Export PDF. With marks off this equals
/// `PrintLayout::default()` (page == document) so the export is byte-identical to
/// one produced before this option existed. With marks on, the page is enlarged
/// by [`MARKS_PAGE_MARGIN_PT`] on every side and the artwork is centred, giving
/// the crop/registration marks room; `marks.bleed_mm` still places the
/// TrimBox/BleedBox and the crop lines.
pub fn export_pdf_layout(marks: PrintMarks, img_w: u32, img_h: u32, dpi: f32) -> PrintLayout {
    let mut layout = PrintLayout {
        marks,
        ..PrintLayout::default()
    };
    if marks.is_active() {
        let (aw, ah) = document_page_points(img_w, img_h, dpi);
        let m = MARKS_PAGE_MARGIN_PT;
        layout.page_points = Some((aw + 2.0 * m, ah + 2.0 * m));
        layout.center = true;
    }
    layout
}

pub fn printable_area_points(
    layout: &PrintLayout,
    img_w: u32,
    img_h: u32,
    dpi: f32,
) -> (f32, f32, f32, f32) {
    let (pw, ph) = page_points(layout, img_w, img_h, dpi);
    let (x, y, w, h) = layout.printable_rect_points.unwrap_or((0.0, 0.0, pw, ph));
    let margin = (layout.margin_mm * 72.0 / 25.4).max(0.0);
    (
        x + margin,
        y + margin,
        (w - 2.0 * margin).max(1.0),
        (h - 2.0 * margin).max(1.0),
    )
}

/// Placement of the image on the page, in points: `(draw_w, draw_h, x, y)` with
/// `(x, y)` the bottom-left corner (PDF origin is bottom-left). Shared by the PDF
/// writer and the dialog preview so what you see matches what prints.
pub fn placement(layout: &PrintLayout, img_w: u32, img_h: u32, dpi: f32) -> (f32, f32, f32, f32) {
    let (_pw, _ph) = page_points(layout, img_w, img_h, dpi);
    let (area_x, area_y, avail_w, avail_h) = printable_area_points(layout, img_w, img_h, dpi);

    let iw = img_w.max(1) as f32;
    let ih = img_h.max(1) as f32;
    let dpi = if dpi > 1.0 { dpi } else { 72.0 };
    let actual_w = iw / dpi * 72.0;
    let actual_h = ih / dpi * 72.0;

    let (dw, dh) = (actual_w, actual_h);

    let (x, y) = if layout.center {
        (area_x + (avail_w - dw) * 0.5, area_y + (avail_h - dh) * 0.5)
    } else {
        // Top-left of the printable area.
        (area_x, area_y + avail_h - dh)
    };
    (dw, dh, x, y)
}

/// Composite straight-alpha RGBA8 onto white and return packed RGB8 (print has no
/// transparency — paper is white).
fn flatten_onto_white(rgba: &[u8], w: u32, h: u32) -> Vec<u8> {
    let n = (w as usize) * (h as usize);
    let mut rgb = vec![0u8; n * 3];
    for i in 0..n {
        let a = rgba[i * 4 + 3] as u16;
        let inv = 255 - a;
        rgb[i * 3] = ((rgba[i * 4] as u16 * a + 255 * inv) / 255) as u8;
        rgb[i * 3 + 1] = ((rgba[i * 4 + 1] as u16 * a + 255 * inv) / 255) as u8;
        rgb[i * 3 + 2] = ((rgba[i * 4 + 2] as u16 * a + 255 * inv) / 255) as u8;
    }
    rgb
}

/// Flate-compress arbitrary bytes for a PDF stream (used for embedded ICC
/// profiles — the synthesized CMYK profile is ~0.5 MB, so it is never stored raw).
fn zlib_bytes(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder
        .write_all(bytes)
        .map_err(|e| format!("PDF stream compression error: {e}"))?;
    encoder
        .finish()
        .map_err(|e| format!("PDF stream compression error: {e}"))
}

fn compress_rgb_lossless(rgba: &[u8], w: u32, h: u32) -> Result<Vec<u8>, String> {
    let rgb = flatten_onto_white(rgba, w, h);
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder
        .write_all(&rgb)
        .map_err(|e| format!("PDF image compression error: {e}"))?;
    encoder
        .finish()
        .map_err(|e| format!("PDF image compression error: {e}"))
}

/// Build a single-page print-ready PDF from a flattened RGBA8 canvas. The image is
/// embedded with lossless zlib compression (`FlateDecode`). When `icc` is given, the image
/// is tagged with that ICC profile (ICCBased colour space, 3-component) and the
/// page carries the layout's rendering intent — so a colour-managed print pipeline
/// reproduces the document accurately. Returns the PDF bytes.
pub fn build_pdf(
    rgba: &[u8],
    w: u32,
    h: u32,
    dpi: f32,
    layout: &PrintLayout,
    icc: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    build_pdf_with_vectors(rgba, w, h, dpi, &[], layout, icc)
}

/// Like [`build_pdf`], but overlays crisp vector paths (see [`PdfVectorObject`])
/// over the flattened RGB image, so a Path layer prints resolution-independent
/// through the print/Save-as-PDF path just like the File ▸ Export path.
pub fn build_pdf_with_vectors(
    rgba: &[u8],
    w: u32,
    h: u32,
    dpi: f32,
    vectors: &[PdfVectorObject],
    layout: &PrintLayout,
    icc: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    build_pdf_with_vectors_overlay(rgba, w, h, dpi, vectors, Vec::new(), layout, icc)
}

/// Like [`build_pdf_with_vectors`], but also draws `overlays` (the pictures of
/// [`pdf_overlays`]) among the native vectors as transparent SMask images, each
/// at its place in the stack — so a Path/Text layer stays crisp with pictures
/// over or between them. None behaves exactly like [`build_pdf_with_vectors`].
/// RGB pages only (ignored on a CMYK ink page).
#[allow(clippy::too_many_arguments)]
pub fn build_pdf_with_vectors_overlay(
    rgba: &[u8],
    w: u32,
    h: u32,
    dpi: f32,
    vectors: &[PdfVectorObject],
    overlays: Vec<PdfOverlay>,
    layout: &PrintLayout,
    icc: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    if w == 0 || h == 0 {
        return Err("Empty image, cannot print".into());
    }
    let expected = (w as usize) * (h as usize) * 4;
    if rgba.len() < expected {
        return Err("Image buffer too small to print".into());
    }
    let page = encode_pdf_page(rgba, w, h, dpi)?.with_overlays(overlays);
    build_pdf_encoded_with_vectors(&page, vectors, layout, icc)
}

/// `[left, top, width, height]` of the pixels of a page that are not plain
/// paper: an RGBA page's not white once laid on white, a CMYK page's
/// (`cmyk`) with any ink. `None` when the page is all paper.
fn ink_bounds(pixels: &[u8], w: u32, h: u32, cmyk: bool) -> Option<[u32; 4]> {
    let inked = |px: &[u8]| {
        if cmyk {
            px.iter().any(|&v| v != 0)
        } else {
            px[3] != 0 && (px[0] != 255 || px[1] != 255 || px[2] != 255)
        }
    };
    let row_len = w as usize * 4;
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
    for (y, row) in pixels.chunks_exact(row_len).take(h as usize).enumerate() {
        let mut seen = row.chunks_exact(4).enumerate().filter(|(_, px)| inked(px));
        let Some((first, _)) = seen.next() else {
            continue;
        };
        let last = seen.next_back().map_or(first, |(x, _)| x);
        x0 = x0.min(first as u32);
        x1 = x1.max(last as u32 + 1);
        y0 = y0.min(y as u32);
        y1 = y as u32 + 1;
    }
    (x0 < x1).then(|| [x0, y0, x1 - x0, y1 - y0])
}

/// The page's picture, cut to what is not paper (see [`ink_bounds`]): a
/// page whose drawing is all vectors keeps no page-sized white picture, the
/// thing a viewer decoded (and colour-managed) on every redraw, which made
/// such a PDF slow to zoom however small the file.
fn trimmed_base(pixels: &[u8], w: u32, h: u32, cmyk: bool) -> Result<TrimmedBase, String> {
    let Some(rect) = ink_bounds(pixels, w, h, cmyk) else {
        return Ok((Vec::new(), [0, 0, 0, 0], None));
    };
    if !cmyk && let Some(rgb) = flat_colour(pixels, w, rect) {
        return Ok((Vec::new(), rect, Some(rgb)));
    }
    let [_, _, rw, rh] = rect;
    let whole = rect == [0, 0, w, h];
    let cut;
    let part = if whole {
        &pixels[..(w as usize) * (h as usize) * 4]
    } else {
        cut = crop_rgba(pixels, w, rect);
        &cut[..]
    };
    let compressed = if cmyk {
        zlib_bytes(part)?
    } else {
        compress_rgb_lossless(part, rw, rh)?
    };
    Ok((compressed, rect, None))
}

/// What [`trimmed_base`] keeps of a page: the compressed picture, where it
/// lies (see [`EncodedPdfPage::base`]) and, when that rectangle is one solid
/// colour, the colour instead of a picture (see [`EncodedPdfPage::flat`]).
type TrimmedBase = (Vec<u8>, [u32; 4], Option<[u8; 3]>);

/// The colour-space resource name a flat background paints through when the
/// page embeds an RGB profile.
const FLAT_BASE_CS: &str = "IaiBase";

/// The colour of the `rect` of an RGBA page when every pixel in it is that one
/// colour, fully opaque: a plain coloured background, which a PDF then paints
/// as a filled rectangle instead of carrying a page-sized picture a viewer
/// resamples on every redraw (a red name plate zoomed in Foxit lagged).
fn flat_colour(pixels: &[u8], w: u32, rect: [u32; 4]) -> Option<[u8; 3]> {
    let [x, y, rw, rh] = rect;
    let row_len = w as usize * 4;
    let first = (y as usize) * row_len + (x as usize) * 4;
    let colour = pixels.get(first..first + 4)?;
    if colour[3] != 255 {
        return None;
    }
    let span = (x as usize * 4)..((x + rw) as usize * 4);
    let uniform = pixels
        .chunks_exact(row_len)
        .skip(y as usize)
        .take(rh as usize)
        .all(|row| row[span.clone()].chunks_exact(4).all(|px| px == colour));
    uniform.then(|| [colour[0], colour[1], colour[2]])
}

/// Row-band height pulled per callback by [`encode_pdf_page_streamed`].
pub const PDF_STREAM_BAND_ROWS: u32 = 256;

/// Encode one page by pulling RGBA row bands top-to-bottom from `next_band`
/// (called with `(y0, rows)`, must return a `width × rows` RGBA buffer) and
/// feeding them straight into the zlib stream — no canvas-sized buffer is ever
/// built, so canvases beyond the flat-buffer cap can print (Viewport
/// Streaming). Byte-identical to [`encode_pdf_page`] on the same pixels.
pub fn encode_pdf_page_streamed(
    w: u32,
    h: u32,
    dpi: f32,
    mut next_band: impl FnMut(u32, u32) -> Result<Vec<u8>, String>,
) -> Result<EncodedPdfPage, String> {
    if w == 0 || h == 0 {
        return Err("Empty page, cannot export PDF".into());
    }
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    let mut y = 0u32;
    while y < h {
        let rows = PDF_STREAM_BAND_ROWS.min(h - y);
        let band = next_band(y, rows)?;
        let expected = (w as usize) * (rows as usize) * 4;
        if band.len() < expected {
            return Err("Print band buffer too small".into());
        }
        let rgb = flatten_onto_white(&band, w, rows);
        encoder
            .write_all(&rgb)
            .map_err(|e| format!("PDF image compression error: {e}"))?;
        y += rows;
    }
    Ok(EncodedPdfPage {
        compressed_rgb: encoder
            .finish()
            .map_err(|e| format!("PDF image compression error: {e}"))?,
        w,
        h,
        dpi,
        // Pulled band by band: what is paper is not known before the end.
        base: [0, 0, w, h],
        flat: None,
        components: 3,
        vector_w: w,
        vector_h: h,
        overlays: Vec::new(),
    })
}

/// Assemble the single-page print PDF around an already-encoded image (see
/// [`build_pdf`] for the layout/ICC semantics).
pub fn build_pdf_encoded(
    page: &EncodedPdfPage,
    layout: &PrintLayout,
    icc: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    build_pdf_encoded_with_vectors(page, &[], layout, icc)
}

/// Like [`build_pdf_encoded`], but overlays crisp vector paths (see
/// [`PdfVectorObject`]) over the raster image. On an RGB page the paths carry
/// sRGB colour; on a DeviceCMYK ink page they carry process ink (`PdfPaintColor`
/// resolves each colour to the page's space), so a CMYK design keeps its vector
/// artwork instead of flattening to one image. Gradient shadings are RGB-only.
pub fn build_pdf_encoded_with_vectors(
    page: &EncodedPdfPage,
    vectors: &[PdfVectorObject],
    layout: &PrintLayout,
    icc: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    let (w, h, dpi) = (page.w, page.h, page.dpi);
    let compressed = &page.compressed_rgb;

    // A CMYK ink page embeds a CMYK profile (matching the app's converter) so a
    // colour-managed viewer/press reproduces the on-screen preview instead of its
    // own default DeviceCMYK interpretation; an RGB page keeps the working RGB
    // profile. An RGB profile handed to a CMYK page (e.g. a printer profile) is
    // ignored — it cannot describe ink.
    let icc = if page.components == 4 {
        icc.filter(|bytes| iai_color::cms::profile_is_cmyk(bytes))
    } else {
        icc
    };
    // Declaring the embedded ink profile as the page's output intent lets the
    // DeviceCMYK vector paths and marks (which stay `k`/`K` so overprint keeps
    // working) separate and preview through the same profile as the image.
    let output_intents = if page.components == 4 && icc.is_some() {
        " /OutputIntents [<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (iAi CMYK) /Info (iAi CMYK) /DestOutputProfile 6 0 R >>]"
    } else {
        ""
    };

    let (pw, ph) = page_points(layout, w, h, dpi);
    let (dw, dh, tx, ty) = placement(layout, w, h, dpi);
    let (clip_x, clip_y, clip_w, clip_h) = printable_area_points(layout, w, h, dpi);

    let mut pdf: Vec<u8> = Vec::new();
    let mut offsets: Vec<usize> = Vec::new();
    pdf.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");

    offsets.push(pdf.len());
    pdf.extend_from_slice(
        format!("1 0 obj\n<< /Type /Catalog /Pages 2 0 R{output_intents} >>\nendobj\n").as_bytes(),
    );

    offsets.push(pdf.len());
    pdf.extend_from_slice(b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n");

    offsets.push(pdf.len());
    // Gradient shadings on both RGB (DeviceRGB) and CMYK (DeviceCMYK) pages; the
    // helper returns empty when there are no gradients.
    let shading_resources = pdf_shading_resources(vectors, page.components == 4);
    let extgstate_resources = pdf_extgstate_resources(vectors);
    // On a colour-managed ink page, expose the embedded CMYK profile (object 6) as
    // a named colour space (`/IaiCmyk`) so the vector paths paint through the same
    // profile as the raster image — otherwise they render with the viewer's own
    // default CMYK and come out the wrong colour.
    let cmyk_cs = (page.components == 4 && icc.is_some()).then_some("IaiCmyk");
    // A flat background on a page with a profile paints through that profile,
    // as its picture would have.
    let base_cs =
        (page.components == 3 && page.flat.is_some() && icc.is_some()).then_some(FLAT_BASE_CS);
    let colorspace_resources = {
        let mut entries = pdf_spot_colorspace_entries(vectors);
        if let Some(name) = cmyk_cs {
            entries.push_str(&format!("/{name} [/ICCBased 6 0 R] "));
        }
        if let Some(name) = base_cs {
            entries.push_str(&format!("/{name} [/ICCBased 6 0 R] "));
        }
        if entries.is_empty() {
            String::new()
        } else {
            format!("/ColorSpace << {entries}>>")
        }
    };
    // TrimBox / BleedBox tag the cut size for a press when marks are on: the
    // artwork is the bleed box, the trim box is that inset by the bleed.
    let box_entries = if layout.marks.is_active() {
        let (trx0, try0, trx1, try1) = marks_trim_box(tx, ty, dw, dh, layout.marks.bleed_mm);
        format!(
            " /BleedBox [{tx:.2} {ty:.2} {:.2} {:.2}] /TrimBox [{trx0:.2} {try0:.2} {trx1:.2} {try1:.2}]",
            tx + dw,
            ty + dh
        )
    } else {
        String::new()
    };
    // The pictures among the native vectors (RGB pages): each an RGB image with
    // a DeviceGray SMask, so it composites at its place in the stack instead
    // of flattening the vectors under it. Objects land after the base image
    // (5) and the optional ICC (6), SMask then image, so the image can
    // reference its mask.
    let overlay_streams = page
        .overlays
        .iter()
        .map(picture_streams)
        .collect::<Result<Vec<_>, _>>()?;
    let first_overlay_obj = if icc.is_some() { 7 } else { 6 };
    let overlay_xobject: String = (0..overlay_streams.len())
        .map(|k| format!(" /Im{} {} 0 R", k + 1, first_overlay_obj + 2 * k + 1))
        .collect();
    let has_base = page.has_picture();
    let base_xobject = if has_base { "/Im0 5 0 R" } else { "" };
    pdf.extend_from_slice(
        format!(
            "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {pw:.2} {ph:.2}]{box_entries} \
             /Resources << /XObject << {base_xobject}{overlay_xobject} >> {shading_resources} {extgstate_resources} {colorspace_resources} >> /Contents 4 0 R >>\nendobj\n"
        )
        .as_bytes(),
    );

    let mut content = format!("q\n{clip_x:.2} {clip_y:.2} {clip_w:.2} {clip_h:.2} re W n\n");
    append_base_picture(&mut content, page, (dw, dh, tx, ty), base_cs);
    content.push_str("Q\n");
    // Overlay crisp vector paths, the pictures among them at their places in
    // the stack (clipped as the base image is). RGB pages emit rg/RG; a
    // colour-managed ink page paints CMYK through the embedded profile
    // (/IaiCmyk cs … scn); an untagged ink page falls back to raw k/K.
    let pictures = overlay_pictures(
        &page.overlays,
        w,
        h,
        dw,
        dh,
        tx,
        ty,
        (clip_x, clip_y, clip_w, clip_h),
    );
    append_vector_content_among(
        &mut content,
        vectors,
        &pictures,
        w,
        h,
        dw,
        dh,
        tx,
        ty,
        cmyk_cs,
    );
    // Crop / registration marks sit in the page margin around the artwork.
    append_print_marks(
        &mut content,
        tx,
        ty,
        dw,
        dh,
        &layout.marks,
        page.components == 4,
    );
    offsets.push(pdf.len());
    pdf.extend_from_slice(format!("4 0 obj\n<< /Length {} >>\nstream\n", content.len()).as_bytes());
    pdf.extend_from_slice(content.as_bytes());
    pdf.extend_from_slice(b"\nendstream\nendobj\n");

    // With a profile (object 6) the image is ICCBased — RGB or, for an ink page,
    // the embedded CMYK profile; without one it is the plain device space.
    let colorspace = if icc.is_some() {
        "[/ICCBased 6 0 R]".to_string()
    } else if page.components == 4 {
        "/DeviceCMYK".to_string()
    } else {
        "/DeviceRGB".to_string()
    };
    offsets.push(pdf.len());
    if has_base {
        let [_, _, bw, bh] = page.base;
        pdf.extend_from_slice(
            format!(
                "5 0 obj\n<< /Type /XObject /Subtype /Image /Width {bw} /Height {bh} \
                 /ColorSpace {colorspace} /Intent /{} /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>\nstream\n",
                layout.intent.pdf_name(),
                compressed.len()
            )
            .as_bytes(),
        );
        pdf.extend_from_slice(compressed);
        pdf.extend_from_slice(b"\nendstream\nendobj\n");
    } else {
        // A page all paper has no picture; its number stays taken.
        pdf.extend_from_slice(b"5 0 obj\nnull\nendobj\n");
    }

    if let Some(icc) = icc {
        let (n, alternate) = if page.components == 4 {
            (4, "/DeviceCMYK")
        } else {
            (3, "/DeviceRGB")
        };
        let compressed_icc = zlib_bytes(icc)?;
        offsets.push(pdf.len());
        pdf.extend_from_slice(
            format!(
                "6 0 obj\n<< /N {n} /Alternate {alternate} /Filter /FlateDecode /Length {} >>\nstream\n",
                compressed_icc.len()
            )
            .as_bytes(),
        );
        pdf.extend_from_slice(&compressed_icc);
        pdf.extend_from_slice(b"\nendstream\nendobj\n");
    }

    // The pictures: DeviceGray SMask (alpha) followed by the RGB image that
    // references it. Same colour space as the base RGB image so they match the
    // page's profile.
    for (k, ((rgb_c, alpha_c), o)) in overlay_streams.iter().zip(&page.overlays).enumerate() {
        let smask_obj = first_overlay_obj + 2 * k;
        append_overlay_objects(
            &mut pdf,
            &mut offsets,
            (smask_obj, smask_obj + 1),
            (o.px_w, o.px_h),
            rgb_c,
            alpha_c,
            &colorspace,
        );
    }

    // Cross-reference table + trailer.
    let xref_off = pdf.len();
    let count = offsets.len() + 1;
    pdf.extend_from_slice(format!("xref\n0 {count}\n").as_bytes());
    pdf.extend_from_slice(b"0000000000 65535 f \n");
    for off in &offsets {
        pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!("trailer\n<< /Size {count} /Root 1 0 R >>\nstartxref\n{xref_off}\n%%EOF\n")
            .as_bytes(),
    );

    Ok(pdf)
}

/// One page's pixels + geometry for [`build_pdf_multipage`].
#[allow(dead_code)]
pub struct MultiPageInput<'a> {
    pub rgba: &'a [u8],
    pub w: u32,
    pub h: u32,
    pub dpi: f32,
}

/// Losslessly compressed raster page ready for the PDF writer.
pub struct EncodedPdfPage {
    compressed_rgb: Vec<u8>,
    w: u32,
    h: u32,
    dpi: f32,
    /// What of the page `compressed_rgb` holds: `[left, top, width, height]`
    /// in the page's `w × h` pixels, the rest plain paper. Width or height 0:
    /// the page is all paper and has no picture at all (see [`ink_bounds`]).
    base: [u32; 4],
    /// `Some` when the whole `base` rectangle is this one opaque sRGB colour:
    /// it is painted as a filled rectangle and `compressed_rgb` is empty.
    flat: Option<[u8; 3]>,
    /// Colour components per pixel in the compressed stream: 3 = RGB,
    /// 4 = DeviceCMYK (ink planes, 255 = full ink).
    components: u8,
    /// Coordinate-space size of native vector objects. Usually identical to the
    /// raster size; it stays at the source canvas size when the raster is
    /// downsampled for a lower export DPI.
    vector_w: u32,
    vector_h: u32,
    /// The transparent pictures drawn among the native vectors of an RGB page
    /// (see [`pdf_overlays`]), their `rect`s in the vector space. Empty on the
    /// common vectors-on-top path and on every CMYK page.
    overlays: Vec<PdfOverlay>,
}

impl EncodedPdfPage {
    /// Whether the page carries a picture (`/Im0`): something not paper that
    /// is not one flat colour.
    fn has_picture(&self) -> bool {
        self.base[2] > 0 && self.base[3] > 0 && self.flat.is_none()
    }

    /// Attach the pictures to draw among the native vectors: RGB ones on an RGB
    /// page, ink ones (cmyk_alpha) on a CMYK page; the others are dropped.
    pub fn with_overlays(mut self, overlays: Vec<PdfOverlay>) -> Self {
        let ink_page = self.components == 4;
        self.overlays = overlays
            .into_iter()
            .filter(|o| {
                let px = o.px_w as usize * o.px_h as usize;
                // Ink pictures on an ink page, RGB ones on an RGB page.
                px > 0
                    && o.rgba.len() >= px * 4
                    && o.cmyk_alpha
                        .as_ref()
                        .map_or(!ink_page, |a| ink_page && a.len() >= px)
            })
            .collect();
        self
    }

    /// Keep native vector geometry registered to its original canvas while the
    /// page image uses fewer pixels at a lower output DPI.
    pub fn with_vector_space(mut self, width: u32, height: u32) -> Self {
        self.vector_w = width.max(1);
        self.vector_h = height.max(1);
        self
    }
}

/// Encode one page independently so a caller can render a large source PDF
/// sequentially and release each full RGBA buffer immediately.
pub fn encode_pdf_page(rgba: &[u8], w: u32, h: u32, dpi: f32) -> Result<EncodedPdfPage, String> {
    if w == 0 || h == 0 {
        return Err("Empty page, cannot export PDF".into());
    }
    let expected = (w as usize)
        .checked_mul(h as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| "PDF page dimensions overflow".to_string())?;
    if rgba.len() < expected {
        return Err("Image buffer too small to export PDF".into());
    }
    let (compressed_rgb, base, flat) = trimmed_base(rgba, w, h, false)?;
    Ok(EncodedPdfPage {
        compressed_rgb,
        w,
        h,
        dpi,
        base,
        flat,
        components: 3,
        vector_w: w,
        vector_h: h,
        overlays: Vec::new(),
    })
}

/// Encode one page of raw CMYK8 ink (4 bytes/pixel, 255 = full ink — exactly
/// PDF's `/DeviceCMYK` convention) for a press-ready PDF. The buffer comes
/// from [`crate::core::canvas::Canvas::flatten_ink`], already composited on
/// white paper, so no alpha handling is needed.
pub fn encode_pdf_page_cmyk(
    cmyk: &[u8],
    w: u32,
    h: u32,
    dpi: f32,
) -> Result<EncodedPdfPage, String> {
    if w == 0 || h == 0 {
        return Err("Empty page, cannot export PDF".into());
    }
    let expected = (w as usize)
        .checked_mul(h as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| "PDF page dimensions overflow".to_string())?;
    if cmyk.len() < expected {
        return Err("Ink buffer too small to export PDF".into());
    }
    let (compressed_rgb, base, flat) = trimmed_base(cmyk, w, h, true)?;
    Ok(EncodedPdfPage {
        compressed_rgb,
        w,
        h,
        dpi,
        base,
        flat,
        components: 4,
        vector_w: w,
        vector_h: h,
        overlays: Vec::new(),
    })
}

/// A resolved paint colour for a PDF vector object, already in the page's output
/// colour space: sRGB for an RGB page, process ink for a CMYK page. CMYK is kept
/// verbatim (never round-tripped through RGB) so pure/rich-black intent reaches
/// the separations, matching the DeviceCMYK raster base drawn on the same page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PdfPaintColor {
    /// sRGB channels in `0..1` → PDF `rg` (fill) / `RG` (stroke).
    Rgb([f32; 3]),
    /// Process CMYK ink fractions in `0..1` → PDF `k` (fill) / `K` (stroke).
    Cmyk([f32; 4]),
    /// A named spot ink at a tint, painted through a `Separation` colour space so
    /// it lands on its own plate. `alt` is the process-CMYK the ink approximates
    /// at full strength (the separation's tint-transform target).
    Spot {
        name: iai_doc::vector::color::SpotName,
        tint: f32,
        alt: [f32; 4],
    },
}

impl PdfPaintColor {
    /// The PDF fill-colour operator line for a device colour (`… rg` / `… k`).
    /// Spot inks are painted via a colour-space resource, not here (see
    /// [`append_vector_content`]); this falls back to the process alternate.
    fn fill_op(&self) -> String {
        match self {
            PdfPaintColor::Rgb([r, g, b]) => format!("{r:.4} {g:.4} {b:.4} rg\n"),
            PdfPaintColor::Cmyk([c, m, y, k]) => format!("{c:.4} {m:.4} {y:.4} {k:.4} k\n"),
            PdfPaintColor::Spot { alt, tint, .. } => {
                let [c, m, y, k] = scale_alt(*alt, *tint);
                format!("{c:.4} {m:.4} {y:.4} {k:.4} k\n")
            }
        }
    }
    /// The PDF stroke-colour operator line for a device colour (`… RG` / `… K`).
    fn stroke_op(&self) -> String {
        match self {
            PdfPaintColor::Rgb([r, g, b]) => format!("{r:.4} {g:.4} {b:.4} RG\n"),
            PdfPaintColor::Cmyk([c, m, y, k]) => format!("{c:.4} {m:.4} {y:.4} {k:.4} K\n"),
            PdfPaintColor::Spot { alt, tint, .. } => {
                let [c, m, y, k] = scale_alt(*alt, *tint);
                format!("{c:.4} {m:.4} {y:.4} {k:.4} K\n")
            }
        }
    }
}

/// Scale a process-CMYK alternate (floats in `0..1`) by a spot tint.
fn scale_alt(alt: [f32; 4], tint: f32) -> [f32; 4] {
    let t = tint.clamp(0.0, 1.0);
    [alt[0] * t, alt[1] * t, alt[2] * t, alt[3] * t]
}

/// One vector object drawn crisply on a PDF page, ON TOP of the raster image.
/// Geometry is in CANVAS PIXEL coordinates (the object transform already
/// applied); the page builder maps it to points with the SAME placement as the
/// image, so each vector lands exactly over its rasterised twin and sharpens the
/// edges at any zoom / print size (true resolution independence). Colours are
/// resolved to the page's colour space ([`PdfPaintColor`]). Only opaque, unmasked,
/// Normal-blend Path layers that sit above all raster content become vectors;
/// everything else stays in the image, so the output is always visually correct.
#[derive(Clone)]
pub struct PdfVectorObject {
    pub path: iai_doc::vector::path::PathData,
    /// Drawn only inside every one of these outlines (canvas space): a
    /// PowerClip frame, a band of a fade.
    pub clips: Vec<iai_doc::vector::path::PathData>,
    pub fill: Option<PdfPaintColor>,
    /// Gradient transform maps unit gradient space directly into canvas pixels.
    /// Keeping it here lets the PDF writer paint axial/radial shadings through
    /// the same affine transform as the editable object, including ellipses.
    /// RGB pages only — CMYK gradient shadings aren't emitted yet.
    pub fill_gradient: Option<iai_doc::vector::style::Gradient>,
    pub stroke: Option<PdfPaintColor>,
    pub stroke_width_px: f32,
    pub stroke_cap: iai_doc::vector::style::LineCap,
    pub stroke_join: iai_doc::vector::style::LineJoin,
    pub stroke_miter_limit: f32,
    pub stroke_dash: Vec<f32>,
    pub stroke_dash_offset: f32,
    pub even_odd: bool,
    /// Overprint the fill on the separations (leave the underlying inks, don't
    /// knock them out). Only meaningful on a DeviceCMYK page; the writer emits an
    /// overprint `ExtGState` (`/op true /OPM 1`) when set.
    pub fill_overprint: bool,
    /// Overprint the outline, independent of the fill (`/OP true /OPM 1`).
    pub stroke_overprint: bool,
    /// Constant fill (non-stroking) alpha in `0..=1`. `< 1` makes the writer emit
    /// a transparency `ExtGState` (`/ca`) so a translucent object stays native
    /// instead of being flattened into the raster.
    pub fill_alpha: f32,
    /// Constant stroke alpha in `0..=1` (`/CA`).
    pub stroke_alpha: f32,
}

/// A PDF-ready split of a canvas: opaque Path layers that PDF can represent
/// natively, plus the layer ids that must be omitted from the raster base. The
/// eligibility rule is deliberately conservative because the current writer
/// overlays native paths after one raster image; only the top uninterrupted Path
/// run can be promoted without changing z-order.
pub struct PdfVectorSelection {
    pub objects: Vec<PdfVectorObject>,
    pub promoted_layer_ids: Vec<u32>,
    /// The pixel layers kept out of the raster base because they are drawn
    /// among the vectors (every layer of `bands`). Empty in the common
    /// vectors-on-top case.
    pub above_layer_ids: Vec<u32>,
    /// Runs of plain pixel layers lying between (or above) the vectors, bottom
    /// up, each drawn as a transparent picture at its place in the stack (see
    /// [`pdf_overlays`]), so a Path/Text layer stays crisp under them.
    pub bands: Vec<PdfPictureBand>,
}

impl PdfVectorSelection {
    /// Nothing drawn as vectors: the whole page is the raster base.
    pub fn empty() -> Self {
        Self {
            objects: Vec::new(),
            promoted_layer_ids: Vec::new(),
            above_layer_ids: Vec::new(),
            bands: Vec::new(),
        }
    }
}

/// A run of pixel layers drawn among the vectors of a PDF page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfPictureBand {
    /// Its layers, bottom up.
    pub layer_ids: Vec<u32>,
    /// How many of the page's vector objects (bottom up) are drawn before it.
    pub after_objects: usize,
}

/// A transparent picture of a page: a [`PdfPictureBand`] flattened alone and
/// cut to where it has pixels.
#[derive(Debug, Clone)]
pub struct PdfOverlay {
    /// RGBA, `px_w × px_h` (fewer pixels than its place on a page exported
    /// at a lower dpi).
    pub rgba: Vec<u8>,
    pub px_w: u32,
    pub px_h: u32,
    /// Its place on the page, in the page's canvas pixels: left, top, width,
    /// height.
    pub rect: [u32; 4],
    /// How many of the page's vector objects are drawn before it.
    pub after_objects: usize,
    /// On a CMYK page: `rgba` holds CMYK ink (255 = full) and this its
    /// coverage, the picture's mask (see [`pdf_ink_overlays`]).
    pub cmyk_alpha: Option<Vec<u8>>,
}

/// Flatten tolerance (canvas pixels) for spot geometry — matches the object
/// rasteriser so a spot film registers pixel-for-pixel with its raster twin.
const SPOT_FLATTEN_TOL: f32 = 0.25;

/// One spot colorant's press separation: the ink coverage it lays on its OWN
/// film (`0` = bare paper, `1` = solid ink), unioned across every promoted vector
/// object that paints the ink — fill and stroke — each scaled by its tint. Built
/// alongside a process knockout mask (see [`spot_separations`]) so a spot area
/// prints once, on this film, instead of twice.
pub struct SpotSeparation {
    pub name: iai_doc::vector::color::SpotName,
    /// Row-major `w*h` ink coverage in `0..=1`.
    pub coverage: Vec<f32>,
}

/// Build one [`SpotSeparation`] per distinct spot colorant painted by `objects`
/// (canvas-pixel geometry from [`collect_pdf_vectors`], `objects[0]` topmost),
/// plus the process knockout mask that keeps each spot area out of the C/M/Y/K
/// plates.
///
/// Returns `(plates, knockout)` where `knockout[i]` in `0..=1` is how far the
/// process plates must be scaled DOWN at pixel `i`. The build honours stacking
/// order: an opaque object HIDES whatever is below it, so a spot only films — and
/// only knocks the process out — where it is actually the topmost ink. That
/// matters because the raster base was composited opaquely: a black headline set
/// over a spot panel bakes real K ink at those pixels, and a naïve
/// spot-geometry knockout would erase the headline from the K plate. Walking
/// top→bottom with an occlusion accumulator, the headline (processed first)
/// occludes the panel beneath it, so the panel neither films nor knocks out under
/// the letters — the K stays, the spot prints around them.
///
/// A spot ink is opaque in the composite, so where it IS on top its footprint in
/// the raster base is just the ink's own process approximation; removing that lets
/// it print once on its dedicated film. Overprinting paints (`fill_overprint` /
/// `stroke_overprint`) neither knock out nor occlude, mirroring the `/op true`
/// state on the PDF-vector path. Tint screens the film but not the knockout — a
/// 50% spot still masks the paper solidly.
///
/// A document that paints no spot inks yields no plates and an all-zero knockout,
/// so its four process plates separate byte-for-byte as before (and the whole
/// rasterisation is skipped).
pub fn spot_separations(
    objects: &[PdfVectorObject],
    w: u32,
    h: u32,
) -> (Vec<SpotSeparation>, Vec<f32>) {
    let n = (w as usize).saturating_mul(h as usize);
    let mut plates: Vec<SpotSeparation> = Vec::new();
    let mut knockout = vec![0f32; n];
    let is_spot = |paint: Option<PdfPaintColor>| matches!(paint, Some(PdfPaintColor::Spot { .. }));
    // Only objects at or above the DEEPEST spot can affect any spot's visibility;
    // anything strictly below every spot is irrelevant to the separations. No spot
    // at all → nothing to do (the common path).
    let Some(last_spot) = objects
        .iter()
        .rposition(|o| is_spot(o.fill) || (is_spot(o.stroke) && o.stroke_width_px > 0.0))
    else {
        return (plates, knockout);
    };
    if n == 0 {
        return (plates, knockout);
    }

    // Coverage already claimed by opaque paints ABOVE the current object.
    let mut occluded = vec![0f32; n];

    for obj in &objects[..=last_spot] {
        let fill_cov = obj.fill.map(|_| fill_cov_of(obj, w, h));
        let stroke_cov =
            (obj.stroke.is_some() && obj.stroke_width_px > 0.0).then(|| stroke_cov_of(obj, w, h));

        if let (Some(PdfPaintColor::Spot { name, tint, .. }), Some(cov)) =
            (obj.fill, fill_cov.as_ref())
        {
            emit_spot_paint(
                &mut plates,
                &mut knockout,
                &occluded,
                n,
                cov,
                name,
                tint,
                obj.fill_overprint,
            );
        }
        if let (Some(PdfPaintColor::Spot { name, tint, .. }), Some(cov)) =
            (obj.stroke, stroke_cov.as_ref())
        {
            emit_spot_paint(
                &mut plates,
                &mut knockout,
                &occluded,
                n,
                cov,
                name,
                tint,
                obj.stroke_overprint,
            );
        }

        // This object now hides what is below — but only where it paints opaquely
        // (a non-overprint paint). Overprints let inks below print through.
        let mut opaque = vec![0f32; n];
        if let Some(cov) = &fill_cov
            && !obj.fill_overprint
        {
            for (o, &c) in opaque.iter_mut().zip(cov) {
                if c > *o {
                    *o = c;
                }
            }
        }
        if let Some(cov) = &stroke_cov
            && !obj.stroke_overprint
        {
            for (o, &c) in opaque.iter_mut().zip(cov) {
                if c > *o {
                    *o = c;
                }
            }
        }
        for (o, &op) in occluded.iter_mut().zip(&opaque) {
            *o = (*o + op * (1.0 - *o)).min(1.0);
        }
    }
    (plates, knockout)
}

/// Geometric fill coverage of `obj` over the whole `w`×`h` canvas.
fn fill_cov_of(obj: &PdfVectorObject, w: u32, h: u32) -> Vec<f32> {
    let contours = iai_doc::vector::flatten::flatten_path(&obj.path, SPOT_FLATTEN_TOL);
    iai_vector::vector::raster::coverage_mask(&contours, w, h, obj.even_odd)
}

/// Geometric coverage of `obj`'s stroke outline — dashed then outlined exactly
/// like the object rasteriser, so a dashed spot rule films as dashes at the right
/// width, caps and joins included.
fn stroke_cov_of(obj: &PdfVectorObject, w: u32, h: u32) -> Vec<f32> {
    let flat = iai_doc::vector::flatten::flatten_path(&obj.path, SPOT_FLATTEN_TOL);
    let closed: Vec<bool> = obj.path.contours.iter().map(|c| c.closed).collect();
    let (lines, lclosed) = iai_vector::vector::raster::dashed_polylines(
        &flat,
        &closed,
        obj.stroke_dash.as_slice(),
        obj.stroke_dash_offset,
    );
    let outline = iai_vector::vector::stroke::stroke_outline_contours(
        &lines,
        &lclosed,
        obj.stroke_width_px * 0.5,
        obj.stroke_cap,
        obj.stroke_join,
        obj.stroke_miter_limit,
        SPOT_FLATTEN_TOL,
    );
    iai_vector::vector::raster::coverage_mask(&outline, w, h, false)
}

/// Fold one spot paint's VISIBLE coverage (`cov` masked by what is already
/// `occluded` above it) onto its film, and — unless it overprints — into the
/// process `knockout`.
#[allow(clippy::too_many_arguments)]
fn emit_spot_paint(
    plates: &mut Vec<SpotSeparation>,
    knockout: &mut [f32],
    occluded: &[f32],
    n: usize,
    cov: &[f32],
    name: iai_doc::vector::color::SpotName,
    tint: f32,
    overprint: bool,
) {
    let vis: Vec<f32> = cov
        .iter()
        .zip(occluded)
        .map(|(c, o)| c * (1.0 - o))
        .collect();
    add_spot_coverage(plates, n, name, &vis, tint);
    if !overprint {
        for (k, v) in knockout.iter_mut().zip(&vis) {
            *k = (*k + v).min(1.0);
        }
    }
}

/// Union `cov * tint` into the plate for `name` (creating it on first sight),
/// taking the per-pixel `max` so overlapping shapes of the same ink never exceed
/// a solid.
fn add_spot_coverage(
    plates: &mut Vec<SpotSeparation>,
    n: usize,
    name: iai_doc::vector::color::SpotName,
    cov: &[f32],
    tint: f32,
) {
    let t = tint.clamp(0.0, 1.0);
    let idx = match plates.iter().position(|p| p.name == name) {
        Some(i) => i,
        None => {
            plates.push(SpotSeparation {
                name,
                coverage: vec![0f32; n],
            });
            plates.len() - 1
        }
    };
    let slot = &mut plates[idx].coverage;
    for (dst, &c) in slot.iter_mut().zip(cov) {
        let v = c * t;
        if v > *dst {
            *dst = v;
        }
    }
}

/// Fold a spot colorant name into a filesystem-safe plate suffix: keep ASCII
/// letters, digits and `-`; collapse every other run (spaces, slashes, `®`,
/// accents…) to a single `_`; trim leading/trailing `_`; fall back to `spot`
/// when nothing survives. Keeps `<stem>_<name>.png` valid on every platform.
pub fn sanitize_plate_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut pending_us = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' {
            if pending_us && !out.is_empty() {
                out.push('_');
            }
            out.push(ch);
            pending_us = false;
        } else {
            pending_us = true;
        }
    }
    if out.is_empty() {
        "spot".to_string()
    } else {
        out
    }
}

fn shape_as_vector(
    shape: &iai_doc::shape::ShapeData,
    layer_offset: (i32, i32),
) -> iai_doc::vector::object::VectorObjectData {
    shape.to_vector_object(layer_offset)
}

fn arrowheads_as_pdf_path(
    path: &iai_doc::vector::path::PathData,
    half: f32,
    start: iai_doc::vector::style::ArrowStyle,
    end: iai_doc::vector::style::ArrowStyle,
) -> Option<iai_doc::vector::path::PathData> {
    use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
    let lines = iai_doc::vector::flatten::flatten_path(path, 0.25);
    let closed: Vec<bool> = path.contours.iter().map(|contour| contour.closed).collect();
    let rings =
        iai_vector::vector::stroke::arrowhead_contours(&lines, &closed, half, start, end, 0.25);
    if rings.is_empty() {
        return None;
    }
    Some(PathData {
        contours: rings
            .into_iter()
            .map(|ring| Contour {
                nodes: ring.into_iter().map(Node::sharp).collect(),
                closed: true,
            })
            .collect(),
        fill_rule: FillRule::NonZero,
    })
}

/// One band of a see-through gradient for the PDF: its outline (canvas
/// space), its solid colour and its alpha.
struct FadeBand {
    clip: iai_doc::vector::path::PathData,
    color: iai_doc::vector::color::ColorValue,
    alpha: f32,
}

/// How many bands a see-through gradient is cut into.
const FADE_BANDS: usize = 64;

/// The colour and alpha of `gradient` at `t` (0 to 1), straight.
fn gradient_at(gradient: &iai_doc::vector::style::Gradient, t: f32) -> ([f32; 3], f32) {
    let stops = gradient.active_stops();
    let rgba = |c: iai_doc::vector::color::ColorValue| {
        let [r, g, b, _] = c.to_rgba8();
        (
            [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0],
            c.alpha(),
        )
    };
    let Some(first) = stops.first() else {
        return ([0.0; 3], 0.0);
    };
    if t <= first.offset {
        return rgba(first.color);
    }
    for pair in stops.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        if t <= b.offset {
            let k = ((t - a.offset) / (b.offset - a.offset).max(1e-6)).clamp(0.0, 1.0);
            let (ca, aa) = rgba(a.color);
            let (cb, ab) = rgba(b.color);
            return (
                [
                    ca[0] + (cb[0] - ca[0]) * k,
                    ca[1] + (cb[1] - ca[1]) * k,
                    ca[2] + (cb[2] - ca[2]) * k,
                ],
                aa + (ab - aa) * k,
            );
        }
    }
    stops.last().map_or(([0.0; 3], 0.0), |s| rgba(s.color))
}

/// The bands of a see-through gradient whose unit space `unit` maps onto the
/// canvas: strips across a linear one, rings of a radial one, the first and
/// last reaching far out as the gradient's colour does past its ends.
fn fade_bands(
    gradient: &iai_doc::vector::style::Gradient,
    unit: iai_geom::vector::affine::AffineTransform,
) -> Vec<FadeBand> {
    use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
    use iai_doc::vector::style::GradientKind;
    use iai_geom::geometry::Point;
    const FAR: f32 = 1.0e4;
    let to_canvas = |x: f32, y: f32| {
        let p = unit.apply_point(Point::new(x, y));
        Node::sharp(p)
    };
    let circle = |r: f32, backwards: bool| {
        let n = 72;
        let mut nodes: Vec<Node> = (0..n)
            .map(|i| {
                let a = i as f32 / n as f32 * std::f32::consts::TAU;
                to_canvas(r * a.cos(), r * a.sin())
            })
            .collect();
        if backwards {
            nodes.reverse();
        }
        Contour::new(nodes, true)
    };
    (0..FADE_BANDS)
        .map(|k| {
            let t0 = k as f32 / FADE_BANDS as f32;
            let t1 = (k + 1) as f32 / FADE_BANDS as f32;
            let (rgb, alpha) = gradient_at(gradient, (t0 + t1) * 0.5);
            let (lo, hi) = (
                if k == 0 { -FAR } else { t0 },
                if k + 1 == FADE_BANDS { FAR } else { t1 },
            );
            let contours = match gradient.kind {
                GradientKind::Linear => vec![Contour::new(
                    vec![
                        to_canvas(lo, -FAR),
                        to_canvas(hi, -FAR),
                        to_canvas(hi, FAR),
                        to_canvas(lo, FAR),
                    ],
                    true,
                )],
                GradientKind::Radial => {
                    let mut c = vec![circle(hi.max(0.0), false)];
                    if k > 0 {
                        c.push(circle(t0, true));
                    }
                    c
                }
            };
            FadeBand {
                clip: PathData::new(contours, FillRule::NonZero),
                color: iai_doc::vector::color::ColorValue::Rgb {
                    r: rgb[0],
                    g: rgb[1],
                    b: rgb[2],
                    a: 1.0,
                },
                alpha,
            }
        })
        .collect()
}

pub fn collect_pdf_vectors(canvas: &crate::canvas::Canvas) -> PdfVectorSelection {
    collect_pdf_vectors_impl(canvas, false)
}

/// Like [`collect_pdf_vectors`], but also promotes a vector run that has opaque
/// pixel layers stacked above it (RGB pages only). Those layers come back in
/// [`PdfVectorSelection::above_layer_ids`] for the caller to re-draw as a single
/// transparent overlay ON TOP of the native vectors (see [`pdf_overlay_raster`]),
/// so a Path/Text layer stays crisp instead of being flattened just because a
/// few images sit over it. Use this only on the RGB export / save-as-PDF paths
/// that emit the overlay; every other writer must keep [`collect_pdf_vectors`],
/// whose base draws all non-vector layers.
pub fn collect_pdf_vectors_layered(canvas: &crate::canvas::Canvas) -> PdfVectorSelection {
    collect_pdf_vectors_impl(canvas, true)
}

fn collect_pdf_vectors_impl(
    canvas: &crate::canvas::Canvas,
    allow_overlay: bool,
) -> PdfVectorSelection {
    use iai_doc::layer::{BlendMode, LayerType};
    use iai_doc::vector::path::FillRule;
    use iai_doc::vector::style::Paint;

    // A CMYK document resolves every paint to process ink under its OWN profile,
    // so the native vectors separate identically to the DeviceCMYK raster base on
    // the page (K stays K). If the profile is unusable we cannot separate safely,
    // so keep the whole page raster (empty selection) rather than guess.
    let cmyk_conv = if canvas.is_cmyk() {
        match canvas.cmyk_converter() {
            Some(conv) => Some(conv),
            None => return PdfVectorSelection::empty(),
        }
    } else {
        None
    };
    let layers = &canvas.layer_stack.layers;
    // Resolve a solid paint into the page's output colour space: verbatim/
    // separated ink on a CMYK doc, sRGB otherwise. Non-solid paints have no flat
    // colour here (gradients are handled separately).
    let paint_color = |p: Paint| -> Option<PdfPaintColor> {
        use iai_doc::vector::color::ColorValue;
        match p {
            // A spot ink keeps its plate identity on ANY page (it becomes a PDF
            // Separation colour space); it is never folded into process here.
            Paint::Solid(ColorValue::Spot {
                name, tint, alt, ..
            }) => Some(PdfPaintColor::Spot {
                name,
                tint,
                alt: [
                    alt[0] as f32 / 255.0,
                    alt[1] as f32 / 255.0,
                    alt[2] as f32 / 255.0,
                    alt[3] as f32 / 255.0,
                ],
            }),
            Paint::Solid(c) => Some(match &cmyk_conv {
                Some(conv) => {
                    let [ci, m, y, k] = c.to_cmyk8(conv);
                    PdfPaintColor::Cmyk([
                        ci as f32 / 255.0,
                        m as f32 / 255.0,
                        y as f32 / 255.0,
                        k as f32 / 255.0,
                    ])
                }
                None => {
                    let [r, g, b, _] = c.to_rgba8();
                    PdfPaintColor::Rgb([r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0])
                }
            }),
            Paint::Gradient(_) => None,
            Paint::None => None,
        }
    };
    let ancestors_are_plain = |index: usize| {
        let mut parent_id = layers[index].parent_id;
        while let Some(id) = parent_id {
            let Some(parent) = layers.iter().find(|layer| layer.id == id) else {
                return false;
            };
            if !parent.visible
                || parent.mask.is_some()
                || (parent.opacity - 1.0).abs() > 1e-3
                || parent.blend_mode != BlendMode::Normal
            {
                return false;
            }
            parent_id = parent.parent_id;
        }
        true
    };

    let mut objects = Vec::new();
    let mut promoted_layer_ids = Vec::new();
    // Pixel layers between vectors, top down: each run with the number of
    // objects above it (see `PdfPictureBand`), and the run being gathered.
    let mut bands: Vec<(Vec<u32>, usize)> = Vec::new();
    let mut pending: Vec<u32> = Vec::new();
    let close_band = |pending: &mut Vec<u32>, bands: &mut Vec<(Vec<u32>, usize)>, above| {
        if !pending.is_empty() {
            bands.push((std::mem::take(pending), above));
        }
    };
    // Walk from the top down and stop at the first painted layer that cannot be
    // represented natively. A run of plain pixel layers (RGB pages, the layered
    // export) does not stop it: it becomes a transparent picture drawn among
    // the vectors at its place in the stack, so a stamp or a photo between
    // two vector layers no longer turns every vector under it into pixels. A
    // run with no vector under it stays in the raster base.
    for (i, layer) in layers.iter().enumerate().rev() {
        if !canvas.layer_stack.is_effectively_visible(i) || layer.is_group() {
            continue;
        }
        // On a CMYK page the run is composited in ink (`pdf_ink_overlays`),
        // which takes no folder.
        if allow_overlay
            && (cmyk_conv.is_none() || layer.parent_id.is_none())
            && matches!(layer.layer_type, LayerType::Raster)
            && layer.mask.is_none()
            && layer.clip_parent_id.is_none()
            && layer.blend_mode == BlendMode::Normal
            && ancestors_are_plain(i)
        {
            pending.push(layer.id);
            continue;
        }
        // PowerClip content is cut by its frame: written as a clip path when
        // the frame is a vector shape (its managed mask is that cut).
        let clip_path = layer
            .clip_parent_id
            .and_then(|id| layers.iter().find(|l| l.id == id))
            .and_then(crate::shaping::layer_canvas_path)
            .map(|(path, _)| path);
        let cut_by_frame = layer.clip_parent_id.is_some() && clip_path.is_some();
        if (layer.mask.is_some() && !cut_by_frame)
            || (layer.clip_parent_id.is_some() && !cut_by_frame)
            || (layer.opacity - 1.0).abs() > 1e-3
            || layer.blend_mode != BlendMode::Normal
            || !ancestors_are_plain(i)
        {
            break;
        }
        // Editable text is promoted through transient glyph outlines. The layer
        // remains Text in the document; only the PDF representation is curves.
        if let LayerType::Text(text) = &layer.layer_type {
            let mut text_objects = iai_text::text::text_vector_objects(text, layer.offset);
            // The tiles are the authoritative appearance of an editable Text
            // layer.  After move/transform/edit round-trips, their ink bounds
            // can differ from the origin reconstructed from TextData (notably
            // for older .iai files).  Screen compositing uses those tiles, so
            // register the transient PDF outlines to the same visible ink
            // centre. The editor's alignment commands use the alpha bounds'
            // centre; registering only the top-left makes a large one-line
            // heading drift when the Bézier bounds and antialiased pixel bounds
            // differ slightly. Tight curve bounds also avoid control handles
            // biasing the correction.
            if let (Some((tile_x0, tile_y0, tile_x1, tile_y1)), Some(vector_bounds)) = (
                layer.tiles.content_bounds(),
                text_objects
                    .iter()
                    .filter_map(|object| object.layer_bounds(0.05))
                    .reduce(|a, b| a.union(b)),
            ) {
                let tile_cx = layer.offset.0 as f32 + (tile_x0 + tile_x1) as f32 * 0.5;
                let tile_cy = layer.offset.1 as f32 + (tile_y0 + tile_y1) as f32 * 0.5;
                let vector_cx = vector_bounds.x + vector_bounds.w * 0.5;
                let vector_cy = vector_bounds.y + vector_bounds.h * 0.5;
                let dx = tile_cx - vector_cx;
                let dy = tile_cy - vector_cy;
                if dx.abs() > 0.01 || dy.abs() > 0.01 {
                    let correction = iai_geom::vector::affine::AffineTransform::translate(dx, dy);
                    for object in &mut text_objects {
                        object.transform = correction.then(&object.transform);
                    }
                }
            }
            // Solid letters, or letters filled with a gradient (gold
            // lettering) on an RGB page.
            if text_objects.is_empty()
                || text_objects.iter().any(|object| {
                    (object.style.opacity - 1.0).abs() > 1e-3
                        || !match object.style.fill {
                            Paint::Solid(color) => color.alpha() >= 1.0 - 1e-3,
                            // Opaque stops: on a CMYK page too, baked
                            // into the page's ink below.
                            Paint::Gradient(g) => g
                                .active_stops()
                                .iter()
                                .all(|s| s.color.alpha() >= 1.0 - 1e-3),
                            Paint::None => false,
                        }
                })
            {
                break;
            }
            close_band(&mut pending, &mut bands, objects.len());
            for object in text_objects {
                let fill_gradient = match object.style.fill {
                    Paint::Gradient(g) => {
                        let mut g = iai_doc::vector::style::Gradient {
                            transform: object.transform.then(&g.transform),
                            ..g
                        };
                        // On a CMYK page each stop in the page's process
                        // ink, as a path's gradient is.
                        if let Some(conv) = &cmyk_conv {
                            for stop in g.stops.iter_mut() {
                                let a = stop.color.alpha();
                                let [c, m, y, k] = stop.color.to_cmyk8(conv);
                                stop.color = iai_doc::vector::color::ColorValue::Cmyk {
                                    c: c as f32 / 255.0,
                                    m: m as f32 / 255.0,
                                    y: y as f32 / 255.0,
                                    k: k as f32 / 255.0,
                                    a,
                                };
                            }
                        }
                        Some(g)
                    }
                    _ => None,
                };
                let fill = paint_color(object.style.fill);
                if fill.is_none() && fill_gradient.is_none() {
                    break;
                }
                objects.push(PdfVectorObject {
                    clips: clip_path.iter().cloned().collect(),
                    path: object.path_in_layer_space(),
                    fill,
                    fill_gradient,
                    stroke: None,
                    stroke_width_px: 0.0,
                    stroke_cap: object.style.stroke_style.cap,
                    stroke_join: object.style.stroke_style.join,
                    stroke_miter_limit: object.style.stroke_style.miter_limit,
                    stroke_dash: Vec::new(),
                    stroke_dash_offset: 0.0,
                    even_odd: false,
                    fill_overprint: false,
                    stroke_overprint: false,
                    fill_alpha: 1.0,
                    stroke_alpha: 1.0,
                });
            }
            promoted_layer_ids.push(layer.id);
            continue;
        }
        let shape_object;
        let obj = match &layer.layer_type {
            LayerType::Vector(iai_doc::vector::object::VectorGeometry::Path(object)) => object,
            LayerType::Vector(iai_doc::vector::object::VectorGeometry::Primitive(shape)) => {
                shape_object = shape_as_vector(shape, layer.offset);
                &shape_object
            }
            // A pixel layer here is not a plain one (or this is a CMYK page or
            // an export without pictures): it ends the vectors.
            _ => break,
        };
        // Overprint only has separation meaning on a DeviceCMYK page: the writer
        // emits an overprint ExtGState so the ink leaves the planes underneath
        // (e.g. black text over colour doesn't knock a hole in it). On an RGB
        // page there are no separations to overprint, so keep such an object in
        // the raster base rather than emit a path with knockout semantics.
        if cmyk_conv.is_none() && (obj.style.fill_overprint || obj.style.stroke_overprint) {
            break;
        }
        // Gradient outlines still need a PDF pattern-stroke implementation.
        // Never promote only the supported half of an object because that would
        // drop artwork. Fill gradients and dash arrays are emitted natively.
        if matches!(obj.style.stroke, Paint::Gradient(_)) {
            break;
        }
        // Translucent SOLID fills/strokes and a partial object opacity are fine —
        // the writer emits a `/ca` `/CA` transparency ExtGState so the object
        // stays native. A translucent GRADIENT fill would need alpha inside the
        // shading function itself, which isn't emitted yet, so keep those in the
        // raster base.
        let translucent_gradient_fill = matches!(obj.style.fill, Paint::Gradient(g)
            if g.active_stops().iter().any(|s| s.color.alpha() < 1.0 - 1e-3));
        // A see-through gradient (a fade) goes as thin bands, each a solid
        // colour at its own constant alpha cut by a clip path: the PDF stays
        // vectors (a soft mask is not written yet).
        if translucent_gradient_fill {
            let Paint::Gradient(gradient) = obj.style.fill else {
                break;
            };
            if obj.brush.is_some() {
                break;
            }
            close_band(&mut pending, &mut bands, objects.len());
            let path = obj.path_in_layer_space();
            let opacity = obj.style.opacity.clamp(0.0, 1.0);
            let half = obj.style.effective_stroke_width() * 0.5;
            // Pushed top down: the outline first, so it ends above the fill.
            if obj.style.stroke.is_visible() && half > 0.0 {
                let Some(stroke) = paint_color(obj.style.stroke) else {
                    break;
                };
                objects.push(PdfVectorObject {
                    clips: clip_path.iter().cloned().collect(),
                    path: path.clone(),
                    fill: None,
                    fill_gradient: None,
                    stroke: Some(stroke),
                    stroke_width_px: obj.style.effective_stroke_width(),
                    stroke_cap: obj.style.stroke_style.cap,
                    stroke_join: obj.style.stroke_style.join,
                    stroke_miter_limit: obj.style.stroke_style.miter_limit,
                    stroke_dash: obj.style.stroke_style.dash.as_slice().to_vec(),
                    stroke_dash_offset: obj.style.stroke_style.dash.offset,
                    even_odd: obj.path.fill_rule == FillRule::EvenOdd,
                    fill_overprint: false,
                    stroke_overprint: obj.style.stroke_overprint,
                    fill_alpha: 1.0,
                    stroke_alpha: opacity
                        * match obj.style.stroke {
                            Paint::Solid(c) => c.alpha(),
                            _ => 1.0,
                        },
                });
            }
            let unit = obj.transform.then(&gradient.transform);
            for band in fade_bands(&gradient, unit) {
                if band.alpha * opacity < 1.0 / 512.0 {
                    continue;
                }
                let Some(fill) = paint_color(Paint::Solid(band.color)) else {
                    continue;
                };
                objects.push(PdfVectorObject {
                    clips: clip_path.iter().cloned().chain([band.clip]).collect(),
                    path: path.clone(),
                    fill: Some(fill),
                    fill_gradient: None,
                    stroke: None,
                    stroke_width_px: 0.0,
                    stroke_cap: obj.style.stroke_style.cap,
                    stroke_join: obj.style.stroke_style.join,
                    stroke_miter_limit: obj.style.stroke_style.miter_limit,
                    stroke_dash: Vec::new(),
                    stroke_dash_offset: 0.0,
                    even_odd: obj.path.fill_rule == FillRule::EvenOdd,
                    fill_overprint: obj.style.fill_overprint,
                    stroke_overprint: false,
                    fill_alpha: band.alpha * opacity,
                    stroke_alpha: 1.0,
                });
            }
            promoted_layer_ids.push(layer.id);
            continue;
        }
        // Effective constant alphas (object opacity × paint alpha) for the ExtGState.
        let obj_opacity = obj.style.opacity.clamp(0.0, 1.0);
        let fill_alpha = obj_opacity
            * match obj.style.fill {
                Paint::Solid(c) => c.alpha(),
                _ => 1.0,
            };
        let stroke_alpha = obj_opacity
            * match obj.style.stroke {
                Paint::Solid(c) => c.alpha(),
                _ => 1.0,
            };
        let fill = match obj.style.fill {
            Paint::Solid(_) => paint_color(obj.style.fill),
            Paint::None | Paint::Gradient(_) => None,
        };
        let fill_gradient = match obj.style.fill {
            Paint::Gradient(mut gradient) => {
                gradient.transform = obj.transform.then(&gradient.transform);
                // On a CMYK page, bake each stop into the page's process ink now
                // (while the converter is in hand) so the shading writes a
                // DeviceCMYK function that separates identically to the ink base.
                if let Some(conv) = &cmyk_conv {
                    for stop in gradient.stops.iter_mut() {
                        let a = stop.color.alpha();
                        let [c, m, y, k] = stop.color.to_cmyk8(conv);
                        stop.color = iai_doc::vector::color::ColorValue::Cmyk {
                            c: c as f32 / 255.0,
                            m: m as f32 / 255.0,
                            y: y as f32 / 255.0,
                            k: k as f32 / 255.0,
                            a,
                        };
                    }
                }
                Some(gradient)
            }
            Paint::None | Paint::Solid(_) => None,
        };
        let half = obj.style.effective_stroke_width() * 0.5;
        let stroke = (obj.style.stroke.is_visible() && half > 0.0)
            .then(|| paint_color(obj.style.stroke))
            .flatten();
        if fill.is_none() && fill_gradient.is_none() && stroke.is_none() {
            continue;
        }
        // A Vector Brush stroke is a variable-width ribbon over an OPEN centerline
        // — filling that centerline as a polygon would be wrong. Emit its expanded
        // closed outline instead (the same geometry Expand Stroke bakes), so the
        // PDF ribbon matches the on-screen raster. If it can't be expanded, fall
        // back to the raster base like any other unsupported object.
        let emitted_path = match &obj.brush {
            Some(brush) => match iai_doc::vector::brush::expand_stroke(&obj.path, brush) {
                Some(mut outline) => {
                    outline.transform(&obj.transform);
                    outline
                }
                None => break,
            },
            None => obj.path_in_layer_space(),
        };
        let arrow_path = if obj.brush.is_none() && stroke.is_some() {
            arrowheads_as_pdf_path(
                &emitted_path,
                obj.style.effective_stroke_width() * 0.5,
                obj.style.stroke_style.start_arrow,
                obj.style.stroke_style.end_arrow,
            )
        } else {
            None
        };
        close_band(&mut pending, &mut bands, objects.len());
        objects.push(PdfVectorObject {
            clips: clip_path.iter().cloned().collect(),
            path: emitted_path,
            fill,
            fill_gradient,
            stroke,
            stroke_width_px: obj.style.effective_stroke_width(),
            stroke_cap: obj.style.stroke_style.cap,
            stroke_join: obj.style.stroke_style.join,
            stroke_miter_limit: obj.style.stroke_style.miter_limit,
            stroke_dash: obj.style.stroke_style.dash.as_slice().to_vec(),
            stroke_dash_offset: obj.style.stroke_style.dash.offset,
            even_odd: obj.path.fill_rule == FillRule::EvenOdd,
            fill_overprint: obj.style.fill_overprint,
            stroke_overprint: obj.style.stroke_overprint,
            fill_alpha,
            stroke_alpha,
        });
        if let (Some(path), Some(fill)) = (arrow_path, stroke) {
            objects.push(PdfVectorObject {
                clips: clip_path.iter().cloned().collect(),
                path,
                fill: Some(fill),
                fill_gradient: None,
                stroke: None,
                stroke_width_px: 0.0,
                stroke_cap: obj.style.stroke_style.cap,
                stroke_join: obj.style.stroke_style.join,
                stroke_miter_limit: obj.style.stroke_style.miter_limit,
                stroke_dash: Vec::new(),
                stroke_dash_offset: 0.0,
                even_odd: false,
                // The arrowhead is drawn with the outline's ink, so it follows
                // the outline's overprint setting.
                fill_overprint: obj.style.stroke_overprint,
                stroke_overprint: false,
                // ...and the outline's alpha.
                fill_alpha: stroke_alpha,
                stroke_alpha: 1.0,
            });
        }
        promoted_layer_ids.push(layer.id);
    }
    // The run still being gathered has no vector under it and stays in the
    // base, at the page's pixels; but pictures placed finer than the page
    // (a generated illustration under the whole drawing) at its top go as a
    // run of their own, drawn on the base before every object, each at its
    // own pixels (plan M4.3).
    if allow_overlay && cmyk_conv.is_none() {
        let placed = |id: &u32| {
            layers
                .iter()
                .find(|l| l.id == *id)
                .is_some_and(|l| l.placed.as_deref().is_some_and(|p| p.still_in(l)))
        };
        let lead = pending.iter().take_while(|id| placed(id)).count();
        if lead > 0 {
            let top: Vec<u32> = pending.drain(..lead).collect();
            bands.push((top, objects.len()));
        }
    }
    objects.reverse();
    promoted_layer_ids.reverse();
    // Bottom up: each run is drawn after the objects below it.
    let total = objects.len();
    let bands: Vec<PdfPictureBand> = bands
        .into_iter()
        .rev()
        .map(|(mut layer_ids, above)| {
            layer_ids.reverse();
            PdfPictureBand {
                layer_ids,
                after_objects: total.saturating_sub(above),
            }
        })
        .collect();
    let above_layer_ids = bands
        .iter()
        .flat_map(|band| band.layer_ids.iter().copied())
        .collect();
    PdfVectorSelection {
        objects,
        promoted_layer_ids,
        above_layer_ids,
        bands,
    }
}

/// True when every group ancestor of `layers[index]` is plain (visible, no mask,
/// full opacity, Normal blend), so the layer can be lifted out as native vectors
/// without losing a group effect. Standalone twin of the closure inside
/// [`collect_pdf_vectors_impl`], for the per-layer SVG extractor below.
fn ancestors_are_plain_at(layers: &[iai_doc::layer::Layer], index: usize) -> bool {
    use iai_doc::layer::BlendMode;
    let mut parent_id = layers[index].parent_id;
    while let Some(id) = parent_id {
        let Some(parent) = layers.iter().find(|layer| layer.id == id) else {
            return false;
        };
        if !parent.visible
            || parent.mask.is_some()
            || (parent.opacity - 1.0).abs() > 1e-3
            || parent.blend_mode != BlendMode::Normal
        {
            return false;
        }
        parent_id = parent.parent_id;
    }
    true
}

/// The native vector objects for a SINGLE layer if it is fully representable as
/// sRGB paths (a Path / Shape / editable Text layer with plain ancestors, no
/// mask, full opacity, Normal blend, opaque solid-or-gradient fills and supported
/// strokes), or `None` if the layer must be rasterized.
///
/// Unlike [`collect_pdf_vectors`] — which promotes only the top contiguous vector
/// run and bakes everything below into one raster base — this classifies one
/// layer at a time, so the SVG writer can keep EVERY vector layer crisp at its
/// own z-position, interleaved with the raster runs above and below it. sRGB
/// only: CMYK / spot paints resolve to their sRGB preview (SVG has no CMYK/spot
/// colour space), which is exactly how the SVG writer shows them anyway.
pub fn layer_vector_objects_srgb(
    canvas: &crate::canvas::Canvas,
    index: usize,
) -> Option<Vec<PdfVectorObject>> {
    // PowerClip content is cut by its frame (see `clipped_layer_vectors`).
    if canvas
        .layer_stack
        .layers
        .get(index)?
        .clip_parent_id
        .is_some()
    {
        return None;
    }
    vector_objects_srgb(canvas, index)
}

/// A PowerClip content layer's vectors, uncut, and its frame's outline in
/// canvas space: for writers that cut with a clip path (SVG). `None` when
/// the layer is not clipped or either is not plain vectors.
pub fn clipped_layer_vectors(
    canvas: &crate::canvas::Canvas,
    index: usize,
) -> Option<(Vec<PdfVectorObject>, iai_doc::vector::path::PathData)> {
    let layers = &canvas.layer_stack.layers;
    let frame_id = layers.get(index)?.clip_parent_id?;
    let frame = layers.iter().find(|l| l.id == frame_id)?;
    let (path, _) = crate::shaping::layer_canvas_path(frame)?;
    Some((vector_objects_srgb(canvas, index)?, path))
}

fn vector_objects_srgb(
    canvas: &crate::canvas::Canvas,
    index: usize,
) -> Option<Vec<PdfVectorObject>> {
    use iai_doc::layer::{BlendMode, LayerType};
    use iai_doc::vector::path::FillRule;
    use iai_doc::vector::style::Paint;

    let layers = &canvas.layer_stack.layers;
    let layer = layers.get(index)?;
    if layer.is_group() || !canvas.layer_stack.is_effectively_visible(index) {
        return None;
    }
    // A PowerClip content layer's mask is its managed clip, written as a
    // clip path instead.
    if (layer.mask.is_some() && layer.clip_parent_id.is_none())
        || (layer.opacity - 1.0).abs() > 1e-3
        || layer.blend_mode != BlendMode::Normal
        || !ancestors_are_plain_at(layers, index)
    {
        return None;
    }
    let rgb = |c: iai_doc::vector::color::ColorValue| -> PdfPaintColor {
        let [r, g, b, _] = c.to_rgba8();
        PdfPaintColor::Rgb([r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0])
    };

    // Editable text → transient glyph outlines (opaque solid fills only).
    if let LayerType::Text(text) = &layer.layer_type {
        let text_objects = iai_text::text::text_vector_objects(text, layer.offset);
        if text_objects.is_empty() {
            return None;
        }
        let mut out = Vec::new();
        for object in text_objects {
            // Solid letters, or a gradient across them (gold lettering).
            let (fill, fill_gradient, alpha) = match object.style.fill {
                Paint::Solid(c) => (
                    Some(rgb(c)),
                    None,
                    object.style.opacity.clamp(0.0, 1.0) * c.alpha(),
                ),
                Paint::Gradient(g) => (
                    None,
                    Some(iai_doc::vector::style::Gradient {
                        transform: object.transform.then(&g.transform),
                        ..g
                    }),
                    object.style.opacity.clamp(0.0, 1.0),
                ),
                Paint::None => return None,
            };
            out.push(PdfVectorObject {
                clips: Vec::new(),
                path: object.path_in_layer_space(),
                fill,
                fill_gradient,
                stroke: None,
                stroke_width_px: 0.0,
                stroke_cap: object.style.stroke_style.cap,
                stroke_join: object.style.stroke_style.join,
                stroke_miter_limit: object.style.stroke_style.miter_limit,
                stroke_dash: Vec::new(),
                stroke_dash_offset: 0.0,
                even_odd: false,
                fill_overprint: false,
                stroke_overprint: false,
                fill_alpha: alpha,
                stroke_alpha: 1.0,
            });
        }
        return Some(out);
    }

    // Path / Shape.
    let shape_object;
    let obj = match &layer.layer_type {
        LayerType::Vector(iai_doc::vector::object::VectorGeometry::Path(object)) => object,
        LayerType::Vector(iai_doc::vector::object::VectorGeometry::Primitive(shape)) => {
            shape_object = shape_as_vector(shape, layer.offset);
            &shape_object
        }
        _ => return None,
    };
    if matches!(obj.style.stroke, Paint::Gradient(_)) {
        return None;
    }
    // See-through objects stay vectors: their alpha goes out as the
    // writer's fill / stroke opacity (a gradient's own stop alphas ride in
    // its stops).
    let opacity = obj.style.opacity.clamp(0.0, 1.0);
    let fill_alpha = opacity
        * match obj.style.fill {
            Paint::Solid(c) => c.alpha(),
            _ => 1.0,
        };
    let stroke_alpha = opacity
        * match obj.style.stroke {
            Paint::Solid(c) => c.alpha(),
            _ => 1.0,
        };
    let fill = match obj.style.fill {
        Paint::Solid(c) => Some(rgb(c)),
        Paint::None | Paint::Gradient(_) => None,
    };
    let fill_gradient = match obj.style.fill {
        Paint::Gradient(mut gradient) => {
            gradient.transform = obj.transform.then(&gradient.transform);
            Some(gradient)
        }
        _ => None,
    };
    let half = obj.style.effective_stroke_width() * 0.5;
    let stroke = (obj.style.stroke.is_visible() && half > 0.0)
        .then(|| match obj.style.stroke {
            Paint::Solid(c) => Some(rgb(c)),
            _ => None,
        })
        .flatten();
    if fill.is_none() && fill_gradient.is_none() && stroke.is_none() {
        return None;
    }
    let emitted_path = match &obj.brush {
        Some(brush) => {
            let mut outline = iai_doc::vector::brush::expand_stroke(&obj.path, brush)?;
            outline.transform(&obj.transform);
            outline
        }
        None => obj.path_in_layer_space(),
    };
    let arrow_path = if obj.brush.is_none() && stroke.is_some() {
        arrowheads_as_pdf_path(
            &emitted_path,
            obj.style.effective_stroke_width() * 0.5,
            obj.style.stroke_style.start_arrow,
            obj.style.stroke_style.end_arrow,
        )
    } else {
        None
    };
    let mut out = vec![PdfVectorObject {
        clips: Vec::new(),
        path: emitted_path,
        fill,
        fill_gradient,
        stroke,
        stroke_width_px: obj.style.effective_stroke_width(),
        stroke_cap: obj.style.stroke_style.cap,
        stroke_join: obj.style.stroke_style.join,
        stroke_miter_limit: obj.style.stroke_style.miter_limit,
        stroke_dash: obj.style.stroke_style.dash.as_slice().to_vec(),
        stroke_dash_offset: obj.style.stroke_style.dash.offset,
        even_odd: obj.path.fill_rule == FillRule::EvenOdd,
        fill_overprint: false,
        stroke_overprint: false,
        fill_alpha,
        stroke_alpha,
    }];
    if let (Some(path), Some(fill)) = (arrow_path, stroke) {
        out.push(PdfVectorObject {
            clips: Vec::new(),
            path,
            fill: Some(fill),
            fill_gradient: None,
            stroke: None,
            stroke_width_px: 0.0,
            stroke_cap: obj.style.stroke_style.cap,
            stroke_join: obj.style.stroke_style.join,
            stroke_miter_limit: obj.style.stroke_style.miter_limit,
            stroke_dash: Vec::new(),
            stroke_dash_offset: 0.0,
            even_odd: false,
            fill_overprint: false,
            stroke_overprint: false,
            fill_alpha: stroke_alpha,
            stroke_alpha: 1.0,
        });
    }
    Some(out)
}

/// The pictures drawn among a page's native vectors: each run of pixel layers
/// in `selection.bands`, flattened alone over transparency (the vectors and
/// the base below show through where it has no pixels) and cut to where it
/// has pixels. Empty when no picture lies between or above the vectors — the
/// common vectors-on-top case.
pub fn pdf_overlays(
    canvas: &crate::canvas::Canvas,
    selection: &PdfVectorSelection,
) -> Vec<PdfOverlay> {
    let (w, h) = (canvas.width, canvas.height);
    selection
        .bands
        .iter()
        .flat_map(|band| -> Vec<PdfOverlay> {
            // Pictures placed finer than the page (a generated
            // illustration): each at its own pixels, when every layer of the
            // run still shows its own.
            let placed: Vec<(&iai_doc::layer::Layer, &iai_doc::placed_image::PlacedImage)> = band
                .layer_ids
                .iter()
                .filter_map(|id| canvas.layer_stack.layers.iter().find(|l| l.id == *id))
                .filter_map(|l| {
                    l.placed
                        .as_deref()
                        .filter(|p| p.still_in(l))
                        .map(|p| (l, p))
                })
                .collect();
            if !placed.is_empty() && placed.len() == band.layer_ids.len() {
                // Each one whole on the page; one cut by the page's edge
                // (or off it) sends the run the flattened way below, as its
                // pixels show — not left out of the PDF, nor moved by a
                // left or top edge clamped to 0 (10/11 audit).
                let whole: Option<Vec<PdfOverlay>> = placed
                    .into_iter()
                    .map(|(l, p)| {
                        let r = p.on_page(l);
                        let (left, top) = (r[0].round(), r[1].round());
                        if left < 0.0 || top < 0.0 {
                            return None;
                        }
                        let (x, y) = (left as u32, top as u32);
                        let rw = (r[2].round() as u32).min(w.saturating_sub(x));
                        let rh = (r[3].round() as u32).min(h.saturating_sub(y));
                        if rw == 0 || rh == 0 || rw + 1 < r[2] as u32 || rh + 1 < r[3] as u32 {
                            return None;
                        }
                        Some(PdfOverlay {
                            rgba: p.rgba.clone(),
                            px_w: p.width,
                            px_h: p.height,
                            rect: [x, y, rw, rh],
                            after_objects: band.after_objects,
                            cmyk_alpha: None,
                        })
                    })
                    .collect();
                if let Some(whole) = whole {
                    return whole;
                }
            }
            let keep: std::collections::HashSet<u32> = band.layer_ids.iter().copied().collect();
            let mut stack = canvas.layer_stack.clone();
            for layer in &mut stack.layers {
                // A group stays: hiding it would hide the band's layers in it.
                if !layer.is_group() && !keep.contains(&layer.id) {
                    layer.visible = false;
                }
            }
            let rgba = stack.flatten(w, h);
            let Some(rect) = alpha_bounds(&rgba, w, h) else {
                return Vec::new();
            };
            vec![PdfOverlay {
                rgba: crop_rgba(&rgba, w, rect),
                px_w: rect[2],
                px_h: rect[3],
                rect,
                after_objects: band.after_objects,
                cmyk_alpha: None,
            }]
        })
        .collect()
}

/// [`pdf_overlays`] for a CMYK page: each run of pixel layers composited in
/// ink alone (the same per-plate model as the page's ink base), its coverage
/// for the mask, cut to where it covers. `None` when a run is not ink-exact:
/// the caller then keeps the page's single-image order.
pub fn pdf_ink_overlays(
    canvas: &crate::canvas::Canvas,
    selection: &PdfVectorSelection,
) -> Option<Vec<PdfOverlay>> {
    let w = canvas.width;
    let mut out = Vec::with_capacity(selection.bands.len());
    for band in &selection.bands {
        let only: std::collections::HashSet<u32> = band.layer_ids.iter().copied().collect();
        let (ink, cover) = canvas.flatten_ink_of(&only)?;
        // The coverage as the alpha of a picture, to find where it is.
        let mut alpha_px = vec![0u8; cover.len() * 4];
        for (px, &a) in alpha_px.chunks_exact_mut(4).zip(&cover) {
            px[3] = a;
        }
        let Some(rect) = alpha_bounds(&alpha_px, w, canvas.height) else {
            continue;
        };
        let [x, y, rw, rh] = rect.map(|v| v as usize);
        let mut mask = Vec::with_capacity(rw * rh);
        for row in y..y + rh {
            let start = row * w as usize + x;
            mask.extend_from_slice(&cover[start..start + rw]);
        }
        out.push(PdfOverlay {
            rgba: crop_rgba(&ink, w, rect),
            px_w: rect[2],
            px_h: rect[3],
            rect,
            after_objects: band.after_objects,
            cmyk_alpha: Some(mask),
        });
    }
    Some(out)
}

/// `[left, top, width, height]` of the pixels of `rgba` (`w × h`) that are
/// not fully clear; `None` when every one is.
fn alpha_bounds(rgba: &[u8], w: u32, h: u32) -> Option<[u32; 4]> {
    let row_len = w as usize * 4;
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
    for (y, row) in rgba.chunks_exact(row_len).take(h as usize).enumerate() {
        let mut seen = row.chunks_exact(4).enumerate().filter(|(_, px)| px[3] != 0);
        let Some((first, _)) = seen.next() else {
            continue;
        };
        let last = seen.next_back().map_or(first, |(x, _)| x);
        x0 = x0.min(first as u32);
        x1 = x1.max(last as u32 + 1);
        y0 = y0.min(y as u32);
        y1 = y as u32 + 1;
    }
    (x0 < x1).then(|| [x0, y0, x1 - x0, y1 - y0])
}

/// The `rect` (`[left, top, width, height]`) of `rgba`, a `w`-wide image.
fn crop_rgba(rgba: &[u8], w: u32, rect: [u32; 4]) -> Vec<u8> {
    let [x, y, cw, ch] = rect.map(|v| v as usize);
    let stride = w as usize * 4;
    let mut out = Vec::with_capacity(cw * ch * 4);
    for row in y..y + ch {
        let start = row * stride + x * 4;
        out.extend_from_slice(&rgba[start..start + cw * 4]);
    }
    out
}

/// Flatten the PDF raster base without native vector paths. Operates on a clone
/// so export cannot perturb visibility, selection, undo, or document dirtiness.
/// Both the promoted vectors AND the pixel layers held aside for the overlay are
/// hidden, so the base is exactly the content BELOW the vector run.
pub fn pdf_raster_base(canvas: &crate::canvas::Canvas, selection: &PdfVectorSelection) -> Vec<u8> {
    if selection.promoted_layer_ids.is_empty() && selection.above_layer_ids.is_empty() {
        return canvas.layer_stack.flatten(canvas.width, canvas.height);
    }
    let hidden: std::collections::HashSet<u32> = selection
        .promoted_layer_ids
        .iter()
        .chain(&selection.above_layer_ids)
        .copied()
        .collect();
    let mut stack = canvas.layer_stack.clone();
    for layer in &mut stack.layers {
        if hidden.contains(&layer.id) {
            layer.visible = false;
        }
    }
    stack.flatten(canvas.width, canvas.height)
}

/// The DeviceCMYK ink raster base for a CMYK page: the flattened ink planes with
/// the promoted vector layers hidden (they are redrawn as native CMYK paths on
/// top), mirroring [`pdf_raster_base`] for RGB. Returns `None` when the stack is
/// not ink-exact (group / blend / mask / adjustment / ink-less pixel) — the
/// caller then rasterises the whole page without native vectors.
pub fn pdf_ink_base(
    canvas: &crate::canvas::Canvas,
    selection: &PdfVectorSelection,
) -> Option<Vec<u8>> {
    // The pictures among the vectors are drawn there, not in the base.
    let hidden: std::collections::HashSet<u32> = selection
        .promoted_layer_ids
        .iter()
        .chain(&selection.above_layer_ids)
        .copied()
        .collect();
    canvas.flatten_ink_excluding(&hidden)
}

/// Append the PDF content-stream operators that draw `objects` (in canvas pixel
/// space) over a page whose image occupies `dw×dh` points at `(tx,ty)` for a
/// `w×h` pixel source. All inline (colours as `rg`/`RG`), so no extra PDF
/// resources or object-number changes are needed.
fn append_pdf_path(
    out: &mut String,
    path: &iai_doc::vector::path::PathData,
    mx: impl Fn(f32) -> f32,
    my: impl Fn(f32) -> f32,
) {
    for contour in &path.contours {
        if contour.nodes.is_empty() {
            continue;
        }
        let node_count = contour.nodes.len();
        let first = contour.nodes[0].anchor;
        out.push_str(&format!("{:.3} {:.3} m\n", mx(first.x), my(first.y)));
        for segment in 0..contour.segment_count() {
            let Some((_p0, p1, p2, p3)) = contour.segment(segment) else {
                continue;
            };
            let straight = contour.nodes[segment].out_handle.is_none()
                && contour.nodes[(segment + 1) % node_count]
                    .in_handle
                    .is_none();
            if straight {
                out.push_str(&format!("{:.3} {:.3} l\n", mx(p3.x), my(p3.y)));
            } else {
                out.push_str(&format!(
                    "{:.3} {:.3} {:.3} {:.3} {:.3} {:.3} c\n",
                    mx(p1.x),
                    my(p1.y),
                    mx(p2.x),
                    my(p2.y),
                    mx(p3.x),
                    my(p3.y)
                ));
            }
        }
        if contour.closed {
            out.push_str("h\n");
        }
    }
}

/// The PDF stitching function for `gradient`'s stops. `cmyk` selects the output
/// colour space: `true` writes 4-component DeviceCMYK samples (the stops were
/// baked to process ink at promotion time), `false` writes 3-component DeviceRGB.
fn gradient_function_pdf(gradient: &iai_doc::vector::style::Gradient, cmyk: bool) -> String {
    use iai_doc::vector::color::ColorValue;
    let color = |value: ColorValue| -> Vec<f32> {
        if cmyk {
            // Stops on a CMYK page are baked to `ColorValue::Cmyk` at promotion;
            // read the ink directly (a stray non-CMYK stop degrades to its naive
            // process approximation rather than mixing colour spaces).
            match value {
                ColorValue::Cmyk { c, m, y, k, .. } => vec![c, m, y, k],
                other => {
                    let [r, g, b, _] = other.to_rgba8();
                    let cmyk = iai_color::cms::naive_rgb_to_cmyk([r, g, b]);
                    vec![
                        cmyk[0] as f32 / 255.0,
                        cmyk[1] as f32 / 255.0,
                        cmyk[2] as f32 / 255.0,
                        cmyk[3] as f32 / 255.0,
                    ]
                }
            }
        } else {
            let [r, g, b, _] = value.to_rgba8();
            vec![r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0]
        }
    };
    let mut stops: Vec<(f32, Vec<f32>)> = Vec::new();
    for stop in gradient.active_stops() {
        let offset = stop.offset.clamp(0.0, 1.0);
        if stops
            .last()
            .is_some_and(|(previous, _)| (offset - *previous).abs() < 1e-6)
        {
            if let Some(last) = stops.last_mut() {
                last.1 = color(stop.color);
            }
        } else {
            stops.push((offset, color(stop.color)));
        }
    }
    let comps = if cmyk { 4 } else { 3 };
    if stops.is_empty() {
        stops.push((0.0, vec![0.0; comps]));
    }
    if stops[0].0 > 0.0 {
        stops.insert(0, (0.0, stops[0].1.clone()));
    }
    if stops.last().is_some_and(|(offset, _)| *offset < 1.0) {
        let last = stops.last().expect("checked").1.clone();
        stops.push((1.0, last));
    }
    if stops.len() == 1 {
        stops.push((1.0, stops[0].1.clone()));
    }
    let arr = |v: &[f32]| {
        v.iter()
            .map(|c| format!("{c:.5}"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let type2 = |a: &[f32], b: &[f32]| {
        format!(
            "<< /FunctionType 2 /Domain [0 1] /C0 [{}] /C1 [{}] /N 1 >>",
            arr(a),
            arr(b)
        )
    };
    if stops.len() == 2 {
        return type2(&stops[0].1, &stops[1].1);
    }
    let functions = stops
        .windows(2)
        .map(|pair| type2(&pair[0].1, &pair[1].1))
        .collect::<Vec<_>>()
        .join(" ");
    let bounds = stops[1..stops.len() - 1]
        .iter()
        .map(|(offset, _)| format!("{offset:.6}"))
        .collect::<Vec<_>>()
        .join(" ");
    let encode = (0..stops.len() - 1)
        .map(|_| "0 1")
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "<< /FunctionType 3 /Domain [0 1] /Functions [{functions}] /Bounds [{bounds}] /Encode [{encode}] >>"
    )
}

/// The `/Shading` resource dictionary for a page's gradient-filled objects.
/// `cmyk` selects DeviceCMYK (a CMYK page, stops already baked to process ink)
/// versus DeviceRGB, so the shading separates identically to the page's ink base.
pub(crate) fn pdf_shading_resources(objects: &[PdfVectorObject], cmyk: bool) -> String {
    use iai_doc::vector::style::GradientKind;
    let cs = if cmyk { "/DeviceCMYK" } else { "/DeviceRGB" };
    let mut entries = String::new();
    for (index, object) in objects.iter().enumerate() {
        let Some(gradient) = object.fill_gradient else {
            continue;
        };
        let (kind, coords) = match gradient.kind {
            GradientKind::Linear => (2, "0 0 1 0"),
            GradientKind::Radial => (3, "0 0 0 0 0 1"),
        };
        entries.push_str(&format!(
            "/IaiSh{index} << /ShadingType {kind} /ColorSpace {cs} /Coords [{coords}] /Function {} /Extend [true true] >> ",
            gradient_function_pdf(&gradient, cmyk)
        ));
    }
    if entries.is_empty() {
        String::new()
    } else {
        format!("/Shading << {entries}>>")
    }
}

/// The effective overprint of an object: fill overprint counts only when the
/// object actually paints a fill, stroke overprint only when it strokes.
fn object_overprint(o: &PdfVectorObject) -> (bool, bool) {
    let has_fill = o.fill.is_some() || o.fill_gradient.is_some();
    let has_stroke = o.stroke.is_some() && o.stroke_width_px > 0.0;
    (
        o.fill_overprint && has_fill,
        o.stroke_overprint && has_stroke,
    )
}

/// A graphics state an object needs: overprint (CMYK separations) and/or a
/// constant fill/stroke transparency (`/ca`, `/CA`). Alphas are held per-mille so
/// states dedupe exactly; `1000` = opaque. The all-default state (opaque, no
/// overprint) is represented by `object_gs` returning `None` (no gs needed).
#[derive(Clone, Copy, PartialEq, Eq)]
struct GsState {
    op_fill: bool,
    op_stroke: bool,
    ca: u16,
    ca_stroke: u16,
}

fn quantize_alpha(a: f32) -> u16 {
    (a.clamp(0.0, 1.0) * 1000.0).round() as u16
}

/// The graphics state an object references, or `None` when it is fully opaque and
/// overprints nothing (so it paints with the page default and needs no `gs`).
fn object_gs(o: &PdfVectorObject) -> Option<GsState> {
    let (op_fill, op_stroke) = object_overprint(o);
    let has_fill = o.fill.is_some() || o.fill_gradient.is_some();
    let has_stroke = o.stroke.is_some() && o.stroke_width_px > 0.0;
    let ca = if has_fill {
        quantize_alpha(o.fill_alpha)
    } else {
        1000
    };
    let ca_stroke = if has_stroke {
        quantize_alpha(o.stroke_alpha)
    } else {
        1000
    };
    let state = GsState {
        op_fill,
        op_stroke,
        ca,
        ca_stroke,
    };
    (op_fill || op_stroke || ca < 1000 || ca_stroke < 1000).then_some(state)
}

/// The distinct graphics states the objects reference, in first-use order (so the
/// resource dict and the content-stream `gs` names agree).
fn gs_states(objects: &[PdfVectorObject]) -> Vec<GsState> {
    let mut states: Vec<GsState> = Vec::new();
    for o in objects {
        if let Some(s) = object_gs(o)
            && !states.contains(&s)
        {
            states.push(s);
        }
    }
    states
}

/// The `/IaiGS{i}` name an object paints under, or `None` when it needs no gs.
fn object_gs_name(o: &PdfVectorObject, states: &[GsState]) -> Option<String> {
    let s = object_gs(o)?;
    states
        .iter()
        .position(|x| *x == s)
        .map(|i| format!("IaiGS{i}"))
}

/// The `/ExtGState` resource entry for the page, holding only the transparency /
/// overprint graphics states the `objects` actually reference. Empty when every
/// object is opaque and overprints nothing. `/op` governs non-stroking (fill) and
/// `/OP` stroking (`/OPM 1` = a zero colorant leaves that separation untouched);
/// `/ca` and `/CA` are constant fill and stroke alpha.
pub(crate) fn pdf_extgstate_resources(objects: &[PdfVectorObject]) -> String {
    let states = gs_states(objects);
    if states.is_empty() {
        return String::new();
    }
    let mut dict = String::from("/ExtGState << ");
    for (i, s) in states.iter().enumerate() {
        dict.push_str(&format!("/IaiGS{i} << /Type /ExtGState"));
        if s.op_fill || s.op_stroke {
            dict.push_str(&format!(" /OP {} /op {} /OPM 1", s.op_stroke, s.op_fill));
        }
        if s.ca < 1000 {
            dict.push_str(&format!(" /ca {:.3}", s.ca as f32 / 1000.0));
        }
        if s.ca_stroke < 1000 {
            dict.push_str(&format!(" /CA {:.3}", s.ca_stroke as f32 / 1000.0));
        }
        dict.push_str(" >> ");
    }
    dict.push_str(">>");
    dict
}

/// A unique spot plate referenced on a page: the colorant name and the process
/// CMYK it approximates at full strength (the `Separation` tint-transform target).
struct SpotPlate {
    name: iai_doc::vector::color::SpotName,
    alt: [f32; 4],
}

/// The spot plates referenced by `objects`, in first-use order (deduped by name).
fn spot_plates(objects: &[PdfVectorObject]) -> Vec<SpotPlate> {
    let mut plates: Vec<SpotPlate> = Vec::new();
    for o in objects {
        for paint in [o.fill, o.stroke].into_iter().flatten() {
            if let PdfPaintColor::Spot { name, alt, .. } = paint
                && !plates.iter().any(|p| p.name == name)
            {
                plates.push(SpotPlate { name, alt });
            }
        }
    }
    plates
}

/// Escape a colorant name into a PDF name token (`/Name`), `#`-encoding anything
/// that isn't a plain printable-ASCII non-delimiter (so spaces etc. are legal).
fn pdf_name_escape(name: &str) -> String {
    let mut out = String::from("/");
    for &b in name.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+') {
            out.push(b as char);
        } else {
            out.push_str(&format!("#{b:02X}"));
        }
    }
    if out.len() == 1 {
        out.push_str("Spot");
    }
    out
}

/// The `/ColorSpace` resource declaring one `Separation` colour space per spot
/// plate (`/IaiSp{i}`), each with a Type-2 tint transform to its CMYK alternate
/// so the ink previews correctly and knocks out onto its own plate.
/// The `/ColorSpace` dictionary entries for the spot `Separation` plates (no
/// surrounding `/ColorSpace << >>`), so a caller can append the process-CMYK
/// ICCBased entry (`/IaiCmyk`) into the same dictionary.
fn pdf_spot_colorspace_entries(objects: &[PdfVectorObject]) -> String {
    let plates = spot_plates(objects);
    let mut entries = String::new();
    for (i, plate) in plates.iter().enumerate() {
        let [c, m, y, k] = plate.alt;
        entries.push_str(&format!(
            "/IaiSp{i} [/Separation {} /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
             /C0 [0 0 0 0] /C1 [{c:.5} {m:.5} {y:.5} {k:.5}] /N 1 >>] ",
            pdf_name_escape(plate.name.as_str())
        ));
    }
    entries
}

#[cfg(test)]
pub(crate) fn pdf_colorspace_resources(objects: &[PdfVectorObject]) -> String {
    let entries = pdf_spot_colorspace_entries(objects);
    if entries.is_empty() {
        String::new()
    } else {
        format!("/ColorSpace << {entries}>>")
    }
}

/// Millimetres → PDF points.
const MM_TO_PT: f32 = 72.0 / 25.4;

/// The trim box `(x0, y0, x1, y1)` in points for an artwork placed at `(tx, ty)`
/// with size `dw × dh` (the bleed box) and the given bleed in millimetres. The
/// trim is the bleed box inset by the bleed, clamped so it never crosses centre.
pub fn marks_trim_box(tx: f32, ty: f32, dw: f32, dh: f32, bleed_mm: f32) -> (f32, f32, f32, f32) {
    let bleed = (bleed_mm * MM_TO_PT)
        .max(0.0)
        .min(dw * 0.5 - 0.5)
        .min(dh * 0.5 - 0.5)
        .max(0.0);
    (tx + bleed, ty + bleed, tx + dw - bleed, ty + dh - bleed)
}

/// Append a full circle centred at `(cx, cy)` with radius `r` as four cubic
/// Bézier arcs (path operators only — the caller strokes or fills it).
fn append_pdf_circle(out: &mut String, cx: f32, cy: f32, r: f32) {
    let k = 0.552_284_75 * r;
    out.push_str(&format!("{:.3} {:.3} m\n", cx + r, cy));
    out.push_str(&format!(
        "{:.3} {:.3} {:.3} {:.3} {:.3} {:.3} c\n",
        cx + r,
        cy + k,
        cx + k,
        cy + r,
        cx,
        cy + r
    ));
    out.push_str(&format!(
        "{:.3} {:.3} {:.3} {:.3} {:.3} {:.3} c\n",
        cx - k,
        cy + r,
        cx - r,
        cy + k,
        cx - r,
        cy
    ));
    out.push_str(&format!(
        "{:.3} {:.3} {:.3} {:.3} {:.3} {:.3} c\n",
        cx - r,
        cy - k,
        cx - k,
        cy - r,
        cx,
        cy - r
    ));
    out.push_str(&format!(
        "{:.3} {:.3} {:.3} {:.3} {:.3} {:.3} c\n",
        cx + k,
        cy - r,
        cx + r,
        cy - k,
        cx + r,
        cy
    ));
    out.push_str("h\n");
}

/// Append the crop and registration marks for an artwork rectangle placed at
/// `(tx, ty)` (bottom-left, PDF points) with size `dw × dh`. That rectangle is the
/// bleed box; the trim box is inset by the bleed. Marks paint in registration
/// colour so they land on every separation — all-ink on a DeviceCMYK page, black
/// on RGB — and sit OUTSIDE the artwork so they never touch the design.
pub(crate) fn append_print_marks(
    out: &mut String,
    tx: f32,
    ty: f32,
    dw: f32,
    dh: f32,
    marks: &PrintMarks,
    cmyk: bool,
) {
    if !marks.is_active() || dw <= 0.0 || dh <= 0.0 {
        return;
    }
    const GAP: f32 = 3.0;
    const CROP_LEN: f32 = 12.0;
    const REG_RADIUS: f32 = 4.0;
    let (l, r, b, t) = (tx, tx + dw, ty, ty + dh); // bleed-box edges
    let (tl, tr, tb, tt) = marks_trim_box(tx, ty, dw, dh, marks.bleed_mm); // trim edges

    let stroke = if cmyk { "1 1 1 1 K" } else { "0 0 0 RG" };
    out.push_str("q\n");
    out.push_str(&format!("{stroke}\n0.5 w\n0 J\n"));

    if marks.crop_marks {
        let mut line = |x1: f32, y1: f32, x2: f32, y2: f32| {
            out.push_str(&format!("{x1:.3} {y1:.3} m\n{x2:.3} {y2:.3} l\nS\n"));
        };
        // Horizontal marks continue the bottom/top trim lines past the L/R edges.
        line(l - GAP - CROP_LEN, tb, l - GAP, tb);
        line(l - GAP - CROP_LEN, tt, l - GAP, tt);
        line(r + GAP, tb, r + GAP + CROP_LEN, tb);
        line(r + GAP, tt, r + GAP + CROP_LEN, tt);
        // Vertical marks continue the left/right trim lines past the B/T edges.
        line(tl, b - GAP - CROP_LEN, tl, b - GAP);
        line(tr, b - GAP - CROP_LEN, tr, b - GAP);
        line(tl, t + GAP, tl, t + GAP + CROP_LEN);
        line(tr, t + GAP, tr, t + GAP + CROP_LEN);
    }

    if marks.registration_marks {
        let reg_offset = GAP + REG_RADIUS + 3.0;
        let cross = REG_RADIUS + 3.0;
        let centers = [
            (tx + dw * 0.5, b - reg_offset), // bottom edge
            (tx + dw * 0.5, t + reg_offset), // top edge
            (l - reg_offset, ty + dh * 0.5), // left edge
            (r + reg_offset, ty + dh * 0.5), // right edge
        ];
        for (cx, cy) in centers {
            append_pdf_circle(out, cx, cy, REG_RADIUS);
            out.push_str("S\n");
            out.push_str(&format!(
                "{:.3} {:.3} m\n{:.3} {:.3} l\nS\n",
                cx - cross,
                cy,
                cx + cross,
                cy
            ));
            out.push_str(&format!(
                "{:.3} {:.3} m\n{:.3} {:.3} l\nS\n",
                cx,
                cy - cross,
                cx,
                cy + cross
            ));
        }
    }
    out.push_str("Q\n");
}

#[allow(clippy::too_many_arguments)]
pub fn append_vector_content(
    out: &mut String,
    objects: &[PdfVectorObject],
    w: u32,
    h: u32,
    dw: f32,
    dh: f32,
    tx: f32,
    ty: f32,
    // When the page embeds a CMYK ICC profile (colour-managed ink page), process
    // CMYK fills/strokes are painted through that named ICCBased colour space
    // (`… cs / … scn`) so the vectors match the ICC-tagged raster image and the
    // app's preview — rather than raw `k`/`K`, which a viewer renders with its own
    // default CMYK space (the exported vectors looked right-shaped but wrong-hued).
    cmyk_cs: Option<&str>,
) {
    append_vector_content_among(out, objects, &[], w, h, dw, dh, tx, ty, cmyk_cs);
}

/// The page's paper and its picture: on an RGB page the artwork area (`dw ×
/// dh` points at `tx, ty`) filled white as the page-sized picture made it (on
/// a CMYK page paper is no ink: nothing to lay down), then the picture, when
/// the page has one, at its place in it (see [`EncodedPdfPage::base`]).
fn append_base_picture(
    out: &mut String,
    page: &EncodedPdfPage,
    area: (f32, f32, f32, f32),
    flat_cs: Option<&str>,
) {
    let (dw, dh, tx, ty) = area;
    if page.components == 3 {
        out.push_str(&format!("1 1 1 rg\n{tx:.2} {ty:.2} {dw:.2} {dh:.2} re f\n"));
    }
    let [x, y, bw, bh] = page.base;
    if bw == 0 || bh == 0 {
        return;
    }
    if let Some([r, g, b]) = page.flat {
        let (sx, sy) = (dw / page.w.max(1) as f32, dh / page.h.max(1) as f32);
        let (px, py) = (tx + x as f32 * sx, ty + dh - (y + bh) as f32 * sy);
        let (r, g, b) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
        match flat_cs {
            Some(cs) => out.push_str(&format!("/{cs} cs {r:.4} {g:.4} {b:.4} sc\n")),
            None => out.push_str(&format!("{r:.4} {g:.4} {b:.4} rg\n")),
        }
        out.push_str(&format!(
            "{px:.4} {py:.4} {:.4} {:.4} re f\n",
            bw as f32 * sx,
            bh as f32 * sy
        ));
        return;
    }
    if page.base == [0, 0, page.w, page.h] {
        out.push_str(&format!(
            "{dw:.2} 0 0 {dh:.2} {tx:.2} {ty:.2} cm\n/Im0 Do\n"
        ));
        return;
    }
    let (sx, sy) = (dw / page.w.max(1) as f32, dh / page.h.max(1) as f32);
    let (px, py) = (tx + x as f32 * sx, ty + dh - (y + bh) as f32 * sy);
    out.push_str(&format!(
        "{:.4} 0 0 {:.4} {px:.4} {py:.4} cm\n/Im0 Do\n",
        bw as f32 * sx,
        bh as f32 * sy
    ));
}

/// The content lines that draw each picture at its place on the page, clipped
/// as the page image is (`clip`: x, y, width, height in points), each with the
/// number of vector objects drawn before it (see [`append_vector_content_among`]).
#[allow(clippy::too_many_arguments)]
fn overlay_pictures(
    overlays: &[PdfOverlay],
    w: u32,
    h: u32,
    dw: f32,
    dh: f32,
    tx: f32,
    ty: f32,
    clip: (f32, f32, f32, f32),
) -> Vec<(usize, String)> {
    let (sx, sy) = (dw / w.max(1) as f32, dh / h.max(1) as f32);
    let (cx, cy, cw, ch) = clip;
    overlays
        .iter()
        .enumerate()
        .map(|(k, o)| {
            let [x, y, rw, rh] = o.rect.map(|v| v as f32);
            let (px, py) = (tx + x * sx, ty + dh - (y + rh) * sy);
            let (pw, ph) = (rw * sx, rh * sy);
            (
                o.after_objects,
                format!(
                    "q\n{cx:.2} {cy:.2} {cw:.2} {ch:.2} re W n\n{pw:.4} 0 0 {ph:.4} {px:.4} {py:.4} cm\n/Im{} Do\nQ\n",
                    k + 1
                ),
            )
        })
        .collect()
}

/// [`append_vector_content`], with `pictures` (content lines, each after the
/// number of objects given, in that order) drawn among the objects at their
/// places in the stack.
#[allow(clippy::too_many_arguments)]
fn append_vector_content_among(
    out: &mut String,
    objects: &[PdfVectorObject],
    pictures: &[(usize, String)],
    w: u32,
    h: u32,
    dw: f32,
    dh: f32,
    tx: f32,
    ty: f32,
    cmyk_cs: Option<&str>,
) {
    let mut pictures = pictures.iter().peekable();
    let mut pictures_up_to = |out: &mut String, drawn: usize| {
        while let Some((_, lines)) = pictures.next_if(|(after, _)| *after <= drawn) {
            out.push_str(lines);
        }
    };
    if objects.is_empty() || w == 0 || h == 0 {
        pictures_up_to(out, usize::MAX);
        return;
    }
    let sx = dw / w as f32;
    let sy = dh / h as f32;
    // Canvas pixel (top-left origin, y-down) → PDF point (bottom-left, y-up).
    let mx = |x: f32| tx + x * sx;
    let my = |y: f32| ty + dh - y * sy;

    // Spot inks paint through page-level Separation colour spaces (/IaiSp{i}).
    let plates = spot_plates(objects);
    let spot_index = |name| plates.iter().position(|p| p.name == name).unwrap_or(0);
    // Transparency / overprint graphics states, in the same order the resource
    // dictionary declares them (so `/IaiGS{i}` names line up).
    let gs = gs_states(objects);

    out.push_str("q\n");
    for (index, o) in objects.iter().enumerate() {
        pictures_up_to(out, index);
        let has_solid_fill = o.fill.is_some();
        let has_gradient_fill = o.fill_gradient.is_some();
        let has_fill = has_solid_fill || has_gradient_fill;
        let has_stroke = o.stroke.is_some() && o.stroke_width_px > 0.0;
        if !has_fill && !has_stroke {
            continue;
        }
        let gs_name = object_gs_name(o, &gs);
        // Cut by its frame: everything of the object inside a clip path.
        for clip in &o.clips {
            out.push_str("q\n");
            append_pdf_path(out, clip, mx, my);
            out.push_str("W n\n");
        }
        if let Some(gradient) = o.fill_gradient {
            out.push_str("q\n");
            // A partial object opacity applies to the shading fill too.
            if let Some(name) = &gs_name {
                out.push_str(&format!("/{name} gs\n"));
            }
            append_pdf_path(out, &o.path, mx, my);
            out.push_str(if o.even_odd { "W* n\n" } else { "W n\n" });
            let page = iai_geom::vector::affine::AffineTransform {
                a: sx,
                b: 0.0,
                c: 0.0,
                d: -sy,
                e: tx,
                f: ty + dh,
            };
            let matrix = page.then(&gradient.transform);
            out.push_str(&format!(
                "{:.6} {:.6} {:.6} {:.6} {:.6} {:.6} cm\n/IaiSh{index} sh\nQ\n",
                matrix.a, matrix.b, matrix.c, matrix.d, matrix.e, matrix.f
            ));
        }

        if has_solid_fill || has_stroke {
            out.push_str("q\n");
            // Set the object's transparency / overprint graphics state (scoped by
            // q/Q): `/ca` `/CA` for a translucent fill/stroke, and on a DeviceCMYK
            // page `/op` `/OP` so its ink leaves the separations underneath.
            if let Some(name) = &gs_name {
                out.push_str(&format!("/{name} gs\n"));
            }
            if let Some(color) = o.fill {
                match color {
                    PdfPaintColor::Spot { name, tint, .. } => {
                        out.push_str(&format!("/IaiSp{} cs\n{tint:.4} scn\n", spot_index(name)))
                    }
                    PdfPaintColor::Cmyk([c, m, y, k]) if cmyk_cs.is_some() => {
                        out.push_str(&format!(
                            "/{} cs\n{c:.4} {m:.4} {y:.4} {k:.4} scn\n",
                            cmyk_cs.unwrap()
                        ))
                    }
                    _ => out.push_str(&color.fill_op()),
                }
            }
            if has_stroke && let Some(color) = o.stroke {
                use iai_doc::vector::style::{LineCap, LineJoin};
                let cap = match o.stroke_cap {
                    LineCap::Butt => 0,
                    LineCap::Round => 1,
                    LineCap::Square => 2,
                };
                let join = match o.stroke_join {
                    LineJoin::Miter => 0,
                    LineJoin::Round => 1,
                    LineJoin::Bevel => 2,
                };
                let dash = o
                    .stroke_dash
                    .iter()
                    .map(|value| format!("{:.3}", value * sx))
                    .collect::<Vec<_>>()
                    .join(" ");
                match color {
                    PdfPaintColor::Spot { name, tint, .. } => {
                        out.push_str(&format!("/IaiSp{} CS\n{tint:.4} SCN\n", spot_index(name)))
                    }
                    PdfPaintColor::Cmyk([c, m, y, k]) if cmyk_cs.is_some() => {
                        out.push_str(&format!(
                            "/{} CS\n{c:.4} {m:.4} {y:.4} {k:.4} SCN\n",
                            cmyk_cs.unwrap()
                        ))
                    }
                    _ => out.push_str(&color.stroke_op()),
                }
                out.push_str(&format!(
                    "{:.3} w\n{cap} J\n{join} j\n{:.3} M\n[{dash}] {:.3} d\n",
                    o.stroke_width_px * sx,
                    o.stroke_miter_limit.max(1.0),
                    o.stroke_dash_offset * sx,
                ));
            }
            append_pdf_path(out, &o.path, mx, my);
            let op = match (has_solid_fill, has_stroke) {
                (true, true) => {
                    if o.even_odd {
                        "B*"
                    } else {
                        "B"
                    }
                }
                (true, false) => {
                    if o.even_odd {
                        "f*"
                    } else {
                        "f"
                    }
                }
                (false, true) => "S",
                (false, false) => "n",
            };
            out.push_str(op);
            out.push_str("\nQ\n");
        }
        for _ in &o.clips {
            out.push_str("Q\n");
        }
    }
    pictures_up_to(out, usize::MAX);
    out.push_str("Q\n");
}

/// Build a multi-page print-ready PDF — one image page per input, each sized to
/// its document's physical dimensions (page = document, image fills the page).
/// Every page is losslessly embedded (`FlateDecode`); a single ICC object is shared
/// across pages when `icc` is given. Object numbers are assigned dynamically:
/// 1=Catalog, 2=Pages, then Page/Contents/Image per page, ICC (if any) last.
#[allow(dead_code)]
pub fn build_pdf_multipage(
    pages: &[MultiPageInput],
    icc: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    if pages.is_empty() {
        return Err("No pages to export as PDF".into());
    }
    let encoded = pages
        .iter()
        .map(|page| encode_pdf_page(page.rgba, page.w, page.h, page.dpi))
        .collect::<Result<Vec<_>, _>>()?;
    build_pdf_multipage_encoded(&encoded, &[], PrintMarks::none(), icc)
}

/// Write one picture among the vectors: its DeviceGray SMask as object
/// `objs.0`, then its image (`size` pixels, in `colorspace`) as `objs.1`.
fn append_overlay_objects(
    pdf: &mut Vec<u8>,
    offsets: &mut Vec<usize>,
    objs: (usize, usize),
    size: (u32, u32),
    rgb: &[u8],
    alpha: &[u8],
    colorspace: &str,
) {
    let ((smask_obj, image_obj), (w, h)) = (objs, size);
    offsets.push(pdf.len());
    pdf.extend_from_slice(
        format!(
            "{smask_obj} 0 obj\n<< /Type /XObject /Subtype /Image /Width {w} /Height {h} \
             /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>\nstream\n",
            alpha.len()
        )
        .as_bytes(),
    );
    pdf.extend_from_slice(alpha);
    pdf.extend_from_slice(b"\nendstream\nendobj\n");
    offsets.push(pdf.len());
    pdf.extend_from_slice(
        format!(
            "{image_obj} 0 obj\n<< /Type /XObject /Subtype /Image /Width {w} /Height {h} \
             /ColorSpace {colorspace} /SMask {smask_obj} 0 R /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>\nstream\n",
            rgb.len()
        )
        .as_bytes(),
    );
    pdf.extend_from_slice(rgb);
    pdf.extend_from_slice(b"\nendstream\nendobj\n");
}

/// A picture among the vectors as the compressed image (RGB, or CMYK ink
/// for an ink page's) and the DeviceGray alpha mask a PDF draws it with.
fn picture_streams(o: &PdfOverlay) -> Result<(Vec<u8>, Vec<u8>), String> {
    match &o.cmyk_alpha {
        Some(alpha) => {
            let px = o.px_w as usize * o.px_h as usize;
            Ok((zlib_bytes(&o.rgba[..px * 4])?, zlib_bytes(&alpha[..px])?))
        }
        None => overlay_image_streams(&o.rgba, o.px_w, o.px_h),
    }
}

/// An above-vectors overlay (`w`×`h` RGBA) as the compressed RGB image and
/// DeviceGray alpha mask a PDF draws it with.
fn overlay_image_streams(rgba: &[u8], w: u32, h: u32) -> Result<(Vec<u8>, Vec<u8>), String> {
    let px = (w as usize) * (h as usize);
    let mut rgb = Vec::with_capacity(px * 3);
    let mut alpha = Vec::with_capacity(px);
    for i in 0..px {
        let o = i * 4;
        rgb.extend_from_slice(&rgba[o..o + 3]);
        alpha.push(rgba[o + 3]);
    }
    Ok((zlib_bytes(&rgb)?, zlib_bytes(&alpha)?))
}

/// `vectors[i]` (when present) are drawn as crisp vector paths over page `i`'s
/// image — see [`PdfVectorObject`] — and its pictures among them, each at its
/// place in the stack. Pass `&[]` for an all-raster PDF.
pub fn build_pdf_multipage_encoded(
    pages: &[EncodedPdfPage],
    vectors: &[Vec<PdfVectorObject>],
    marks: PrintMarks,
    icc: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    if pages.is_empty() {
        return Err("No pages to export as PDF".into());
    }
    // Multipage pages carry the default rendering intent (Perceptual); the
    // per-page layout only varies the marks/page geometry, not the intent.
    let intent = PrintLayout::default().intent;
    let base = 3usize; // objects 1=Catalog, 2=Pages; per-page objects start at 3
    let n = pages.len();
    // The shared (RGB) ICC object only exists when an RGB page would reference
    // it; DeviceCMYK ink pages always carry their own colour space.
    let icc = if pages.iter().any(|p| p.components == 3) {
        icc
    } else {
        None
    };
    let icc_obj = icc.map(|_| base + n * 3);
    let rgb_colorspace = match icc_obj {
        Some(obj) => format!("[/ICCBased {obj} 0 R]"),
        None => "/DeviceRGB".to_string(),
    };
    // The pictures among a page's vectors: each one's alpha mask and image are
    // numbered after every page and the profile, mask first.
    let mut next_obj = base + n * 3 + usize::from(icc_obj.is_some());
    let mut overlays: Vec<Vec<(usize, Vec<u8>, Vec<u8>)>> = Vec::with_capacity(n);
    for page in pages {
        let mut streams = Vec::with_capacity(page.overlays.len());
        for o in &page.overlays {
            let (rgb, alpha) = picture_streams(o)?;
            streams.push((next_obj, rgb, alpha));
            next_obj += 2;
        }
        overlays.push(streams);
    }

    // Resolve page geometry; pixel data is already compressed independently.
    struct Encoded<'a> {
        compressed_rgb: &'a [u8],
        pw: f32,
        ph: f32,
        dw: f32,
        dh: f32,
        tx: f32,
        ty: f32,
        components: u8,
        vector_w: u32,
        vector_h: u32,
    }
    let mut encoded: Vec<Encoded<'_>> = Vec::with_capacity(n);
    for page in pages {
        // Per-page layout so each page carries its own press marks: with marks off
        // this is PrintLayout::default() (page == document), byte-identical to
        // before; with marks on the page is enlarged and the artwork centred.
        let layout = export_pdf_layout(marks, page.w, page.h, page.dpi);
        let (pw, ph) = page_points(&layout, page.w, page.h, page.dpi);
        let (dw, dh, tx, ty) = placement(&layout, page.w, page.h, page.dpi);
        encoded.push(Encoded {
            compressed_rgb: &page.compressed_rgb,
            pw,
            ph,
            dw,
            dh,
            tx,
            ty,
            components: page.components,
            vector_w: page.vector_w,
            vector_h: page.vector_h,
        });
    }

    let mut pdf: Vec<u8> = Vec::new();
    let mut offsets: Vec<usize> = Vec::new();
    pdf.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");

    offsets.push(pdf.len());
    pdf.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");

    let kids = (0..n)
        .map(|i| format!("{} 0 R", base + i * 3))
        .collect::<Vec<_>>()
        .join(" ");
    offsets.push(pdf.len());
    pdf.extend_from_slice(
        format!("2 0 obj\n<< /Type /Pages /Kids [{kids}] /Count {n} >>\nendobj\n").as_bytes(),
    );

    for (i, e) in encoded.iter().enumerate() {
        let page_obj = base + i * 3;
        let content_obj = page_obj + 1;
        let image_obj = page_obj + 2;
        let shading_resources = vectors
            .get(i)
            .map(|objects| pdf_shading_resources(objects, e.components == 4))
            .unwrap_or_default();
        let extgstate_resources = vectors
            .get(i)
            .map(|objects| pdf_extgstate_resources(objects))
            .unwrap_or_default();
        // A flat background paints through the shared RGB profile, as its
        // picture would have.
        let base_cs = icc_obj
            .filter(|_| e.components == 3 && pages[i].flat.is_some())
            .map(|obj| (FLAT_BASE_CS, obj));
        let colorspace_resources = {
            let mut entries = vectors
                .get(i)
                .map(|objects| pdf_spot_colorspace_entries(objects))
                .unwrap_or_default();
            if let Some((name, obj)) = base_cs {
                entries.push_str(&format!("/{name} [/ICCBased {obj} 0 R] "));
            }
            if entries.is_empty() {
                String::new()
            } else {
                format!("/ColorSpace << {entries}>>")
            }
        };

        // TrimBox / BleedBox tag the cut size when press marks are on: the
        // artwork is the bleed box, the trim box is that inset by the bleed.
        let box_entries = if marks.is_active() {
            let (trx0, try0, trx1, try1) = marks_trim_box(e.tx, e.ty, e.dw, e.dh, marks.bleed_mm);
            format!(
                " /BleedBox [{:.2} {:.2} {:.2} {:.2}] /TrimBox [{trx0:.2} {try0:.2} {trx1:.2} {try1:.2}]",
                e.tx,
                e.ty,
                e.tx + e.dw,
                e.ty + e.dh
            )
        } else {
            String::new()
        };
        let overlay_xobject: String = overlays[i]
            .iter()
            .enumerate()
            .map(|(k, (smask, _, _))| format!(" /Im{} {} 0 R", k + 1, smask + 1))
            .collect();
        let has_base = pages[i].has_picture();
        let base_xobject = if has_base {
            format!("/Im0 {image_obj} 0 R")
        } else {
            String::new()
        };
        offsets.push(pdf.len());
        pdf.extend_from_slice(
            format!(
                "{page_obj} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {:.2} {:.2}]{box_entries} \
                 /Resources << /XObject << {base_xobject}{overlay_xobject} >> {shading_resources} {extgstate_resources} {colorspace_resources} >> /Contents {content_obj} 0 R >>\nendobj\n",
                e.pw, e.ph
            )
            .as_bytes(),
        );

        let mut content = format!("q\n0 0 {:.2} {:.2} re W n\n", e.pw, e.ph);
        append_base_picture(
            &mut content,
            &pages[i],
            (e.dw, e.dh, e.tx, e.ty),
            base_cs.map(|(name, _)| name),
        );
        content.push_str("Q\n");
        // Overlay crisp vector paths, the pictures among them at their places
        // in the stack. RGB pages emit rg/RG; DeviceCMYK ink pages emit raw
        // k/K (multipage pages carry no embedded CMYK profile).
        let pictures = overlay_pictures(
            &pages[i].overlays,
            e.vector_w,
            e.vector_h,
            e.dw,
            e.dh,
            e.tx,
            e.ty,
            (0.0, 0.0, e.pw, e.ph),
        );
        append_vector_content_among(
            &mut content,
            vectors.get(i).map_or(&[][..], Vec::as_slice),
            &pictures,
            e.vector_w,
            e.vector_h,
            e.dw,
            e.dh,
            e.tx,
            e.ty,
            None,
        );
        // Crop / registration marks around the artwork (multipage pages carry no
        // embedded CMYK profile, so ink pages mark in raw all-ink K).
        append_print_marks(
            &mut content,
            e.tx,
            e.ty,
            e.dw,
            e.dh,
            &marks,
            e.components == 4,
        );
        offsets.push(pdf.len());
        pdf.extend_from_slice(
            format!(
                "{content_obj} 0 obj\n<< /Length {} >>\nstream\n",
                content.len()
            )
            .as_bytes(),
        );
        pdf.extend_from_slice(content.as_bytes());
        pdf.extend_from_slice(b"\nendstream\nendobj\n");

        let colorspace = if e.components == 4 {
            "/DeviceCMYK"
        } else {
            rgb_colorspace.as_str()
        };
        offsets.push(pdf.len());
        if !has_base {
            // A page all paper has no picture; its number stays taken.
            pdf.extend_from_slice(format!("{image_obj} 0 obj\nnull\nendobj\n").as_bytes());
            continue;
        }
        let [_, _, bw, bh] = pages[i].base;
        pdf.extend_from_slice(
            format!(
                "{image_obj} 0 obj\n<< /Type /XObject /Subtype /Image /Width {bw} /Height {bh} \
                 /ColorSpace {colorspace} /Intent /{} /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>\nstream\n",
                intent.pdf_name(),
                e.compressed_rgb.len()
            )
            .as_bytes(),
        );
        pdf.extend_from_slice(e.compressed_rgb);
        pdf.extend_from_slice(b"\nendstream\nendobj\n");
    }

    if let (Some(obj), Some(icc)) = (icc_obj, icc) {
        offsets.push(pdf.len());
        pdf.extend_from_slice(
            format!(
                "{obj} 0 obj\n<< /N 3 /Alternate /DeviceRGB /Length {} >>\nstream\n",
                icc.len()
            )
            .as_bytes(),
        );
        pdf.extend_from_slice(icc);
        pdf.extend_from_slice(b"\nendstream\nendobj\n");
    }

    for (page, streams) in pages.iter().zip(&overlays) {
        // An ink page's pictures are ink, as its own picture is.
        let colorspace = if page.components == 4 {
            "/DeviceCMYK"
        } else {
            rgb_colorspace.as_str()
        };
        for (o, (smask_obj, rgb, alpha)) in page.overlays.iter().zip(streams) {
            append_overlay_objects(
                &mut pdf,
                &mut offsets,
                (*smask_obj, smask_obj + 1),
                (o.px_w, o.px_h),
                rgb,
                alpha,
                colorspace,
            );
        }
    }

    let xref_off = pdf.len();
    let count = offsets.len() + 1;
    pdf.extend_from_slice(format!("xref\n0 {count}\n").as_bytes());
    pdf.extend_from_slice(b"0000000000 65535 f \n");
    for off in &offsets {
        pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!("trailer\n<< /Size {count} /Root 1 0 R >>\nstartxref\n{xref_off}\n%%EOF\n")
            .as_bytes(),
    );

    Ok(pdf)
}

/// Downsample a four-channel page buffer for PDF output while preserving its
/// physical page size. `target_dpi == 0` means keep the source resolution;
/// export never upscales a page.
pub fn prepare_pdf_pixels(
    pixels: Vec<u8>,
    width: u32,
    height: u32,
    source_dpi: f32,
    target_dpi: u32,
) -> Result<(Vec<u8>, u32, u32, f32), String> {
    let source_dpi = source_dpi.max(1.0);
    if target_dpi == 0 || target_dpi as f32 >= source_dpi {
        return Ok((pixels, width, height, source_dpi));
    }
    let scale = target_dpi as f64 / source_dpi as f64;
    let output_w = ((width as f64 * scale).round() as u32).max(1);
    let output_h = ((height as f64 * scale).round() as u32).max(1);
    let source = image::RgbaImage::from_raw(width, height, pixels)
        .ok_or_else(|| "Bộ đệm trang PDF không đúng kích thước".to_string())?;
    let output = image::imageops::resize(
        &source,
        output_w,
        output_h,
        image::imageops::FilterType::Lanczos3,
    );
    Ok((output.into_raw(), output_w, output_h, target_dpi as f32))
}

/// [`prepare_pdf_pixels`] for a transparent overlay: resampled premultiplied,
/// so the colour of see-through pixels (black) does not bleed into its edges.
fn prepare_pdf_overlay_pixels(
    mut pixels: Vec<u8>,
    width: u32,
    height: u32,
    source_dpi: f32,
    target_dpi: u32,
) -> Result<(Vec<u8>, u32, u32), String> {
    if target_dpi == 0 || target_dpi as f32 >= source_dpi.max(1.0) {
        return Ok((pixels, width, height));
    }
    for px in pixels.chunks_exact_mut(4) {
        let a = u16::from(px[3]);
        for c in &mut px[..3] {
            *c = ((u16::from(*c) * a + 127) / 255) as u8;
        }
    }
    let (mut out, out_w, out_h, _) =
        prepare_pdf_pixels(pixels, width, height, source_dpi, target_dpi)?;
    for px in out.chunks_exact_mut(4) {
        let a = u16::from(px[3]);
        for c in &mut px[..3] {
            *c = match a {
                0 => 0,
                _ => ((u16::from(*c).min(a) * 255 + a / 2) / a) as u8,
            };
        }
    }
    Ok((out, out_w, out_h))
}

/// Encode a set of page snapshots into one multi-page PDF with native vector
/// overlays, optional downsampling, press marks and an embedded ICC profile.
/// Runs on the export worker thread (no `App` access), so both the single-doc
/// page export and the "combine all tabs" export share one encoding path.
pub fn build_snapshots_pdf(
    snapshots: Vec<crate::canvas::Canvas>,
    target_dpi: u32,
    marks: PrintMarks,
    icc: Option<Vec<u8>>,
) -> Result<Vec<u8>, String> {
    let count = snapshots.len();
    let mut encoded = Vec::with_capacity(count);
    let mut vectors = Vec::with_capacity(count);
    for canvas in snapshots {
        // A picture layer above the vectors (a stamp, a scanned mark) goes on
        // top of them as a transparent image, instead of turning every vector
        // and every letter below it into pixels.
        let selection = crate::print::collect_pdf_vectors_layered(&canvas);
        let rgba = crate::print::pdf_raster_base(&canvas, &selection);
        let overlays = crate::print::pdf_overlays(&canvas, &selection);
        let source_dpi = canvas.metadata.resolution_ppi;
        let (rgba, width, height, dpi) =
            prepare_pdf_pixels(rgba, canvas.width, canvas.height, source_dpi, target_dpi)
                .map_err(|e| format!("Lỗi chuẩn bị trang PDF: {e}"))?;
        // A picture keeps its place on the page; at a lower dpi it has fewer
        // pixels.
        let overlays = overlays
            .into_iter()
            .map(|o| {
                let (rgba, px_w, px_h) =
                    prepare_pdf_overlay_pixels(o.rgba, o.px_w, o.px_h, source_dpi, target_dpi)?;
                Ok(PdfOverlay {
                    rgba,
                    px_w,
                    px_h,
                    ..o
                })
            })
            .collect::<Result<Vec<_>, String>>()
            .map_err(|e| format!("Lỗi chuẩn bị trang PDF: {e}"))?;
        let page = crate::print::encode_pdf_page(&rgba, width, height, dpi)
            .map_err(|e| format!("Lỗi mã hoá trang PDF: {e}"))?
            .with_vector_space(canvas.width, canvas.height)
            .with_overlays(overlays);
        encoded.push(page);
        vectors.push(selection.objects);
    }
    crate::print::build_pdf_multipage_encoded(&encoded, &vectors, marks, icc.as_deref())
        .map_err(|e| format!("Lỗi tạo PDF: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_keeps_document_physical_size_even_when_larger_than_paper() {
        let layout = PrintLayout {
            page_points: Some((360.0, 504.0)),
            center: true,
            margin_mm: 10.0,
            ..Default::default()
        };
        let (dw, dh, x, y) = placement(&layout, 2480, 3508, 300.0);

        assert!(
            (dw - 595.2).abs() < 0.5,
            "A4 width at 300 dpi should stay physical"
        );
        assert!(
            (dh - 841.92).abs() < 0.5,
            "A4 height at 300 dpi should stay physical"
        );
        assert!(
            x < 0.0,
            "oversized centered image should extend beyond paper horizontally"
        );
        assert!(
            y < 0.0,
            "oversized centered image should extend beyond paper vertically"
        );
    }

    #[test]
    fn build_pdf_produces_valid_header_and_eof() {
        let rgba = vec![128u8; 8 * 8 * 4];
        let pdf = build_pdf(&rgba, 8, 8, 72.0, &PrintLayout::default(), None).expect("pdf");
        assert!(pdf.starts_with(b"%PDF-1.4"), "missing PDF header");
        assert!(pdf.ends_with(b"%%EOF\n"), "missing EOF");
        assert!(
            pdf.windows(11).any(|w| w == b"FlateDecode"),
            "image not embedded"
        );
        assert!(
            !pdf.windows(9).any(|w| w == b"DCTDecode"),
            "lossy JPEG compression must not be used"
        );
        assert!(pdf.windows(9).any(|w| w == b"startxref"), "missing xref");
    }

    #[test]
    fn build_pdf_without_icc_uses_device_rgb() {
        let rgba = vec![128u8; 8 * 8 * 4];
        let pdf = build_pdf(&rgba, 8, 8, 72.0, &PrintLayout::default(), None).expect("pdf");
        let text = String::from_utf8_lossy(&pdf);
        assert!(
            text.contains("/ColorSpace /DeviceRGB"),
            "printer-managed PDFs should stay plain RGB"
        );
        assert!(
            !pdf.windows(8).any(|w| w == b"ICCBased"),
            "ICC object should only be emitted for app-managed print colour"
        );
    }

    #[test]
    fn pdf_image_compression_roundtrips_losslessly() {
        use std::io::Read;

        let rgba = [
            10, 20, 30, 255, // opaque
            200, 100, 50, 128, // alpha-composited onto white
        ];
        let compressed = compress_rgb_lossless(&rgba, 2, 1).expect("compress");
        let mut decoded = Vec::new();
        flate2::read::ZlibDecoder::new(compressed.as_slice())
            .read_to_end(&mut decoded)
            .expect("decompress");

        assert_eq!(decoded, flatten_onto_white(&rgba, 2, 1));
    }

    #[test]
    fn build_pdf_media_box_matches_document_size() {
        let rgba = vec![128u8; 600 * 300 * 4];
        let pdf = build_pdf(&rgba, 600, 300, 300.0, &PrintLayout::default(), None).expect("pdf");
        let text = String::from_utf8_lossy(&pdf);
        assert!(
            text.contains("/MediaBox [0 0 144.00 72.00]"),
            "PDF page size should match canvas physical size"
        );
    }

    #[test]
    fn build_pdf_can_preview_printer_paper_size() {
        let rgba = vec![128u8; 1181 * 1772 * 4];
        let layout = PrintLayout {
            page_points: Some(A4_POINTS),
            center: true,
            ..Default::default()
        };
        let pdf = build_pdf(&rgba, 1181, 1772, 300.0, &layout, None).expect("pdf");
        let text = String::from_utf8_lossy(&pdf);
        assert!(
            text.contains("/MediaBox [0 0 595.28 841.89]"),
            "Print PDF page should match selected printer paper"
        );
        assert!(
            text.contains("283.44 0 0 425.28"),
            "10x15cm image should stay physically small on A4 paper"
        );
    }

    #[test]
    fn streamed_pdf_matches_flat_pdf_bytes() {
        // The same pixels through the flat path and the row-band streamed path
        // must produce identical PDF bytes, pinning the Viewport-Streaming
        // print output to the classic one.
        let (w, h) = (60u32, 700u32); // > one 256-row band, uneven remainder
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                rgba.extend_from_slice(&[
                    (x * 4) as u8,
                    (y % 251) as u8,
                    ((x + y) % 253) as u8,
                    if x % 7 == 0 { 200 } else { 255 },
                ]);
            }
        }
        let layout = PrintLayout::default();
        let flat = build_pdf(&rgba, w, h, 300.0, &layout, None).unwrap();
        let page = encode_pdf_page_streamed(w, h, 300.0, |y, rows| {
            let start = ((y * w) * 4) as usize;
            let len = ((rows * w) * 4) as usize;
            Ok(rgba[start..start + len].to_vec())
        })
        .unwrap();
        let streamed = build_pdf_encoded(&page, &layout, None).unwrap();
        assert_eq!(flat, streamed);
    }

    #[test]
    fn build_pdf_rejects_empty() {
        assert!(build_pdf(&[], 0, 0, 72.0, &PrintLayout::default(), None).is_err());
    }

    #[test]
    fn build_pdf_multipage_has_one_page_per_input() {
        let a = vec![10u8; 8 * 8 * 4];
        let b = vec![20u8; 16 * 8 * 4];
        let c = vec![30u8; 4 * 12 * 4];
        let pages = [
            MultiPageInput {
                rgba: &a,
                w: 8,
                h: 8,
                dpi: 72.0,
            },
            MultiPageInput {
                rgba: &b,
                w: 16,
                h: 8,
                dpi: 72.0,
            },
            MultiPageInput {
                rgba: &c,
                w: 4,
                h: 12,
                dpi: 72.0,
            },
        ];
        let pdf = build_pdf_multipage(&pages, None).expect("pdf");
        assert!(pdf.starts_with(b"%PDF-1.4"), "missing header");
        assert!(pdf.ends_with(b"%%EOF\n"), "missing EOF");
        assert!(
            pdf.windows(9).any(|w| w == b"startxref"),
            "missing startxref"
        );
        let count = pdf.windows(11).filter(|w| *w == b"FlateDecode").count();
        assert_eq!(count, 3, "expected one image per page");
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/Count 3"), "page count should be 3");
        // First page is 8x8 at 72 dpi => 8pt square MediaBox.
        assert!(
            text.contains("/MediaBox [0 0 8.00 8.00]"),
            "first page size wrong"
        );
    }

    #[test]
    fn build_pdf_multipage_rejects_empty() {
        assert!(build_pdf_multipage(&[], None).is_err());
    }

    #[test]
    fn single_page_print_pdf_embeds_vector_path_operators() {
        use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
        use iai_geom::geometry::Point;

        // The Ctrl+P / print Save-as-PDF path (build_pdf_with_vectors) must draw
        // qualifying Path layers as crisp vectors, just like File ▸ Export does.
        let rgba = vec![255u8; 4 * 4 * 4];
        let path = PathData::new(
            vec![Contour::new(
                vec![
                    Node::sharp(Point::new(0.0, 0.0)),
                    Node::sharp(Point::new(4.0, 0.0)),
                    Node::sharp(Point::new(2.0, 4.0)),
                ],
                true,
            )],
            FillRule::NonZero,
        );
        let obj = PdfVectorObject {
            clips: Vec::new(),
            path,
            fill: Some(PdfPaintColor::Rgb([0.0, 0.0, 1.0])),
            fill_gradient: None,
            stroke: None,
            stroke_width_px: 0.0,
            stroke_cap: iai_doc::vector::style::LineCap::Butt,
            stroke_join: iai_doc::vector::style::LineJoin::Miter,
            stroke_miter_limit: 4.0,
            stroke_dash: Vec::new(),
            stroke_dash_offset: 0.0,
            even_odd: false,
            fill_overprint: false,
            stroke_overprint: false,
            fill_alpha: 1.0,
            stroke_alpha: 1.0,
        };
        let pdf = build_pdf_with_vectors(
            &rgba,
            4,
            4,
            72.0,
            std::slice::from_ref(&obj),
            &PrintLayout::default(),
            None,
        )
        .expect("pdf");
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains(" m\n"), "vector moveto present");
        assert!(text.contains(" l\n"), "vector lineto present");
        assert!(
            text.contains("0.0000 0.0000 1.0000 rg"),
            "blue fill colour set"
        );
        assert!(text.contains("f\nQ"), "nonzero fill operator present");
        // Plain build_pdf (no vectors) draws no path: only the paper.
        let plain = build_pdf(&rgba, 4, 4, 72.0, &PrintLayout::default(), None).expect("pdf");
        assert!(
            !String::from_utf8_lossy(&plain).contains(" m\n"),
            "raster-only PDF has no vector overlay"
        );
    }

    /// A `PdfVectorObject` that fills the rect `[x0,x1)×[0,h)` with a spot ink —
    /// the fixture for the spot-separation tests.
    fn spot_fill_rect(
        name: &str,
        tint: f32,
        x0: f32,
        x1: f32,
        h: f32,
        overprint: bool,
    ) -> PdfVectorObject {
        use iai_doc::vector::color::SpotName;
        use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
        use iai_geom::geometry::Point;
        let path = PathData::new(
            vec![Contour::new(
                vec![
                    Node::sharp(Point::new(x0, 0.0)),
                    Node::sharp(Point::new(x1, 0.0)),
                    Node::sharp(Point::new(x1, h)),
                    Node::sharp(Point::new(x0, h)),
                ],
                true,
            )],
            FillRule::NonZero,
        );
        PdfVectorObject {
            clips: Vec::new(),
            path,
            fill: Some(PdfPaintColor::Spot {
                name: SpotName::new(name),
                tint,
                alt: [0.0, 1.0, 1.0, 0.0],
            }),
            fill_gradient: None,
            stroke: None,
            stroke_width_px: 0.0,
            stroke_cap: iai_doc::vector::style::LineCap::Butt,
            stroke_join: iai_doc::vector::style::LineJoin::Miter,
            stroke_miter_limit: 4.0,
            stroke_dash: Vec::new(),
            stroke_dash_offset: 0.0,
            even_odd: false,
            fill_overprint: overprint,
            stroke_overprint: false,
            fill_alpha: 1.0,
            stroke_alpha: 1.0,
        }
    }

    #[test]
    fn spot_fill_gets_its_own_plate_and_knocks_out_process() {
        // 4×4 canvas, a solid spot square on the left half (x in [0,2)).
        let obj = spot_fill_rect("PANTONE 185 C", 1.0, 0.0, 2.0, 4.0, false);
        let (plates, knockout) = spot_separations(std::slice::from_ref(&obj), 4, 4);
        assert_eq!(plates.len(), 1);
        assert_eq!(plates[0].name.as_str(), "PANTONE 185 C");
        let at = |x: usize, y: usize| y * 4 + x;
        assert!(
            plates[0].coverage[at(0, 0)] > 0.99,
            "inside is solid spot ink"
        );
        assert!(plates[0].coverage[at(3, 0)] < 0.01, "outside is bare paper");
        assert!(
            knockout[at(0, 0)] > 0.99,
            "process knocked out under the ink"
        );
        assert!(knockout[at(3, 0)] < 0.01, "process kept outside the ink");
    }

    #[test]
    fn overprinting_spot_fill_keeps_process_ink() {
        let obj = spot_fill_rect("Silver", 1.0, 0.0, 2.0, 4.0, true);
        let (plates, knockout) = spot_separations(std::slice::from_ref(&obj), 4, 4);
        assert_eq!(plates.len(), 1, "overprint ink still films");
        assert!(plates[0].coverage[0] > 0.99);
        assert!(
            knockout.iter().all(|&k| k < 0.01),
            "overprint leaves process untouched"
        );
    }

    #[test]
    fn half_tint_screens_the_plate_but_masks_the_paper_solidly() {
        let obj = spot_fill_rect("Spot Green", 0.5, 0.0, 2.0, 4.0, false);
        let (plates, knockout) = spot_separations(std::slice::from_ref(&obj), 4, 4);
        assert!(
            (plates[0].coverage[0] - 0.5).abs() < 0.02,
            "tint screens the ink to 50%"
        );
        assert!(knockout[0] > 0.99, "knockout is geometric, not tint-scaled");
    }

    #[test]
    fn same_spot_name_unions_into_one_plate() {
        // Two adjacent squares of the SAME ink cover the whole 4-wide canvas.
        let left = spot_fill_rect("PANTONE 032 C", 1.0, 0.0, 2.0, 4.0, false);
        let right = spot_fill_rect("PANTONE 032 C", 1.0, 2.0, 4.0, 4.0, false);
        let (plates, _) = spot_separations(&[left, right], 4, 4);
        assert_eq!(plates.len(), 1, "one colorant → one plate");
        assert!(
            plates[0].coverage.iter().all(|&c| c > 0.99),
            "union covers the canvas"
        );
    }

    #[test]
    fn process_only_document_yields_no_spot_plates_or_knockout() {
        use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
        use iai_geom::geometry::Point;
        let path = PathData::new(
            vec![Contour::new(
                vec![
                    Node::sharp(Point::new(0.0, 0.0)),
                    Node::sharp(Point::new(2.0, 0.0)),
                    Node::sharp(Point::new(2.0, 2.0)),
                ],
                true,
            )],
            FillRule::NonZero,
        );
        let obj = PdfVectorObject {
            clips: Vec::new(),
            path,
            fill: Some(PdfPaintColor::Cmyk([0.0, 0.0, 0.0, 1.0])),
            fill_gradient: None,
            stroke: None,
            stroke_width_px: 0.0,
            stroke_cap: iai_doc::vector::style::LineCap::Butt,
            stroke_join: iai_doc::vector::style::LineJoin::Miter,
            stroke_miter_limit: 4.0,
            stroke_dash: Vec::new(),
            stroke_dash_offset: 0.0,
            even_odd: false,
            fill_overprint: false,
            stroke_overprint: false,
            fill_alpha: 1.0,
            stroke_alpha: 1.0,
        };
        let (plates, knockout) = spot_separations(std::slice::from_ref(&obj), 4, 4);
        assert!(plates.is_empty());
        assert!(knockout.iter().all(|&k| k == 0.0));
    }

    #[test]
    fn spot_stroke_films_along_the_outline() {
        use iai_doc::vector::color::SpotName;
        use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
        use iai_geom::geometry::Point;
        // A horizontal open segment across the middle row, thick spot stroke.
        let path = PathData::new(
            vec![Contour::new(
                vec![
                    Node::sharp(Point::new(0.0, 5.0)),
                    Node::sharp(Point::new(10.0, 5.0)),
                ],
                false,
            )],
            FillRule::NonZero,
        );
        let obj = PdfVectorObject {
            clips: Vec::new(),
            path,
            fill: None,
            fill_gradient: None,
            stroke: Some(PdfPaintColor::Spot {
                name: SpotName::new("Spot Line"),
                tint: 1.0,
                alt: [0.0, 0.0, 0.0, 1.0],
            }),
            stroke_width_px: 4.0,
            stroke_cap: iai_doc::vector::style::LineCap::Butt,
            stroke_join: iai_doc::vector::style::LineJoin::Miter,
            stroke_miter_limit: 4.0,
            stroke_dash: Vec::new(),
            stroke_dash_offset: 0.0,
            even_odd: false,
            fill_overprint: false,
            stroke_overprint: false,
            fill_alpha: 1.0,
            stroke_alpha: 1.0,
        };
        let (plates, knockout) = spot_separations(std::slice::from_ref(&obj), 10, 10);
        assert_eq!(plates.len(), 1);
        let at = |x: usize, y: usize| y * 10 + x;
        assert!(
            plates[0].coverage[at(5, 5)] > 0.9,
            "ink on the stroke centre"
        );
        assert!(
            plates[0].coverage[at(5, 0)] < 0.01,
            "no ink far from the stroke"
        );
        assert!(knockout[at(5, 5)] > 0.9, "stroke knocks process out too");
    }

    #[test]
    fn process_object_above_a_spot_protects_the_process_plate() {
        // A spot panel over the whole 4×4 canvas, with an opaque PROCESS square
        // stacked ON TOP of its left half. `objects[0]` is topmost, so the
        // process square is listed first. The baked raster has real K ink under
        // the square; the separations must keep it (not erase it as spot area).
        let mut process_sq = spot_fill_rect("unused", 1.0, 0.0, 2.0, 4.0, false);
        process_sq.fill = Some(PdfPaintColor::Cmyk([0.0, 0.0, 0.0, 1.0]));
        let spot_panel = spot_fill_rect("PANTONE 185 C", 1.0, 0.0, 4.0, 4.0, false);
        let (plates, knockout) = spot_separations(&[process_sq, spot_panel], 4, 4);
        assert_eq!(plates.len(), 1, "only the spot colorant makes a plate");
        let at = |x: usize, y: usize| y * 4 + x;
        // Left half — spot hidden under the process square: no film, K preserved.
        assert!(
            plates[0].coverage[at(0, 0)] < 0.01,
            "hidden spot is not on the film"
        );
        assert!(
            knockout[at(0, 0)] < 0.01,
            "the black square's K ink is preserved"
        );
        // Right half — spot exposed: it films and knocks the process out.
        assert!(
            plates[0].coverage[at(3, 0)] > 0.99,
            "exposed spot films solid"
        );
        assert!(
            knockout[at(3, 0)] > 0.99,
            "process removed under the exposed spot"
        );
    }

    #[test]
    fn sanitize_plate_name_is_filesystem_safe() {
        assert_eq!(sanitize_plate_name("PANTONE 185 C"), "PANTONE_185_C");
        assert_eq!(sanitize_plate_name("  Reflex/Blue  "), "Reflex_Blue");
        assert_eq!(sanitize_plate_name("®™"), "spot");
        assert_eq!(sanitize_plate_name("Silver"), "Silver");
    }

    #[test]
    fn editable_text_is_promoted_to_crisp_pdf_curves() {
        use iai_doc::layer::LayerType;
        use iai_text::text::TextData;

        let mut canvas = crate::canvas::Canvas::new_blank(320, 120);
        let index = canvas.layer_stack.active_idx;
        let text = TextData {
            content: "Sharp PDF text".to_string(),
            font_px: 42.0,
            color: [12, 34, 56, 255],
            ..TextData::default()
        };
        let layer_id = {
            let layer = &mut canvas.layer_stack.layers[index];
            layer.layer_type = LayerType::Text(text);
            layer.offset = (18, 22);
            layer.id
        };

        let selection = collect_pdf_vectors(&canvas);
        assert_eq!(selection.promoted_layer_ids, vec![layer_id]);
        assert!(!selection.objects.is_empty());
        assert!(selection.objects.iter().all(|object| object.fill.is_some()));

        let base = pdf_raster_base(&canvas, &selection);
        let pdf = build_pdf_with_vectors(
            &base,
            canvas.width,
            canvas.height,
            72.0,
            &selection.objects,
            &PrintLayout::default(),
            None,
        )
        .expect("text PDF");
        let source = String::from_utf8_lossy(&pdf);
        assert!(source.contains(" m\n") && source.contains("f\nQ"));
    }

    #[test]
    fn pdf_text_curves_follow_the_visible_tile_ink_position() {
        use iai_doc::layer::LayerType;
        use iai_raster::tile::TileMap;
        use iai_text::text::{TextData, rasterize};

        let text = TextData {
            content: "Visible text".to_string(),
            font_px: 36.0,
            ..TextData::default()
        };
        let Some(raster) = rasterize(&text) else {
            return;
        };
        let inset = (37u32, 19u32);
        let (w, h) = (raster.width + inset.0 + 4, raster.height + inset.1 + 4);
        let mut rgba = vec![0u8; w as usize * h as usize * 4];
        for y in 0..raster.height {
            let src = y as usize * raster.width as usize * 4;
            let dst = ((y + inset.1) as usize * w as usize + inset.0 as usize) * 4;
            rgba[dst..dst + raster.width as usize * 4]
                .copy_from_slice(&raster.rgba[src..src + raster.width as usize * 4]);
        }

        let mut canvas = crate::canvas::Canvas::new_blank(500, 200);
        let layer = &mut canvas.layer_stack.layers[canvas.layer_stack.active_idx];
        layer.layer_type = LayerType::Text(text);
        layer.offset = (11, 23);
        layer.width = w;
        layer.height = h;
        layer.tiles = TileMap::from_rgba(&rgba, w, h);
        let (ink_x0, ink_y0, ink_x1, ink_y1) =
            layer.tiles.content_bounds().expect("tile ink bounds");
        let expected_cx = layer.offset.0 as f32 + (ink_x0 + ink_x1) as f32 * 0.5;
        let expected_cy = layer.offset.1 as f32 + (ink_y0 + ink_y1) as f32 * 0.5;

        let selection = collect_pdf_vectors(&canvas);
        let bounds = selection
            .objects
            .iter()
            .filter_map(|object| iai_doc::vector::flatten::tight_bounds(&object.path, 0.05))
            .reduce(|a, b| a.union(b))
            .expect("text vector bounds");
        assert!((bounds.x + bounds.w * 0.5 - expected_cx).abs() < 0.01);
        assert!((bounds.y + bounds.h * 0.5 - expected_cy).abs() < 0.01);
    }

    #[test]
    fn large_centered_text_keeps_its_visible_center_in_pdf_curves() {
        use iai_doc::layer::LayerType;
        use iai_raster::tile::TileMap;
        use iai_text::text::{TextData, rasterize};

        let text = TextData {
            content: "IAI DESIGN STUDIO".to_string(),
            font_px: 180.0,
            ..TextData::default()
        };
        let Some(raster) = rasterize(&text) else {
            return;
        };
        let tiles = TileMap::from_rgba(&raster.rgba, raster.width, raster.height);
        let (x0, y0, x1, y1) = tiles.content_bounds().expect("visible text ink");

        let mut canvas = crate::canvas::Canvas::new_blank(1800, 600);
        let layer = &mut canvas.layer_stack.layers[canvas.layer_stack.active_idx];
        layer.layer_type = LayerType::Text(text);
        layer.width = raster.width;
        layer.height = raster.height;
        layer.tiles = tiles;
        // Mirror the editor's horizontal/vertical center commands: they align
        // the visible alpha bounds, not the padded text raster rectangle.
        layer.offset = (
            (canvas.width as f32 * 0.5 - (x0 + x1) as f32 * 0.5).round() as i32,
            (canvas.height as f32 * 0.5 - (y0 + y1) as f32 * 0.5).round() as i32,
        );

        let visible_cx = layer.offset.0 as f32 + (x0 + x1) as f32 * 0.5;
        let visible_cy = layer.offset.1 as f32 + (y0 + y1) as f32 * 0.5;
        let selection = collect_pdf_vectors(&canvas);
        let pdf_bounds = selection
            .objects
            .iter()
            .filter_map(|object| iai_doc::vector::flatten::tight_bounds(&object.path, 0.05))
            .reduce(|a, b| a.union(b))
            .expect("PDF text curves");
        let pdf_cx = pdf_bounds.x + pdf_bounds.w * 0.5;
        let pdf_cy = pdf_bounds.y + pdf_bounds.h * 0.5;

        assert!(
            (pdf_cx - visible_cx).abs() < 0.01,
            "large centered text drifted horizontally: visible={visible_cx}, pdf={pdf_cx}"
        );
        assert!(
            (pdf_cy - visible_cy).abs() < 0.01,
            "large centered text drifted vertically: visible={visible_cy}, pdf={pdf_cy}"
        );
    }

    #[test]
    fn a_shrunk_overlay_keeps_its_colour_at_its_edges() {
        // A white square on a see-through page, halved: its soft edge stays
        // white, not grey from the black of the empty pixels.
        let (w, h) = (16u32, 16u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 4..12 {
            for x in 4..12 {
                let o = ((y * w + x) * 4) as usize;
                rgba[o..o + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
        let (out, out_w, out_h) = prepare_pdf_overlay_pixels(rgba, w, h, 300.0, 150).unwrap();
        assert_eq!((out.len(), out_w, out_h), (8 * 8 * 4, 8, 8));
        for px in out.chunks_exact(4).filter(|px| px[3] > 8) {
            assert!(px[0] > 240 && px[1] > 240 && px[2] > 240, "{px:?}");
        }
    }

    /// The owner's map (28/10): two small picture layers on top of fifty
    /// paths and texts made the exported PDF one picture. The pictures now
    /// go on top as a transparent image and the paths stay paths.
    #[test]
    fn a_picture_above_the_vectors_leaves_them_vectors_in_the_exported_pdf() {
        use iai_doc::vector::color::ColorValue;
        use iai_doc::vector::object::VectorObjectData;
        use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
        use iai_doc::vector::style::VectorStyle;
        use iai_geom::geometry::Point;
        use iai_geom::vector::affine::AffineTransform;
        use iai_vector::command_vector::apply_object_to_layer;

        let mut canvas = crate::canvas::Canvas::from_rgba(vec![255; 64 * 64 * 4], 64, 64);
        let index = canvas.add_layer();
        let path = PathData::new(
            vec![Contour::new(
                vec![
                    Node::sharp(Point::new(4.0, 4.0)),
                    Node::sharp(Point::new(40.0, 4.0)),
                    Node::sharp(Point::new(40.0, 40.0)),
                    Node::sharp(Point::new(4.0, 40.0)),
                ],
                true,
            )],
            FillRule::NonZero,
        );
        apply_object_to_layer(
            &mut canvas.layer_stack.layers[index],
            VectorObjectData::new(
                path,
                VectorStyle::filled(ColorValue::rgb(0.0, 0.0, 1.0)),
                AffineTransform::IDENTITY,
            ),
        );
        // A small picture on top of it all.
        let top = canvas.add_layer();
        let mark = vec![200u8; 6 * 6 * 4];
        let layer = &mut canvas.layer_stack.layers[top];
        layer.tiles = iai_raster::tile::TileMap::from_rgba(&mark, 6, 6);
        layer.width = 6;
        layer.height = 6;
        layer.offset = (50, 50);
        canvas.flatten_full();

        let pdf = build_snapshots_pdf(vec![canvas], 0, PrintMarks::none(), None).unwrap();
        let text = String::from_utf8_lossy(&pdf);
        // The picture is the overlay, with its alpha mask.
        assert!(text.contains("/Im1 Do"), "no overlay drawn");
        assert!(text.contains("/SMask"), "the overlay has no mask");
        // The square is a filled path, not pixels of the base image.
        assert!(text.contains(" re W n"));
        let content = text
            .split("stream\n")
            .find(|part| part.contains(" re W n"))
            .unwrap_or_default();
        assert!(content.contains(" l\n"), "no path drawn");
        assert!(
            content.find("/Im1 Do") > content.find(" l"),
            "the overlay is drawn after the vectors"
        );
    }

    /// The page's picture keeps only what is not paper: all paper, no
    /// picture (a white page-sized one made a vector PDF slow to zoom); a
    /// mark in a corner, just the mark, where it was; a photo, all of it.
    #[test]
    fn the_page_picture_keeps_only_what_is_not_paper() {
        let (w, h) = (40u32, 30u32);
        let white = vec![255u8; (w * h * 4) as usize];
        let page = encode_pdf_page(&white, w, h, 72.0).unwrap();
        assert_eq!(page.base, [0, 0, 0, 0]);
        let pdf = build_pdf_multipage_encoded(&[page], &[], PrintMarks::none(), None).unwrap();
        let text = String::from_utf8_lossy(&pdf);
        assert!(!text.contains("/Subtype /Image") && !text.contains("/Im0"));
        assert!(text.contains("1 1 1 rg"), "the paper is laid down white");

        let mut marked = white.clone();
        for (x, y) in [(30u32, 20u32), (33, 24)] {
            let i = ((y * w + x) * 4) as usize;
            marked[i..i + 4].copy_from_slice(&[200, 10, 10, 255]);
        }
        let page = encode_pdf_page(&marked, w, h, 72.0).unwrap();
        assert_eq!(page.base, [30, 20, 4, 5]);
        let pdf = build_pdf_with_vectors(&marked, w, h, 72.0, &[], &PrintLayout::default(), None)
            .unwrap();
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/Width 4 /Height 5"), "only the mark");
        assert!(text.contains("/Im0 Do"));

        let photo: Vec<u8> = (0..w * h)
            .flat_map(|i| [(i % 200) as u8, 90, 40, 255])
            .collect();
        assert_eq!(
            encode_pdf_page(&photo, w, h, 72.0).unwrap().base,
            [0, 0, w, h]
        );
    }

    /// A page whose picture is one solid colour (a red name plate under
    /// vector lettering) carries no picture: the colour is a filled rectangle,
    /// through the page's profile when it has one. One odd pixel keeps the
    /// picture.
    #[test]
    fn a_flat_coloured_page_is_a_rectangle_not_a_picture() {
        let (w, h) = (40u32, 20u32);
        let red: Vec<u8> = (0..w * h).flat_map(|_| [200u8, 16, 46, 255]).collect();
        let page = encode_pdf_page(&red, w, h, 72.0).unwrap();
        assert_eq!(page.flat, Some([200, 16, 46]));
        assert!(page.compressed_rgb.is_empty());
        let pdf = build_pdf_multipage_encoded(&[page], &[], PrintMarks::none(), None).unwrap();
        let text = String::from_utf8_lossy(&pdf);
        assert!(!text.contains("/Subtype /Image") && !text.contains("/Im0"));
        assert!(text.contains("0.7843 0.0627 0.1804 rg"), "{text}");
        assert!(
            text.contains("0.0000 0.0000 40.0000 20.0000 re f"),
            "{text}"
        );

        let icc = iai_color::cms::srgb_icc_bytes();
        let pdf =
            build_pdf_with_vectors(&red, w, h, 72.0, &[], &PrintLayout::default(), Some(&icc))
                .unwrap();
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/IaiBase [/ICCBased 6 0 R]"), "{text}");
        assert!(
            text.contains("/IaiBase cs 0.7843 0.0627 0.1804 sc"),
            "{text}"
        );
        assert!(!text.contains("/Im0"));
        let page = encode_pdf_page(&red, w, h, 72.0).unwrap();
        let pdf =
            build_pdf_multipage_encoded(&[page], &[], PrintMarks::none(), Some(&icc)).unwrap();
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/IaiBase [/ICCBased 6 0 R]"), "{text}");

        let mut odd = red.clone();
        odd[(5 * w as usize + 7) * 4] = 201;
        let page = encode_pdf_page(&odd, w, h, 72.0).unwrap();
        assert_eq!(page.flat, None);
        assert_eq!(page.base, [0, 0, w, h]);
    }

    /// A picture between two vector layers is drawn between them, cut to its
    /// pixels; both vectors stay paths.
    #[test]
    fn a_picture_between_vectors_is_drawn_between_them() {
        use iai_doc::vector::color::ColorValue;
        use iai_doc::vector::object::VectorObjectData;
        use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
        use iai_doc::vector::style::VectorStyle;
        use iai_geom::geometry::Point;
        use iai_geom::vector::affine::AffineTransform;
        use iai_vector::command_vector::apply_object_to_layer;

        let square = |x0: f32, y0: f32, x1: f32, y1: f32, rgb: (f32, f32, f32)| {
            VectorObjectData::new(
                PathData::new(
                    vec![Contour::new(
                        vec![
                            Node::sharp(Point::new(x0, y0)),
                            Node::sharp(Point::new(x1, y0)),
                            Node::sharp(Point::new(x1, y1)),
                            Node::sharp(Point::new(x0, y1)),
                        ],
                        true,
                    )],
                    FillRule::NonZero,
                ),
                VectorStyle::filled(ColorValue::rgb(rgb.0, rgb.1, rgb.2)),
                AffineTransform::IDENTITY,
            )
        };
        let mut canvas = crate::canvas::Canvas::from_rgba(vec![255; 64 * 64 * 4], 64, 64);
        let below = canvas.add_layer();
        apply_object_to_layer(
            &mut canvas.layer_stack.layers[below],
            square(4.0, 4.0, 30.0, 30.0, (0.0, 0.0, 1.0)),
        );
        let picture = canvas.add_layer();
        {
            let layer = &mut canvas.layer_stack.layers[picture];
            layer.tiles = iai_raster::tile::TileMap::from_rgba(&vec![180u8; 8 * 6 * 4], 8, 6);
            (layer.width, layer.height, layer.offset) = (8, 6, (20, 22));
        }
        let above = canvas.add_layer();
        apply_object_to_layer(
            &mut canvas.layer_stack.layers[above],
            square(24.0, 24.0, 50.0, 50.0, (0.0, 1.0, 0.0)),
        );
        canvas.flatten_full();

        let selection = collect_pdf_vectors_layered(&canvas);
        assert_eq!(selection.objects.len(), 2, "both squares stay paths");
        let picture_id = canvas.layer_stack.layers[picture].id;
        assert_eq!(
            selection.bands,
            vec![PdfPictureBand {
                layer_ids: vec![picture_id],
                after_objects: 1
            }]
        );
        let overlays = pdf_overlays(&canvas, &selection);
        assert_eq!(overlays.len(), 1);
        assert_eq!(overlays[0].rect, [20, 22, 8, 6], "only where it has pixels");
        // The base keeps the paper only: no square, no picture.
        let base = pdf_raster_base(&canvas, &selection);
        assert!(base.chunks_exact(4).all(|px| px == [255, 255, 255, 255]));

        let pdf = build_snapshots_pdf(vec![canvas], 0, PrintMarks::none(), None).unwrap();
        let text = String::from_utf8_lossy(&pdf);
        let content = text
            .split("stream\n")
            .find(|part| part.contains(" re W n"))
            .unwrap_or_default();
        let blue = content
            .find("0.0000 0.0000 1.0000 rg")
            .expect("blue square");
        let green = content
            .find("0.0000 1.0000 0.0000 rg")
            .expect("green square");
        let pic = content.find("/Im1 Do").expect("the picture");
        assert!(blue < pic && pic < green, "drawn bottom up: {content}");
        assert!(text.contains("/Width 8 /Height 6"), "the picture is 8 × 6");
    }

    /// M4.3: a picture placed under every vector (a generated
    /// illustration) goes in the PDF at its own pixels, drawn on the base
    /// before the vectors, not in the base at the page's.
    #[test]
    fn a_placed_picture_under_the_vectors_keeps_its_own_pixels() {
        use iai_doc::vector::color::ColorValue;
        use iai_doc::vector::object::VectorObjectData;
        use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
        use iai_doc::vector::style::VectorStyle;
        use iai_geom::geometry::Point;
        use iai_geom::vector::affine::AffineTransform;
        use iai_vector::command_vector::apply_object_to_layer;

        let mut canvas = crate::canvas::Canvas::from_rgba(vec![255; 64 * 64 * 4], 64, 64);
        let art = canvas.add_layer();
        let page_px = vec![90u8; 16 * 16 * 4];
        {
            let layer = &mut canvas.layer_stack.layers[art];
            layer.tiles = iai_raster::tile::TileMap::from_rgba(&page_px, 16, 16);
            (layer.width, layer.height, layer.offset) = (16, 16, (8, 8));
            layer.placed = Some(std::sync::Arc::new(iai_doc::placed_image::PlacedImage {
                rgba: vec![90u8; 64 * 64 * 4],
                width: 64,
                height: 64,
                rect: [0.0, 0.0, 16.0, 16.0],
                sig: iai_doc::placed_image::pixels_sig(&page_px, 16, 16),
            }));
        }
        let shape = canvas.add_layer();
        apply_object_to_layer(
            &mut canvas.layer_stack.layers[shape],
            VectorObjectData::new(
                PathData::new(
                    vec![Contour::new(
                        vec![
                            Node::sharp(Point::new(30.0, 30.0)),
                            Node::sharp(Point::new(60.0, 30.0)),
                            Node::sharp(Point::new(60.0, 60.0)),
                        ],
                        true,
                    )],
                    FillRule::NonZero,
                ),
                VectorStyle::filled(ColorValue::rgb(1.0, 0.0, 0.0)),
                AffineTransform::IDENTITY,
            ),
        );
        canvas.flatten_full();
        let art_id = canvas.layer_stack.layers[art].id;
        let selection = collect_pdf_vectors_layered(&canvas);
        assert_eq!(
            selection.bands,
            vec![PdfPictureBand {
                layer_ids: vec![art_id],
                after_objects: 0
            }]
        );
        let overlays = pdf_overlays(&canvas, &selection);
        assert_eq!(overlays.len(), 1);
        assert_eq!(
            (overlays[0].px_w, overlays[0].px_h),
            (64, 64),
            "its own pixels"
        );
        let base = pdf_raster_base(&canvas, &selection);
        assert!(base.chunks_exact(4).all(|px| px == [255, 255, 255, 255]));
        // Printing (not layered) keeps it in the base as before.
        let plain = collect_pdf_vectors(&canvas);
        assert!(plain.bands.is_empty());
    }

    /// 10/11 audit: a placed picture the page's left edge cuts is not left
    /// out of the PDF (nor moved right by its edge clamped to 0): the run
    /// goes in as its pixels show.
    #[test]
    fn a_placed_picture_cut_by_the_page_edge_stays_in_the_pdf() {
        use iai_doc::vector::color::ColorValue;
        use iai_doc::vector::object::VectorObjectData;
        use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
        use iai_doc::vector::style::VectorStyle;
        use iai_geom::geometry::Point;
        use iai_geom::vector::affine::AffineTransform;
        use iai_vector::command_vector::apply_object_to_layer;

        let mut canvas = crate::canvas::Canvas::from_rgba(vec![255; 64 * 64 * 4], 64, 64);
        let art = canvas.add_layer();
        let page_px = vec![90u8; 16 * 16 * 4];
        {
            let layer = &mut canvas.layer_stack.layers[art];
            layer.tiles = iai_raster::tile::TileMap::from_rgba(&page_px, 16, 16);
            (layer.width, layer.height, layer.offset) = (16, 16, (-4, 8));
            layer.placed = Some(std::sync::Arc::new(iai_doc::placed_image::PlacedImage {
                rgba: vec![90u8; 64 * 64 * 4],
                width: 64,
                height: 64,
                rect: [0.0, 0.0, 16.0, 16.0],
                sig: iai_doc::placed_image::pixels_sig(&page_px, 16, 16),
            }));
        }
        let shape = canvas.add_layer();
        apply_object_to_layer(
            &mut canvas.layer_stack.layers[shape],
            VectorObjectData::new(
                PathData::new(
                    vec![Contour::new(
                        vec![
                            Node::sharp(Point::new(30.0, 30.0)),
                            Node::sharp(Point::new(60.0, 30.0)),
                            Node::sharp(Point::new(60.0, 60.0)),
                        ],
                        true,
                    )],
                    FillRule::NonZero,
                ),
                VectorStyle::filled(ColorValue::rgb(1.0, 0.0, 0.0)),
                AffineTransform::IDENTITY,
            ),
        );
        canvas.flatten_full();
        let selection = collect_pdf_vectors_layered(&canvas);
        assert_eq!(selection.bands.len(), 1);
        let overlays = pdf_overlays(&canvas, &selection);
        assert_eq!(overlays.len(), 1, "still in the PDF");
        assert_eq!(overlays[0].rect, [0, 8, 12, 16], "where its pixels show");
    }

    #[test]
    fn promoted_path_is_removed_from_pdf_raster_base() {
        use iai_doc::vector::color::ColorValue;
        use iai_doc::vector::object::VectorObjectData;
        use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
        use iai_doc::vector::style::VectorStyle;
        use iai_geom::geometry::Point;
        use iai_geom::vector::affine::AffineTransform;
        use iai_vector::command_vector::apply_object_to_layer;

        let mut canvas = crate::canvas::Canvas::from_rgba(vec![255; 16 * 16 * 4], 16, 16);
        let index = canvas.add_layer();
        let path = PathData::new(
            vec![Contour::new(
                vec![
                    Node::sharp(Point::new(2.0, 2.0)),
                    Node::sharp(Point::new(14.0, 2.0)),
                    Node::sharp(Point::new(14.0, 14.0)),
                    Node::sharp(Point::new(2.0, 14.0)),
                ],
                true,
            )],
            FillRule::NonZero,
        );
        apply_object_to_layer(
            &mut canvas.layer_stack.layers[index],
            VectorObjectData::new(
                path,
                VectorStyle::filled(ColorValue::rgb(1.0, 0.0, 0.0)),
                AffineTransform::IDENTITY,
            ),
        );

        let full = canvas.export_flat();
        let selection = collect_pdf_vectors(&canvas);
        assert_eq!(selection.objects.len(), 1);
        let base = pdf_raster_base(&canvas, &selection);
        let center = ((8 * 16 + 8) * 4) as usize;
        assert!(
            full[center] > 200 && full[center + 1] < 30,
            "full canvas contains red Path"
        );
        assert_eq!(&base[center..center + 4], &[255, 255, 255, 255]);
    }

    #[test]
    fn gradient_fill_and_dashed_outline_are_native_pdf_vectors() {
        use iai_doc::vector::color::ColorValue;
        use iai_doc::vector::object::VectorObjectData;
        use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
        use iai_doc::vector::style::{
            DashPattern, Gradient, GradientKind, GradientStop, Paint, StrokeStyle, VectorStyle,
        };
        use iai_geom::geometry::Point;
        use iai_geom::vector::affine::AffineTransform;
        use iai_vector::command_vector::apply_object_to_layer;

        let mut gradient = Gradient::two_color(
            GradientKind::Radial,
            ColorValue::rgb(1.0, 0.0, 0.0),
            ColorValue::rgb(0.0, 0.0, 1.0),
            AffineTransform::translate(8.0, 8.0).then(&AffineTransform::scale(6.0, 3.0)),
        );
        gradient.stop_count = 3;
        gradient.stops[1] = GradientStop {
            offset: 0.4,
            color: ColorValue::rgb(0.0, 1.0, 0.0),
        };
        gradient.stops[2] = GradientStop {
            offset: 1.0,
            color: ColorValue::rgb(0.0, 0.0, 1.0),
        };
        let style = VectorStyle {
            fill: Paint::Gradient(gradient),
            stroke: Paint::Solid(ColorValue::BLACK),
            stroke_style: StrokeStyle {
                width: 2.0,
                dash: DashPattern::from_slice(&[3.0, 2.0], 1.0),
                ..StrokeStyle::default()
            },
            ..VectorStyle::default()
        };
        let path = PathData::new(
            vec![Contour::new(
                vec![
                    Node::sharp(Point::new(2.0, 2.0)),
                    Node::sharp(Point::new(14.0, 2.0)),
                    Node::sharp(Point::new(14.0, 14.0)),
                    Node::sharp(Point::new(2.0, 14.0)),
                ],
                true,
            )],
            FillRule::NonZero,
        );
        let mut canvas = crate::canvas::Canvas::from_rgba(vec![255; 16 * 16 * 4], 16, 16);
        let index = canvas.add_layer();
        apply_object_to_layer(
            &mut canvas.layer_stack.layers[index],
            VectorObjectData::new(path, style, AffineTransform::IDENTITY),
        );

        let selection = collect_pdf_vectors(&canvas);
        assert_eq!(selection.objects.len(), 1);
        assert!(selection.objects[0].fill_gradient.is_some());
        assert_eq!(selection.objects[0].stroke_dash, vec![3.0, 2.0]);
        let base = pdf_raster_base(&canvas, &selection);
        let pdf = build_pdf_with_vectors(
            &base,
            16,
            16,
            72.0,
            &selection.objects,
            &PrintLayout::default(),
            None,
        )
        .expect("gradient pdf");
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/ShadingType 3"));
        assert!(text.contains("/FunctionType 3"));
        assert!(text.contains("/IaiSh0 sh"));
        assert!(text.contains("[3.000 2.000] 1.000 d"));
        lopdf::Document::load_mem(&pdf).expect("valid PDF structure");
    }

    #[test]
    fn top_shape_does_not_force_path_below_it_into_pdf_raster() {
        use iai_doc::layer::LayerType;
        use iai_doc::shape::{ShapeData, ShapeKind};
        use iai_doc::vector::color::ColorValue;
        use iai_doc::vector::object::VectorObjectData;
        use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
        use iai_doc::vector::style::{Gradient, GradientKind, Paint, VectorStyle};
        use iai_geom::geometry::Point;
        use iai_geom::vector::affine::AffineTransform;
        use iai_vector::command_vector::apply_object_to_layer;

        let mut canvas = crate::canvas::Canvas::from_rgba(vec![255; 100 * 100 * 4], 100, 100);
        let path_index = canvas.add_layer();
        apply_object_to_layer(
            &mut canvas.layer_stack.layers[path_index],
            VectorObjectData::new(
                PathData::new(
                    vec![Contour::new(
                        vec![
                            Node::sharp(Point::new(10.0, 10.0)),
                            Node::sharp(Point::new(90.0, 10.0)),
                            Node::sharp(Point::new(50.0, 90.0)),
                        ],
                        true,
                    )],
                    FillRule::NonZero,
                ),
                VectorStyle::filled(ColorValue::rgb(1.0, 0.0, 0.0)),
                AffineTransform::IDENTITY,
            ),
        );
        let shape_index = canvas.add_layer();
        let (mut shape, offset) = ShapeData::from_canvas_span(
            ShapeKind::Rectangle,
            15.0,
            15.0,
            70.0,
            70.0,
            12.0,
            true,
            [0, 0, 0, 255],
            0.0,
            [0, 0, 0, 0],
        );
        shape.style.fill = Paint::Gradient(Gradient::two_color(
            GradientKind::Linear,
            ColorValue::rgb(0.0, 0.0, 0.0),
            ColorValue::rgb(0.0, 0.0, 1.0),
            AffineTransform::translate(shape.x0, shape.y0)
                .then(&AffineTransform::scale((shape.x1 - shape.x0).abs(), 1.0)),
        ));
        canvas.layer_stack.layers[shape_index].layer_type =
            LayerType::Vector(iai_doc::vector::object::VectorGeometry::Primitive(shape));
        canvas.layer_stack.layers[shape_index].offset = offset;

        let selection = collect_pdf_vectors(&canvas);
        assert_eq!(selection.objects.len(), 2);
        assert_eq!(selection.promoted_layer_ids.len(), 2);
        assert!(
            selection.objects[1].fill_gradient.is_some(),
            "primitive Shape gradient must stay native"
        );
        let base = pdf_raster_base(&canvas, &selection);
        let pdf = build_pdf_with_vectors(
            &base,
            100,
            100,
            72.0,
            &selection.objects,
            &PrintLayout::default(),
            None,
        )
        .expect("shape and path PDF");
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains(" rg\n"), "solid Path must stay native");
        assert!(
            text.contains("/ShadingType 2") && text.contains("/IaiSh1 sh"),
            "primitive Shape gradient must be emitted as native PDF shading"
        );
    }

    #[test]
    fn nonopaque_path_stays_in_pdf_raster_base() {
        use iai_doc::layer::LayerType;
        let mut canvas = crate::canvas::Canvas::new(4, 4);
        let index = canvas.add_layer();
        canvas.layer_stack.layers[index].opacity = 0.5;
        // A non-Path layer is enough to pin the conservative eligibility rule;
        // importantly, no layer id may be hidden from the raster base.
        assert!(matches!(
            canvas.layer_stack.layers[index].layer_type,
            LayerType::Raster
        ));
        let selection = collect_pdf_vectors(&canvas);
        assert!(selection.promoted_layer_ids.is_empty());
    }

    #[test]
    fn brush_stroke_promotes_as_closed_native_outline() {
        use iai_doc::vector::brush::BrushStroke;
        use iai_doc::vector::color::ColorValue;
        use iai_doc::vector::object::VectorObjectData;
        use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
        use iai_doc::vector::style::{LineCap, VectorStyle};
        use iai_geom::geometry::Point;
        use iai_geom::vector::affine::AffineTransform;
        use iai_vector::command_vector::apply_object_to_layer;

        let mut canvas = crate::canvas::Canvas::from_rgba(vec![255; 60 * 60 * 4], 60, 60);
        let index = canvas.add_layer();
        // Open centerline + uniform brush, painted by a solid fill.
        let centerline = PathData::new(
            vec![Contour::new(
                vec![
                    Node::sharp(Point::new(10.0, 30.0)),
                    Node::sharp(Point::new(50.0, 30.0)),
                ],
                false,
            )],
            FillRule::NonZero,
        );
        apply_object_to_layer(
            &mut canvas.layer_stack.layers[index],
            VectorObjectData::new_brush(
                centerline,
                VectorStyle::filled(ColorValue::rgb(0.0, 0.0, 0.0)),
                AffineTransform::IDENTITY,
                BrushStroke::uniform(8.0, LineCap::Round),
            ),
        );
        let selection = collect_pdf_vectors(&canvas);
        assert_eq!(selection.objects.len(), 1, "brush ribbon promoted natively");
        // The emitted path is the CLOSED expanded outline, not the open centerline.
        assert!(
            selection.objects[0].path.contours.iter().all(|c| c.closed),
            "emitted brush outline must be closed"
        );
        assert!(
            selection.objects[0].fill.is_some(),
            "ribbon filled natively"
        );
    }

    #[test]
    fn rgb_overprint_path_stays_in_raster_base() {
        use iai_doc::vector::color::ColorValue;
        use iai_doc::vector::object::VectorObjectData;
        use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
        use iai_doc::vector::style::VectorStyle;
        use iai_geom::geometry::Point;
        use iai_geom::vector::affine::AffineTransform;
        use iai_vector::command_vector::apply_object_to_layer;

        // Overprint is meaningful on separations, not on an additive RGB page, so
        // an RGB overprint object is left in the raster base (CMYK is promoted —
        // see cmyk_overprint_object_is_promoted_and_emits_extgstate).
        let mut style = VectorStyle::filled(ColorValue::rgb(1.0, 0.0, 0.0));
        style.fill_overprint = true;
        let path = PathData::new(
            vec![Contour::new(
                vec![
                    Node::sharp(Point::new(1.0, 1.0)),
                    Node::sharp(Point::new(7.0, 1.0)),
                    Node::sharp(Point::new(4.0, 7.0)),
                ],
                true,
            )],
            FillRule::NonZero,
        );
        let mut canvas = crate::canvas::Canvas::new(8, 8);
        let index = canvas.add_layer();
        apply_object_to_layer(
            &mut canvas.layer_stack.layers[index],
            VectorObjectData::new(path, style, AffineTransform::IDENTITY),
        );
        let selection = collect_pdf_vectors(&canvas);
        assert!(selection.objects.is_empty());
        assert!(selection.promoted_layer_ids.is_empty());
    }

    #[test]
    fn multipage_pdf_embeds_vector_path_operators() {
        use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
        use iai_geom::geometry::Point;

        // A 4×4 white RGB page with a filled red triangle drawn on top as vector.
        let rgba = vec![255u8; 4 * 4 * 4];
        let page = encode_pdf_page(&rgba, 4, 4, 72.0).expect("encode");
        let path = PathData::new(
            vec![Contour::new(
                vec![
                    Node::sharp(Point::new(0.0, 0.0)),
                    Node::sharp(Point::new(4.0, 0.0)),
                    Node::sharp(Point::new(2.0, 4.0)),
                ],
                true,
            )],
            FillRule::NonZero,
        );
        let obj = PdfVectorObject {
            clips: Vec::new(),
            path,
            fill: Some(PdfPaintColor::Rgb([1.0, 0.0, 0.0])),
            fill_gradient: None,
            stroke: None,
            stroke_width_px: 0.0,
            stroke_cap: iai_doc::vector::style::LineCap::Butt,
            stroke_join: iai_doc::vector::style::LineJoin::Miter,
            stroke_miter_limit: 4.0,
            stroke_dash: Vec::new(),
            stroke_dash_offset: 0.0,
            even_odd: false,
            fill_overprint: false,
            stroke_overprint: false,
            fill_alpha: 1.0,
            stroke_alpha: 1.0,
        };
        let pdf = build_pdf_multipage_encoded(&[page], &[vec![obj]], PrintMarks::none(), None)
            .expect("pdf");
        let text = String::from_utf8_lossy(&pdf);
        // The content stream is uncompressed, so the path operators are visible.
        assert!(text.contains(" m\n"), "vector moveto present");
        assert!(text.contains(" l\n"), "vector lineto present");
        assert!(
            text.contains("1.0000 0.0000 0.0000 rg"),
            "red fill colour set"
        );
        assert!(text.contains("f\nQ"), "nonzero fill operator present");
        // At most the page's own picture (none when it is all paper): the vector
        // overlay adds no image XObject.
        let images = pdf.windows(11).filter(|w| *w == b"FlateDecode").count();
        assert!(
            images <= 1,
            "vector overlay adds no image XObject: {images}"
        );
    }

    #[test]
    fn cmyk_page_gets_native_devicecmyk_vector_overlay() {
        use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
        use iai_geom::geometry::Point;

        // A DeviceCMYK ink page carries its vectors as native DeviceCMYK paths
        // (k operator), keeping the artwork crisp with no sRGB leak.
        // One pixel of ink, so the page keeps a picture.
        let mut ink = vec![0u8; 4 * 4 * 4];
        ink[3] = 60;
        let page = encode_pdf_page_cmyk(&ink, 4, 4, 72.0).expect("encode cmyk");
        let path = PathData::new(
            vec![Contour::new(
                vec![
                    Node::sharp(Point::new(0.0, 0.0)),
                    Node::sharp(Point::new(4.0, 0.0)),
                    Node::sharp(Point::new(2.0, 4.0)),
                ],
                true,
            )],
            FillRule::NonZero,
        );
        let obj = PdfVectorObject {
            clips: Vec::new(),
            path,
            fill: Some(PdfPaintColor::Cmyk([0.0, 1.0, 1.0, 0.0])),
            fill_gradient: None,
            stroke: None,
            stroke_width_px: 0.0,
            stroke_cap: iai_doc::vector::style::LineCap::Butt,
            stroke_join: iai_doc::vector::style::LineJoin::Miter,
            stroke_miter_limit: 4.0,
            stroke_dash: Vec::new(),
            stroke_dash_offset: 0.0,
            even_odd: false,
            fill_overprint: false,
            stroke_overprint: false,
            fill_alpha: 1.0,
            stroke_alpha: 1.0,
        };
        let pdf = build_pdf_multipage_encoded(&[page], &[vec![obj]], PrintMarks::none(), None)
            .expect("pdf");
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/DeviceCMYK"), "ink page is DeviceCMYK");
        assert!(
            text.contains(" k\n"),
            "vector fill uses the DeviceCMYK k operator"
        );
        assert!(
            !text.contains(" rg\n"),
            "no sRGB fill leaks onto a CMYK page"
        );
    }

    #[test]
    fn build_pdf_multipage_can_embed_icc() {
        let a = vec![10u8; 8 * 8 * 4];
        let icc = iai_color::cms::srgb_icc_bytes();
        let pages = [MultiPageInput {
            rgba: &a,
            w: 8,
            h: 8,
            dpi: 72.0,
        }];
        let pdf = build_pdf_multipage(&pages, Some(&icc)).expect("pdf");
        assert!(pdf.windows(8).any(|w| w == b"ICCBased"), "missing ICCBased");
    }

    #[test]
    fn build_pdf_with_icc_is_color_managed() {
        let rgba = vec![128u8; 8 * 8 * 4];
        let icc = iai_color::cms::srgb_icc_bytes();
        let layout = PrintLayout {
            intent: RenderIntent::RelativeColorimetric,
            ..Default::default()
        };
        let pdf = build_pdf(&rgba, 8, 8, 72.0, &layout, Some(&icc)).expect("pdf");
        assert!(pdf.windows(8).any(|w| w == b"ICCBased"), "missing ICCBased");
        let intent = b"RelativeColorimetric";
        assert!(
            pdf.windows(intent.len()).any(|w| w == intent),
            "missing rendering intent"
        );
    }

    #[test]
    fn cmyk_pdf_page_uses_devicecmyk_and_drops_printer_icc() {
        use std::io::Read;

        let cmyk: Vec<u8> = (0..2 * 2 * 4).map(|i| (i * 13) as u8).collect();
        let page = encode_pdf_page_cmyk(&cmyk, 2, 2, 72.0).expect("encode");
        let icc = iai_color::cms::srgb_icc_bytes();
        let pdf = build_pdf_encoded(&page, &PrintLayout::default(), Some(&icc)).expect("pdf");
        let text = String::from_utf8_lossy(&pdf);
        assert!(
            text.contains("/ColorSpace /DeviceCMYK"),
            "ink page must be DeviceCMYK"
        );
        assert!(
            !pdf.windows(8).any(|w| w == b"ICCBased"),
            "an RGB printer profile must not tag an ink page"
        );
        // The embedded stream is the raw ink bytes, losslessly.
        let mut decoded = Vec::new();
        flate2::read::ZlibDecoder::new(page.compressed_rgb.as_slice())
            .read_to_end(&mut decoded)
            .expect("decompress");
        assert_eq!(decoded, cmyk);
    }

    #[test]
    fn cmyk_pdf_page_embeds_matching_cmyk_profile() {
        // A CMYK page given a CMYK profile tags the ink as ICCBased(N=4) and
        // declares it as the page output intent, so a colour-managed viewer/press
        // renders the same colours the app previews (this is the CMYK-export fix).
        let cmyk: Vec<u8> = (0..2 * 2 * 4).map(|i| (i * 7) as u8).collect();
        let page = encode_pdf_page_cmyk(&cmyk, 2, 2, 72.0).expect("encode");
        let icc = iai_color::cms::generic_cmyk_icc_bytes();
        assert!(
            !icc.is_empty(),
            "synthesized CMYK profile must be available"
        );
        let pdf = build_pdf_encoded(&page, &PrintLayout::default(), Some(icc)).expect("pdf");
        let text = String::from_utf8_lossy(&pdf);
        assert!(
            text.contains("/ColorSpace [/ICCBased 6 0 R]"),
            "ink image must be tagged with the embedded CMYK profile"
        );
        assert!(
            text.contains("/N 4 /Alternate /DeviceCMYK"),
            "embedded profile object must be 4-component CMYK"
        );
        assert!(
            text.contains("/OutputIntents"),
            "page must declare the CMYK output intent"
        );
    }

    #[test]
    fn cmyk_pdf_page_rejects_short_buffer() {
        assert!(encode_pdf_page_cmyk(&[0u8; 15], 2, 2, 72.0).is_err());
        assert!(encode_pdf_page_cmyk(&[], 0, 2, 72.0).is_err());
    }

    #[test]
    fn multipage_mixed_pages_keep_per_page_colorspace() {
        let rgb_page = encode_pdf_page(&[10u8; 8 * 8 * 4], 8, 8, 72.0).expect("rgb");
        let ink_page = encode_pdf_page_cmyk(&[20u8; 8 * 8 * 4], 8, 8, 72.0).expect("ink");
        let icc = iai_color::cms::srgb_icc_bytes();
        let pdf =
            build_pdf_multipage_encoded(&[rgb_page, ink_page], &[], PrintMarks::none(), Some(&icc))
                .expect("pdf");
        let text = String::from_utf8_lossy(&pdf);
        assert!(
            text.contains("/ColorSpace [/ICCBased"),
            "RGB page keeps the shared ICC colour space"
        );
        assert!(
            text.contains("/ColorSpace /DeviceCMYK"),
            "ink page is DeviceCMYK"
        );
        assert!(pdf.ends_with(b"%%EOF\n"), "missing EOF");
    }

    #[test]
    fn multipage_all_ink_pages_skip_unused_icc_object() {
        let ink_page = encode_pdf_page_cmyk(&[20u8; 8 * 8 * 4], 8, 8, 72.0).expect("ink");
        let icc = iai_color::cms::srgb_icc_bytes();
        let pdf = build_pdf_multipage_encoded(&[ink_page], &[], PrintMarks::none(), Some(&icc))
            .expect("pdf");
        assert!(
            !pdf.windows(8).any(|w| w == b"ICCBased"),
            "no RGB page references the ICC object, so it must not be embedded"
        );
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/ColorSpace /DeviceCMYK"));
        assert!(pdf.ends_with(b"%%EOF\n"), "missing EOF");
    }

    #[test]
    fn pdf_paint_color_emits_devicecmyk_operators() {
        assert_eq!(
            PdfPaintColor::Rgb([1.0, 0.0, 0.0]).fill_op(),
            "1.0000 0.0000 0.0000 rg\n"
        );
        assert_eq!(
            PdfPaintColor::Cmyk([0.0, 0.0, 0.0, 1.0]).fill_op(),
            "0.0000 0.0000 0.0000 1.0000 k\n"
        );
        assert_eq!(
            PdfPaintColor::Cmyk([0.1, 0.2, 0.3, 0.4]).stroke_op(),
            "0.1000 0.2000 0.3000 0.4000 K\n"
        );
    }

    /// A CMYK document keeps its vector artwork as native DeviceCMYK paths, and a
    /// CMYK-authored pure black stays pure K (verbatim, never round-tripped
    /// through RGB) all the way to the promoted PDF colour.
    #[test]
    fn cmyk_document_promotes_vectors_with_verbatim_process_ink() {
        use crate::canvas::CmykProfile;
        use iai_doc::vector::color::ColorValue;
        use iai_doc::vector::object::VectorObjectData;
        use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
        use iai_doc::vector::style::VectorStyle;
        use iai_geom::geometry::Point;
        use iai_geom::vector::affine::AffineTransform;
        use iai_vector::command_vector::apply_object_to_layer;

        let mut canvas = crate::canvas::Canvas::from_rgba(vec![255; 32 * 32 * 4], 32, 32);
        canvas
            .convert_to_cmyk(CmykProfile::Naive)
            .expect("convert to CMYK");
        let index = canvas.add_layer();
        let path = PathData::new(
            vec![Contour::new(
                vec![
                    Node::sharp(Point::new(4.0, 4.0)),
                    Node::sharp(Point::new(28.0, 4.0)),
                    Node::sharp(Point::new(28.0, 28.0)),
                    Node::sharp(Point::new(4.0, 28.0)),
                ],
                true,
            )],
            FillRule::NonZero,
        );
        apply_object_to_layer(
            &mut canvas.layer_stack.layers[index],
            VectorObjectData::new(
                path,
                VectorStyle::filled(ColorValue::cmyk(0.0, 0.0, 0.0, 1.0)),
                AffineTransform::IDENTITY,
            ),
        );

        let selection = collect_pdf_vectors(&canvas);
        assert_eq!(
            selection.objects.len(),
            1,
            "the top CMYK vector is promoted"
        );
        match selection.objects[0].fill {
            Some(PdfPaintColor::Cmyk([c, m, y, k])) => {
                assert!(
                    c == 0.0 && m == 0.0 && y == 0.0 && k >= 0.999,
                    "pure K must stay pure K, got {c},{m},{y},{k}"
                );
            }
            other => panic!("expected a DeviceCMYK fill, got {other:?}"),
        }
    }

    /// The DeviceCMYK ink base drops the promoted vector layers so they aren't
    /// painted twice (once baked, once as the native path on top).
    #[test]
    fn pdf_ink_base_excludes_promoted_layers() {
        use crate::canvas::CmykProfile;

        // Red → M+Y ink; a single ink-exact raster layer.
        let mut canvas = crate::canvas::Canvas::from_rgba(vec![255, 0, 0, 255], 1, 1);
        canvas
            .convert_to_cmyk(CmykProfile::Naive)
            .expect("convert to CMYK");
        let layer_id = canvas.layer_stack.layers[0].id;

        let none = PdfVectorSelection::empty();
        assert_eq!(
            pdf_ink_base(&canvas, &none).expect("ink base")[..4],
            [0, 255, 255, 0],
            "with nothing promoted the base carries the red ink"
        );

        let promoted = PdfVectorSelection {
            promoted_layer_ids: vec![layer_id],
            ..PdfVectorSelection::empty()
        };
        assert_eq!(
            pdf_ink_base(&canvas, &promoted).expect("ink base")[..4],
            [0, 0, 0, 0],
            "the only layer is promoted, so the base is bare paper"
        );
    }

    /// End to end: a CMYK page carries both the DeviceCMYK raster base and native
    /// On a CMYK page too, a picture between two vector layers is drawn
    /// between them, in ink with its coverage for a mask; both stay paths.
    #[test]
    fn a_cmyk_picture_between_vectors_is_drawn_between_them_in_ink() {
        use crate::canvas::CmykProfile;
        use iai_doc::vector::color::ColorValue;
        use iai_doc::vector::object::VectorObjectData;
        use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
        use iai_doc::vector::style::VectorStyle;
        use iai_geom::geometry::Point;
        use iai_geom::vector::affine::AffineTransform;
        use iai_vector::command_vector::apply_object_to_layer;

        let square = |x0: f32, x1: f32| {
            VectorObjectData::new(
                PathData::new(
                    vec![Contour::new(
                        vec![
                            Node::sharp(Point::new(x0, x0)),
                            Node::sharp(Point::new(x1, x0)),
                            Node::sharp(Point::new(x1, x1)),
                            Node::sharp(Point::new(x0, x1)),
                        ],
                        true,
                    )],
                    FillRule::NonZero,
                ),
                VectorStyle::filled(ColorValue::rgb(0.0, 0.0, 0.0)),
                AffineTransform::IDENTITY,
            )
        };
        let mut canvas = crate::canvas::Canvas::from_rgba(vec![255; 48 * 48 * 4], 48, 48);
        canvas
            .convert_to_cmyk(CmykProfile::Naive)
            .expect("convert to CMYK");
        let below = canvas.add_layer();
        apply_object_to_layer(&mut canvas.layer_stack.layers[below], square(4.0, 20.0));
        let picture = canvas.add_layer();
        let converter = canvas.cmyk_converter().expect("converter");
        {
            let layer = &mut canvas.layer_stack.layers[picture];
            let mut tiles =
                iai_raster::tile::TileMap::from_rgba(&[10u8, 120, 200, 255].repeat(6 * 5), 6, 5);
            tiles.encode_ink_from_mirror(&converter);
            layer.tiles = tiles;
            (layer.width, layer.height, layer.offset) = (6, 5, (16, 18));
        }
        let above = canvas.add_layer();
        apply_object_to_layer(&mut canvas.layer_stack.layers[above], square(18.0, 40.0));

        let selection = collect_pdf_vectors_layered(&canvas);
        assert_eq!(selection.objects.len(), 2, "both squares stay paths");
        assert_eq!(selection.bands.len(), 1);
        let overlays = pdf_ink_overlays(&canvas, &selection).expect("ink-exact");
        assert_eq!(overlays.len(), 1);
        assert_eq!(overlays[0].rect, [16, 18, 6, 5]);
        let alpha = overlays[0].cmyk_alpha.as_ref().expect("ink with a mask");
        assert!(alpha.iter().all(|&a| a == 255));
        let base = pdf_ink_base(&canvas, &selection).expect("ink base");
        assert!(
            base.iter().all(|&v| v == 0),
            "the picture is not in the base"
        );

        let page = encode_pdf_page_cmyk(&base, 48, 48, 72.0)
            .unwrap()
            .with_overlays(overlays);
        let pdf = build_pdf_encoded_with_vectors(
            &page,
            &selection.objects,
            &PrintLayout::default(),
            None,
        )
        .unwrap();
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/Width 6 /Height 5 /ColorSpace /DeviceCMYK /SMask"));
        let content = text
            .split("stream\n")
            .find(|part| part.contains(" re W n"))
            .unwrap_or_default();
        let pic = content.find("/Im1 Do").expect("the picture");
        let fills: Vec<usize> = content.match_indices("\nf\n").map(|(i, _)| i).collect();
        assert_eq!(fills.len(), 2, "{content}");
        assert!(fills[0] < pic && pic < fills[1], "drawn bottom up");
    }

    /// CMYK vector paths (k/K operators), never sRGB (rg/RG).
    #[test]
    fn cmyk_vector_pdf_uses_devicecmyk_operators() {
        use crate::canvas::CmykProfile;
        use iai_doc::vector::color::ColorValue;
        use iai_doc::vector::object::VectorObjectData;
        use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
        use iai_doc::vector::style::VectorStyle;
        use iai_geom::geometry::Point;
        use iai_geom::vector::affine::AffineTransform;
        use iai_vector::command_vector::apply_object_to_layer;

        let mut canvas = crate::canvas::Canvas::from_rgba(vec![255; 24 * 24 * 4], 24, 24);
        canvas
            .convert_to_cmyk(CmykProfile::Naive)
            .expect("convert to CMYK");
        let index = canvas.add_layer();
        apply_object_to_layer(
            &mut canvas.layer_stack.layers[index],
            VectorObjectData::new(
                PathData::new(
                    vec![Contour::new(
                        vec![
                            Node::sharp(Point::new(3.0, 3.0)),
                            Node::sharp(Point::new(21.0, 3.0)),
                            Node::sharp(Point::new(21.0, 21.0)),
                            Node::sharp(Point::new(3.0, 21.0)),
                        ],
                        true,
                    )],
                    FillRule::NonZero,
                ),
                VectorStyle::filled(ColorValue::cmyk(0.0, 1.0, 1.0, 0.0)),
                AffineTransform::IDENTITY,
            ),
        );

        let selection = collect_pdf_vectors(&canvas);
        let ink = pdf_ink_base(&canvas, &selection).expect("ink base");
        let page = encode_pdf_page_cmyk(&ink, 24, 24, 72.0).expect("cmyk page");
        let pdf = build_pdf_encoded_with_vectors(
            &page,
            &selection.objects,
            &PrintLayout::default(),
            None,
        )
        .expect("cmyk vector pdf");
        let text = String::from_utf8_lossy(&pdf);
        // The square is a vector and the rest paper: no picture, and paper is
        // no ink, so nothing is laid down for it.
        assert!(
            !text.contains("/Subtype /Image"),
            "a page all paper has no picture"
        );
        assert!(!text.contains("0 0 0 0 k"), "no ink laid down for paper");
        assert!(
            text.contains(" k\n"),
            "vector fill uses the DeviceCMYK k operator"
        );
        assert!(
            !text.contains(" rg\n"),
            "no sRGB fill leaks onto a CMYK page"
        );
    }

    /// A gradient-filled vector on a CMYK page is emitted as a native DeviceCMYK
    /// axial shading (4-component function), not baked into the ink raster.
    #[test]
    fn cmyk_gradient_fill_is_a_native_devicecmyk_shading() {
        use crate::canvas::CmykProfile;
        use iai_doc::vector::color::ColorValue;
        use iai_doc::vector::object::VectorObjectData;
        use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
        use iai_doc::vector::style::{Gradient, GradientKind, Paint, VectorStyle};
        use iai_geom::geometry::Point;
        use iai_geom::vector::affine::AffineTransform;
        use iai_vector::command_vector::apply_object_to_layer;

        let mut canvas = crate::canvas::Canvas::from_rgba(vec![255; 24 * 24 * 4], 24, 24);
        canvas
            .convert_to_cmyk(CmykProfile::Naive)
            .expect("convert to CMYK");
        let index = canvas.add_layer();
        // A linear gradient from cyan to magenta filling a square.
        let gradient = Gradient::two_color(
            GradientKind::Linear,
            ColorValue::cmyk(1.0, 0.0, 0.0, 0.0),
            ColorValue::cmyk(0.0, 1.0, 0.0, 0.0),
            AffineTransform::IDENTITY,
        );
        let mut style = VectorStyle::filled(ColorValue::cmyk(1.0, 0.0, 0.0, 0.0));
        style.fill = Paint::Gradient(gradient);
        apply_object_to_layer(
            &mut canvas.layer_stack.layers[index],
            VectorObjectData::new(
                PathData::new(
                    vec![Contour::new(
                        vec![
                            Node::sharp(Point::new(3.0, 3.0)),
                            Node::sharp(Point::new(21.0, 3.0)),
                            Node::sharp(Point::new(21.0, 21.0)),
                            Node::sharp(Point::new(3.0, 21.0)),
                        ],
                        true,
                    )],
                    FillRule::NonZero,
                ),
                style,
                AffineTransform::IDENTITY,
            ),
        );

        let selection = collect_pdf_vectors(&canvas);
        assert!(
            selection.objects.iter().any(|o| o.fill_gradient.is_some()),
            "the CMYK gradient object is promoted, not baked into the raster"
        );
        let ink = pdf_ink_base(&canvas, &selection).expect("ink base");
        let page = encode_pdf_page_cmyk(&ink, 24, 24, 72.0).expect("cmyk page");
        let pdf = build_pdf_encoded_with_vectors(
            &page,
            &selection.objects,
            &PrintLayout::default(),
            None,
        )
        .expect("cmyk gradient pdf");
        let text = String::from_utf8_lossy(&pdf);
        assert!(
            text.contains("/ShadingType 2") && text.contains("/IaiSh0 sh"),
            "an axial shading is painted"
        );
        assert!(
            text.contains("/ColorSpace /DeviceCMYK /Coords"),
            "the shading colour space is DeviceCMYK: {text}"
        );
        // A 4-component CMYK stop colour appears in the shading function.
        assert!(
            text.contains("/C0 [1.00000 0.00000 0.00000 0.00000]"),
            "the cyan stop is a 4-component DeviceCMYK sample"
        );
    }

    /// A translucent solid fill stays a native PDF path painted under a `/ca`
    /// transparency ExtGState, instead of being flattened into the raster.
    #[test]
    fn translucent_vector_is_native_with_a_ca_extgstate() {
        use iai_doc::vector::color::ColorValue;
        use iai_doc::vector::object::VectorObjectData;
        use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
        use iai_doc::vector::style::VectorStyle;
        use iai_geom::geometry::Point;
        use iai_geom::vector::affine::AffineTransform;
        use iai_vector::command_vector::apply_object_to_layer;

        let mut canvas = crate::canvas::Canvas::from_rgba(vec![255; 24 * 24 * 4], 24, 24);
        let index = canvas.add_layer();
        // A half-transparent red square.
        let fill = ColorValue::Rgb {
            r: 1.0,
            g: 0.0,
            b: 0.0,
            a: 0.5,
        };
        apply_object_to_layer(
            &mut canvas.layer_stack.layers[index],
            VectorObjectData::new(
                PathData::new(
                    vec![Contour::new(
                        vec![
                            Node::sharp(Point::new(3.0, 3.0)),
                            Node::sharp(Point::new(21.0, 3.0)),
                            Node::sharp(Point::new(21.0, 21.0)),
                            Node::sharp(Point::new(3.0, 21.0)),
                        ],
                        true,
                    )],
                    FillRule::NonZero,
                ),
                VectorStyle::filled(fill),
                AffineTransform::IDENTITY,
            ),
        );

        let selection = collect_pdf_vectors(&canvas);
        assert!(
            selection
                .objects
                .iter()
                .any(|o| (o.fill_alpha - 0.5).abs() < 1e-3),
            "the translucent fill is promoted as native with alpha 0.5"
        );
        let base = pdf_raster_base(&canvas, &selection);
        let page = encode_pdf_page(&base, 24, 24, 72.0).expect("page");
        let pdf = build_pdf_encoded_with_vectors(
            &page,
            &selection.objects,
            &PrintLayout::default(),
            None,
        )
        .expect("pdf");
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/ExtGState"), "an ExtGState is declared");
        assert!(text.contains("/ca 0.500"), "half-alpha /ca emitted: {text}");
        assert!(text.contains("/IaiGS0 gs"), "the object references the gs");
    }

    #[test]
    fn pdf_extgstate_resources_lists_only_used_overprint_states() {
        use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
        use iai_geom::geometry::Point;

        let tri = || {
            PathData::new(
                vec![Contour::new(
                    vec![
                        Node::sharp(Point::new(0.0, 0.0)),
                        Node::sharp(Point::new(4.0, 0.0)),
                        Node::sharp(Point::new(2.0, 4.0)),
                    ],
                    true,
                )],
                FillRule::NonZero,
            )
        };
        let base = PdfVectorObject {
            clips: Vec::new(),
            path: tri(),
            fill: Some(PdfPaintColor::Cmyk([0.0, 0.0, 0.0, 1.0])),
            fill_gradient: None,
            stroke: None,
            stroke_width_px: 0.0,
            stroke_cap: iai_doc::vector::style::LineCap::Butt,
            stroke_join: iai_doc::vector::style::LineJoin::Miter,
            stroke_miter_limit: 4.0,
            stroke_dash: Vec::new(),
            stroke_dash_offset: 0.0,
            even_odd: false,
            fill_overprint: false,
            stroke_overprint: false,
            fill_alpha: 1.0,
            stroke_alpha: 1.0,
        };
        // Nothing overprints → no ExtGState resource.
        assert!(pdf_extgstate_resources(&[base.clone()]).is_empty());

        // A fill-overprint object references a single overprint state.
        let mut fill_op = base.clone();
        fill_op.fill_overprint = true;
        let res = pdf_extgstate_resources(&[fill_op]);
        assert!(res.contains("/IaiGS0"), "an overprint state present: {res}");
        assert!(res.contains("/op true"));
        assert!(res.contains("/OPM 1"));
        assert!(!res.contains("/IaiGS1"), "only one state is emitted: {res}");

        // A fill overprint flag with no visible fill draws nothing to overprint.
        let mut ghost = base;
        ghost.fill = None;
        ghost.fill_overprint = true;
        assert!(pdf_extgstate_resources(&[ghost]).is_empty());
    }

    /// A CMYK document with an overprint fill promotes the object AND carries the
    /// overprint flag through, so the writer can emit the ExtGState.
    #[test]
    fn cmyk_overprint_object_is_promoted_and_emits_extgstate() {
        use crate::canvas::CmykProfile;
        use iai_doc::vector::color::ColorValue;
        use iai_doc::vector::object::VectorObjectData;
        use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
        use iai_doc::vector::style::VectorStyle;
        use iai_geom::geometry::Point;
        use iai_geom::vector::affine::AffineTransform;
        use iai_vector::command_vector::apply_object_to_layer;

        let mut canvas = crate::canvas::Canvas::from_rgba(vec![255; 24 * 24 * 4], 24, 24);
        canvas
            .convert_to_cmyk(CmykProfile::Naive)
            .expect("convert to CMYK");
        let index = canvas.add_layer();
        let mut style = VectorStyle::filled(ColorValue::cmyk(0.0, 0.0, 0.0, 1.0));
        style.fill_overprint = true;
        apply_object_to_layer(
            &mut canvas.layer_stack.layers[index],
            VectorObjectData::new(
                PathData::new(
                    vec![Contour::new(
                        vec![
                            Node::sharp(Point::new(3.0, 3.0)),
                            Node::sharp(Point::new(21.0, 3.0)),
                            Node::sharp(Point::new(21.0, 21.0)),
                            Node::sharp(Point::new(3.0, 21.0)),
                        ],
                        true,
                    )],
                    FillRule::NonZero,
                ),
                style,
                AffineTransform::IDENTITY,
            ),
        );

        let selection = collect_pdf_vectors(&canvas);
        assert_eq!(
            selection.objects.len(),
            1,
            "overprint object is still promoted"
        );
        assert!(
            selection.objects[0].fill_overprint,
            "the fill overprint flag reaches the PDF object"
        );

        let ink = pdf_ink_base(&canvas, &selection).expect("ink base");
        let page = encode_pdf_page_cmyk(&ink, 24, 24, 72.0).expect("cmyk page");
        let pdf = build_pdf_encoded_with_vectors(
            &page,
            &selection.objects,
            &PrintLayout::default(),
            None,
        )
        .expect("cmyk overprint pdf");
        let text = String::from_utf8_lossy(&pdf);
        assert!(
            text.contains("/ExtGState"),
            "page declares an ExtGState resource"
        );
        assert!(text.contains("/OPM 1"), "standard overprint mode set");
        assert!(
            text.contains("/IaiGS0 gs\n"),
            "overprint state applied to the object"
        );
    }

    #[test]
    fn export_pdf_layout_enlarges_page_only_when_marks_are_active() {
        // Marks off => byte-identical to a plain export (page == document).
        let plain = export_pdf_layout(PrintMarks::none(), 600, 400, 72.0);
        assert_eq!(plain, PrintLayout::default());
        assert!(plain.page_points.is_none());

        // Marks on => page enlarged by the marks margin on every side, artwork
        // centred, marks carried through.
        let marks = PrintMarks {
            bleed_mm: 3.0,
            crop_marks: true,
            registration_marks: true,
        };
        let l = export_pdf_layout(marks, 600, 400, 72.0);
        let (aw, ah) = document_page_points(600, 400, 72.0);
        let (pw, ph) = l.page_points.expect("enlarged page");
        assert!((pw - (aw + 2.0 * MARKS_PAGE_MARGIN_PT)).abs() < 1e-3);
        assert!((ph - (ah + 2.0 * MARKS_PAGE_MARGIN_PT)).abs() < 1e-3);
        assert!(l.center);
        assert_eq!(l.marks, marks);
        // The artwork is inset by the margin, so crop/registration marks (which
        // reach ~17 pt outside the artwork) stay on the page.
        let (dw, dh, tx, ty) = placement(&l, 600, 400, 72.0);
        assert!((tx - MARKS_PAGE_MARGIN_PT).abs() < 0.5);
        assert!((ty - MARKS_PAGE_MARGIN_PT).abs() < 0.5);
        assert!(tx + dw <= pw - MARKS_PAGE_MARGIN_PT + 0.5);
        assert!(ty + dh <= ph - MARKS_PAGE_MARGIN_PT + 0.5);
    }

    #[test]
    fn multipage_export_adds_trim_box_and_marks_only_when_requested() {
        let rgba = vec![200u8; 8 * 8 * 4];
        let marks = PrintMarks {
            bleed_mm: 2.0,
            crop_marks: true,
            registration_marks: true,
        };
        let page = encode_pdf_page(&rgba, 8, 8, 72.0).expect("encode");
        let pdf = build_pdf_multipage_encoded(&[page], &[], marks, None).expect("pdf");
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/TrimBox"), "press page must carry a TrimBox");
        assert!(
            text.contains("/BleedBox"),
            "press page must carry a BleedBox"
        );

        // Marks off => no boxes, matching the pre-marks output.
        let plain_page = encode_pdf_page(&rgba, 8, 8, 72.0).expect("encode");
        let plain =
            build_pdf_multipage_encoded(&[plain_page], &[], PrintMarks::none(), None).expect("pdf");
        assert!(!String::from_utf8_lossy(&plain).contains("/TrimBox"));
    }

    #[test]
    fn marks_trim_box_insets_by_bleed() {
        // No bleed → the trim box equals the bleed box (the artwork).
        assert_eq!(
            marks_trim_box(10.0, 20.0, 100.0, 80.0, 0.0),
            (10.0, 20.0, 110.0, 100.0)
        );
        // 25.4 mm = 72 pt inset on every side.
        let (x0, y0, x1, y1) = marks_trim_box(0.0, 0.0, 300.0, 300.0, 25.4);
        assert!((x0 - 72.0).abs() < 0.01 && (y0 - 72.0).abs() < 0.01);
        assert!((x1 - 228.0).abs() < 0.01 && (y1 - 228.0).abs() < 0.01);
        // An absurd bleed clamps so the trim never crosses the centre.
        let (x0, _, x1, _) = marks_trim_box(0.0, 0.0, 100.0, 100.0, 1000.0);
        assert!((0.0..=1.0).contains(&(x1 - x0)));
    }

    #[test]
    fn append_print_marks_draws_crop_and_registration_in_registration_colour() {
        // CMYK page: registration colour is all-ink so marks hit every plate.
        let mut cmyk = String::new();
        append_print_marks(
            &mut cmyk,
            50.0,
            50.0,
            120.0,
            90.0,
            &PrintMarks {
                bleed_mm: 3.0,
                crop_marks: true,
                registration_marks: true,
            },
            true,
        );
        assert!(
            cmyk.contains("1 1 1 1 K"),
            "registration ink on CMYK: {cmyk}"
        );
        assert!(cmyk.contains(" l\nS\n"), "crop mark line stroked");
        assert!(cmyk.contains(" c\n"), "registration circle arcs present");

        // RGB page: registration marks fall back to black.
        let mut rgb = String::new();
        append_print_marks(
            &mut rgb,
            0.0,
            0.0,
            100.0,
            100.0,
            &PrintMarks {
                bleed_mm: 0.0,
                crop_marks: true,
                registration_marks: false,
            },
            false,
        );
        assert!(rgb.contains("0 0 0 RG"), "black marks on RGB");
        assert!(
            !rgb.contains(" c\n"),
            "no registration circle when disabled"
        );

        // Nothing to draw when marks are off.
        let mut off = String::new();
        append_print_marks(&mut off, 0.0, 0.0, 100.0, 100.0, &PrintMarks::none(), true);
        assert!(off.is_empty());
    }

    #[test]
    fn print_marks_write_trim_and_bleed_boxes() {
        let rgba = vec![255u8; 4 * 4 * 4];
        let layout = PrintLayout {
            page_points: Some((300.0, 300.0)),
            marks: PrintMarks {
                bleed_mm: 2.0,
                crop_marks: true,
                registration_marks: true,
            },
            ..Default::default()
        };
        let pdf = build_pdf(&rgba, 4, 4, 72.0, &layout, None).expect("pdf");
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/TrimBox ["), "trim box tagged for the press");
        assert!(
            text.contains("/BleedBox ["),
            "bleed box tagged for the press"
        );

        // Default layout (marks off) leaves the page exactly as before.
        let plain = build_pdf(&rgba, 4, 4, 72.0, &PrintLayout::default(), None).expect("pdf");
        let plain = String::from_utf8_lossy(&plain);
        assert!(!plain.contains("/TrimBox"), "no press boxes without marks");
    }

    #[test]
    fn pdf_name_escape_encodes_spaces_and_specials() {
        assert_eq!(pdf_name_escape("PANTONE 185 C"), "/PANTONE#20185#20C");
        assert_eq!(pdf_name_escape("Silver"), "/Silver");
        assert_eq!(pdf_name_escape(""), "/Spot");
    }

    /// A spot-filled object exports as a PDF `Separation` colour space (its own
    /// plate) rather than being folded into process, on an RGB or CMYK page.
    #[test]
    fn spot_object_exports_as_a_separation_colour_space() {
        use iai_doc::vector::color::ColorValue;
        use iai_doc::vector::object::VectorObjectData;
        use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
        use iai_doc::vector::style::VectorStyle;
        use iai_geom::geometry::Point;
        use iai_geom::vector::affine::AffineTransform;
        use iai_vector::command_vector::apply_object_to_layer;

        let mut canvas = crate::canvas::Canvas::from_rgba(vec![255; 24 * 24 * 4], 24, 24);
        let index = canvas.add_layer();
        apply_object_to_layer(
            &mut canvas.layer_stack.layers[index],
            VectorObjectData::new(
                PathData::new(
                    vec![Contour::new(
                        vec![
                            Node::sharp(Point::new(3.0, 3.0)),
                            Node::sharp(Point::new(21.0, 3.0)),
                            Node::sharp(Point::new(21.0, 21.0)),
                            Node::sharp(Point::new(3.0, 21.0)),
                        ],
                        true,
                    )],
                    FillRule::NonZero,
                ),
                // Full-tint warm-red spot ink (alt = M+Y process).
                VectorStyle::filled(ColorValue::spot(
                    "PANTONE Warm Red C",
                    [0, 255, 255, 0],
                    1.0,
                )),
                AffineTransform::IDENTITY,
            ),
        );

        let selection = collect_pdf_vectors(&canvas);
        assert_eq!(selection.objects.len(), 1, "the spot object is promoted");
        assert!(
            matches!(selection.objects[0].fill, Some(PdfPaintColor::Spot { .. })),
            "fill kept as a spot ink, not converted to process"
        );

        let base = pdf_raster_base(&canvas, &selection);
        let pdf = build_pdf_with_vectors(
            &base,
            24,
            24,
            72.0,
            &selection.objects,
            &PrintLayout::default(),
            None,
        )
        .expect("spot pdf");
        let text = String::from_utf8_lossy(&pdf);
        assert!(
            text.contains("/Separation /PANTONE#20Warm#20Red#20C /DeviceCMYK"),
            "declares the named Separation plate: {text}"
        );
        assert!(
            text.contains("/IaiSp0 cs\n"),
            "paints through the spot colour space"
        );
        assert!(text.contains("1.0000 scn\n"), "full-tint fill");
        // The tint transform maps full tint to the process alternate (M+Y).
        assert!(text.contains("/C1 [0.00000 1.00000 1.00000 0.00000]"));
    }

    #[test]
    fn half_tint_spot_paints_at_reduced_coverage() {
        let obj = PdfVectorObject {
            clips: Vec::new(),
            path: iai_doc::vector::path::PathData::new(
                vec![iai_doc::vector::path::Contour::new(
                    vec![
                        iai_doc::vector::path::Node::sharp(iai_geom::geometry::Point::new(
                            0.0, 0.0,
                        )),
                        iai_doc::vector::path::Node::sharp(iai_geom::geometry::Point::new(
                            4.0, 0.0,
                        )),
                        iai_doc::vector::path::Node::sharp(iai_geom::geometry::Point::new(
                            2.0, 4.0,
                        )),
                    ],
                    true,
                )],
                iai_doc::vector::path::FillRule::NonZero,
            ),
            fill: Some(PdfPaintColor::Spot {
                name: iai_doc::vector::color::SpotName::new("Spot Green"),
                tint: 0.5,
                alt: [1.0, 0.0, 1.0, 0.0],
            }),
            fill_gradient: None,
            stroke: None,
            stroke_width_px: 0.0,
            stroke_cap: iai_doc::vector::style::LineCap::Butt,
            stroke_join: iai_doc::vector::style::LineJoin::Miter,
            stroke_miter_limit: 4.0,
            stroke_dash: Vec::new(),
            stroke_dash_offset: 0.0,
            even_odd: false,
            fill_overprint: false,
            stroke_overprint: false,
            fill_alpha: 1.0,
            stroke_alpha: 1.0,
        };
        let mut content = String::new();
        append_vector_content(
            &mut content,
            std::slice::from_ref(&obj),
            4,
            4,
            4.0,
            4.0,
            0.0,
            0.0,
            None,
        );
        assert!(
            content.contains("/IaiSp0 cs\n0.5000 scn\n"),
            "half tint: {content}"
        );
        assert!(pdf_colorspace_resources(std::slice::from_ref(&obj)).contains("/Separation"));
    }
}
