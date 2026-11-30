use super::*;
use iai_doc::vector::flatten::flatten_path;
use iai_vector::vector::raster::coverage_mask;

/// A picture drawn by a coverage function, anti-aliased 4×4.
fn paint(w: u32, h: u32, ink: impl Fn(f32, f32) -> bool) -> Vec<u8> {
    let mut v = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            let mut n = 0u32;
            for sy in 0..4 {
                for sx in 0..4 {
                    let px = x as f32 + (sx as f32 + 0.5) / 4.0;
                    let py = y as f32 + (sy as f32 + 0.5) / 4.0;
                    n += u32::from(ink(px, py));
                }
            }
            v.push((n * 255 / 16) as u8);
        }
    }
    v
}

fn star(px: f32, py: f32, cx: f32, cy: f32, r_out: f32, r_in: f32) -> bool {
    // A five-pointed star as the union of its triangles' test: inside when
    // the polygon winding says so.
    let pts: Vec<Point> = (0..10)
        .map(|k| {
            let a = std::f32::consts::PI * k as f32 / 5.0 - std::f32::consts::FRAC_PI_2;
            let r = if k % 2 == 0 { r_out } else { r_in };
            Point::new(cx + r * a.cos(), cy + r * a.sin())
        })
        .collect();
    inside(&pts, Point::new(px, py))
}

fn drawn(t: &Tracing, w: u32, h: u32) -> Vec<u8> {
    let mut out = vec![0u8; (w * h) as usize];
    for o in &t.objects {
        let polys = flatten_path(&o.path, 0.1);
        let cov = coverage_mask(&polys, w, h, true);
        for (d, c) in out.iter_mut().zip(cov) {
            *d = (*d).max((c * 255.0).round() as u8);
        }
    }
    out
}

#[test]
fn a_star_keeps_its_ten_sharp_corners_and_a_disc_has_none() {
    let (w, h) = (200, 100);
    let v = paint(w, h, |x, y| {
        star(x, y, 50.0, 52.0, 40.0, 16.0)
            || ((x - 150.0).powi(2) + (y - 50.0).powi(2)).sqrt() < 30.0
    });
    let t = trace(&v, w, h, (0, 0, w, h), &TraceOptions::default()).expect("traced");
    assert_eq!(
        t.objects.len(),
        2,
        "{:?}",
        t.objects.iter().map(|o| o.bounds).collect::<Vec<_>>()
    );
    let star_obj = &t.objects[0];
    let disc = &t.objects[1];
    assert!(star_obj.bounds.0 < 20.0 && disc.bounds.0 > 110.0);
    assert_eq!(star_obj.corners, 10, "star corners");
    assert_eq!(disc.corners, 0, "disc corners");
    assert!(disc.nodes <= 8, "disc nodes {}", disc.nodes);
    assert!(star_obj.nodes <= 20, "star nodes {}", star_obj.nodes);
    let a = check(&v, &drawn(&t, w, h), w, (0, 0, w, h), t.threshold);
    assert!(a.score > 0.97, "{a:?}");
}

#[test]
fn a_ring_keeps_its_hole_and_specks_go() {
    let (w, h) = (120, 120);
    let mut v = paint(w, h, |x, y| {
        let r = ((x - 60.0).powi(2) + (y - 60.0).powi(2)).sqrt();
        (20.0..40.0).contains(&r)
    });
    // A speck of two pixels.
    v[5 * 120 + 5] = 255;
    v[5 * 120 + 6] = 255;
    let t = trace(&v, w, h, (0, 0, w, h), &TraceOptions::default()).expect("traced");
    assert_eq!(t.objects.len(), 1);
    assert_eq!(t.objects[0].path.contours.len(), 2);
    assert_eq!(t.specks, 1);
    let a = check(&v, &drawn(&t, w, h), w, (0, 0, w, h), t.threshold);
    assert!(a.score > 0.98, "{a:?}");
}

#[test]
fn pieces_near_each_other_are_one_object() {
    let (w, h) = (200, 60);
    let v = paint(w, h, |x, y| {
        let dot = |cx: f32| ((x - cx).powi(2) + (y - 30.0).powi(2)).sqrt() < 8.0;
        dot(20.0) || dot(38.0) || dot(150.0)
    });
    let t = trace(&v, w, h, (0, 0, w, h), &TraceOptions::default()).expect("traced");
    assert_eq!(t.objects.len(), 2);
    assert_eq!(t.objects[0].path.contours.len(), 2);
}

#[test]
fn a_mirrored_tracing_is_symmetric_and_symmetry_is_found() {
    let (w, h) = (160, 80);
    // Almost symmetric about x = 80: the right half is a little off.
    let mut v = paint(w, h, |x, y| {
        let lobe = |cx: f32| ((x - cx).powi(2) / 400.0 + (y - 40.0).powi(2) / 100.0) < 1.0;
        lobe(50.0) || lobe(110.0) || (x - 80.0).abs() < 4.0 && (y - 40.0).abs() < 20.0
    });
    let (axis, score) = symmetry(&v, w, (0, 0, w, h), true).expect("axis");
    assert!((axis - 80.0).abs() <= 0.5, "{axis}");
    assert!(score > 0.95, "{score}");
    v[40 * 160 + 130] = 0;
    apply_mirror(
        &mut v,
        w,
        (0, 0, w, h),
        Mirror {
            vertical: true,
            at: 80.0,
            keep_first: true,
        },
    );
    for y in 0..h {
        for x in 0..80 {
            let a = v[(y * w + x) as usize];
            let b = v[(y * w + (159 - x)) as usize];
            assert_eq!(a, b, "{x},{y}");
        }
    }
}

#[test]
fn a_picture_with_nothing_on_it_says_so() {
    let v = vec![0u8; 50 * 50];
    assert_eq!(
        trace(&v, 50, 50, (0, 0, 50, 50), &TraceOptions::default()).unwrap_err(),
        TraceError::Nothing
    );
}

/// The owner's sample of ornaments: `IAI_TRACE_SAMPLE=<png> cargo test -p
/// iai-pro trace_the_sample -- --ignored --nocapture`.
#[test]
#[ignore = "reads a picture named by IAI_TRACE_SAMPLE"]
fn trace_the_sample() {
    let Ok(path) = std::env::var("IAI_TRACE_SAMPLE") else {
        return;
    };
    let img = image::open(&path).expect("open").to_rgba8();
    let (w, h) = img.dimensions();
    let mut v = ink_field(img.as_raw(), false);
    let num = |k: &str, d: f32| {
        std::env::var(k)
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(d)
    };
    let opts = TraceOptions {
        tolerance: num("TOL", 0.5),
        smooth: num("SMOOTH", 0.5),
        min_area: num("MINAREA", 6.0),
        hairlines: num("HAIR", 2.5),
        ..TraceOptions::default()
    };
    let started = std::time::Instant::now();
    keep_hairlines(&mut v, w, h, (0, 0, w, h), opts.hairlines);
    let t = trace(&v, w, h, (0, 0, w, h), &opts).expect("traced");
    let took = started.elapsed();
    let d = drawn(&t, w, h);
    let a = check(&v, &d, w, (0, 0, w, h), t.threshold);
    println!(
        "{w}x{h}: {} objects, threshold {}, specks {}, {took:?}, score {:.4} strict {:.4}, missing {}, extra {}",
        t.objects.len(),
        t.threshold,
        t.specks,
        a.score,
        a.strict,
        a.missing,
        a.extra
    );
    for o in &t.objects {
        let b = o.bounds;
        let area = (
            b.0.max(0.0) as u32,
            b.1.max(0.0) as u32,
            (b.2.ceil() as u32).min(w),
            (b.3.ceil() as u32).min(h),
        );
        let one = check(&v, &d, w, area, t.threshold);
        let sym = symmetry(&v, w, area, true);
        if std::env::var_os("QUIET").is_some() {
            continue;
        }
        println!(
            "  {:?} nodes {} corners {} score {:.4} sym {:?}",
            b, o.nodes, o.corners, one.score, sym
        );
    }
    if let Ok(out) = std::env::var("IAI_TRACE_RENDER") {
        // The tracing alone, four times as large, nodes marked.
        let k = 4.0f32;
        let (rw, rh) = (w * 4, h * 4);
        let mut cov = vec![0.0f32; (rw * rh) as usize];
        let mut marks = Vec::new();
        for o in &t.objects {
            let polys: Vec<Vec<Point>> = flatten_path(&o.path, 0.05)
                .into_iter()
                .map(|p| {
                    p.into_iter()
                        .map(|q| Point::new(q.x * k, q.y * k))
                        .collect()
                })
                .collect();
            for (c, m) in cov.iter_mut().zip(coverage_mask(&polys, rw, rh, true)) {
                *c = c.max(m);
            }
            for c in &o.path.contours {
                for n in &c.nodes {
                    marks.push((n.anchor, n.kind == NodeKind::Cusp));
                }
            }
        }
        let mut rgba: Vec<u8> = cov
            .iter()
            .flat_map(|c| {
                let g = (255.0 * (1.0 - c)) as u8;
                [g, g, g, 255]
            })
            .collect();
        for (p, cusp) in marks {
            let (cx, cy) = ((p.x * k) as i64, (p.y * k) as i64);
            for dy in -1..=1i64 {
                for dx in -1..=1i64 {
                    let (x, y) = (cx + dx, cy + dy);
                    if x >= 0 && y >= 0 && x < i64::from(rw) && y < i64::from(rh) {
                        let i = ((y as u32 * rw + x as u32) * 4) as usize;
                        let c = if cusp { [255, 0, 0] } else { [0, 160, 255] };
                        rgba[i..i + 3].copy_from_slice(&c);
                    }
                }
            }
        }
        image::RgbaImage::from_raw(rw, rh, rgba)
            .expect("render")
            .save(out)
            .expect("save");
    }
    if let Ok(out) = std::env::var("IAI_TRACE_OUT") {
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for (s, dr) in v.iter().zip(&d) {
            let (a, b) = (*s > t.threshold, *dr > 127);
            let px = match (a, b) {
                (true, true) => [40, 40, 40, 255],
                (true, false) => [230, 30, 30, 255],
                (false, true) => [30, 90, 230, 255],
                (false, false) => [255, 255, 255, 255],
            };
            rgba.extend_from_slice(&px);
        }
        image::RgbaImage::from_raw(w, h, rgba)
            .expect("diff")
            .save(out)
            .expect("save");
    }
}

/// A picture of flat colours (a logo): `IAI_TRACE_SAMPLE=<png> IAI_TRACE_RENDER=<png>
/// cargo test -p iai-pro --lib trace_the_sample_in_colour -- --ignored --nocapture`.
#[test]
#[ignore = "reads a picture named by IAI_TRACE_SAMPLE"]
fn trace_the_sample_in_colour() {
    let Ok(path) = std::env::var("IAI_TRACE_SAMPLE") else {
        return;
    };
    let img = image::open(&path).expect("open").to_rgba8();
    let (w, h) = img.dimensions();
    let rgba = img.as_raw();
    let started = std::time::Instant::now();
    let max = std::env::var("COLORS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(12);
    let p = color::palette(rgba, w, (0, 0, w, h), max).expect("palette");
    println!("palette {:?}", started.elapsed());
    println!("palette bg {:?} ink? {}", p.background, p.is_ink());
    for s in &p.colours {
        println!("  {:?} {:.3}", s.rgb, s.share);
    }
    let shapes =
        trace_colours(rgba, w, h, (0, 0, w, h), &TraceOptions::default(), &p).expect("traced");
    // Lay them on the background, largest first.
    let bg = p.background.rgb;
    let mut out: Vec<u8> = (0..w * h).flat_map(|_| bg).collect();
    for s in &shapes {
        let polys = flatten_path(&s.path, 0.1);
        let cov = coverage_mask(&polys, w, h, true);
        for (i, c) in cov.iter().enumerate() {
            for k in 0..3 {
                let o = &mut out[i * 3 + k];
                *o = (f32::from(*o) * (1.0 - c) + f32::from(s.rgb[k]) * c).round() as u8;
            }
        }
        println!(
            "  layer {:?} nodes {} corners {}",
            s.rgb, s.nodes, s.corners
        );
    }
    let a = color::agreement(rgba, &out, w, (0, 0, w, h), bg, true);
    if let (Ok(o), Some(m)) = (std::env::var("IAI_TRACE_WRONG"), a.mask.as_ref()) {
        let px: Vec<u8> = rgba
            .chunks_exact(4)
            .zip(m)
            .flat_map(|(p, &bad)| {
                if bad {
                    [230, 0, 0]
                } else {
                    let l = |c: u8| (f32::from(c) * 0.35 + 255.0 * 0.65) as u8;
                    [l(p[0]), l(p[1]), l(p[2])]
                }
            })
            .collect();
        image::RgbImage::from_raw(w, h, px)
            .expect("img")
            .save(o)
            .expect("save");
    }
    println!(
        "{w}x{h}: {} colours, {:?}, colour score {:.4}, wrong {}",
        shapes.len(),
        started.elapsed(),
        a.score,
        a.wrong
    );
    if let Ok(o) = std::env::var("IAI_TRACE_RENDER") {
        image::RgbImage::from_raw(w, h, out)
            .expect("img")
            .save(o)
            .expect("save");
    }
}

/// The objects of a picture of flat colours, numbered: `IAI_TRACE_SAMPLE=<png>
/// IAI_TRACE_RENDER=<png> cargo test -p iai-pro --lib objects_of_the_sample -- --ignored --nocapture`.
#[test]
#[ignore = "reads a picture named by IAI_TRACE_SAMPLE"]
fn objects_of_the_sample() {
    let Ok(path) = std::env::var("IAI_TRACE_SAMPLE") else {
        return;
    };
    let img = image::open(&path).expect("open").to_rgba8();
    let (w, h) = img.dimensions();
    let rgba = img.as_raw();
    let started = std::time::Instant::now();
    let p = color::palette(rgba, w, (0, 0, w, h), 12).expect("palette");
    let objs = objects::find(rgba, w, h, (0, 0, w, h), &p);
    println!("{} objects in {:?}", objs.objects.len(), started.elapsed());
    for o in &objs.objects {
        let mask = objs.mask(&[o.id]);
        let outline = objects::outline_of(&mask, w, h, o.bounds);
        let f = objects::fits(&mask, w, o.bounds, outline.as_ref());
        let best = f
            .first()
            .map(|(s, v)| format!("{:.3} {:?}", v, s))
            .unwrap_or_default();
        let best: String = best.chars().take(90).collect();
        println!(
            "  #{} {:?} area {} w {:.1} {:?} touches {:?} | {}",
            o.id, o.rgb, o.area, o.width, o.bounds, o.touches, best
        );
    }
    if let Ok(out) = std::env::var("IAI_TRACE_RENDER") {
        let (px, dw, dh) = objects::numbered(rgba, &objs, (0, 0, w, h), 2);
        image::RgbaImage::from_raw(dw, dh, px)
            .expect("img")
            .save(out)
            .expect("save");
    }
}

/// Line art as outlined pieces: `IAI_TRACE_SAMPLE=<png> IAI_TRACE_RENDER=<png>
/// cargo test -p iai-pro --lib outlined_sample -- --ignored --nocapture`. The
/// render: the pieces drawn back to front, fill and stroke, twice as large.
#[test]
#[ignore = "reads a picture named by IAI_TRACE_SAMPLE"]
fn outlined_sample() {
    use iai_doc::vector::object::VectorObjectData;
    use iai_doc::vector::style::{LineJoin, VectorStyle};
    use iai_geom::vector::affine::AffineTransform;
    let Ok(path) = std::env::var("IAI_TRACE_SAMPLE") else {
        return;
    };
    let img = image::open(&path).expect("open").to_rgba8();
    let (w, h) = img.dimensions();
    let rgba = img.as_raw();
    let started = std::time::Instant::now();
    let colours = std::env::var("IAI_TRACE_COLORS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8);
    let p = color::palette(rgba, w, (0, 0, w, h), colours).expect("palette");
    let objs = objects::find(rgba, w, h, (0, 0, w, h), &p);
    let num = |k: &str| -> Vec<u32> {
        std::env::var(k)
            .unwrap_or_default()
            .split(',')
            .filter_map(|v| v.trim().parse().ok())
            .collect()
    };
    let opts = outlined::OutlinedOptions {
        line: num("IAI_OUTLINE_LINE").first().copied(),
        cells: num("IAI_OUTLINE_CELLS"),
        ..outlined::OutlinedOptions::default()
    };
    let out = outlined::analyse(&objs, &opts).expect("outlined");
    println!(
        "{} pieces, stroke {:.1} {:?}, in {:?}",
        out.pieces.len(),
        out.stroke,
        out.stroke_rgb,
        started.elapsed()
    );
    for r in &out.overlaps {
        println!(
            "  {} over {} {}",
            r.front,
            r.back,
            if r.sure { "" } else { "(guess)" }
        );
    }
    for pc in &out.pieces {
        println!(
            "  piece {} hidden {} nodes {} bounds {:?}",
            pc.cell,
            pc.hidden,
            pc.path.total_nodes(),
            objs.get(pc.cell).map(|o| o.bounds)
        );
    }
    if let Ok(o) = std::env::var("IAI_TRACE_RENDER") {
        let k = 2u8;
        let (rw, rh) = (w * 2, h * 2);
        let mut canvas = vec![255u8; (rw * rh * 4) as usize];
        let mut put = |object: &VectorObjectData| {
            let Some(r) = iai_vector::vector::display::rasterize_for_display(object, k) else {
                return;
            };
            for y in 0..r.height {
                for x in 0..r.width {
                    let (cx, cy) = (x as i32 + r.offset.0, y as i32 + r.offset.1);
                    if cx < 0 || cy < 0 || cx >= rw as i32 || cy >= rh as i32 {
                        continue;
                    }
                    let s = &r.rgba[((y * r.width + x) * 4) as usize..][..4];
                    let a = f32::from(s[3]) / 255.0;
                    let d = ((cy as u32 * rw + cx as u32) * 4) as usize;
                    for c in 0..3 {
                        canvas[d + c] =
                            (f32::from(s[c]) * a + f32::from(canvas[d + c]) * (1.0 - a)) as u8;
                    }
                }
            }
        };
        let sc = out.stroke_rgb;
        for pc in &out.pieces {
            let mut style = VectorStyle::from_shape_fields(
                true,
                [pc.fill[0], pc.fill[1], pc.fill[2], 255],
                out.stroke,
                [sc[0], sc[1], sc[2], 255],
            );
            style.stroke_style.join = LineJoin::Round;
            put(&VectorObjectData::new(
                pc.path.clone(),
                style,
                AffineTransform::IDENTITY,
            ));
        }
        if let Some(l) = &out.loose {
            let style =
                VectorStyle::from_shape_fields(true, [sc[0], sc[1], sc[2], 255], 0.0, [0; 4]);
            put(&VectorObjectData::new(
                l.clone(),
                style,
                AffineTransform::IDENTITY,
            ));
        }
        image::RgbaImage::from_raw(rw, rh, canvas)
            .expect("img")
            .save(o)
            .expect("save");
    }
}
