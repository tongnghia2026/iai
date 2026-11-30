//! Line art drawn the way a designer draws it: a picture where flat colours
//! are parted by an outline of one colour and width (a bamboo shoot of
//! orange bracts edged in red, petals, scales, a cartoon) is not one block
//! of colour with lines laid over it, but a stack of whole pieces, each a
//! closed shape filled with its colour and stroked with the outline, the
//! front ones over the back ones.
//!
//! - Each patch of colour the outline closes in is the visible part of a
//!   piece; its path runs along the middle of the outline around it.
//! - Which of two neighbours is in front: the line they share is the front
//!   piece's own edge, which bulges away from it (a bract, a petal is
//!   convex), biting into the one behind. Where the line is straight the
//!   lower piece is taken to be in front (bracts, scales and petals are
//!   drawn from the top down), and the agent can say otherwise.
//! - A piece behind is drawn whole: its outline is carried on under the
//!   pieces in front as one smooth curve, heading on as it went under, so
//!   moving or recolouring one piece shows no hole.
//! - Bits of the outline no piece's edge draws (veins, a line ending inside
//!   a patch) are given back as loose lines.

use std::collections::HashMap;

use iai_doc::vector::path::{FillRule, PathData};
use iai_geom::geometry::Point;
use iai_geom::vector::affine::AffineTransform;

use super::color::Rgb;
use super::objects::{Objects, soft};
use super::{TraceOptions, trace};

/// What to take as outline and patches, and how to draw.
#[derive(Clone, Debug)]
pub struct OutlinedOptions {
    /// The outline object; found when `None` (the thin object most patches
    /// touch).
    pub line: Option<u32>,
    /// The patches; when empty, every object the outline touches that is
    /// wider than it.
    pub cells: Vec<u32>,
    /// The agent's word on who is in front: `(front, back)` pairs, over
    /// what is measured.
    pub front: Vec<(u32, u32)>,
    /// How far the curves may stray from the pixels.
    pub tolerance: f32,
    pub smooth: f32,
}

impl Default for OutlinedOptions {
    fn default() -> Self {
        Self {
            line: None,
            cells: Vec::new(),
            front: Vec::new(),
            tolerance: 1.0,
            smooth: 0.8,
        }
    }
}

/// One piece of the stack.
#[derive(Clone, Debug)]
pub struct Piece {
    /// The patch it is drawn from.
    pub cell: u32,
    pub fill: Rgb,
    /// Along the middle of its outline, the hidden part included.
    pub path: PathData,
    /// Pixels it was drawn on with under the pieces in front.
    pub hidden: u32,
}

/// Two neighbours, which is in front, and whether that was measured (a
/// curved shared edge) or guessed (a straight one: the lower in front).
#[derive(Clone, Debug, PartialEq)]
pub struct Overlap {
    pub front: u32,
    pub back: u32,
    pub sure: bool,
}

#[derive(Clone, Debug)]
pub struct Outlined {
    pub line: u32,
    /// The outline's width, pixels.
    pub stroke: f32,
    pub stroke_rgb: Rgb,
    /// Back to front.
    pub pieces: Vec<Piece>,
    pub overlaps: Vec<Overlap>,
    /// Bits of the outline no piece's edge draws (veins), as filled shapes
    /// in the outline's colour.
    pub loose: Option<PathData>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutlinedError {
    /// No thin object touching two patches or more.
    NoLine,
    /// Fewer than one patch.
    NoCells,
}

/// A part of the page, end exclusive.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Win {
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
}

impl Win {
    fn around(b: (u32, u32, u32, u32), pad: u32, w: u32, h: u32) -> Self {
        Self {
            x0: b.0.saturating_sub(pad),
            y0: b.1.saturating_sub(pad),
            x1: (b.2 + pad).min(w),
            y1: (b.3 + pad).min(h),
        }
    }
    fn union(self, o: Win) -> Win {
        Win {
            x0: self.x0.min(o.x0),
            y0: self.y0.min(o.y0),
            x1: self.x1.max(o.x1),
            y1: self.y1.max(o.y1),
        }
    }
    fn meets(self, o: Win) -> bool {
        self.x0 < o.x1 && o.x0 < self.x1 && self.y0 < o.y1 && o.y0 < self.y1
    }
    fn w(self) -> usize {
        (self.x1 - self.x0) as usize
    }
    fn h(self) -> usize {
        (self.y1 - self.y0) as usize
    }
    fn len(self) -> usize {
        self.w() * self.h()
    }
}

/// One squared distance transform along a line (Felzenszwalb–Huttenlocher).
fn dt1(f: &[f64], d: &mut [f64], v: &mut [usize], z: &mut [f64]) {
    let n = f.len();
    if n == 0 {
        return;
    }
    let mut k = 0usize;
    v[0] = 0;
    z[0] = f64::NEG_INFINITY;
    z[1] = f64::INFINITY;
    for q in 1..n {
        let qf = q as f64;
        let mut s;
        loop {
            let p = v[k];
            let pf = p as f64;
            s = ((f[q] + qf * qf) - (f[p] + pf * pf)) / (2.0 * qf - 2.0 * pf);
            if s <= z[k] && k > 0 {
                k -= 1;
            } else {
                break;
            }
        }
        k += 1;
        v[k] = q;
        z[k] = s;
        z[k + 1] = f64::INFINITY;
    }
    k = 0;
    for (q, out) in d.iter_mut().enumerate().take(n) {
        let qf = q as f64;
        while z[k + 1] < qf {
            k += 1;
        }
        let p = v[k] as f64;
        *out = (qf - p) * (qf - p) + f[v[k]];
    }
}

/// Each pixel's distance to the nearest set one (`ww × hh`).
fn distance(set: &[bool], ww: usize, hh: usize) -> Vec<f32> {
    const BIG: f64 = 1e12;
    let n = ww.max(hh);
    let mut f = vec![0f64; n];
    let mut d = vec![0f64; n];
    let mut v = vec![0usize; n];
    let mut z = vec![0f64; n + 1];
    let mut g = vec![0f64; ww * hh];
    for x in 0..ww {
        for y in 0..hh {
            f[y] = if set[y * ww + x] { 0.0 } else { BIG };
        }
        dt1(&f[..hh], &mut d[..hh], &mut v, &mut z);
        for y in 0..hh {
            g[y * ww + x] = d[y];
        }
    }
    let mut out = vec![0f32; ww * hh];
    for y in 0..hh {
        f[..ww].copy_from_slice(&g[y * ww..(y + 1) * ww]);
        dt1(&f[..ww], &mut d[..ww], &mut v, &mut z);
        for x in 0..ww {
            out[y * ww + x] = d[x].sqrt() as f32;
        }
    }
    out
}

/// The pixels of `ids` in a window.
fn cells_in(objs: &Objects, ids: &[u32], win: Win) -> Vec<bool> {
    let mut out = vec![false; win.len()];
    for y in win.y0..win.y1 {
        for x in win.x0..win.x1 {
            let id = objs.of[y as usize * objs.w as usize + x as usize];
            if id != 0 && ids.contains(&id) {
                out[(y - win.y0) as usize * win.w() + (x - win.x0) as usize] = true;
            }
        }
    }
    out
}

/// The pixels within `r` of `ids`, in a window.
fn grown(objs: &Objects, ids: &[u32], win: Win, r: f32) -> Vec<bool> {
    let set = cells_in(objs, ids, win);
    distance(&set, win.w(), win.h())
        .into_iter()
        .map(|d| d <= r)
        .collect()
}

/// A line's width: twice its pixels' typical distance from its edge along
/// its middle (the mean width, area over outline, comes out short where
/// lines meet).
fn width_of(objs: &Objects, id: u32, b: (u32, u32, u32, u32)) -> f32 {
    let win = Win::around(b, 1, objs.w, objs.h);
    let set = cells_in(objs, &[id], win);
    let off: Vec<bool> = set.iter().map(|s| !s).collect();
    let d = distance(&off, win.w(), win.h());
    let (ww, hh) = (win.w(), win.h());
    // The ridge: pixels no farther from the edge than a neighbour across.
    let mut ridge: Vec<f32> = Vec::new();
    for y in 1..hh.saturating_sub(1) {
        for x in 1..ww.saturating_sub(1) {
            let k = y * ww + x;
            if !set[k] {
                continue;
            }
            let v = d[k];
            let peak_x = v >= d[k - 1] && v >= d[k + 1];
            let peak_y = v >= d[k - ww] && v >= d[k + ww];
            if peak_x || peak_y {
                ridge.push(v);
            }
        }
    }
    if ridge.is_empty() {
        return 0.0;
    }
    ridge.sort_by(f32::total_cmp);
    2.0 * ridge[ridge.len() / 2] - 0.5
}

/// A piece is solid: a hole in its patch that is not the page showing
/// through (a vein, a dot of another colour drawn on it) is filled.
fn solid(objs: &Objects, mut mask: Vec<bool>, win: Win) -> Vec<bool> {
    let (ww, hh) = (win.w(), win.h());
    let border: Vec<bool> = (0..mask.len())
        .map(|k| {
            let (x, y) = (k % ww, k / ww);
            x == 0 || y == 0 || x + 1 == ww || y + 1 == hh
        })
        .collect();
    let off: Vec<bool> = mask.iter().map(|m| !m).collect();
    let outside = joined(&off, &border, ww, hh);
    let mut seen = vec![false; mask.len()];
    for start in 0..mask.len() {
        if mask[start] || outside[start] || seen[start] {
            continue;
        }
        let mut seed = vec![false; mask.len()];
        seed[start] = true;
        let hole = joined(&off, &seed, ww, hh);
        let (mut n, mut page) = (0usize, 0usize);
        for (k, hv) in hole.iter().enumerate() {
            if *hv {
                seen[k] = true;
                n += 1;
                let (x, y) = (k % ww + win.x0 as usize, k / ww + win.y0 as usize);
                if objs.of[y * objs.w as usize + x] == 0 {
                    page += 1;
                }
            }
        }
        if page * 2 < n {
            for (k, hv) in hole.iter().enumerate() {
                if *hv {
                    mask[k] = true;
                }
            }
        }
    }
    mask
}

/// Copy a window's mask into another window (outside: false).
fn rewin(mask: &[bool], from: Win, to: Win) -> Vec<bool> {
    let mut out = vec![false; to.len()];
    for y in from.y0.max(to.y0)..from.y1.min(to.y1) {
        for x in from.x0.max(to.x0)..from.x1.min(to.x1) {
            out[(y - to.y0) as usize * to.w() + (x - to.x0) as usize] =
                mask[(y - from.y0) as usize * from.w() + (x - from.x0) as usize];
        }
    }
    out
}

/// A piece's hidden part, as a designer draws it: where its outline runs
/// along the pieces in front (`front`: within reach of them), the outline
/// is carried on under them as one smooth curve from where it goes under to
/// where it comes out, with the same heading at both ends (a circle's arc
/// when the ends turn alike), kept inside `safe`. Returns the piece's
/// whole mask (`own` with what was added).
fn carried_on(own: &[bool], front: &[bool], safe: &[bool], win: Win, stroke: f32) -> Vec<bool> {
    let (ww, hh) = (win.w(), win.h());
    let field: Vec<u8> = own.iter().map(|o| if *o { 255 } else { 0 }).collect();
    let f = super::march::Field {
        values: &field,
        w: ww as u32,
        h: hh as u32,
        scan: (0, 0, ww as u32, hh as u32),
    };
    let Some(ring) = super::march::rings(&f, 127.5)
        .into_iter()
        .filter(|r| r.area > 0.0)
        .max_by(|a, b| a.area.total_cmp(&b.area))
    else {
        return own.to_vec();
    };
    let pts = ring.pts;
    let n = pts.len();
    if n < 8 {
        return own.to_vec();
    }
    let at = |p: Point, m: &[bool]| {
        let (x, y) = (p.x.floor() as i64, p.y.floor() as i64);
        x >= 0
            && y >= 0
            && (x as usize) < ww
            && (y as usize) < hh
            && m[y as usize * ww + x as usize]
    };
    // Points along the pieces in front, by a probe just outside the outline.
    let under: Vec<bool> = (0..n)
        .map(|i| {
            let (a, b) = (pts[(i + n - 1) % n], pts[(i + 1) % n]);
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            let l = (dx * dx + dy * dy).sqrt().max(1e-3);
            // Outward: whichever side is not the piece.
            let one = Point::new(pts[i].x - dy / l * 1.5, pts[i].y + dx / l * 1.5);
            let other = Point::new(pts[i].x + dy / l * 1.5, pts[i].y - dx / l * 1.5);
            let out = if at(one, own) { other } else { one };
            at(out, front)
        })
        .collect();
    if under.iter().all(|u| *u) || !under.iter().any(|u| *u) {
        return own.to_vec();
    }
    // Runs of points under the front pieces, around the ring.
    let start0 = (0..n).find(|&i| !under[i]).unwrap_or(0);
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i < n {
        let k = (start0 + i) % n;
        if under[k] {
            let s = k;
            let mut len = 0;
            while len < n && under[(s + len) % n] {
                len += 1;
            }
            runs.push((s, len));
            i += len;
        } else {
            i += 1;
        }
    }
    let reach = ((stroke * 2.0).ceil() as usize).max(3);
    let mut poly: Vec<Point> = Vec::with_capacity(n);
    let mut skip = vec![false; n];
    let mut bridges: HashMap<usize, Vec<Point>> = HashMap::new();
    for &(s, len) in &runs {
        if len < 3 {
            continue;
        }
        let e = (s + len - 1) % n;
        let a = pts[s];
        let d = pts[e];
        let back = pts[(s + n - reach.min(n / 4)) % n];
        let fwd = pts[(e + reach.min(n / 4)) % n];
        let unit = |v: (f32, f32)| {
            let l = (v.0 * v.0 + v.1 * v.1).sqrt().max(1e-3);
            (v.0 / l, v.1 / l)
        };
        let t0 = unit((a.x - back.x, a.y - back.y));
        let t1 = unit((fwd.x - d.x, fwd.y - d.y));
        let chord = ((d.x - a.x).powi(2) + (d.y - a.y).powi(2)).sqrt();
        if chord < 1.0 {
            continue;
        }
        // A circle's arc between headings `turn` apart.
        let turn = (t0.0 * t1.0 + t0.1 * t1.1).clamp(-1.0, 1.0).acos();
        let mut l = if turn < 0.15 {
            chord / 3.0
        } else {
            let r = chord / (2.0 * (turn / 2.0).sin()).max(1e-3);
            (4.0 / 3.0) * (turn.min(std::f32::consts::PI) / 4.0).tan() * r
        };
        let near_end = |p: Point| {
            let da = ((p.x - a.x).powi(2) + (p.y - a.y).powi(2)).sqrt();
            let dd = ((p.x - d.x).powi(2) + (p.y - d.y).powi(2)).sqrt();
            da.min(dd) <= stroke * 1.5 + 1.0
        };
        let curve = |l: f32| -> Vec<Point> {
            let b = Point::new(a.x + t0.0 * l, a.y + t0.1 * l);
            let c = Point::new(d.x - t1.0 * l, d.y - t1.1 * l);
            let steps = (chord.max(l) / 1.5).ceil().clamp(4.0, 400.0) as usize;
            (1..steps)
                .map(|k| {
                    let t = k as f32 / steps as f32;
                    let u = 1.0 - t;
                    Point::new(
                        u * u * u * a.x
                            + 3.0 * u * u * t * b.x
                            + 3.0 * u * t * t * c.x
                            + t * t * t * d.x,
                        u * u * u * a.y
                            + 3.0 * u * u * t * b.y
                            + 3.0 * u * t * t * c.y
                            + t * t * t * d.y,
                    )
                })
                .collect()
        };
        let mut way = curve(l);
        for _ in 0..8 {
            if way
                .iter()
                .all(|p| near_end(*p) || at(*p, safe) || at(*p, own))
            {
                break;
            }
            l *= 0.7;
            way = curve(l);
        }
        if !way
            .iter()
            .all(|p| near_end(*p) || at(*p, safe) || at(*p, own))
        {
            way.clear();
        }
        for k in 1..len.saturating_sub(1) {
            skip[(s + k) % n] = true;
        }
        bridges.insert(s, way);
    }
    for (k, p) in pts.iter().enumerate() {
        if skip[k] {
            continue;
        }
        poly.push(*p);
        if let Some(way) = bridges.get(&k) {
            poly.extend(way.iter().copied());
        }
    }
    if poly.len() < 3 {
        return own.to_vec();
    }
    let cov = iai_vector::vector::raster::coverage_mask(&[poly], ww as u32, hh as u32, false);
    cov.iter()
        .zip(own)
        .zip(safe)
        .map(|((c, o), s)| *o || (*c > 0.5 && *s))
        .collect()
}

/// Keep only what hangs together (8 neighbours) with the `seed` pixels.
fn joined(mask: &[bool], seed: &[bool], ww: usize, hh: usize) -> Vec<bool> {
    let mut out = vec![false; mask.len()];
    let mut stack: Vec<usize> = (0..mask.len()).filter(|&i| seed[i] && mask[i]).collect();
    for &i in &stack {
        out[i] = true;
    }
    while let Some(i) = stack.pop() {
        let (x, y) = ((i % ww) as i64, (i / ww) as i64);
        for dy in -1..=1i64 {
            for dx in -1..=1i64 {
                let (nx, ny) = (x + dx, y + dy);
                if nx < 0 || ny < 0 || nx >= ww as i64 || ny >= hh as i64 {
                    continue;
                }
                let j = ny as usize * ww + nx as usize;
                if mask[j] && !out[j] {
                    out[j] = true;
                    stack.push(j);
                }
            }
        }
    }
    out
}

/// A window mask traced as a smooth closed path, on the page.
fn traced(mask: &[bool], win: Win, tolerance: f32, smooth: f32) -> Option<PathData> {
    // Two pixels of margin so an outline touching the window's edge closes.
    let (ww, hh) = (win.w() + 4, win.h() + 4);
    let mut field = vec![0u8; ww * hh];
    for y in 0..win.h() {
        for x in 0..win.w() {
            if mask[y * win.w() + x] {
                field[(y + 2) * ww + x + 2] = 255;
            }
        }
    }
    let field = soft(&field, ww as u32, hh as u32);
    let opts = TraceOptions {
        threshold: Some(110),
        tolerance,
        smooth,
        corner_angle: 70.0,
        min_area: 4.0,
        group_gap: Some(f32::MAX),
        hairlines: 1.0,
        reach: 5.0,
        ..TraceOptions::default()
    };
    let t = trace(
        &field,
        ww as u32,
        hh as u32,
        (0, 0, ww as u32, hh as u32),
        &opts,
    )
    .ok()?;
    let contours: Vec<_> = t
        .objects
        .into_iter()
        .flat_map(|o| o.path.contours)
        .collect();
    if contours.is_empty() {
        return None;
    }
    let mut path = PathData::new(contours, FillRule::EvenOdd);
    path.transform(&AffineTransform::translate(
        win.x0 as f32 - 2.0,
        win.y0 as f32 - 2.0,
    ));
    Some(path)
}

/// A mask's outline (its largest ring), on the page.
fn ring_of(mask: &[bool], win: Win) -> Vec<Point> {
    let field: Vec<u8> = mask.iter().map(|m| if *m { 255 } else { 0 }).collect();
    let f = super::march::Field {
        values: &field,
        w: win.w() as u32,
        h: win.h() as u32,
        scan: (0, 0, win.w() as u32, win.h() as u32),
    };
    super::march::rings(&f, 127.5)
        .into_iter()
        .filter(|r| r.area > 0.0)
        .max_by(|a, b| a.area.total_cmp(&b.area))
        .map(|r| {
            r.pts
                .into_iter()
                .map(|p| Point::new(p.x + win.x0 as f32, p.y + win.y0 as f32))
                .collect()
        })
        .unwrap_or_default()
}

/// How sharply a ring turns where it passes `at` (radians, 0: straight
/// on), over `reach` points either side; `None` when it passes no nearer
/// than `near`.
fn turn_near(ring: &[Point], at: (f32, f32), reach: usize, near: f32) -> Option<f32> {
    let n = ring.len();
    if n < reach * 2 + 3 {
        return None;
    }
    let (j, d) = ring
        .iter()
        .enumerate()
        .map(|(k, p)| (k, (p.x - at.0).powi(2) + (p.y - at.1).powi(2)))
        .min_by(|x, y| x.1.total_cmp(&y.1))?;
    if d.sqrt() > near {
        return None;
    }
    let (p, q, r) = (ring[(j + n - reach) % n], ring[j], ring[(j + reach) % n]);
    let u = (q.x - p.x, q.y - p.y);
    let v = (r.x - q.x, r.y - q.y);
    let lu = (u.0 * u.0 + u.1 * u.1).sqrt().max(1e-3);
    let lv = (v.0 * v.0 + v.1 * v.1).sqrt().max(1e-3);
    Some(
        ((u.0 * v.0 + u.1 * v.1) / (lu * lv))
            .clamp(-1.0, 1.0)
            .acos(),
    )
}

/// Who of two neighbouring patches is in front, from the band of outline
/// between them: `(front, back, sure)`.
fn in_front(
    objs: &Objects,
    (a, ring_a): (u32, &[Point]),
    (b, ring_b): (u32, &[Point]),
    band: &[(f32, f32)],
    stroke: f32,
    cells: &[u32],
) -> Option<(u32, u32, bool)> {
    if band.len() < 4 {
        return None;
    }
    let n = band.len() as f32;
    let c = band
        .iter()
        .fold((0.0, 0.0), |s, p| (s.0 + p.0 / n, s.1 + p.1 / n));
    let far = |from: (f32, f32)| {
        band.iter()
            .copied()
            .max_by(|p, q| {
                let dp = (p.0 - from.0).powi(2) + (p.1 - from.1).powi(2);
                let dq = (q.0 - from.0).powi(2) + (q.1 - from.1).powi(2);
                dp.total_cmp(&dq)
            })
            .unwrap_or(from)
    };
    let p1 = far(c);
    let p2 = far(p1);
    let len = ((p2.0 - p1.0).powi(2) + (p2.1 - p1.1).powi(2)).sqrt();
    let lower = |ab: (u32, u32)| {
        let bot = |id: u32| objs.get(id).map_or(0, |o| o.bounds.3);
        if bot(ab.0) >= bot(ab.1) {
            (ab.0, ab.1, false)
        } else {
            (ab.1, ab.0, false)
        }
    };
    if len < 3.0 {
        return Some(lower((a, b)));
    }
    // Where the shared line ends, three patches meet: the front piece's
    // edge goes straight on, the one behind turns a corner there (a T).
    let reach = (stroke * 1.5 + 3.0).round() as usize;
    let near = stroke * 1.5 + 3.0;
    let (mut ta, mut tb, mut ends) = (0.0f32, 0.0f32, 0);
    for end in [p1, p2] {
        let (Some(x), Some(y)) = (
            turn_near(ring_a, end, reach, near),
            turn_near(ring_b, end, reach, near),
        ) else {
            continue;
        };
        // Both turning hard: a tip where they meet, not a T.
        if x > 2.0 && y > 2.0 {
            continue;
        }
        // A T has a third patch at it; the end of a line at the drawing's
        // edge (the page beyond) says nothing of who is in front.
        let r = near.ceil() as i64;
        let third = (-r..=r).any(|dy| {
            (-r..=r).any(|dx| {
                let (qx, qy) = (end.0 as i64 + dx, end.1 as i64 + dy);
                qx >= 0 && qy >= 0 && qx < i64::from(objs.w) && qy < i64::from(objs.h) && {
                    let id = objs.of[qy as usize * objs.w as usize + qx as usize];
                    id != a && id != b && cells.contains(&id)
                }
            })
        });
        if !third {
            continue;
        }
        ta += x;
        tb += y;
        ends += 1;
    }
    if ends > 0 && (ta - tb).abs() > 0.45 * ends as f32 {
        return Some(if ta < tb { (a, b, true) } else { (b, a, true) });
    }
    let nrm = (-(p2.1 - p1.1) / len, (p2.0 - p1.0) / len);
    let sag = band
        .iter()
        .map(|p| (p.0 - p1.0) * nrm.0 + (p.1 - p1.1) * nrm.1)
        .sum::<f32>()
        / n;
    if sag.abs() < 0.6 || sag.abs() / len < 0.02 {
        return Some(lower((a, b)));
    }
    // Look past the band on the side it bulges to: the patch there is the
    // one bitten into, behind.
    let s = sag.signum();
    let reach = stroke * 0.5 + 2.5;
    let mut votes: HashMap<u32, u32> = HashMap::new();
    for p in band {
        let (qx, qy) = (p.0 + nrm.0 * s * reach, p.1 + nrm.1 * s * reach);
        if qx < 0.0 || qy < 0.0 || qx >= objs.w as f32 || qy >= objs.h as f32 {
            continue;
        }
        let id = objs.of[qy as usize * objs.w as usize + qx as usize];
        if id == a || id == b {
            *votes.entry(id).or_insert(0) += 1;
        }
    }
    let va = votes.get(&a).copied().unwrap_or(0);
    let vb = votes.get(&b).copied().unwrap_or(0);
    if va == vb {
        return Some(lower((a, b)));
    }
    let back = if va > vb { a } else { b };
    let front = if back == a { b } else { a };
    Some((front, back, true))
}

/// A patch the outline runs into without quite closing it off (a small or
/// soft picture: the lines between the bracts stop a pixel or two short of
/// the edge) is split where the lines run, the small gaps closed: each part
/// a patch of its own. `None` when nothing splits.
fn split_cells(
    objs: &Objects,
    line: u32,
    cells: &[u32],
    stroke: f32,
) -> Option<(Objects, Vec<u32>)> {
    let (w, h) = (objs.w, objs.h);
    let mut out = objs.clone();
    let mut next = objs.objects.iter().map(|o| o.id).max().unwrap_or(0) + 1;
    let mut new_cells: Vec<u32> = Vec::new();
    let mut any = false;
    let least = (stroke * stroke * 6.0).max(30.0) as usize;
    for &c in cells {
        let Some(cell) = objs.get(c) else { continue };
        let win = Win::around(cell.bounds, 2, w, h);
        let (ww, hh) = (win.w(), win.h());
        let mine = cells_in(objs, &[c], win);
        let lines = cells_in(objs, &[line], win);
        if !lines.iter().any(|l| *l) {
            new_cells.push(c);
            continue;
        }
        let d = distance(&lines, ww, hh);
        let mut parts: Vec<Vec<bool>> = Vec::new();
        for gap in [stroke * 0.5 + 0.5, 1.5, 2.5, 3.5] {
            let free: Vec<bool> = (0..mine.len()).map(|k| mine[k] && d[k] > gap).collect();
            let mut seen = vec![false; free.len()];
            let mut found: Vec<Vec<bool>> = Vec::new();
            for start in 0..free.len() {
                if !free[start] || seen[start] {
                    continue;
                }
                let mut seed = vec![false; free.len()];
                seed[start] = true;
                let comp = joined(&free, &seed, ww, hh);
                let n = comp.iter().filter(|v| **v).count();
                for (k, v) in comp.iter().enumerate() {
                    if *v {
                        seen[k] = true;
                    }
                }
                if n >= least {
                    found.push(comp);
                }
            }
            if found.len() >= 2 {
                parts = found;
                break;
            }
        }
        if parts.len() < 2 {
            new_cells.push(c);
            continue;
        }
        any = true;
        // Every pixel of the patch to the part it reaches first.
        let mut label = vec![0usize; mine.len()];
        let mut queue = std::collections::VecDeque::new();
        for (pi, part) in parts.iter().enumerate() {
            for (k, v) in part.iter().enumerate() {
                if *v {
                    label[k] = pi + 1;
                    queue.push_back(k);
                }
            }
        }
        while let Some(k) = queue.pop_front() {
            let (x, y) = (k % ww, k / ww);
            let mut look = |nx: usize, ny: usize| {
                let j = ny * ww + nx;
                if mine[j] && label[j] == 0 {
                    label[j] = label[k];
                    queue.push_back(j);
                }
            };
            if x > 0 {
                look(x - 1, y);
            }
            if x + 1 < ww {
                look(x + 1, y);
            }
            if y > 0 {
                look(x, y - 1);
            }
            if y + 1 < hh {
                look(x, y + 1);
            }
        }
        let ids: Vec<u32> = (0..parts.len()).map(|k| next + k as u32).collect();
        next += parts.len() as u32;
        let mut stats: Vec<(u32, (u32, u32, u32, u32), u32)> =
            vec![(0, (u32::MAX, u32::MAX, 0, 0), 0); parts.len()];
        for k in 0..mine.len() {
            if !mine[k] {
                continue;
            }
            let (x, y) = ((k % ww) as u32 + win.x0, (k / ww) as u32 + win.y0);
            let li = if label[k] == 0 { 1 } else { label[k] };
            let id = ids[li - 1];
            out.of[y as usize * w as usize + x as usize] = id;
            let st = &mut stats[li - 1];
            st.0 += 1;
            st.1 = (
                st.1.0.min(x),
                st.1.1.min(y),
                st.1.2.max(x + 1),
                st.1.3.max(y + 1),
            );
            // Outline pixels: a neighbour not of this part.
            let other = |nx: i64, ny: i64| {
                if nx < 0 || ny < 0 || nx >= ww as i64 || ny >= hh as i64 {
                    return true;
                }
                let j = ny as usize * ww + nx as usize;
                !mine[j] || (if label[j] == 0 { 1 } else { label[j] }) != li
            };
            let (fx, fy) = ((k % ww) as i64, (k / ww) as i64);
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                if other(fx + dx, fy + dy) {
                    st.2 += 1;
                }
            }
        }
        out.objects.retain(|o| o.id != c);
        for (k, id) in ids.iter().enumerate() {
            let (area, bounds, outline) = stats[k];
            let mut touches = cell.touches.clone();
            touches.extend(ids.iter().copied().filter(|i| i != id));
            out.objects.push(super::objects::Object {
                id: *id,
                rgb: cell.rgb,
                area,
                bounds,
                width: 2.0 * area as f32 / outline.max(1) as f32,
                touches,
            });
            new_cells.push(*id);
        }
        for o in &mut out.objects {
            if o.touches.contains(&c) {
                o.touches.retain(|t| *t != c);
                o.touches.extend(ids.iter().copied());
            }
        }
    }
    any.then_some((out, new_cells))
}

/// Read line art as a stack of outlined pieces.
pub fn analyse(objs: &Objects, o: &OutlinedOptions) -> Result<Outlined, OutlinedError> {
    let (w, h) = (objs.w, objs.h);
    let line = match o.line {
        Some(l) => objs.get(l).ok_or(OutlinedError::NoLine)?,
        None => objs
            .objects
            .iter()
            .filter(|l| {
                l.touches
                    .iter()
                    .filter(|t| objs.get(**t).is_some_and(|c| c.width > l.width * 1.5))
                    .count()
                    >= 2
            })
            .max_by_key(|l| (l.touches.len(), l.area))
            .ok_or(OutlinedError::NoLine)?,
    };
    let stroke = width_of(objs, line.id, line.bounds)
        .max(line.width)
        .max(1.0);
    let cells: Vec<u32> = if o.cells.is_empty() {
        line.touches
            .iter()
            .copied()
            .filter(|t| {
                objs.get(*t).is_some_and(|c| {
                    c.width > stroke * 1.5 && c.area as f32 > stroke * stroke * 2.0
                })
            })
            .collect()
    } else {
        o.cells.iter().copied().filter(|c| *c != line.id).collect()
    };
    if cells.is_empty() {
        return Err(OutlinedError::NoCells);
    }
    let line = line.clone();
    let split = split_cells(objs, line.id, &cells, stroke);
    let (objs, cells) = match &split {
        Some((o, c)) => (o, c.clone()),
        None => (objs, cells),
    };
    let half = stroke * 0.5;
    let pad = (stroke * 2.0).ceil() as u32 + 4;
    // Each patch grown to the middle of its outline.
    let wins: Vec<Win> = cells
        .iter()
        .map(|c| Win::around(objs.get(*c).map_or((0, 0, 1, 1), |o| o.bounds), pad, w, h))
        .collect();
    let mids: Vec<Vec<bool>> = cells
        .iter()
        .zip(&wins)
        .map(|(c, win)| solid(objs, grown(objs, &[*c], *win, half), *win))
        .collect();
    let rings: Vec<Vec<Point>> = mids
        .iter()
        .zip(&wins)
        .map(|(m, w)| ring_of(m, *w))
        .collect();
    // Neighbours, and who is in front.
    let mut overlaps: Vec<Overlap> = Vec::new();
    for i in 0..cells.len() {
        for j in i + 1..cells.len() {
            if !wins[i].meets(wins[j]) {
                continue;
            }
            let win = wins[i].union(wins[j]);
            let a = grown(objs, &[cells[i]], win, half + 1.0);
            let b = grown(objs, &[cells[j]], win, half + 1.0);
            let band: Vec<(f32, f32)> = (0..win.len())
                .filter(|&k| a[k] && b[k])
                .map(|k| {
                    (
                        (k % win.w()) as f32 + win.x0 as f32 + 0.5,
                        (k / win.w()) as f32 + win.y0 as f32 + 0.5,
                    )
                })
                .collect();
            if (band.len() as f32) < (stroke * 2.0).max(4.0) {
                continue;
            }
            let said = o.front.iter().find(|(f, b)| {
                (*f == cells[i] && *b == cells[j]) || (*f == cells[j] && *b == cells[i])
            });
            let rel = match said {
                Some((f, b)) => Some((*f, *b, true)),
                None => in_front(
                    objs,
                    (cells[i], &rings[i]),
                    (cells[j], &rings[j]),
                    &band,
                    stroke,
                    &cells,
                ),
            };
            if let Some((front, back, sure)) = rel {
                overlaps.push(Overlap { front, back, sure });
            }
        }
    }
    // Back to front: each piece after every piece it is in front of; ties
    // (and loops) by the higher bottom first.
    let bottom = |c: u32| objs.get(c).map_or(0, |o| o.bounds.3);
    let mut left: Vec<u32> = cells.clone();
    let mut order: Vec<u32> = Vec::new();
    while !left.is_empty() {
        let ready: Vec<u32> = left
            .iter()
            .copied()
            .filter(|c| {
                !overlaps
                    .iter()
                    .any(|r| r.front == *c && left.contains(&r.back))
            })
            .collect();
        let pool = if ready.is_empty() { &left } else { &ready };
        let next = pool
            .iter()
            .copied()
            .min_by_key(|c| (bottom(*c), *c))
            .unwrap_or(left[0]);
        order.push(next);
        left.retain(|c| *c != next);
    }
    // Each piece whole: a piece behind runs on under the ones in front of it.
    let mut pieces = Vec::new();
    let mut full: Vec<(Win, Vec<bool>)> = Vec::new();
    for &c in &order {
        let i = cells.iter().position(|x| *x == c).unwrap_or(0);
        let fronts: Vec<usize> = overlaps
            .iter()
            .filter(|r| r.back == c)
            .filter_map(|r| cells.iter().position(|x| *x == r.front))
            .collect();
        let mut win = wins[i];
        for &f in &fronts {
            win = win.union(wins[f]);
        }
        let own = rewin(&mids[i], wins[i], win);
        let mut mask = own.clone();
        let mut hidden = 0u32;
        if !fronts.is_empty() {
            let ids: Vec<u32> = fronts.iter().map(|f| cells[*f]).collect();
            // Where the outline may run unseen: within the front pieces'
            // outlines (their stroke covers this one's), meeting this
            // piece's own edge.
            let safe = grown(objs, &ids, win, half + 0.5);
            let front = grown(objs, &ids, win, half + 2.0);
            let more = carried_on(&own, &front, &safe, win, stroke);
            mask = joined(&more, &own, win.w(), win.h());
            hidden = mask.iter().zip(&own).filter(|(m, o)| **m && !**o).count() as u32;
        }
        if let Some(path) = traced(&mask, win, o.tolerance, o.smooth) {
            pieces.push(Piece {
                cell: c,
                fill: objs.get(c).map_or([0, 0, 0], |o| o.rgb),
                path,
                hidden,
            });
            full.push((win, mask));
        }
    }
    // The outline's pixels no piece's edge draws.
    // With the lines of its colour standing alone inside a patch (veins).
    let same = |a: Rgb, b: Rgb| {
        (0..3)
            .map(|k| (i32::from(a[k]) - i32::from(b[k])).pow(2))
            .sum::<i32>()
            < 30 * 30
    };
    let mut line_ids = vec![line.id];
    let mut lb = line.bounds;
    for v in &objs.objects {
        if v.id != line.id && same(v.rgb, line.rgb) && v.touches.iter().any(|t| cells.contains(t)) {
            line_ids.push(v.id);
            lb = (
                lb.0.min(v.bounds.0),
                lb.1.min(v.bounds.1),
                lb.2.max(v.bounds.2),
                lb.3.max(v.bounds.3),
            );
        }
    }
    let lw = Win::around(lb, 1, w, h);
    let line_px = cells_in(objs, &line_ids, lw);
    let mut drawn = vec![false; lw.len()];
    for (win, mask) in &full {
        if !win.meets(lw) {
            continue;
        }
        let inside = distance(
            &mask.iter().map(|m| !m).collect::<Vec<_>>(),
            win.w(),
            win.h(),
        );
        let outside = distance(mask, win.w(), win.h());
        for y in win.y0.max(lw.y0)..win.y1.min(lw.y1) {
            for x in win.x0.max(lw.x0)..win.x1.min(lw.x1) {
                let k = (y - win.y0) as usize * win.w() + (x - win.x0) as usize;
                let d = if mask[k] { inside[k] } else { outside[k] };
                if d <= half + 1.2 {
                    drawn[(y - lw.y0) as usize * lw.w() + (x - lw.x0) as usize] = true;
                }
            }
        }
    }
    let rest: Vec<bool> = line_px.iter().zip(&drawn).map(|(l, d)| *l && !*d).collect();
    // Drop crumbs: keep pieces of the rest bigger than a square of the stroke.
    let mut keep = vec![false; rest.len()];
    let mut seen = vec![false; rest.len()];
    for start in 0..rest.len() {
        if !rest[start] || seen[start] {
            continue;
        }
        let mut seed = vec![false; rest.len()];
        seed[start] = true;
        let comp = joined(&rest, &seed, lw.w(), lw.h());
        let n = comp.iter().filter(|c| **c).count();
        for (k, c) in comp.iter().enumerate() {
            if *c {
                seen[k] = true;
                if n as f32 >= (stroke * stroke * 1.5).max(8.0) {
                    keep[k] = true;
                }
            }
        }
    }
    // Grown back a little: they were cut where a piece's edge takes over.
    let loose = if keep.iter().any(|k| *k) {
        let d = distance(&keep, lw.w(), lw.h());
        let grown: Vec<bool> = d
            .iter()
            .zip(&line_px)
            .map(|(d, l)| *d <= 1.5 && *l)
            .collect();
        traced(&grown, lw, o.tolerance.min(0.6), o.smooth.min(0.5))
    } else {
        None
    };
    Ok(Outlined {
        line: line.id,
        stroke,
        stroke_rgb: line.rgb,
        pieces,
        overlaps,
        loose,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::trace::color::palette;
    use crate::core::trace::objects::find;

    /// Two orange discs edged in red, the right one in front of the left,
    /// on white; and a red vein inside the front one.
    fn picture(w: u32, h: u32) -> Vec<u8> {
        let mut v = Vec::new();
        let (lx, rx, cy, r, sw) = (60.0f32, 100.0f32, 60.0f32, 34.0f32, 4.0f32);
        for y in 0..h {
            for x in 0..w {
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                let dl = ((fx - lx).powi(2) + (fy - cy).powi(2)).sqrt();
                let dr = ((fx - rx).powi(2) + (fy - cy).powi(2)).sqrt();
                let mut c = [255u8, 255, 255];
                // The back disc.
                if dl < r + sw / 2.0 {
                    c = if dl > r - sw / 2.0 {
                        [200, 30, 0]
                    } else {
                        [255, 140, 0]
                    };
                }
                // The front disc over it.
                if dr < r + sw / 2.0 {
                    c = if dr > r - sw / 2.0 {
                        [200, 30, 0]
                    } else {
                        [255, 140, 0]
                    };
                    // A vein: a short line inside it.
                    if (fy - cy).abs() < sw / 2.0 && fx > rx - 5.0 && fx < rx + 15.0 {
                        c = [200, 30, 0];
                    }
                }
                v.extend_from_slice(&[c[0], c[1], c[2], 255]);
            }
        }
        v
    }

    #[test]
    fn two_overlapping_outlined_discs_become_two_whole_pieces() {
        let (w, h) = (170, 120);
        let v = picture(w, h);
        let p = palette(&v, w, (0, 0, w, h), 6).expect("palette");
        let objs = find(&v, w, h, (0, 0, w, h), &p);
        let out = analyse(&objs, &OutlinedOptions::default()).expect("outlined");
        assert!((out.stroke - 4.0).abs() < 1.5, "stroke {}", out.stroke);
        assert_eq!(out.pieces.len(), 2, "{:?}", out.overlaps);
        // The back one (left) first, and sure of it.
        let left = |c: u32| objs.get(c).map_or(0, |o| o.bounds.0) < 40;
        assert!(left(out.pieces[0].cell), "{:?}", out.overlaps);
        assert!(out.overlaps.iter().all(|r| r.sure), "{:?}", out.overlaps);
        // The back disc is drawn whole: its path is a full circle of radius
        // 34 about (60, 60), the hidden part included.
        let back = &out.pieces[0];
        assert!(back.hidden > 300, "hidden {}", back.hidden);
        let pts: Vec<Point> = iai_doc::vector::flatten::flatten_path(&back.path, 0.2)
            .into_iter()
            .flatten()
            .collect();
        let b = pts
            .iter()
            .fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |b, p| {
                (b.0.min(p.x), b.1.min(p.y), b.2.max(p.x), b.3.max(p.y))
            });
        let (cx, cy) = ((b.0 + b.2) / 2.0, (b.1 + b.3) / 2.0);
        assert!((cx - 60.0).abs() < 2.0 && (cy - 60.0).abs() < 2.0, "{b:?}");
        assert!(((b.2 - b.0) / 2.0 - 34.0).abs() < 2.5, "{b:?}");
        // The vein is a loose line.
        assert!(out.loose.is_some());
    }

    #[test]
    fn distances_are_euclidean() {
        let mut set = vec![false; 25];
        set[12] = true;
        let d = distance(&set, 5, 5);
        assert!((d[0] - 8f32.sqrt()).abs() < 1e-4);
        assert!((d[14] - 2.0).abs() < 1e-4);
        assert_eq!(d[12], 0.0);
    }
}
