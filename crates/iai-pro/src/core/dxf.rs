//! The page's vector layers as a DXF drawing, for cutting plotters, laser
//! and CNC software and CAD: every outline as a polyline (curves flattened
//! finely), in millimetres at the document's resolution, y up, one DXF
//! layer per iAi layer, its colour kept (true colour). Fills are not a
//! thing in DXF: the cutter follows the outlines.

use std::fmt::Write as _;

use iai_canvas::canvas::Canvas;
use iai_canvas::print::{PdfPaintColor, layer_vector_objects_srgb};
use iai_doc::layer::LayerType;
use iai_doc::vector::flatten::flatten_path;
use iai_doc::vector::path::PathData;

fn rgb_of(c: &PdfPaintColor) -> u32 {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let cmyk = |v: [f32; 4]| {
        iai_color::cms::naive_cmyk_to_rgb([byte(v[0]), byte(v[1]), byte(v[2]), byte(v[3])])
    };
    let [r, g, b] = match c {
        PdfPaintColor::Rgb([r, g, b]) => [byte(*r), byte(*g), byte(*b)],
        PdfPaintColor::Cmyk(v) => cmyk(*v),
        PdfPaintColor::Spot { alt, tint, .. } => {
            let t = tint.clamp(0.0, 1.0);
            cmyk([alt[0] * t, alt[1] * t, alt[2] * t, alt[3] * t])
        }
    };
    (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)
}

/// A DXF layer name: letters, digits, `_` and `-` only.
fn layer_name(name: &str, k: usize) -> String {
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(60)
        .collect();
    format!("L{k:03}_{clean}")
}

/// The DXF text of `canvas`'s visible vector layers.
pub fn build_dxf(canvas: &Canvas) -> String {
    let ppi = if canvas.metadata.resolution_ppi > 1.0 {
        canvas.metadata.resolution_ppi
    } else {
        72.0
    };
    let mm = 25.4 / ppi;
    let h = canvas.height as f32;
    let mut out = String::new();
    // A header saying millimetres; then the entities.
    out.push_str("0\nSECTION\n2\nHEADER\n9\n$INSUNITS\n70\n4\n9\n$MEASUREMENT\n70\n1\n0\nENDSEC\n");
    out.push_str("0\nSECTION\n2\nENTITIES\n");
    for (i, layer) in canvas.layer_stack.layers.iter().enumerate() {
        if !matches!(layer.layer_type, LayerType::Vector(_))
            || !canvas.layer_stack.is_effectively_visible(i)
        {
            continue;
        }
        let Some(objects) = layer_vector_objects_srgb(canvas, i) else {
            continue;
        };
        let name = layer_name(&layer.name, i);
        for o in objects {
            let colour = o
                .stroke
                .as_ref()
                .filter(|_| o.stroke_width_px > 0.0)
                .or(o.fill.as_ref())
                .map_or(0, rgb_of);
            for c in &o.path.contours {
                let single = PathData::new(vec![c.clone()], o.path.fill_rule);
                for poly in flatten_path(&single, 0.1) {
                    if poly.len() < 2 {
                        continue;
                    }
                    let closed = c.closed;
                    let _ = write!(
                        out,
                        "0\nPOLYLINE\n8\n{name}\n420\n{colour}\n66\n1\n70\n{}\n",
                        if closed { 1 } else { 0 }
                    );
                    for p in &poly {
                        let _ = write!(
                            out,
                            "0\nVERTEX\n8\n{name}\n10\n{:.4}\n20\n{:.4}\n30\n0\n",
                            p.x * mm,
                            (h - p.y) * mm
                        );
                    }
                    let _ = write!(out, "0\nSEQEND\n8\n{name}\n");
                }
            }
        }
    }
    out.push_str("0\nENDSEC\n0\nEOF\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use iai_doc::vector::object::VectorObjectData;
    use iai_doc::vector::path::{Contour, FillRule, Node};
    use iai_doc::vector::style::VectorStyle;
    use iai_geom::geometry::Point;
    use iai_geom::vector::affine::AffineTransform;

    #[test]
    fn a_square_becomes_a_closed_polyline_in_millimetres() {
        let mut canvas = Canvas::new(100, 100);
        canvas.metadata.resolution_ppi = 25.4;
        let square = PathData::new(
            vec![Contour::new(
                vec![
                    Node::sharp(Point::new(10.0, 10.0)),
                    Node::sharp(Point::new(30.0, 10.0)),
                    Node::sharp(Point::new(30.0, 30.0)),
                    Node::sharp(Point::new(10.0, 30.0)),
                ],
                true,
            )],
            FillRule::NonZero,
        );
        let object = VectorObjectData::new(
            square,
            VectorStyle::from_shape_fields(true, [255, 0, 0, 255], 0.0, [0; 4]),
            AffineTransform::IDENTITY,
        );
        let idx = canvas.layer_stack.add_layer(100, 100);
        iai_vector::command_vector::apply_object_to_layer(
            &mut canvas.layer_stack.layers[idx],
            object,
        );
        canvas.layer_stack.layers[idx].name = "Ô vuông".to_string();
        let dxf = build_dxf(&canvas);
        assert!(dxf.contains("POLYLINE"), "{dxf}");
        assert!(dxf.contains("\n70\n1\n"), "closed");
        assert!(dxf.contains("\n420\n16711680\n"), "red");
        // 1 px = 1 mm at 25.4 ppi; y up: (10, 10) is (10, 90).
        assert!(dxf.contains("10\n10.0000\n20\n90.0000\n"), "{dxf}");
        assert!(dxf.ends_with("EOF\n"));
    }
}
