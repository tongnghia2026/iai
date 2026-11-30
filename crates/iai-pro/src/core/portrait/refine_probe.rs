//! A probe of the Smart brush of Refine Selection seeded by the portrait
//! analysis (it needs the portrait analysis, so it lives beside it).

use crate::core::refine::{RefineSession, StampOp};
use crate::core::selection::{EdgeCache, Selection};

fn session(w: usize, h: usize, mask: Vec<u8>) -> RefineSession {
    let mut sel = Selection::new(w as u32, h as u32);
    sel.mask = mask.clone();
    sel.active = true;
    RefineSession::new(sel, mask)
}

/// Opt-in: IAI_REFINE_PROBE is a folder with photos and `strokes.txt`
/// (`name.jpg radius x,y x,y …` per line). The selection starts as the
/// portrait analysis's hair and skin, cut hard at half and grown 6 px
/// (like a rough Select Subject: faint strands out, backdrop spill in);
/// each line paints Smart along the path, then Alt + Smart, and writes
/// photo | start | Smart | Alt sheets of the stroke's area.
#[test]
#[ignore]
fn probe_refine_brush() {
    use crate::core::selection::{compute_sobel, pixels_to_lab};
    let Ok(dir) = std::env::var("IAI_REFINE_PROBE") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let list = std::fs::read_to_string(dir.join("strokes.txt")).unwrap();
    for (n, line) in list.lines().filter(|l| !l.trim().is_empty()).enumerate() {
        let mut parts = line.split_whitespace();
        let name = parts.next().unwrap().to_string();
        let radius: f32 = parts.next().unwrap().parse().unwrap();
        let path: Vec<(f32, f32)> = parts
            .map(|p| {
                let (x, y) = p.split_once(',').unwrap();
                (x.parse().unwrap(), y.parse().unwrap())
            })
            .collect();
        let image = image::open(dir.join(&name)).unwrap().to_rgba8();
        let (width, height) = image.dimensions();
        let rgba = image.into_raw();
        let (w, h) = (width as usize, height as usize);
        let model =
            crate::core::portrait::analyze(&rgba, width, height, false, None, &|_| {}).unwrap();
        let face = &model.faces[0];
        let mut start = vec![0u8; w * h];
        for (region, mask) in [
            (face.hair_region, face.hair_mask()),
            (face.skin.region(), face.skin.mask()),
        ] {
            for y in 0..region.h as usize {
                for x in 0..region.w as usize {
                    if mask[y * region.w as usize + x] >= 128 {
                        start[(region.y as usize + y) * w + region.x as usize + x] = 255;
                    }
                }
            }
        }
        let mut grown = start.clone();
        for y in 0..h {
            for x in 0..w {
                if start[y * w + x] == 0 {
                    continue;
                }
                for yy in y.saturating_sub(6)..(y + 7).min(h) {
                    for xx in x.saturating_sub(6)..(x + 7).min(w) {
                        grown[yy * w + xx] = 255;
                    }
                }
            }
        }
        let cache = EdgeCache {
            lab: pixels_to_lab(&rgba, width, height),
            sobel: compute_sobel(&rgba, width, height),
            width,
            height,
            layer_idx: 0,
            layer_revision: 0,
            sample_merged: false,
        };
        let mut dabs = vec![path[0]];
        for pair in path.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let steps = ((b.0 - a.0).hypot(b.1 - a.1) / (radius * 0.35))
                .ceil()
                .max(1.0) as usize;
            for i in 1..=steps {
                let t = i as f32 / steps as f32;
                dabs.push((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t));
            }
        }
        let mut s = session(w, h, grown.clone());
        let started = std::time::Instant::now();
        s.begin_stroke();
        s.paint(Some(&cache), StampOp::Smart, &dabs, radius, 0.5);
        s.end_stroke();
        let smart = s.base_mask().to_vec();
        let smart_ms = started.elapsed().as_millis();
        s.begin_stroke();
        s.paint(Some(&cache), StampOp::SmartOut, &dabs, radius, 0.5);
        s.end_stroke();
        let out = s.base_mask().to_vec();
        println!(
            "{n} {name}: {} dabs, Smart {smart_ms} ms ({:.1} ms/dab)",
            dabs.len(),
            smart_ms as f32 / dabs.len() as f32
        );
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for &(x, y) in &path {
            x0 = x0.min(x - radius * 1.6);
            y0 = y0.min(y - radius * 1.6);
            x1 = x1.max(x + radius * 1.6);
            y1 = y1.max(y + radius * 1.6);
        }
        let (x0, y0) = (x0.max(0.0) as u32, y0.max(0.0) as u32);
        let (x1, y1) = ((x1 as u32).min(width), (y1 as u32).min(height));
        let (cw, ch) = (x1 - x0, y1 - y0);
        let tile = |mask: Option<&[u8]>| {
            image::RgbImage::from_fn(cw, ch, |x, y| {
                let i = ((y0 + y) * width + x0 + x) as usize;
                let c = [
                    rgba[i * 4] as f32,
                    rgba[i * 4 + 1] as f32,
                    rgba[i * 4 + 2] as f32,
                ];
                let m = mask.map_or(0.0, |m| m[i] as f32 / 255.0 * 0.7);
                let tint = [255.0, 40.0, 40.0];
                image::Rgb(std::array::from_fn(|k| {
                    (c[k] * (1.0 - m) + tint[k] * m) as u8
                }))
            })
        };
        let tiles = [
            tile(None),
            tile(Some(&grown)),
            tile(Some(&smart)),
            tile(Some(&out)),
        ];
        let mut sheet = image::RgbImage::from_pixel(cw * 4 + 18, ch, image::Rgb([255; 3]));
        for (k, t) in tiles.iter().enumerate() {
            image::imageops::replace(&mut sheet, t, ((cw + 6) * k as u32) as i64, 0);
        }
        sheet.save(dir.join(format!("rb_{n}_{name}.png"))).unwrap();
    }
}
