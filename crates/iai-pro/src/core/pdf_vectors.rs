//! The drawing inside a PDF page, taken out as it was drawn: its paths with
//! their fills and strokes, its letters as outlines with the text they
//! spell, rather than the page as a picture. A designer's PDF (a logo, a
//! sign) usually holds the vectors already; this gets them back.
//!
//! Not taken: pictures placed in the page (counted), pattern and gradient
//! paints (drawn grey, counted), clipping (counted: what a clip hid shows).
//!
//! An SVG ([`read_svg`]) gives the same: its paths, its text as outlines
//! (with the words), gradients as their first colour.

use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
use iai_geom::geometry::Point;

use hayro::hayro_interpret::font::Glyph;
use hayro::hayro_interpret::util::TransformExt;
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, GlyphDrawMode, Image, InterpreterCache,
    InterpreterSettings, Paint, PathDrawMode, SoftMask, interpret_page,
};
use kurbo::{Affine, BezPath, PathEl, Rect};

/// One drawn shape, in page pixels.
#[derive(Clone, Debug)]
pub struct PdfShape {
    pub path: PathData,
    pub fill: Option<[u8; 4]>,
    /// Colour and width.
    pub stroke: Option<([u8; 4], f32)>,
}

/// One line of text: its letters' outlines and what they spell.
#[derive(Clone, Debug)]
pub struct PdfTextLine {
    pub text: String,
    pub path: PathData,
    pub color: [u8; 4],
    /// `(x0, y0, x1, y1)`, page pixels.
    pub bounds: (f32, f32, f32, f32),
    /// The font size, pixels.
    pub size: f32,
    /// The font's PostScript name in the PDF ("TimesNewRomanPS-BoldMT"),
    /// when the PDF says it.
    pub font: Option<String>,
    pub bold: bool,
    pub italic: bool,
}

/// A picture placed in the page, at its own resolution.
#[derive(Clone, Debug)]
pub struct PdfPicture {
    /// Straight RGBA, `width × height`.
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// Picture pixel → page pixel, `[a, b, c, d, e, f]` (x' = a x + c y + e).
    pub transform: [f64; 6],
    /// How many shapes were drawn before it (its place in the stack).
    pub after_shapes: usize,
}

#[derive(Clone, Debug)]
pub struct PdfPageVectors {
    pub width: u32,
    pub height: u32,
    /// In drawing order, back to front.
    pub shapes: Vec<PdfShape>,
    /// Top to bottom.
    pub text: Vec<PdfTextLine>,
    pub images: usize,
    pub patterns: usize,
    pub clips: usize,
    /// The pictures themselves (raster ones; stencil masks are counted only).
    pub pictures: Vec<PdfPicture>,
}

/// A path through `t`, as the document's own path.
fn path_of(p: &BezPath, t: Affine, rule: FillRule) -> PathData {
    let mut contours: Vec<Contour> = Vec::new();
    let mut nodes: Vec<Node> = Vec::new();
    let pt = |q: kurbo::Point| {
        let q = t * q;
        Point::new(q.x as f32, q.y as f32)
    };
    let flush = |nodes: &mut Vec<Node>, contours: &mut Vec<Contour>, closed: bool| {
        if nodes.len() >= 2 {
            let mut ns = std::mem::take(nodes);
            if closed
                && ns.len() >= 3
                && let (Some(first), Some(last)) = (ns.first(), ns.last())
                && (first.anchor.x - last.anchor.x).abs() < 1e-3
                && (first.anchor.y - last.anchor.y).abs() < 1e-3
            {
                // The closing point repeats the first: one node.
                let last = ns.pop();
                if let (Some(last), Some(first)) = (last, ns.first_mut()) {
                    first.in_handle = last.in_handle;
                }
            }
            contours.push(Contour::new(ns, closed));
        } else {
            nodes.clear();
        }
    };
    let mut cur = kurbo::Point::ZERO;
    for el in p.elements() {
        match *el {
            PathEl::MoveTo(a) => {
                flush(&mut nodes, &mut contours, false);
                nodes.push(Node::sharp(pt(a)));
                cur = a;
            }
            PathEl::LineTo(a) => {
                nodes.push(Node::sharp(pt(a)));
                cur = a;
            }
            PathEl::QuadTo(c, a) => {
                let c1 = cur + (c - cur) * (2.0 / 3.0);
                let c2 = a + (c - a) * (2.0 / 3.0);
                if let Some(last) = nodes.last_mut() {
                    last.out_handle = Some(pt(c1));
                }
                let mut n = Node::sharp(pt(a));
                n.in_handle = Some(pt(c2));
                nodes.push(n);
                cur = a;
            }
            PathEl::CurveTo(c1, c2, a) => {
                if let Some(last) = nodes.last_mut() {
                    last.out_handle = Some(pt(c1));
                }
                let mut n = Node::sharp(pt(a));
                n.in_handle = Some(pt(c2));
                nodes.push(n);
                cur = a;
            }
            PathEl::ClosePath => {
                flush(&mut nodes, &mut contours, true);
            }
        }
    }
    flush(&mut nodes, &mut contours, false);
    PathData::new(contours, rule)
}

/// A paint's colour; patterns grey.
fn colour(paint: &Paint<'_>, patterns: &mut usize) -> [u8; 4] {
    match paint {
        Paint::Color(c) => c.to_rgba().to_rgba8(),
        Paint::Pattern(_) => {
            *patterns += 1;
            [128, 128, 128, 255]
        }
    }
}

/// One letter drawn.
struct Letter {
    path: PathData,
    color: [u8; 4],
    ch: String,
    /// Its baseline origin and size on the page.
    x: f32,
    y: f32,
    size: f32,
    right: f32,
    font: Option<String>,
    bold: bool,
    italic: bool,
}

#[derive(Default)]
struct Collect {
    shapes: Vec<PdfShape>,
    letters: Vec<Letter>,
    images: usize,
    patterns: usize,
    clips: usize,
    pictures: Vec<PdfPicture>,
}

/// The most picture pixels kept from one PDF (beyond, they are counted).
const MAX_PICTURE_PIXELS: usize = 60_000_000;

impl<'a> Device<'a> for Collect {
    fn set_soft_mask(&mut self, _mask: Option<SoftMask<'a>>) {}
    fn set_blend_mode(&mut self, _blend_mode: BlendMode) {}
    fn draw_path(
        &mut self,
        path: &BezPath,
        transform: Affine,
        paint: &Paint<'a>,
        draw_mode: &PathDrawMode,
    ) {
        let c = colour(paint, &mut self.patterns);
        match draw_mode {
            PathDrawMode::Fill(rule) => {
                let rule = match rule {
                    hayro::hayro_interpret::FillRule::EvenOdd => FillRule::EvenOdd,
                    hayro::hayro_interpret::FillRule::NonZero => FillRule::NonZero,
                };
                self.shapes.push(PdfShape {
                    path: path_of(path, transform, rule),
                    fill: Some(c),
                    stroke: None,
                });
            }
            PathDrawMode::Stroke(props) => {
                let scale = transform.determinant().abs().sqrt() as f32;
                self.shapes.push(PdfShape {
                    path: path_of(path, transform, FillRule::NonZero),
                    fill: None,
                    stroke: Some((c, (props.line_width * scale).max(0.1))),
                });
            }
        }
    }
    fn push_clip_path(&mut self, _clip_path: &ClipPath) {
        self.clips += 1;
    }
    fn push_transparency_group(
        &mut self,
        _opacity: f32,
        _mask: Option<SoftMask<'a>>,
        _blend_mode: BlendMode,
    ) {
    }
    fn draw_glyph(
        &mut self,
        glyph: &Glyph<'a>,
        transform: Affine,
        glyph_transform: Affine,
        paint: &Paint<'a>,
        draw_mode: &GlyphDrawMode,
    ) {
        if matches!(draw_mode, GlyphDrawMode::Invisible) {
            return;
        }
        let Glyph::Outline(g) = glyph else {
            return;
        };
        let t = transform * glyph_transform;
        let path = path_of(&g.outline(), t, FillRule::NonZero);
        let ch = match glyph.as_unicode() {
            Some(hayro::hayro_interpret::hayro_cmap::BfString::Char(c)) => c.to_string(),
            Some(hayro::hayro_interpret::hayro_cmap::BfString::String(s)) => s,
            None => String::new(),
        };
        // The em square (1000 units) through the transform.
        let o = t * kurbo::Point::ZERO;
        let up = t * kurbo::Point::new(0.0, 1000.0);
        let size = ((up - o).hypot()) as f32;
        let b = path_bounds(&path);
        let c = colour(paint, &mut self.patterns);
        let data = g.font_data();
        let font = data.as_ref().and_then(|d| d.postscript_name.clone());
        let named = font.as_deref().unwrap_or_default().to_ascii_lowercase();
        let bold = data
            .as_ref()
            .and_then(|d| d.weight)
            .is_some_and(|w| w >= 600)
            || named.contains("bold")
            || named.contains("black")
            || named.contains("heavy");
        let italic = data.as_ref().is_some_and(|d| d.is_italic)
            || named.contains("italic")
            || named.contains("oblique");
        self.letters.push(Letter {
            path,
            color: c,
            ch,
            x: o.x as f32,
            y: o.y as f32,
            size,
            right: b.map_or(o.x as f32, |b| b.2),
            font,
            bold,
            italic,
        });
    }
    fn draw_image(&mut self, image: Image<'a, '_>, transform: Affine) {
        self.images += 1;
        let Image::Raster(r) = image else {
            return;
        };
        let kept: usize = self.pictures.iter().map(|p| p.rgba.len() / 4).sum();
        let after_shapes = self.shapes.len();
        let mut got: Option<PdfPicture> = None;
        r.with_rgba(
            |data, alpha| {
                use hayro::hayro_interpret::ImageData;
                let (w, h) = (data.width(), data.height());
                let n = w as usize * h as usize;
                if n == 0 || kept + n > MAX_PICTURE_PIXELS {
                    return;
                }
                let (sx, sy) = data.scale_factors();
                let mut rgba = Vec::with_capacity(n * 4);
                match &data {
                    ImageData::Rgb(d) => {
                        for px in d.data.chunks_exact(3) {
                            rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
                        }
                    }
                    ImageData::Luma(d) => {
                        for v in &d.data {
                            rgba.extend_from_slice(&[*v, *v, *v, 255]);
                        }
                    }
                }
                // A mask of the same size gives each pixel its alpha.
                if let Some(a) = alpha.filter(|a| a.width == w && a.height == h) {
                    for (px, v) in rgba.chunks_exact_mut(4).zip(&a.data) {
                        px[3] = *v;
                    }
                }
                let t = transform * Affine::scale_non_uniform(f64::from(sx), f64::from(sy));
                got = Some(PdfPicture {
                    rgba,
                    width: w,
                    height: h,
                    transform: t.as_coeffs(),
                    after_shapes,
                });
            },
            None,
        );
        if let Some(p) = got {
            self.pictures.push(p);
        }
    }
    fn pop_clip_path(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}

fn path_bounds(p: &PathData) -> Option<(f32, f32, f32, f32)> {
    let mut b: Option<(f32, f32, f32, f32)> = None;
    for c in &p.contours {
        for n in &c.nodes {
            let q = n.anchor;
            b = Some(match b {
                None => (q.x, q.y, q.x, q.y),
                Some(b) => (b.0.min(q.x), b.1.min(q.y), b.2.max(q.x), b.3.max(q.y)),
            });
        }
    }
    b
}

/// Letters into lines: one baseline, one colour, close enough along.
fn lines(mut letters: Vec<Letter>) -> Vec<PdfTextLine> {
    letters.sort_by(|a, b| {
        let row = |l: &Letter| (l.y / (l.size * 0.5).max(1.0)).round();
        row(a).total_cmp(&row(b)).then(a.x.total_cmp(&b.x))
    });
    let mut out: Vec<PdfTextLine> = Vec::new();
    let mut last: Option<(f32, f32, f32)> = None; // y, right edge, size
    for l in letters {
        let joins = last.is_some_and(|(y, right, size)| {
            (l.y - y).abs() < size * 0.3
                && l.x >= right - size * 0.5
                && l.x - right < size * 1.5
                && out.last().is_some_and(|line| line.color == l.color)
        });
        if joins && let (Some(line), Some((_, right, size))) = (out.last_mut(), last) {
            if l.x - right > size * 0.2 && !line.text.ends_with(' ') && !l.ch.starts_with(' ') {
                line.text.push(' ');
            }
            line.text.push_str(&l.ch);
            line.path.contours.extend(l.path.contours.iter().cloned());
            if let Some(b) = path_bounds(&l.path) {
                line.bounds = (
                    line.bounds.0.min(b.0),
                    line.bounds.1.min(b.1),
                    line.bounds.2.max(b.2),
                    line.bounds.3.max(b.3),
                );
            }
        } else {
            let b = path_bounds(&l.path).unwrap_or((l.x, l.y - l.size, l.x, l.y));
            out.push(PdfTextLine {
                text: l.ch.clone(),
                path: l.path.clone(),
                color: l.color,
                bounds: b,
                size: l.size,
                font: l.font.clone(),
                bold: l.bold,
                italic: l.italic,
            });
        }
        last = Some((l.y, l.right.max(l.x), l.size));
    }
    for line in &mut out {
        line.text = line.text.trim().to_string();
    }
    out.retain(|l| !l.path.contours.is_empty());
    out
}

/// The vectors of page `page` (0-based) of the PDF `bytes`, `dpi` pixels
/// to the inch.
pub fn read_page(bytes: Vec<u8>, page: usize, dpi: f32) -> Result<PdfPageVectors, String> {
    let pdf = hayro::hayro_syntax::Pdf::new(bytes).map_err(|e| format!("not a PDF: {e:?}"))?;
    let pages = pdf.pages();
    let pg = pages
        .get(page)
        .ok_or_else(|| format!("the PDF has {} pages", pages.len()))?;
    let scale = (dpi / 72.0) as f64;
    let (pw, ph) = pg.render_dimensions();
    let (w, h) = (
        (pw as f64 * scale).ceil() as u32,
        (ph as f64 * scale).ceil() as u32,
    );
    if w == 0 || h == 0 || w > 20_000 || h > 20_000 {
        return Err(format!("the page comes out {w} × {h} pixels"));
    }
    let initial = Affine::scale(scale) * pg.initial_transform(true).to_kurbo();
    let cache = InterpreterCache::new();
    let mut cx = Context::new(
        initial,
        Rect::new(0.0, 0.0, f64::from(w), f64::from(h)),
        &cache,
        pg.xref(),
        InterpreterSettings::default(),
    );
    let mut dev = Collect::default();
    interpret_page(pg, &mut cx, &mut dev);
    Ok(PdfPageVectors {
        width: w,
        height: h,
        shapes: dev.shapes,
        text: lines(dev.letters),
        images: dev.images,
        patterns: dev.patterns,
        clips: dev.clips,
        pictures: dev.pictures,
    })
}

// ---- SVG ------------------------------------------------------------------------

fn svg_path(p: &usvg::tiny_skia_path::Path, t: usvg::Transform, rule: FillRule) -> PathData {
    use usvg::tiny_skia_path::PathSegment;
    let mut b = BezPath::new();
    let k = |q: usvg::tiny_skia_path::Point| kurbo::Point::new(f64::from(q.x), f64::from(q.y));
    for seg in p.segments() {
        match seg {
            PathSegment::MoveTo(a) => b.move_to(k(a)),
            PathSegment::LineTo(a) => b.line_to(k(a)),
            PathSegment::QuadTo(c, a) => b.quad_to(k(c), k(a)),
            PathSegment::CubicTo(c1, c2, a) => b.curve_to(k(c1), k(c2), k(a)),
            PathSegment::Close => b.close_path(),
        }
    }
    let a = Affine::new([
        f64::from(t.sx),
        f64::from(t.ky),
        f64::from(t.kx),
        f64::from(t.sy),
        f64::from(t.tx),
        f64::from(t.ty),
    ]);
    path_of(&b, a, rule)
}

fn svg_paint(paint: &usvg::Paint, opacity: f32, patterns: &mut usize) -> [u8; 4] {
    let a = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    match paint {
        usvg::Paint::Color(c) => [c.red, c.green, c.blue, a],
        usvg::Paint::LinearGradient(g) => {
            *patterns += 1;
            g.stops().first().map_or([128, 128, 128, a], |st| {
                let c = st.color();
                [c.red, c.green, c.blue, a]
            })
        }
        usvg::Paint::RadialGradient(g) => {
            *patterns += 1;
            g.stops().first().map_or([128, 128, 128, a], |st| {
                let c = st.color();
                [c.red, c.green, c.blue, a]
            })
        }
        usvg::Paint::Pattern(_) => {
            *patterns += 1;
            [128, 128, 128, a]
        }
    }
}

fn svg_shape(p: &usvg::Path, patterns: &mut usize) -> Option<PdfShape> {
    if !p.is_visible() {
        return None;
    }
    let t = p.abs_transform();
    let rule = match p.fill().map(usvg::Fill::rule) {
        Some(usvg::FillRule::EvenOdd) => FillRule::EvenOdd,
        _ => FillRule::NonZero,
    };
    let fill = p
        .fill()
        .map(|f| svg_paint(f.paint(), f.opacity().get(), patterns));
    let scale = ((t.sx * t.sy - t.kx * t.ky).abs()).sqrt();
    let stroke = p.stroke().map(|st| {
        (
            svg_paint(st.paint(), st.opacity().get(), patterns),
            (st.width().get() * scale).max(0.1),
        )
    });
    Some(PdfShape {
        path: svg_path(p.data(), t, rule),
        fill,
        stroke,
    })
}

fn svg_walk(g: &usvg::Group, out: &mut PdfPageVectors) {
    for node in g.children() {
        match node {
            usvg::Node::Group(g) => svg_walk(g, out),
            usvg::Node::Path(p) => {
                if let Some(shape) = svg_shape(p, &mut out.patterns) {
                    out.shapes.push(shape);
                }
            }
            usvg::Node::Image(_) => out.images += 1,
            usvg::Node::Text(t) => {
                let words: String = t.chunks().iter().map(|c| c.text()).collect();
                // The first span's font: family, bold, italic.
                let span_font = t
                    .chunks()
                    .iter()
                    .flat_map(|c| c.spans())
                    .next()
                    .map(|sp| sp.font().clone());
                let font = span_font
                    .as_ref()
                    .and_then(|f| f.families().first())
                    .map(|fam| fam.to_string().trim_matches(['"', '\'']).to_string())
                    .filter(|n| !n.is_empty());
                let bold = span_font.as_ref().is_some_and(|f| f.weight() >= 600);
                let italic = span_font
                    .as_ref()
                    .is_some_and(|f| !matches!(f.style(), usvg::FontStyle::Normal));
                let mut path = PathData::new(Vec::new(), FillRule::NonZero);
                let mut color = [0, 0, 0, 255];
                let mut first = true;
                let mut flat = PdfPageVectors {
                    width: 0,
                    height: 0,
                    shapes: Vec::new(),
                    text: Vec::new(),
                    images: 0,
                    patterns: 0,
                    clips: 0,
                    pictures: Vec::new(),
                };
                svg_walk(t.flattened(), &mut flat);
                for sh in flat.shapes {
                    if first && let Some(c) = sh.fill {
                        color = c;
                        first = false;
                    }
                    path.contours.extend(sh.path.contours);
                }
                if let Some(b) = path_bounds(&path) {
                    out.text.push(PdfTextLine {
                        text: words.trim().to_string(),
                        size: (b.3 - b.1).max(1.0),
                        path,
                        color,
                        bounds: b,
                        font,
                        bold,
                        italic,
                    });
                }
            }
        }
    }
}

/// The shapes and text of an SVG, in its own pixels.
pub fn read_svg(bytes: &[u8]) -> Result<PdfPageVectors, String> {
    let mut opt = usvg::Options::default();
    opt.fontdb_mut().load_system_fonts();
    let tree = usvg::Tree::from_data(bytes, &opt).map_err(|e| format!("not an SVG: {e}"))?;
    let size = tree.size();
    let mut out = PdfPageVectors {
        width: size.width().ceil().max(1.0) as u32,
        height: size.height().ceil().max(1.0) as u32,
        shapes: Vec::new(),
        text: Vec::new(),
        images: 0,
        patterns: 0,
        clips: 0,
        pictures: Vec::new(),
    };
    if out.width > 20_000 || out.height > 20_000 {
        return Err(format!("the SVG is {} × {} pixels", out.width, out.height));
    }
    svg_walk(tree.root(), &mut out);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_svg_gives_back_its_shapes() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="80">
            <g transform="translate(10 5)">
              <rect x="0" y="0" width="20" height="10" fill="#ff0000"/>
              <circle cx="50" cy="40" r="10" fill="none" stroke="#0000ff" stroke-width="3"/>
            </g></svg>"##;
        let v = read_svg(svg).expect("svg");
        assert_eq!((v.width, v.height), (100, 80));
        let rect = v.shapes.iter().find(|s| s.fill.is_some()).expect("rect");
        assert_eq!(rect.fill, Some([255, 0, 0, 255]));
        let b = path_bounds(&rect.path).expect("bounds");
        assert!(
            (b.0 - 10.0).abs() < 0.01 && (b.1 - 5.0).abs() < 0.01,
            "{b:?}"
        );
        let ring = v.shapes.iter().find(|s| s.stroke.is_some()).expect("ring");
        assert_eq!(ring.stroke, Some(([0, 0, 255, 255], 3.0)));
    }

    /// A one-page PDF: a red filled square, a blue stroked line, "Hi" in
    /// Helvetica.
    fn sample() -> Vec<u8> {
        let content = b"1 0 0 rg 10 10 50 50 re f 0 0 1 RG 4 w 100 20 m 180 20 l S BT /F1 24 Tf 20 100 Td (Hi) Tj ET";
        let mut objs: Vec<Vec<u8>> = Vec::new();
        objs.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
        objs.push(b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec());
        objs.push(
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 150] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>"
                .to_vec(),
        );
        let mut s = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
        s.extend_from_slice(content);
        s.extend_from_slice(b"\nendstream");
        objs.push(s);
        objs.push(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec());
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objs.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            out.extend_from_slice(o);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        out.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes(),
        );
        for o in offsets {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF",
                objs.len() + 1
            )
            .as_bytes(),
        );
        out
    }

    #[test]
    fn a_pdf_page_gives_back_its_shapes_strokes_and_text() {
        let v = read_page(sample(), 0, 72.0).expect("read");
        assert_eq!((v.width, v.height), (200, 150));
        let fill = v
            .shapes
            .iter()
            .find(|s| s.fill.is_some())
            .expect("the square");
        assert_eq!(fill.fill, Some([255, 0, 0, 255]));
        let b = path_bounds(&fill.path).expect("bounds");
        // y flipped: the square from 10 to 60 up the page is 90 to 140 down.
        assert!(
            (b.0 - 10.0).abs() < 0.01 && (b.1 - 90.0).abs() < 0.01,
            "{b:?}"
        );
        assert!(
            (b.2 - 60.0).abs() < 0.01 && (b.3 - 140.0).abs() < 0.01,
            "{b:?}"
        );
        let line = v
            .shapes
            .iter()
            .find(|s| s.stroke.is_some())
            .expect("the line");
        assert_eq!(line.stroke, Some(([0, 0, 255, 255], 4.0)));
        assert_eq!(
            v.text.len(),
            1,
            "{:?}",
            v.text.iter().map(|t| &t.text).collect::<Vec<_>>()
        );
        assert_eq!(v.text[0].text, "Hi");
        assert!((v.text[0].size - 24.0).abs() < 0.5, "{}", v.text[0].size);
    }

    /// A page 100 × 100 with a 2 × 2 picture (red, green / blue, white)
    /// drawn over x 20–60, y 10–50 up the page.
    fn picture_pdf() -> Vec<u8> {
        let content = b"q 40 0 0 40 20 10 cm /Im1 Do Q";
        let pixels: [u8; 12] = [255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255];
        let mut objs: Vec<Vec<u8>> = Vec::new();
        objs.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
        objs.push(b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec());
        objs.push(
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources << /XObject << /Im1 5 0 R >> >> >>"
                .to_vec(),
        );
        let mut c = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
        c.extend_from_slice(content);
        c.extend_from_slice(b"\nendstream");
        objs.push(c);
        let mut im = b"<< /Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length 12 >>\nstream\n".to_vec();
        im.extend_from_slice(&pixels);
        im.extend_from_slice(b"\nendstream");
        objs.push(im);
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objs.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            out.extend_from_slice(o);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        out.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes(),
        );
        for o in offsets {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF",
                objs.len() + 1
            )
            .as_bytes(),
        );
        out
    }

    #[test]
    fn a_pdf_picture_comes_out_at_its_own_size_and_place() {
        let v = read_page(picture_pdf(), 0, 72.0).expect("read");
        assert_eq!(v.images, 1);
        assert_eq!(v.pictures.len(), 1);
        let p = &v.pictures[0];
        assert_eq!((p.width, p.height), (2, 2));
        assert_eq!(&p.rgba[0..4], &[255, 0, 0, 255]);
        // Its first pixel's corner lands top-left of the box: x 20, y 50 down.
        let [a, b, c, d, e, f] = p.transform;
        let (x, y) = (a * 0.0 + c * 0.0 + e, b * 0.0 + d * 0.0 + f);
        let (x2, y2) = (a * 2.0 + c * 2.0 + e, b * 2.0 + d * 2.0 + f);
        let (lo_x, hi_x) = (x.min(x2), x.max(x2));
        let (lo_y, hi_y) = (y.min(y2), y.max(y2));
        assert!(
            (lo_x - 20.0).abs() < 0.01 && (hi_x - 60.0).abs() < 0.01,
            "{lo_x} {hi_x}"
        );
        assert!(
            (lo_y - 50.0).abs() < 0.01 && (hi_y - 90.0).abs() < 0.01,
            "{lo_y} {hi_y}"
        );
    }
}
