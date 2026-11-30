//! Tracing a picture into vector shapes, as a designer redraws an ornament
//! or a logo: the outlines of the ink (dark on light, or the other way),
//! sharp where the drawing is sharp and smooth where it curves, holes kept,
//! specks dropped, the pieces that belong together kept together.
//!
//! 1. The picture becomes an ink field ([`ink_field`]); an optional mirror
//!    makes a symmetric drawing exactly symmetric ([`Mirror`]).
//! 2. Marching squares draws the outlines at sub-pixel precision
//!    ([`march`]).
//! 3. Each outline's corners are found by its turn measured at two scales:
//!    a true corner turns as much at both, a small curve turns more at the
//!    larger. The rest is smoothed lightly (corners pinned, the outline
//!    neither shrinking nor growing) and fitted with cubics ([`fit`]).
//! 4. Outlines are grouped: holes into the ink around them, pieces closer
//!    than `group_gap` into one object.
//!
//! [`check`] measures a tracing against the picture, for the agent to judge
//! and redo its work.

pub mod color;
pub mod fit;
pub mod frames;
pub mod letters;
pub mod march;
pub mod objects;
pub mod outlined;
pub mod regions;

use iai_doc::vector::path::{Contour, FillRule, Node, NodeKind, PathData};
use iai_geom::geometry::Point;

use fit::{Cubic, add, dot, mul, sub, unit};
use march::{Field, Ring};

/// More outlines than this is a photo or noise, not a drawing.
pub const MAX_RINGS: usize = 40_000;

/// How a picture is traced.
#[derive(Clone, Debug)]
pub struct TraceOptions {
    /// The ink level of an edge, 1 to 254; `None` finds it (Otsu).
    pub threshold: Option<u8>,
    /// Light ink on a dark ground.
    pub invert: bool,
    /// The farthest the curves may stray from the outline, in pixels.
    pub tolerance: f32,
    /// How much the outline is smoothed before fitting, 0 to 1.
    pub smooth: f32,
    /// A turn sharper than this (degrees) is a corner.
    pub corner_angle: f32,
    /// Pieces and holes smaller than this (square pixels) are dropped.
    pub min_area: f32,
    /// Pieces closer than this (pixels) are one object; `None`: 1.5 % of
    /// the traced area's diagonal.
    pub group_gap: Option<f32>,
    pub mirror: Option<Mirror>,
    /// Faint thin lines are raised this many times at most before tracing
    /// (1 leaves them); see [`keep_hairlines`].
    pub hairlines: f32,
    /// How far (pixels) an edge is looked along to tell a corner from a
    /// ripple, and the scale the smoothing irons out: 2 follows the pixels
    /// closely; 4–6 reads a jagged JPEG edge as the smooth line it is.
    pub reach: f32,
}

impl Default for TraceOptions {
    fn default() -> Self {
        Self {
            threshold: None,
            invert: false,
            tolerance: 0.5,
            smooth: 0.5,
            corner_angle: 60.0,
            min_area: 6.0,
            group_gap: None,
            mirror: None,
            hairlines: 2.5,
            reach: REACH,
        }
    }
}

/// One half of the picture laid over the other before tracing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mirror {
    /// A vertical axis (left and right are mirrored); else horizontal.
    pub vertical: bool,
    /// The axis, in pixels from the field's left (or top) edge.
    pub at: f32,
    /// The left (or top) half is kept; else the right (or bottom).
    pub keep_first: bool,
}

/// The ink of an RGBA picture: dark on light (or light on dark when
/// `invert`), transparency counting as no ink.
pub fn ink_field(rgba: &[u8], invert: bool) -> Vec<u8> {
    rgba.chunks_exact(4)
        .map(|p| {
            let lum =
                (u32::from(p[0]) * 299 + u32::from(p[1]) * 587 + u32::from(p[2]) * 114) / 1000;
            let ink = if invert { lum } else { 255 - lum };
            ((ink * u32::from(p[3])) / 255) as u8
        })
        .collect()
}

/// Strengthen faint thin lines: where the strongest ink within two pixels
/// is weak but clearly there (a hairline drawn lighter than a pixel), it is
/// raised toward full ink, at most `gain` times; strokes that reach full ink
/// somewhere near are left as they are. Small pictures lose their hairlines
/// to the threshold without this.
pub fn keep_hairlines(values: &mut [u8], w: u32, h: u32, scan: (u32, u32, u32, u32), gain: f32) {
    let (x0, y0, x1, y1) = scan;
    if gain <= 1.0 || x1 <= x0 || y1 <= y0 {
        return;
    }
    const R: i64 = 2;
    // The local maximum, rows first then columns (a square window).
    let width = (x1 - x0) as usize;
    let height = (y1 - y0) as usize;
    let at = |x: usize, y: usize| (y0 as usize + y) * w as usize + x0 as usize + x;
    let mut rows = vec![0u8; width * height];
    for y in 0..height {
        for x in 0..width {
            let lo = (x as i64 - R).max(0) as usize;
            let hi = ((x as i64 + R) as usize).min(width - 1);
            let m = (lo..=hi)
                .filter_map(|k| values.get(at(k, y)).copied())
                .max()
                .unwrap_or(0);
            rows[y * width + x] = m;
        }
    }
    let _ = h;
    for y in 0..height {
        let lo = (y as i64 - R).max(0) as usize;
        let hi = ((y as i64 + R) as usize).min(height - 1);
        for x in 0..width {
            let m = (lo..=hi).map(|k| rows[k * width + x]).max().unwrap_or(0);
            if !(24..250).contains(&m) {
                continue;
            }
            let g = (250.0 / f32::from(m)).min(gain);
            if let Some(v) = values.get_mut(at(x, y)) {
                *v = (f32::from(*v) * g).round().min(255.0) as u8;
            }
        }
    }
}

/// Otsu's threshold of the field inside `scan`, kept between 40 and 215 so a
/// page of almost nothing still traces at a sensible level.
pub fn otsu(values: &[u8], w: u32, scan: (u32, u32, u32, u32)) -> u8 {
    let (x0, y0, x1, y1) = scan;
    let mut hist = [0u64; 256];
    for y in y0..y1 {
        let row = y as usize * w as usize;
        for x in x0..x1 {
            if let Some(&v) = values.get(row + x as usize) {
                hist[usize::from(v)] += 1;
            }
        }
    }
    let total: u64 = hist.iter().sum();
    if total == 0 {
        return 128;
    }
    let sum: f64 = hist
        .iter()
        .enumerate()
        .map(|(i, &c)| i as f64 * c as f64)
        .sum();
    let (mut w0, mut sum0, mut best, mut at) = (0u64, 0.0f64, -1.0f64, 128usize);
    for (t, &c) in hist.iter().enumerate() {
        w0 += c;
        if w0 == 0 {
            continue;
        }
        let w1 = total - w0;
        if w1 == 0 {
            break;
        }
        sum0 += t as f64 * c as f64;
        let m0 = sum0 / w0 as f64;
        let m1 = (sum - sum0) / w1 as f64;
        let between = w0 as f64 * w1 as f64 * (m0 - m1) * (m0 - m1);
        if between > best {
            best = between;
            at = t;
        }
    }
    (at as u8).clamp(40, 215)
}

/// Lay one half of the field inside `scan` over the other.
pub fn apply_mirror(values: &mut [u8], w: u32, scan: (u32, u32, u32, u32), m: Mirror) {
    let (x0, y0, x1, y1) = scan;
    let src = values.to_vec();
    let get = |x: i64, y: i64| -> f32 {
        if x < i64::from(x0) || y < i64::from(y0) || x >= i64::from(x1) || y >= i64::from(y1) {
            return 0.0;
        }
        src.get(y as usize * w as usize + x as usize)
            .copied()
            .map_or(0.0, f32::from)
    };
    for y in y0..y1 {
        for x in x0..x1 {
            // The pixel's centre, and its mirror image.
            let c = if m.vertical {
                x as f32 + 0.5
            } else {
                y as f32 + 0.5
            };
            let first_side = c < m.at;
            if first_side == m.keep_first {
                continue;
            }
            let mc = 2.0 * m.at - c - 0.5;
            let lo = mc.floor();
            let t = mc - lo;
            let lo = lo as i64;
            let v = if m.vertical {
                get(lo, i64::from(y)) * (1.0 - t) + get(lo + 1, i64::from(y)) * t
            } else {
                get(i64::from(x), lo) * (1.0 - t) + get(i64::from(x), lo + 1) * t
            };
            if let Some(slot) = values.get_mut(y as usize * w as usize + x as usize) {
                *slot = v.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

/// A traced object: one compound path (even-odd), where it lies.
#[derive(Clone, Debug)]
pub struct Traced {
    pub path: PathData,
    /// `(x0, y0, x1, y1)` in the field's pixels.
    pub bounds: (f32, f32, f32, f32),
    pub nodes: usize,
    pub corners: usize,
}

/// What a tracing came to.
#[derive(Clone, Debug)]
pub struct Tracing {
    pub objects: Vec<Traced>,
    pub threshold: u8,
    /// Outlines dropped as specks.
    pub specks: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TraceError {
    /// No ink at that threshold in the area.
    Nothing,
    /// Too many outlines: a photo, or noise.
    TooMany(usize),
}

/// Trace the field's `scan` area (pixels, end exclusive).
pub fn trace(
    values: &[u8],
    w: u32,
    h: u32,
    scan: (u32, u32, u32, u32),
    opts: &TraceOptions,
) -> Result<Tracing, TraceError> {
    let threshold = opts.threshold.unwrap_or_else(|| otsu(values, w, scan));
    let field = Field { values, w, h, scan };
    let rings = march::rings(&field, f32::from(threshold) + 0.5);
    if rings.len() > MAX_RINGS {
        return Err(TraceError::TooMany(rings.len()));
    }
    let before = rings.len();
    let rings: Vec<Ring> = rings
        .into_iter()
        .filter(|r| r.area.abs() >= opts.min_area.max(0.0))
        .collect();
    let specks = before - rings.len();
    if !rings.iter().any(|r| r.area > 0.0) {
        return Err(TraceError::Nothing);
    }
    let diag = {
        let (x0, y0, x1, y1) = scan;
        (((x1 - x0) as f32).powi(2) + ((y1 - y0) as f32).powi(2)).sqrt()
    };
    let gap = opts.group_gap.unwrap_or((diag * 0.015).max(3.0));
    let groups = group(&rings, gap);
    let mut objects = Vec::with_capacity(groups.len());
    for members in groups {
        let mut contours = Vec::new();
        let mut corners = 0;
        let mut b = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for &i in &members {
            let Some(r) = rings.get(i) else { continue };
            let (c, k) = outline(&r.pts, opts);
            if let Some(c) = c {
                corners += k;
                contours.push(c);
            }
            for p in &r.pts {
                b = (b.0.min(p.x), b.1.min(p.y), b.2.max(p.x), b.3.max(p.y));
            }
        }
        if contours.is_empty() {
            continue;
        }
        let nodes = contours.iter().map(|c| c.nodes.len()).sum();
        objects.push(Traced {
            path: PathData::new(contours, FillRule::EvenOdd),
            bounds: b,
            nodes,
            corners,
        });
    }
    // Top to bottom, then left to right, as a person reads the page.
    objects.sort_by(|a, b| {
        let row = |o: &Traced| (o.bounds.1 / 8.0).floor();
        row(a)
            .total_cmp(&row(b))
            .then(a.bounds.0.total_cmp(&b.bounds.0))
    });
    if objects.is_empty() {
        return Err(TraceError::Nothing);
    }
    Ok(Tracing {
        objects,
        threshold,
        specks,
    })
}

fn bbox(pts: &[Point]) -> (f32, f32, f32, f32) {
    pts.iter()
        .fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |b, p| {
            (b.0.min(p.x), b.1.min(p.y), b.2.max(p.x), b.3.max(p.y))
        })
}

fn inside(pts: &[Point], p: Point) -> bool {
    let n = pts.len();
    let mut c = false;
    let mut j = n.wrapping_sub(1);
    for i in 0..n {
        let (a, b) = (pts[i], pts[j % n]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            c = !c;
        }
        j = i;
    }
    c
}

/// Some point of `a` lies within `gap` of some point of `b`. Long outlines
/// are sampled (at most 800 points each), the gap widened by the sampling
/// step so a near pair is not missed between samples.
fn close(a: &[Point], b: &[Point], gap: f32) -> bool {
    let step = |pts: &[Point]| (pts.len() / 800).max(1);
    let (sa, sb) = (step(a), step(b));
    // Outline points are about a pixel apart.
    let reach = gap + (sa.max(sb) as f32) * 0.75;
    let reach2 = reach * reach;
    a.iter().step_by(sa).any(|p| {
        b.iter().step_by(sb).any(|q| {
            let (dx, dy) = (p.x - q.x, p.y - q.y);
            dx * dx + dy * dy <= reach2
        })
    })
}

/// The rings as objects: each hole with the ink around it, pieces closer
/// than `gap` together. Indices into `rings`.
fn group(rings: &[Ring], gap: f32) -> Vec<Vec<usize>> {
    let n = rings.len();
    // No gap too wide: one object of everything.
    if gap >= f32::MAX {
        return vec![(0..n).collect()];
    }
    let boxes: Vec<_> = rings.iter().map(|r| bbox(&r.pts)).collect();
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(p: &mut [usize], mut i: usize) -> usize {
        while p[i] != i {
            p[i] = p[p[i]];
            i = p[i];
        }
        i
    }
    let join = |p: &mut Vec<usize>, a: usize, b: usize| {
        let (ra, rb) = (find(p, a), find(p, b));
        if ra != rb {
            p[ra] = rb;
        }
    };
    // Holes: into the smallest ink outline around them.
    let outers: Vec<usize> = (0..n).filter(|&i| rings[i].area > 0.0).collect();
    for h in (0..n).filter(|&i| rings[i].area < 0.0) {
        let hb = boxes[h];
        let probe = rings[h].pts[0];
        let around = outers
            .iter()
            .copied()
            .filter(|&o| {
                let ob = boxes[o];
                ob.0 <= hb.0 && ob.1 <= hb.1 && ob.2 >= hb.2 && ob.3 >= hb.3
            })
            .filter(|&o| inside(&rings[o].pts, probe))
            .min_by(|&a, &b| rings[a].area.total_cmp(&rings[b].area));
        if let Some(o) = around {
            join(&mut parent, h, o);
        }
    }
    // Pieces near one another.
    let mut order: Vec<usize> = outers.clone();
    order.sort_by(|&a, &b| boxes[a].0.total_cmp(&boxes[b].0));
    for (k, &a) in order.iter().enumerate() {
        let ab = boxes[a];
        for &b in &order[k + 1..] {
            let bb = boxes[b];
            if bb.0 > ab.2 + gap {
                break;
            }
            let dx = (bb.0 - ab.2).max(ab.0 - bb.2).max(0.0);
            let dy = (bb.1 - ab.3).max(ab.1 - bb.3).max(0.0);
            if dx <= gap && dy <= gap && close(&rings[a].pts, &rings[b].pts, gap) {
                join(&mut parent, a, b);
            }
        }
    }
    let mut groups: std::collections::BTreeMap<usize, Vec<usize>> = Default::default();
    for i in 0..n {
        let r = find(&mut parent, i);
        groups.entry(r).or_default().push(i);
    }
    groups
        .into_values()
        .filter(|g| g.iter().any(|&i| rings[i].area > 0.0))
        .collect()
}

/// Turn angle (radians) at point `i` of a closed outline, measured to the
/// points `reach` away along it each way.
fn turn(pts: &[Point], cum: &[f32], total: f32, i: usize, reach: f32) -> f32 {
    let n = pts.len();
    let at = |d: f32| -> Point {
        // The point at arc distance d (wrapping) from point 0.
        let d = d.rem_euclid(total);
        let k = cum
            .partition_point(|&c| c <= d)
            .saturating_sub(1)
            .min(n - 1);
        let a = pts[k];
        let b = pts[(k + 1) % n];
        let seg = cum.get(k + 1).copied().unwrap_or(total) - cum[k];
        let t = if seg > 1e-6 { (d - cum[k]) / seg } else { 0.0 };
        a.lerp(b, t.clamp(0.0, 1.0))
    };
    let here = pts[i];
    let back = at(cum[i] - reach);
    let ahead = at(cum[i] + reach);
    let v_in = unit(sub(here, back));
    let v_out = unit(sub(ahead, here));
    if fit::len(v_in) == 0.0 || fit::len(v_out) == 0.0 {
        return 0.0;
    }
    dot(v_in, v_out).clamp(-1.0, 1.0).acos()
}

/// Corner reach in pixels.
const REACH: f32 = 2.0;

/// The corners of a closed outline: indices into `pts`, in order.
fn corners(pts: &[Point], corner_angle: f32, reach: f32) -> Vec<usize> {
    let n = pts.len();
    if n < 8 {
        return Vec::new();
    }
    let mut cum = Vec::with_capacity(n);
    let mut acc = 0.0f32;
    for i in 0..n {
        cum.push(acc);
        acc += pts[i].distance_to(pts[(i + 1) % n]);
    }
    let total = acc;
    if total < reach * 8.0 {
        return Vec::new();
    }
    let limit = corner_angle.to_radians();
    // The turn seen from twice the reach is the corner's size (an
    // anti-aliased tip looks blunt from close by); a small curve turns
    // about twice as much there as from the reach, a corner about as much.
    let mut sharp = vec![0.0f32; n];
    let mut cand: Vec<usize> = Vec::new();
    for i in 0..n {
        let near = turn(pts, &cum, total, i, reach);
        if near < limit * 0.5 {
            continue;
        }
        let far = turn(pts, &cum, total, i, reach * 2.0);
        if far > limit && far < near * 1.6 {
            sharp[i] = far;
            cand.push(i);
        }
    }
    let a1 = sharp;
    // Keep the sharpest point of each cluster.
    cand.sort_by(|&a, &b| a1[b].total_cmp(&a1[a]));
    let mut kept: Vec<usize> = Vec::new();
    for c in cand {
        let near = kept.iter().any(|&k| {
            let d = (cum[c] - cum[k]).abs();
            d.min(total - d) < reach * 1.5
        });
        if !near {
            kept.push(c);
        }
    }
    kept.sort_unstable();
    kept
}

/// Taubin smoothing of a closed outline, `pinned` points held: it smooths
/// without shrinking.
fn smooth(pts: &mut [Point], pinned: &[bool], passes: usize) {
    let n = pts.len();
    if n < 5 {
        return;
    }
    for _ in 0..passes {
        for factor in [0.5f32, -0.53] {
            let prev = pts.to_vec();
            for i in 0..n {
                if pinned[i] {
                    continue;
                }
                let a = prev[(i + n - 1) % n];
                let b = prev[(i + 1) % n];
                let mid = mul(add(a, b), 0.5);
                pts[i] = add(prev[i], mul(sub(mid, prev[i]), factor));
            }
        }
    }
}

/// The direction from point `i` toward the points ahead (or behind), seen
/// from about `REACH` away.
fn tangent(pts: &[Point], i: usize, ahead: bool) -> Point {
    let n = pts.len();
    let here = pts[i];
    let mut k = i;
    for _ in 0..n {
        k = if ahead { (k + 1) % n } else { (k + n - 1) % n };
        if pts[k].distance_to(here) >= REACH || k == i {
            break;
        }
    }
    unit(sub(pts[k], here))
}

/// A closed outline (dense points) as a contour of cubics, corners kept.
pub fn outline_ring(raw: &[Point], opts: &TraceOptions) -> Option<Contour> {
    outline(raw, opts).0
}

/// A closed outline as a contour of cubics (`None` when it degenerates),
/// and how many corners it kept.
fn outline(raw: &[Point], opts: &TraceOptions) -> (Option<Contour>, usize) {
    let mut pts = raw.to_vec();
    let n = pts.len();
    if n < 3 {
        return (None, 0);
    }
    let reach = opts.reach.max(REACH);
    let cs = corners(&pts, opts.corner_angle, reach);
    let mut pinned = vec![false; n];
    for &c in &cs {
        pinned[c] = true;
    }
    // Taubin's pass irons out ripples a few points long; as many more passes
    // as the reach is wider, squared, iron out the wider ones.
    let k = reach / REACH;
    let passes = (opts.smooth.clamp(0.0, 1.0) * 6.0 * k * k).round() as usize;
    smooth(&mut pts, &pinned, passes);
    let tol = opts.tolerance.max(0.05);
    let mut cubics: Vec<Cubic> = Vec::new();
    let mut corner_start: Vec<bool> = Vec::new();
    if cs.is_empty() {
        // A smooth loop: start where it turns most, close it smoothly.
        let seam = {
            let mut cum = Vec::with_capacity(n);
            let mut acc = 0.0f32;
            for i in 0..n {
                cum.push(acc);
                acc += pts[i].distance_to(pts[(i + 1) % n]);
            }
            (0..n)
                .max_by(|&a, &b| {
                    turn(&pts, &cum, acc, a, REACH).total_cmp(&turn(&pts, &cum, acc, b, REACH))
                })
                .unwrap_or(0)
        };
        let run: Vec<Point> = (0..=n).map(|k| pts[(seam + k) % n]).collect();
        let t = unit(sub(tangent(&pts, seam, true), tangent(&pts, seam, false)));
        fit::fit_run(&run, t, mul(t, -1.0), tol, &mut cubics);
        corner_start = vec![false; cubics.len()];
    } else {
        for (ci, &start) in cs.iter().enumerate() {
            let end = cs[(ci + 1) % cs.len()];
            let mut run = Vec::new();
            let mut k = start;
            loop {
                run.push(pts[k]);
                if k == end && run.len() > 1 {
                    break;
                }
                k = (k + 1) % n;
                if run.len() > n + 1 {
                    break;
                }
            }
            if run.len() < 2 {
                continue;
            }
            let left = tangent(&pts, start, true);
            let right = tangent(&pts, end, false);
            let first = cubics.len();
            fit::fit_run(&run, left, right, tol, &mut cubics);
            for i in first..cubics.len() {
                corner_start.push(i == first);
            }
        }
    }
    (contour_of(&cubics, &corner_start, tol), cs.len())
}

/// The cubics of a closed outline as a contour: a node where each begins,
/// sharp where `corner_start` says, straight segments without handles.
pub fn contour_of(cubics: &[Cubic], corner_start: &[bool], tol: f32) -> Option<Contour> {
    let m = cubics.len();
    if m == 0 {
        return None;
    }
    let line: Vec<bool> = cubics
        .iter()
        .map(|c| fit::is_line(c, (tol * 0.25).max(0.05)))
        .collect();
    let mut nodes = Vec::with_capacity(m);
    for k in 0..m {
        let cur = cubics[k];
        let prev_k = (k + m - 1) % m;
        let prev = cubics[prev_k];
        for p in [cur[0], cur[1], prev[2]] {
            if !p.x.is_finite() || !p.y.is_finite() {
                return None;
            }
        }
        let out_handle = (!line[k] && cur[1].distance_to(cur[0]) > 1e-4).then_some(cur[1]);
        let in_handle = (!line[prev_k] && prev[2].distance_to(cur[0]) > 1e-4).then_some(prev[2]);
        let corner = corner_start.get(k).copied().unwrap_or(true);
        let kind = match (corner, in_handle, out_handle) {
            (false, Some(ih), Some(oh)) => {
                let a = unit(sub(cur[0], ih));
                let b = unit(sub(oh, cur[0]));
                if dot(a, b) > 0.985 {
                    NodeKind::Smooth
                } else {
                    NodeKind::Cusp
                }
            }
            _ => NodeKind::Cusp,
        };
        nodes.push(Node {
            anchor: cur[0],
            in_handle,
            out_handle,
            kind,
        });
    }
    Some(Contour::new(nodes, true))
}

/// The best mirror axis of the ink in `area` (pixels, end exclusive) and
/// how well the two halves agree, 0 to 1: `vertical` axes mirror left and
/// right.
pub fn symmetry(
    values: &[u8],
    w: u32,
    area: (u32, u32, u32, u32),
    vertical: bool,
) -> Option<(f32, f32)> {
    let (x0, y0, x1, y1) = area;
    if x1 <= x0 + 2 || y1 <= y0 + 2 {
        return None;
    }
    let get = |x: i64, y: i64| -> f32 {
        if x < i64::from(x0) || y < i64::from(y0) || x >= i64::from(x1) || y >= i64::from(y1) {
            return 0.0;
        }
        values
            .get(y as usize * w as usize + x as usize)
            .copied()
            .map_or(0.0, f32::from)
    };
    // Step through pixels with a stride so a large area stays quick.
    let span = if vertical { x1 - x0 } else { y1 - y0 };
    let stride = (((x1 - x0) * (y1 - y0)) / 120_000).max(1) as usize;
    let centre = if vertical {
        (x0 + x1) as f32 / 2.0
    } else {
        (y0 + y1) as f32 / 2.0
    };
    let reach = (span as f32 * 0.06).max(2.0);
    let mut best: Option<(f32, f32)> = None;
    let mut a = centre - reach;
    while a <= centre + reach {
        let (mut both, mut either) = (0.0f64, 0.0f64);
        for y in (y0..y1).step_by(stride) {
            for x in x0..x1 {
                let v = get(i64::from(x), i64::from(y));
                let m = if vertical {
                    get((2.0 * a - x as f32 - 1.0).round() as i64, i64::from(y))
                } else {
                    get(i64::from(x), (2.0 * a - y as f32 - 1.0).round() as i64)
                };
                both += f64::from(v.min(m));
                either += f64::from(v.max(m));
            }
        }
        let score = if either > 0.0 {
            (both / either) as f32
        } else {
            0.0
        };
        if best.is_none_or(|b| score > b.1) {
            best = Some((a, score));
        }
        a += 0.5;
    }
    best
}

/// How a tracing agrees with the picture it was traced from.
#[derive(Clone, Debug, PartialEq)]
pub struct Agreement {
    /// The share of the ink drawn right, 0 to 1: a pixel is wrong only
    /// when the other side has no ink within a pixel of it, so an edge laid
    /// a fraction of a pixel off does not count; a missing or added piece
    /// does.
    pub score: f32,
    /// Shared ink over all ink, pixel by pixel (soft IoU), 0 to 1: strict
    /// on edges, mostly of use on large pictures.
    pub strict: f32,
    /// Pixels of the picture's ink the tracing leaves out.
    pub missing: u64,
    /// Pixels the tracing inks that the picture does not.
    pub extra: u64,
    /// Pixels of ink in the picture.
    pub ink: u64,
    /// The worst cells: `(x, y, size, missing, extra)`.
    pub worst: Vec<(u32, u32, u32, u64, u64)>,
}

/// Compare the picture's ink (`source`, read about `threshold`) with the
/// tracing's coverage (`drawn`, 0 to 255), both `w` wide, inside `area`.
pub fn check(
    source: &[u8],
    drawn: &[u8],
    w: u32,
    area: (u32, u32, u32, u32),
    threshold: u8,
) -> Agreement {
    let (x0, y0, x1, y1) = area;
    let cell = (((x1 - x0).max(y1 - y0)) / 24).clamp(12, 96);
    let cols = (x1 - x0).div_ceil(cell) as usize;
    let rows = (y1 - y0).div_ceil(cell) as usize;
    let mut cells = vec![(0u64, 0u64); cols * rows];
    // The picture's ink as coverage: a ramp across the threshold, as wide
    // as it can be with the paper still at 0 and full ink at 1.
    let t = f32::from(threshold);
    let half = (t + 0.5).min(255.0 - t - 0.5).max(1.0);
    let lo = t + 0.5 - half;
    let cov_a = |i: usize| -> f32 {
        let s = source.get(i).copied().map_or(0.0, f32::from);
        ((s - lo) / (2.0 * half)).clamp(0.0, 1.0)
    };
    let cov_b = |i: usize| -> f32 { drawn.get(i).copied().map_or(0.0, f32::from) / 255.0 };
    let index = |x: u32, y: u32| y as usize * w as usize + x as usize;
    // Any ink of `cov` within a pixel of (x, y), inside the area.
    let near = |cov: &dyn Fn(usize) -> f32, x: u32, y: u32| -> bool {
        for yy in y.saturating_sub(1).max(y0)..=(y + 1).min(y1 - 1) {
            for xx in x.saturating_sub(1).max(x0)..=(x + 1).min(x1 - 1) {
                if cov(index(xx, yy)) > 0.5 {
                    return true;
                }
            }
        }
        false
    };
    let (mut both, mut either) = (0.0f64, 0.0f64);
    let (mut missing, mut extra, mut ink, mut drawn_ink) = (0u64, 0u64, 0u64, 0u64);
    for y in y0..y1 {
        for x in x0..x1 {
            let i = index(x, y);
            let (a, b) = (cov_a(i), cov_b(i));
            both += f64::from(a.min(b));
            either += f64::from(a.max(b));
            let c = ((y - y0) / cell) as usize * cols + ((x - x0) / cell) as usize;
            if a > 0.5 {
                ink += 1;
                if b <= 0.5 && !near(&cov_b, x, y) {
                    missing += 1;
                    if let Some(slot) = cells.get_mut(c) {
                        slot.0 += 1;
                    }
                }
            }
            if b > 0.5 {
                drawn_ink += 1;
                if a <= 0.5 && !near(&cov_a, x, y) {
                    extra += 1;
                    if let Some(slot) = cells.get_mut(c) {
                        slot.1 += 1;
                    }
                }
            }
        }
    }
    let mut worst: Vec<(u32, u32, u32, u64, u64)> = cells
        .iter()
        .enumerate()
        .filter(|(_, c)| c.0 + c.1 > 0)
        .map(|(k, c)| {
            let cx = x0 + (k % cols) as u32 * cell;
            let cy = y0 + (k / cols) as u32 * cell;
            (cx, cy, cell, c.0, c.1)
        })
        .collect();
    worst.sort_by_key(|c| std::cmp::Reverse(c.3 + c.4));
    worst.truncate(5);
    let all = ink.max(drawn_ink);
    Agreement {
        score: if all > 0 {
            1.0 - ((missing + extra) as f64 / all as f64).min(1.0) as f32
        } else {
            1.0
        },
        strict: if either > 0.0 {
            (both / either) as f32
        } else {
            1.0
        },
        missing,
        extra,
        ink,
        worst,
    }
}

/// One colour of a tracing in colour: its shape (covering the colours laid
/// above it too, so none of the paper shows between them).
#[derive(Clone, Debug)]
pub struct ColourShape {
    pub rgb: color::Rgb,
    /// Its share of the picture's pixels.
    pub share: f32,
    pub path: PathData,
    pub bounds: (f32, f32, f32, f32),
    pub nodes: usize,
    pub corners: usize,
    /// The best vertical and horizontal mirror axes of its shape, and how
    /// well each holds.
    pub symmetry: [Option<(f32, f32)>; 2],
}

/// Trace the picture (RGBA, `w × h`) in its colours: one shape per colour of
/// `palette`, largest first (the bottom of the stack). Colours that come to
/// nothing are left out.
pub fn trace_colours(
    rgba: &[u8],
    w: u32,
    h: u32,
    scan: (u32, u32, u32, u32),
    opts: &TraceOptions,
    palette: &color::Palette,
) -> Result<Vec<ColourShape>, TraceError> {
    use rayon::prelude::*;
    let all = palette.all();
    let n = all.len();
    let traced: Vec<Result<Option<ColourShape>, TraceError>> = (1..n)
        .into_par_iter()
        .map(|k| {
            // This colour and every colour above it.
            let set: Vec<usize> = (k..n).collect();
            let mut field = color::membership(rgba, w, h, scan, &all, &set);
            if let Some(m) = opts.mirror {
                apply_mirror(&mut field, w, scan, m);
            }
            let one = TraceOptions {
                threshold: Some(127),
                group_gap: Some(f32::MAX),
                ..opts.clone()
            };
            let t = match trace(&field, w, h, scan, &one) {
                Ok(t) => t,
                Err(TraceError::Nothing) => return Ok(None),
                Err(e) => return Err(e),
            };
            let mut contours = Vec::new();
            let (mut nodes, mut corners) = (0, 0);
            let mut b = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            for o in t.objects {
                nodes += o.nodes;
                corners += o.corners;
                b = (
                    b.0.min(o.bounds.0),
                    b.1.min(o.bounds.1),
                    b.2.max(o.bounds.2),
                    b.3.max(o.bounds.3),
                );
                contours.extend(o.path.contours);
            }
            let area = (
                b.0.floor().max(0.0) as u32,
                b.1.floor().max(0.0) as u32,
                (b.2.ceil().max(0.0) as u32).min(w),
                (b.3.ceil().max(0.0) as u32).min(h),
            );
            let symmetry = [
                symmetry(&field, w, area, true),
                symmetry(&field, w, area, false),
            ];
            let swatch = palette
                .colours
                .get(k - 1)
                .copied()
                .unwrap_or(color::Swatch {
                    rgb: all[k],
                    share: 0.0,
                });
            Ok(Some(ColourShape {
                rgb: swatch.rgb,
                share: swatch.share,
                path: PathData::new(contours, FillRule::EvenOdd),
                bounds: b,
                nodes,
                corners,
                symmetry,
            }))
        })
        .collect();
    let mut out = Vec::new();
    for t in traced {
        if let Some(s) = t? {
            out.push(s);
        }
    }
    if out.is_empty() {
        return Err(TraceError::Nothing);
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
