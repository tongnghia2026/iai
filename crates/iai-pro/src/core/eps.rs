//! The page's vector and text layers as an EPS file (Encapsulated
//! PostScript), for print shops and older design programs: every shape as
//! a filled and / or stroked path, curves kept, in points at the document's
//! resolution, colours in RGB or (`cmyk`) process CMYK. Lettering goes as
//! curves. Transparency and gradients are not a thing in plain EPS: a
//! gradient is filled with its middle colour.

use std::fmt::Write as _;

use iai_canvas::canvas::Canvas;
use iai_canvas::print::{PdfPaintColor, layer_vector_objects_srgb};
use iai_doc::layer::LayerType;
use iai_doc::vector::path::PathData;
use iai_doc::vector::style::{LineCap, LineJoin};

/// A colour as the PostScript operator sets it.
fn colour_op(c: &PdfPaintColor, cmyk: bool) -> String {
    let rgb_to_cmyk = |[r, g, b]: [f32; 3]| {
        let k = 1.0 - r.max(g).max(b);
        if k >= 0.999 {
            return [0.0, 0.0, 0.0, 1.0];
        }
        let d = 1.0 - k;
        [(1.0 - r - k) / d, (1.0 - g - k) / d, (1.0 - b - k) / d, k]
    };
    let cmyk_to_rgb = |[c, m, y, k]: [f32; 4]| {
        [
            (1.0 - c) * (1.0 - k),
            (1.0 - m) * (1.0 - k),
            (1.0 - y) * (1.0 - k),
        ]
    };
    let (rgb, ink) = match c {
        PdfPaintColor::Rgb(v) => (*v, rgb_to_cmyk(*v)),
        PdfPaintColor::Cmyk(v) => (cmyk_to_rgb(*v), *v),
        PdfPaintColor::Spot { alt, tint, .. } => {
            let t = tint.clamp(0.0, 1.0);
            let v = [alt[0] * t, alt[1] * t, alt[2] * t, alt[3] * t];
            (cmyk_to_rgb(v), v)
        }
    };
    let f = |v: f32| format!("{:.4}", v.clamp(0.0, 1.0));
    if cmyk {
        format!(
            "{} {} {} {} setcmykcolor",
            f(ink[0]),
            f(ink[1]),
            f(ink[2]),
            f(ink[3])
        )
    } else {
        format!("{} {} {} setrgbcolor", f(rgb[0]), f(rgb[1]), f(rgb[2]))
    }
}

/// The path in PostScript, `k` points a pixel, y up from `h`.
fn path_ops(out: &mut String, path: &PathData, k: f32, h: f32) {
    let p = |x: f32, y: f32| format!("{:.3} {:.3}", x * k, (h - y) * k);
    for c in &path.contours {
        let n = c.nodes.len();
        if n == 0 {
            continue;
        }
        let _ = writeln!(
            out,
            "{} moveto",
            p(c.nodes[0].anchor.x, c.nodes[0].anchor.y)
        );
        let segments = if c.closed { n } else { n - 1 };
        for i in 0..segments {
            let a = &c.nodes[i];
            let b = &c.nodes[(i + 1) % n];
            match (a.out_handle, b.in_handle) {
                (None, None) => {
                    let _ = writeln!(out, "{} lineto", p(b.anchor.x, b.anchor.y));
                }
                (h1, h2) => {
                    let h1 = h1.unwrap_or(a.anchor);
                    let h2 = h2.unwrap_or(b.anchor);
                    let _ = writeln!(
                        out,
                        "{} {} {} curveto",
                        p(h1.x, h1.y),
                        p(h2.x, h2.y),
                        p(b.anchor.x, b.anchor.y)
                    );
                }
            }
        }
        if c.closed {
            out.push_str("closepath\n");
        }
    }
}

/// The middle colour of a gradient, for plain EPS.
fn gradient_middle(g: &iai_doc::vector::style::Gradient) -> Option<PdfPaintColor> {
    let stops = g.active_stops();
    let mid = stops.get(stops.len() / 2)?;
    let [r, gg, b, _] = mid.color.to_rgba8();
    Some(PdfPaintColor::Rgb([
        f32::from(r) / 255.0,
        f32::from(gg) / 255.0,
        f32::from(b) / 255.0,
    ]))
}

/// The EPS text of `canvas`'s visible vector and text layers; `cmyk` writes
/// the colours as process CMYK.
pub fn build_eps(canvas: &Canvas, cmyk: bool) -> String {
    let ppi = if canvas.metadata.resolution_ppi > 1.0 {
        canvas.metadata.resolution_ppi
    } else {
        72.0
    };
    let k = 72.0 / ppi;
    let h = canvas.height as f32;
    let (bw, bh) = (
        (canvas.width as f32 * k).ceil() as u32,
        (h * k).ceil() as u32,
    );
    let mut out = String::new();
    out.push_str("%!PS-Adobe-3.0 EPSF-3.0\n");
    let _ = writeln!(out, "%%BoundingBox: 0 0 {bw} {bh}");
    let _ = writeln!(
        out,
        "%%HiResBoundingBox: 0 0 {:.3} {:.3}",
        canvas.width as f32 * k,
        h * k
    );
    out.push_str("%%Creator: iAi\n%%LanguageLevel: 2\n");
    if cmyk {
        out.push_str("%%DocumentProcessColors: Cyan Magenta Yellow Black\n");
    }
    out.push_str("%%EndComments\n");
    for (i, layer) in canvas.layer_stack.layers.iter().enumerate() {
        if !canvas.layer_stack.is_effectively_visible(i) {
            continue;
        }
        match &layer.layer_type {
            LayerType::Vector(_) => {
                let Some(objects) = layer_vector_objects_srgb(canvas, i) else {
                    continue;
                };
                for o in objects {
                    let _ = writeln!(out, "% {}", layer.name.replace(['\n', '\r'], " "));
                    let fill = o
                        .fill
                        .or_else(|| o.fill_gradient.as_ref().and_then(gradient_middle));
                    if let Some(fill) = &fill {
                        out.push_str("newpath\n");
                        path_ops(&mut out, &o.path, k, h);
                        let _ = writeln!(out, "{}", colour_op(fill, cmyk));
                        out.push_str(if o.even_odd { "eofill\n" } else { "fill\n" });
                    }
                    if let Some(stroke) = o.stroke.as_ref().filter(|_| o.stroke_width_px > 0.0) {
                        out.push_str("newpath\n");
                        path_ops(&mut out, &o.path, k, h);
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
                        let _ = writeln!(
                            out,
                            "{:.3} setlinewidth {cap} setlinecap {join} setlinejoin {:.2} setmiterlimit",
                            o.stroke_width_px * k,
                            o.stroke_miter_limit.max(1.0)
                        );
                        if o.stroke_dash.is_empty() {
                            out.push_str("[] 0 setdash\n");
                        } else {
                            let dash: Vec<String> = o
                                .stroke_dash
                                .iter()
                                .map(|d| format!("{:.3}", d * k))
                                .collect();
                            let _ = writeln!(
                                out,
                                "[{}] {:.3} setdash",
                                dash.join(" "),
                                o.stroke_dash_offset * k
                            );
                        }
                        let _ = writeln!(out, "{}", colour_op(stroke, cmyk));
                        out.push_str("stroke\n");
                    }
                }
            }
            LayerType::Text(td) => {
                for g in iai_text::text::text_to_curves(td, layer.offset) {
                    let [r, gg, b, a] = g.color;
                    if a == 0 {
                        continue;
                    }
                    let _ = writeln!(out, "% {}", layer.name.replace(['\n', '\r'], " "));
                    out.push_str("newpath\n");
                    path_ops(&mut out, &g.path, k, h);
                    let c = PdfPaintColor::Rgb([
                        f32::from(r) / 255.0,
                        f32::from(gg) / 255.0,
                        f32::from(b) / 255.0,
                    ]);
                    let _ = writeln!(out, "{}", colour_op(&c, cmyk));
                    out.push_str("fill\n");
                }
            }
            _ => {}
        }
    }
    out.push_str("showpage\n%%EOF\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_go_as_rgb_or_cmyk() {
        let red = PdfPaintColor::Rgb([1.0, 0.0, 0.0]);
        assert_eq!(colour_op(&red, false), "1.0000 0.0000 0.0000 setrgbcolor");
        assert_eq!(
            colour_op(&red, true),
            "0.0000 1.0000 1.0000 0.0000 setcmykcolor"
        );
        let black = PdfPaintColor::Cmyk([0.0, 0.0, 0.0, 1.0]);
        assert_eq!(
            colour_op(&black, true),
            "0.0000 0.0000 0.0000 1.0000 setcmykcolor"
        );
    }
}
