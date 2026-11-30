//! A picture of flat colours cut into its objects, for an agent to redraw
//! one by one as a person would: each piece of one colour that hangs
//! together is an object; the thin halos a sharpened or JPEG picture puts
//! along an edge (a line of teal between green and white) and the specks
//! are given to the object they cling to, so an edge stays where the
//! drawing has it.
//!
//! Then what a person sees in an object ([`fits`]): a disc, a ring (a
//! circle drawn with a line), an ellipse, a star, a polygon, or a free
//! shape; and how one object maps onto another like it ([`similarity`]),
//! to draw it once and copy it.

use std::collections::HashMap;

use iai_doc::vector::flatten::flatten_path;
use iai_doc::vector::path::{Contour, FillRule, Node, PathData};
use iai_geom::geometry::Point;

use super::color::{Palette, Rgb};
use super::march::{Field, rings};

/// Pieces smaller than this (pixels) are specks.
const SPECK: u32 = 16;

/// One object of the picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Object {
    /// Its number, from 1, in reading order (top to bottom, left to right).
    pub id: u32,
    pub rgb: Rgb,
    pub area: u32,
    /// `(x0, y0, x1, y1)`, pixels, end exclusive.
    pub bounds: (u32, u32, u32, u32),
    /// Its mean width (twice its area over its outline): a line one or two
    /// pixels wide is drawn as a line.
    pub width: f32,
    /// Objects it touches.
    pub touches: Vec<u32>,
}

/// The picture's objects and which object each pixel is (0: background).
#[derive(Clone, Debug)]
pub struct Objects {
    pub w: u32,
    pub h: u32,
    pub of: Vec<u32>,
    pub objects: Vec<Object>,
    pub palette: Palette,
}

impl Objects {
    /// The pixels of the objects `ids`, 255 or 0, the whole page.
    pub fn mask(&self, ids: &[u32]) -> Vec<u8> {
        self.of
            .iter()
            .map(|o| if *o != 0 && ids.contains(o) { 255 } else { 0 })
            .collect()
    }

    /// [`Self::mask`] filled only inside `area` (`(x0, y0, x1, y1)`, end
    /// exclusive; the objects' bounds): the same mask when `area` holds
    /// them, without reading the whole page.
    pub fn mask_in(&self, ids: &[u32], area: (u32, u32, u32, u32)) -> Vec<u8> {
        let mut out = vec![0u8; self.of.len()];
        let w = self.w as usize;
        for y in area.1..area.3.min(self.h) {
            let row = y as usize * w;
            for x in area.0 as usize..(area.2.min(self.w) as usize) {
                let o = self.of[row + x];
                if o != 0 && ids.contains(&o) {
                    out[row + x] = 255;
                }
            }
        }
        out
    }

    pub fn get(&self, id: u32) -> Option<&Object> {
        self.objects.iter().find(|o| o.id == id)
    }

    /// The bounds of the objects `ids` together.
    pub fn bounds(&self, ids: &[u32]) -> Option<(u32, u32, u32, u32)> {
        ids.iter().filter_map(|i| self.get(*i)).fold(None, |b, o| {
            let c = o.bounds;
            Some(match b {
                None => c,
                Some(b) => (b.0.min(c.0), b.1.min(c.1), b.2.max(c.2), b.3.max(c.3)),
            })
        })
    }
}

fn dist2(a: Rgb, b: Rgb) -> i32 {
    (0..3)
        .map(|k| {
            let d = i32::from(a[k]) - i32::from(b[k]);
            d * d
        })
        .sum()
}

/// Statistics of the pieces of a labelling: area, bounds, outline length,
/// and how much outline each shares with each neighbour (0: background).
struct Stats {
    area: Vec<u32>,
    bounds: Vec<(u32, u32, u32, u32)>,
    outline: Vec<u32>,
    border: Vec<HashMap<u32, u32>>,
}

fn stats(of: &[u32], n: usize, w: u32, h: u32, scan: (u32, u32, u32, u32)) -> Stats {
    let mut s = Stats {
        area: vec![0; n + 1],
        bounds: vec![(u32::MAX, u32::MAX, 0, 0); n + 1],
        outline: vec![0; n + 1],
        border: vec![HashMap::new(); n + 1],
    };
    let (x0, y0, x1, y1) = scan;
    let at = |x: u32, y: u32| of[y as usize * w as usize + x as usize];
    for y in y0..y1 {
        for x in x0..x1 {
            let c = at(x, y);
            if c == 0 {
                continue;
            }
            let ci = c as usize;
            s.area[ci] += 1;
            let b = &mut s.bounds[ci];
            *b = (b.0.min(x), b.1.min(y), b.2.max(x + 1), b.3.max(y + 1));
            for (dx, dy) in [(1i64, 0i64), (-1, 0), (0, 1), (0, -1)] {
                let (nx, ny) = (i64::from(x) + dx, i64::from(y) + dy);
                let other = if nx < i64::from(x0)
                    || ny < i64::from(y0)
                    || nx >= i64::from(x1)
                    || ny >= i64::from(y1)
                {
                    0
                } else {
                    at(nx as u32, ny as u32)
                };
                if other != c {
                    s.outline[ci] += 1;
                    *s.border[ci].entry(other).or_insert(0) += 1;
                }
            }
        }
    }
    let _ = h;
    s
}

/// Label the pieces of one colour that hang together (8 neighbours).
fn pieces(label: &[u8], w: u32, h: u32, scan: (u32, u32, u32, u32)) -> (Vec<u32>, usize) {
    let mut of = vec![0u32; w as usize * h as usize];
    let (x0, y0, x1, y1) = scan;
    let mut next = 0u32;
    let mut stack = Vec::new();
    for y in y0..y1 {
        for x in x0..x1 {
            let i = y as usize * w as usize + x as usize;
            if label[i] == 0 || of[i] != 0 {
                continue;
            }
            next += 1;
            let l = label[i];
            of[i] = next;
            stack.push((x, y));
            while let Some((cx, cy)) = stack.pop() {
                for dy in -1i64..=1 {
                    for dx in -1i64..=1 {
                        let (nx, ny) = (i64::from(cx) + dx, i64::from(cy) + dy);
                        if nx < i64::from(x0)
                            || ny < i64::from(y0)
                            || nx >= i64::from(x1)
                            || ny >= i64::from(y1)
                        {
                            continue;
                        }
                        let j = ny as usize * w as usize + nx as usize;
                        if label[j] == l && of[j] == 0 {
                            of[j] = next;
                            stack.push((nx as u32, ny as u32));
                        }
                    }
                }
            }
        }
    }
    (of, next as usize)
}

/// Paper-coloured shapes cut out of the drawing (white words on an orange
/// label, a white logo on a blue band) are holes in it: given numbers after
/// `n` as objects of their own (the background colour), so they are drawn,
/// and read as words, not lost under the shape drawn whole (10/11, the
/// probe's sign and labels). A hole is one when the shape round it is
/// solid (6 px wide or more), or is itself cut off from the paper and the
/// hole is not small beside it (the white inside a ring on a white logo).
/// The paper inside a letter of ink on the paper (the eye of an «o») stays
/// paper. Returns the pieces' count.
fn knockouts(
    label: &[u8],
    of: &mut [u32],
    n: usize,
    w: u32,
    h: u32,
    scan: (u32, u32, u32, u32),
) -> usize {
    let (x0, y0, x1, y1) = scan;
    let paper: Vec<u8> = label
        .iter()
        .zip(of.iter())
        .map(|(l, o)| u8::from(*l == 0 && *o == 0))
        .collect();
    let (holes, m) = pieces(&paper, w, h, scan);
    if m == 0 || n == 0 {
        return n;
    }
    let st = stats(of, n, w, h, scan);
    let mut area = vec![0u32; m + 1];
    let mut edge = vec![false; m + 1];
    let mut around: Vec<HashMap<u32, u32>> = vec![HashMap::new(); m + 1];
    let wu = w as usize;
    for y in y0..y1 {
        for x in x0..x1 {
            let k = holes[y as usize * wu + x as usize] as usize;
            if k == 0 {
                continue;
            }
            area[k] += 1;
            if x == x0 || y == y0 || x + 1 == x1 || y + 1 == y1 {
                edge[k] = true;
            }
            for (dx, dy) in [(1i64, 0i64), (-1, 0), (0, 1), (0, -1)] {
                let (nx, ny) = (i64::from(x) + dx, i64::from(y) + dy);
                if nx < i64::from(x0)
                    || ny < i64::from(y0)
                    || nx >= i64::from(x1)
                    || ny >= i64::from(y1)
                {
                    continue;
                }
                let o = of[ny as usize * wu + nx as usize];
                if o != 0 {
                    *around[k].entry(o).or_insert(0) += 1;
                }
            }
        }
    }
    // Which holes are paper, from the page's edge inward: a hole held by a
    // thin shape that touches paper is paper too (a table's cells, the
    // inside of a frame); one held by a solid shape is cut out of it.
    // What is left (shut in by thin shapes that touch no paper: the white
    // inside a ring on a white logo) is cut out when not small beside its
    // shape.
    const OPEN: u8 = 0;
    const PAPER: u8 = 1;
    const CUT: u8 = 2;
    let width = |o: usize| 2.0 * st.area[o] as f32 / st.outline[o].max(1) as f32;
    let mut state = vec![OPEN; m + 1];
    let mut host = vec![0usize; m + 1];
    for k in 1..=m {
        if edge[k] || area[k] < SPECK {
            state[k] = PAPER;
        }
        host[k] = around[k]
            .iter()
            .max_by_key(|(o, v)| (**v, **o))
            .map_or(0, |(o, _)| *o as usize);
        if host[k] == 0 {
            state[k] = PAPER;
        }
    }
    // The holes each object borders.
    let mut sides: Vec<Vec<usize>> = vec![Vec::new(); n + 1];
    for k in 1..=m {
        for o in around[k].keys() {
            sides[*o as usize].push(k);
        }
    }
    loop {
        let mut changed = false;
        for k in 1..=m {
            if state[k] != OPEN {
                continue;
            }
            let hk = host[k];
            let hosts: u32 = around[k].keys().map(|o| st.area[*o as usize]).sum();
            if width(hk) >= 6.0 && area[k] * 2 <= hosts {
                state[k] = CUT;
                changed = true;
            } else if sides[hk].iter().any(|&j| state[j] == PAPER) {
                state[k] = PAPER;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let mut next = n as u32;
    let mut new_of = vec![0u32; m + 1];
    for k in 1..=m {
        let cut = match state[k] {
            CUT => true,
            OPEN => area[k] * 2 >= st.area[host[k]],
            _ => false,
        };
        if cut {
            next += 1;
            new_of[k] = next;
        }
    }
    if next as usize == n {
        return n;
    }
    for (v, k) in of.iter_mut().zip(&holes) {
        if *k != 0 && new_of[*k as usize] != 0 {
            *v = new_of[*k as usize];
        }
    }
    next as usize
}

/// Cut the picture (RGBA, `w × h`) into its objects, with `palette`'s
/// colours, inside `scan`.
pub fn find(rgba: &[u8], w: u32, h: u32, scan: (u32, u32, u32, u32), palette: &Palette) -> Objects {
    let all = palette.all();
    // Each pixel's colour: the nearest of the palette (0: background).
    let mut label = vec![0u8; w as usize * h as usize];
    let (x0, y0, x1, y1) = scan;
    for y in y0..y1 {
        for x in x0..x1 {
            let i = y as usize * w as usize + x as usize;
            let Some(p) = rgba.get(i * 4..i * 4 + 4) else {
                continue;
            };
            let a = u32::from(p[3]);
            let on_white = |c: u8| ((u32::from(c) * a + 255 * (255 - a)) / 255) as u8;
            let c = [on_white(p[0]), on_white(p[1]), on_white(p[2])];
            let best = (0..all.len())
                .min_by_key(|&k| dist2(c, all[k]))
                .unwrap_or(0);
            label[i] = best as u8;
        }
    }
    let (mut of, mut n) = pieces(&label, w, h, scan);
    // Give specks and halos to what they cling to, a few rounds.
    for _ in 0..4 {
        let st = stats(&of, n, w, h, scan);
        let mut to: Vec<u32> = (0..=n as u32).collect();
        let mut changed = false;
        for c in 1..=n {
            let area = st.area[c];
            if area == 0 {
                continue;
            }
            let outline = st.outline[c].max(1);
            let width = 2.0 * area as f32 / outline as f32;
            let biggest = |with_bg: bool| {
                st.border[c]
                    .iter()
                    .filter(|(k, _)| with_bg || **k != 0)
                    .max_by_key(|(k, v)| (**v, st.area[**k as usize]))
                    .map(|(k, v)| (*k, *v))
            };
            let target = if area < SPECK {
                biggest(true).map(|(k, _)| k)
            } else {
                match biggest(false) {
                    // A halo: thin, along one object bigger than itself,
                    // and between it and something else (a line inside
                    // one object, all its outline that object's, is a
                    // line of the drawing, not a halo).
                    Some((k, shared))
                        if width < 2.2
                            && shared as f32 >= 0.35 * outline as f32
                            && (outline - shared) as f32 >= 0.25 * outline as f32
                            && st.area[k as usize] > area * 3 =>
                    {
                        Some(k)
                    }
                    _ => None,
                }
            };
            if let Some(t) = target {
                to[c] = t;
                changed = true;
            }
        }
        if !changed {
            break;
        }
        // Follow chains (a speck given to a halo given to an object).
        for c in 1..=n {
            let mut t = to[c];
            let mut guard = 0;
            while t != 0 && to[t as usize] != t && guard < 16 {
                t = to[t as usize];
                guard += 1;
            }
            to[c] = t;
        }
        for v in of.iter_mut() {
            if *v != 0 {
                *v = to[*v as usize];
            }
        }
        // Renumber the pieces left.
        let mut renum = vec![0u32; n + 1];
        let mut m = 0u32;
        for v in of.iter_mut() {
            if *v != 0 {
                let r = &mut renum[*v as usize];
                if *r == 0 {
                    m += 1;
                    *r = m;
                }
                *v = *r;
            }
        }
        n = m as usize;
    }
    n = knockouts(&label, &mut of, n, w, h, scan);
    let st = stats(&of, n, w, h, scan);
    // The colour of a piece: its pixels' palette colour (the most of them).
    let mut colour_votes: Vec<HashMap<u8, u32>> = vec![HashMap::new(); n + 1];
    for (i, &c) in of.iter().enumerate() {
        if c != 0 {
            *colour_votes[c as usize].entry(label[i]).or_insert(0) += 1;
        }
    }
    let mut order: Vec<usize> = (1..=n).filter(|&c| st.area[c] >= SPECK).collect();
    order.sort_by_key(|&c| {
        let b = st.bounds[c];
        // Rows of about 24 pixels, then left to right.
        (b.1 / 24, b.0)
    });
    let mut id_of = vec![0u32; n + 1];
    for (k, &c) in order.iter().enumerate() {
        id_of[c] = k as u32 + 1;
    }
    for v in of.iter_mut() {
        *v = id_of[*v as usize];
    }
    let objects = order
        .iter()
        .map(|&c| {
            let label = colour_votes[c]
                .iter()
                .max_by_key(|(_, v)| **v)
                .map_or(0, |(k, _)| *k);
            let mut touches: Vec<u32> = st.border[c]
                .iter()
                .filter(|(k, v)| **k != 0 && **v >= 4 && id_of[**k as usize] != 0)
                .map(|(k, _)| id_of[*k as usize])
                .collect();
            touches.sort_unstable();
            Object {
                id: id_of[c],
                rgb: all.get(usize::from(label)).copied().unwrap_or([0, 0, 0]),
                area: st.area[c],
                bounds: st.bounds[c],
                width: 2.0 * st.area[c] as f32 / st.outline[c].max(1) as f32,
                touches,
            }
        })
        .collect();
    Objects {
        w,
        h,
        of,
        objects,
        palette: palette.clone(),
    }
}

/// A mask softened a little (a 3×3 box), so its traced outline is smooth
/// and a hair larger than the pixels (neighbours overlap, no paper shows).
pub fn soft(mask: &[u8], w: u32, h: u32) -> Vec<u8> {
    soft_in(mask, w, h, (0, 0, w, h))
}

/// [`soft`] only inside `area` (`(x0, y0, x1, y1)`, end exclusive), 0
/// elsewhere: an object's outline needs only the pixels around it, and the
/// whole page for each of a thousand objects held the window for a minute.
pub fn soft_in(mask: &[u8], w: u32, h: u32, area: (u32, u32, u32, u32)) -> Vec<u8> {
    let mut out = vec![0u8; mask.len()];
    let (x0, y0) = (i64::from(area.0), i64::from(area.1));
    let (x1, y1) = (i64::from(area.2.min(w)), i64::from(area.3.min(h)));
    for y in y0..y1 {
        for x in x0..x1 {
            let mut s = 0u32;
            for dy in -1..=1i64 {
                for dx in -1..=1i64 {
                    let (nx, ny) = (x + dx, y + dy);
                    if nx >= 0 && ny >= 0 && nx < i64::from(w) && ny < i64::from(h) {
                        s += u32::from(mask[ny as usize * w as usize + nx as usize]);
                    }
                }
            }
            out[y as usize * w as usize + x as usize] = (s / 9) as u8;
        }
    }
    out
}

// ---- what a person sees in an object ----------------------------------------

/// A shape an object may be.
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Disc {
        cx: f32,
        cy: f32,
        r: f32,
    },
    /// A circle drawn with a line `width` wide.
    Ring {
        cx: f32,
        cy: f32,
        r: f32,
        width: f32,
    },
    Ellipse {
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        angle: f32,
    },
    /// `points` points, the first at `angle` (radians, from +x toward +y).
    Star {
        cx: f32,
        cy: f32,
        outer: f32,
        inner: f32,
        points: u32,
        angle: f32,
    },
    /// Straight sides through the corners.
    Polygon {
        corners: Vec<[f32; 2]>,
    },
    /// A gear: `teeth` teeth between the root circle and the outer one,
    /// each `top` of the pitch wide at its tip and `base` at its root, the
    /// first centred at `angle`; a round hole of radius `hole` (0: none).
    Gear {
        cx: f32,
        cy: f32,
        outer: f32,
        root: f32,
        teeth: u32,
        top: f32,
        base: f32,
        angle: f32,
        hole: f32,
    },
    /// A rectangle `w` x `h` about its centre, turned `angle` (radians),
    /// its corners rounded to radius `r` (0: square corners).
    RoundRect {
        cx: f32,
        cy: f32,
        w: f32,
        h: f32,
        r: f32,
        angle: f32,
    },
    /// Three corners joined straight.
    Triangle {
        corners: [[f32; 2]; 3],
    },
}

/// A rectangle with rounded corners (see [`Shape::RoundRect`]): straight
/// sides, true quarter arcs at the corners.
pub fn round_rect_contour(cx: f32, cy: f32, w: f32, h: f32, r: f32, angle: f32) -> Contour {
    use std::f32::consts::FRAC_PI_2;
    let (hw, hh) = (w.max(0.2) / 2.0, h.max(0.2) / 2.0);
    let r = r.clamp(0.0, hw.min(hh));
    let (s, c) = angle.sin_cos();
    let turn = |p: Point| {
        let (x, y) = (p.x - cx, p.y - cy);
        Point::new(cx + x * c - y * s, cy + x * s + y * c)
    };
    if r < 0.05 {
        let nodes = [(-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh)]
            .into_iter()
            .map(|(x, y)| Node::sharp(turn(Point::new(cx + x, cy + y))))
            .collect();
        return Contour::new(nodes, true);
    }
    // Corner centres, clockwise from the top right (y down), and the angle
    // each corner's arc starts at.
    let corners = [
        (cx + hw - r, cy - hh + r, -FRAC_PI_2),
        (cx + hw - r, cy + hh - r, 0.0),
        (cx - hw + r, cy + hh - r, FRAC_PI_2),
        (cx - hw + r, cy - hh + r, std::f32::consts::PI),
    ];
    let mut nodes = Vec::with_capacity(8);
    for (ox, oy, a) in corners {
        let arc = arc_handles(ox, oy, r, a, a + FRAC_PI_2);
        let mut start = Node::sharp(turn(arc[0]));
        start.out_handle = Some(turn(arc[1]));
        let mut end = Node::sharp(turn(arc[3]));
        end.in_handle = Some(turn(arc[2]));
        nodes.push(start);
        nodes.push(end);
    }
    Contour::new(nodes, true)
}

/// A circular arc as one cubic: from angle `a` to `b` (radians, either
/// way) at radius `r` about `(cx, cy)`: start, out handle, in handle, end.
pub fn arc_handles(cx: f32, cy: f32, r: f32, a: f32, b: f32) -> [Point; 4] {
    let d = b - a;
    let k = 4.0 / 3.0 * (d / 4.0).tan() * r;
    let at = |t: f32| Point::new(cx + r * t.cos(), cy + r * t.sin());
    let tan = |t: f32| (-t.sin(), t.cos());
    let (p0, p3) = (at(a), at(b));
    let (t0, t1) = (tan(a), tan(b));
    [
        p0,
        Point::new(p0.x + t0.0 * k, p0.y + t0.1 * k),
        Point::new(p3.x - t1.0 * k, p3.y - t1.1 * k),
        p3,
    ]
}

/// A circle as four true quarter arcs.
pub fn circle_contour(cx: f32, cy: f32, r: f32) -> Contour {
    use std::f32::consts::FRAC_PI_2;
    let nodes = (0..4)
        .map(|k| {
            let a = FRAC_PI_2 * k as f32;
            let next = arc_handles(cx, cy, r, a, a + FRAC_PI_2);
            let prev = arc_handles(cx, cy, r, a - FRAC_PI_2, a);
            Node::with_handles(
                next[0],
                prev[2],
                next[1],
                iai_doc::vector::path::NodeKind::Symmetric,
            )
        })
        .collect();
    Contour::new(nodes, true)
}

/// A gear's outline (see [`Shape::Gear`]): flanks straight, tips and roots
/// true arcs; the hole a second contour (even-odd).
#[allow(clippy::too_many_arguments)]
pub fn gear_path(
    cx: f32,
    cy: f32,
    outer: f32,
    root: f32,
    teeth: u32,
    top: f32,
    base: f32,
    angle: f32,
    hole: f32,
) -> PathData {
    let n = teeth.max(3);
    let pitch = std::f32::consts::TAU / n as f32;
    let top = top.clamp(0.02, 0.95);
    let base = base.clamp(top + 0.01, 0.98);
    let (top, base) = (top * pitch / 2.0, base * pitch / 2.0);
    let at = |r: f32, t: f32| Point::new(cx + r * t.cos(), cy + r * t.sin());
    let mut nodes: Vec<Node> = Vec::with_capacity(n as usize * 4);
    for k in 0..n {
        let c = angle + pitch * k as f32;
        let tip = arc_handles(cx, cy, outer, c - top, c + top);
        let after = arc_handles(cx, cy, root, c + base, c + pitch - base);
        let before = arc_handles(cx, cy, root, c - pitch + base, c - base);
        let mut n1 = Node::sharp(at(root, c - base));
        n1.in_handle = Some(before[2]);
        let mut n2 = Node::sharp(tip[0]);
        n2.out_handle = Some(tip[1]);
        let mut n3 = Node::sharp(tip[3]);
        n3.in_handle = Some(tip[2]);
        let mut n4 = Node::sharp(at(root, c + base));
        n4.out_handle = Some(after[1]);
        nodes.extend([n1, n2, n3, n4]);
    }
    let mut contours = vec![Contour::new(nodes, true)];
    if hole > 0.5 && hole < root {
        contours.push(circle_contour(cx, cy, hole));
    }
    PathData::new(contours, FillRule::EvenOdd)
}

impl Shape {
    /// The shape as a path (a ring: its band, even-odd).
    pub fn path(&self) -> PathData {
        let ring = |cx: f32, cy: f32, rx: f32, ry: f32, angle: f32| -> Contour {
            // Four cubics, the kappa of a circle.
            const K: f32 = 0.552_284_8;
            let (s, c) = angle.sin_cos();
            let at = |x: f32, y: f32| Point::new(cx + x * c - y * s, cy + x * s + y * c);
            let pts = [(rx, 0.0), (0.0, ry), (-rx, 0.0), (0.0, -ry)];
            let tans = [(0.0, ry), (-rx, 0.0), (0.0, -ry), (rx, 0.0)];
            let nodes = (0..4)
                .map(|i| {
                    let (x, y) = pts[i];
                    let (tx, ty) = tans[i];
                    Node::with_handles(
                        at(x, y),
                        at(x - tx * K, y - ty * K),
                        at(x + tx * K, y + ty * K),
                        iai_doc::vector::path::NodeKind::Symmetric,
                    )
                })
                .collect();
            Contour::new(nodes, true)
        };
        match *self {
            Shape::Disc { cx, cy, r } => {
                PathData::new(vec![ring(cx, cy, r, r, 0.0)], FillRule::EvenOdd)
            }
            Shape::Ring { cx, cy, r, width } => PathData::new(
                vec![
                    ring(cx, cy, r + width / 2.0, r + width / 2.0, 0.0),
                    ring(
                        cx,
                        cy,
                        (r - width / 2.0).max(0.1),
                        (r - width / 2.0).max(0.1),
                        0.0,
                    ),
                ],
                FillRule::EvenOdd,
            ),
            Shape::Ellipse {
                cx,
                cy,
                rx,
                ry,
                angle,
            } => PathData::new(vec![ring(cx, cy, rx, ry, angle)], FillRule::EvenOdd),
            Shape::Star {
                cx,
                cy,
                outer,
                inner,
                points,
                angle,
            } => {
                let n = points.max(3) * 2;
                let nodes = (0..n)
                    .map(|k| {
                        let a = angle + std::f32::consts::PI * k as f32 / points.max(3) as f32;
                        let r = if k % 2 == 0 { outer } else { inner };
                        Node::sharp(Point::new(cx + r * a.cos(), cy + r * a.sin()))
                    })
                    .collect();
                PathData::new(vec![Contour::new(nodes, true)], FillRule::EvenOdd)
            }
            Shape::Gear {
                cx,
                cy,
                outer,
                root,
                teeth,
                top,
                base,
                angle,
                hole,
            } => gear_path(cx, cy, outer, root, teeth, top, base, angle, hole),
            Shape::Polygon { ref corners } => PathData::new(
                vec![Contour::new(
                    corners
                        .iter()
                        .map(|c| Node::sharp(Point::new(c[0], c[1])))
                        .collect(),
                    true,
                )],
                FillRule::EvenOdd,
            ),
            Shape::RoundRect {
                cx,
                cy,
                w,
                h,
                r,
                angle,
            } => PathData::new(
                vec![round_rect_contour(cx, cy, w, h, r, angle)],
                FillRule::EvenOdd,
            ),
            Shape::Triangle { corners } => PathData::new(
                vec![Contour::new(
                    corners
                        .iter()
                        .map(|c| Node::sharp(Point::new(c[0], c[1])))
                        .collect(),
                    true,
                )],
                FillRule::EvenOdd,
            ),
        }
    }
}

/// How well `path` covers `mask` (255/0, `w` wide) inside `area`: shared
/// over either (IoU), 0 to 1.
pub fn overlap(path: &PathData, mask: &[u8], w: u32, area: (u32, u32, u32, u32)) -> f32 {
    let (x0, y0, x1, y1) = area;
    let (aw, ah) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
    if aw == 0 || ah == 0 {
        return 0.0;
    }
    let polys: Vec<Vec<Point>> = flatten_path(path, 0.1)
        .into_iter()
        .map(|p| {
            p.into_iter()
                .map(|q| Point::new(q.x - x0 as f32, q.y - y0 as f32))
                .collect()
        })
        .collect();
    let even_odd = path.fill_rule == FillRule::EvenOdd;
    let cov = iai_vector::vector::raster::coverage_mask(&polys, aw, ah, even_odd);
    let (mut both, mut either) = (0.0f64, 0.0f64);
    for y in 0..ah {
        for x in 0..aw {
            let a = f64::from(cov[(y * aw + x) as usize]);
            let m = f64::from(mask[(y0 + y) as usize * w as usize + (x0 + x) as usize]) / 255.0;
            both += a.min(m);
            either += a.max(m);
        }
    }
    if either > 0.0 {
        (both / either) as f32
    } else {
        0.0
    }
}

/// The mask's pixel centres.
fn points(mask: &[u8], w: u32, area: (u32, u32, u32, u32)) -> Vec<[f32; 2]> {
    let (x0, y0, x1, y1) = area;
    let mut out = Vec::new();
    for y in y0..y1 {
        for x in x0..x1 {
            if mask[y as usize * w as usize + x as usize] > 127 {
                out.push([x as f32 + 0.5, y as f32 + 0.5]);
            }
        }
    }
    out
}

/// Centre and the second moments `(xx, xy, yy)` of points.
fn moments(pts: &[[f32; 2]]) -> ([f32; 2], [f32; 3]) {
    let n = pts.len().max(1) as f64;
    let (mut sx, mut sy) = (0.0f64, 0.0f64);
    for p in pts {
        sx += f64::from(p[0]);
        sy += f64::from(p[1]);
    }
    let (cx, cy) = (sx / n, sy / n);
    let (mut xx, mut xy, mut yy) = (0.0f64, 0.0f64, 0.0f64);
    for p in pts {
        let (dx, dy) = (f64::from(p[0]) - cx, f64::from(p[1]) - cy);
        xx += dx * dx;
        xy += dx * dy;
        yy += dy * dy;
    }
    (
        [cx as f32, cy as f32],
        [(xx / n) as f32, (xy / n) as f32, (yy / n) as f32],
    )
}

/// The principal axes of second moments: (major, minor) variances and the
/// major axis's angle.
fn axes(m: [f32; 3]) -> (f32, f32, f32) {
    let (a, b, c) = (m[0], m[1], m[2]);
    let tr = a + c;
    let det = a * c - b * b;
    let disc = ((tr * tr / 4.0) - det).max(0.0).sqrt();
    let l1 = tr / 2.0 + disc;
    let l2 = (tr / 2.0 - disc).max(0.0);
    let angle = 0.5 * (2.0 * b).atan2(a - c);
    (l1, l2, angle)
}

/// A circle through the points, least squares (Kåsa): centre, radius, and
/// the points' spread about it.
fn circle(pts: &[[f32; 2]]) -> Option<(f32, f32, f32, f32)> {
    if pts.len() < 6 {
        return None;
    }
    // Solve [x y 1]·[D E F] = -(x² + y²), normal equations, about the
    // centroid for precision.
    let (c, _) = moments(pts);
    let (mut sxx, mut sxy, mut syy, mut sx, mut sy) = (0.0f64, 0.0f64, 0.0f64, 0.0f64, 0.0f64);
    let (mut sxz, mut syz, mut sz) = (0.0f64, 0.0f64, 0.0f64);
    let n = pts.len() as f64;
    for p in pts {
        let (x, y) = (f64::from(p[0] - c[0]), f64::from(p[1] - c[1]));
        let z = x * x + y * y;
        sxx += x * x;
        sxy += x * y;
        syy += y * y;
        sx += x;
        sy += y;
        sxz += x * z;
        syz += y * z;
        sz += z;
    }
    // 3×3 system.
    let m = [[sxx, sxy, sx], [sxy, syy, sy], [sx, sy, n]];
    let r = [-sxz, -syz, -sz];
    let det = |m: [[f64; 3]; 3]| {
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
            - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    };
    let d = det(m);
    if d.abs() < 1e-9 {
        return None;
    }
    let col = |k: usize| {
        let mut mm = m;
        for i in 0..3 {
            mm[i][k] = r[i];
        }
        det(mm) / d
    };
    let (dd, ee, ff) = (col(0), col(1), col(2));
    let (ux, uy) = (-dd / 2.0, -ee / 2.0);
    let rad2 = ux * ux + uy * uy - ff;
    if rad2 <= 0.0 {
        return None;
    }
    let rad = rad2.sqrt();
    let mut spread = 0.0f64;
    for p in pts {
        let (x, y) = (f64::from(p[0] - c[0]) - ux, f64::from(p[1] - c[1]) - uy);
        spread += ((x * x + y * y).sqrt() - rad).powi(2);
    }
    Some((
        (ux + f64::from(c[0])) as f32,
        (uy + f64::from(c[1])) as f32,
        rad as f32,
        (spread / n).sqrt() as f32,
    ))
}

/// What each shape makes of the mask, and how well it covers it (IoU), the
/// best first. `outline` is the object's traced outline (for the polygon).
pub fn fits(
    mask: &[u8],
    w: u32,
    area: (u32, u32, u32, u32),
    outline: Option<&Contour>,
) -> Vec<(Shape, f32)> {
    let pts = points(mask, w, area);
    if pts.len() < 6 {
        return Vec::new();
    }
    let pad = |a: (u32, u32, u32, u32), p: u32| {
        (
            a.0.saturating_sub(p),
            a.1.saturating_sub(p),
            a.2 + p,
            a.3 + p,
        )
    };
    let h = (mask.len() / w.max(1) as usize) as u32;
    let clip = |a: (u32, u32, u32, u32)| (a.0, a.1, a.2.min(w), a.3.min(h));
    let judge = |s: Shape, area2: (u32, u32, u32, u32)| {
        let score = overlap(&s.path(), mask, w, clip(area2));
        (s, score)
    };
    let mut out = Vec::new();
    let (c, m) = moments(&pts);
    let n = pts.len() as f32;
    let around = pad(area, 3);
    // Disc: the area's own radius.
    out.push(judge(
        Shape::Disc {
            cx: c[0],
            cy: c[1],
            r: (n / std::f32::consts::PI).sqrt(),
        },
        around,
    ));
    // Ellipse: from the moments (a uniform ellipse has variance r²/4).
    let (l1, l2, angle) = axes(m);
    out.push(judge(
        Shape::Ellipse {
            cx: c[0],
            cy: c[1],
            rx: 2.0 * l1.sqrt(),
            ry: 2.0 * l2.sqrt(),
            angle,
        },
        around,
    ));
    // Ring: a circle through the pixels, as wide as they are thick. Pixels
    // far off the circle (a stray piece) are left out and it is fitted
    // again, a few times.
    let mut kept = pts.clone();
    let mut fit = circle(&kept);
    for _ in 0..4 {
        let Some((cx, cy, r, _)) = fit else { break };
        let mut res: Vec<f32> = kept
            .iter()
            .map(|p| (((p[0] - cx).powi(2) + (p[1] - cy).powi(2)).sqrt() - r).abs())
            .collect();
        let mut sorted = res.clone();
        sorted.sort_by(f32::total_cmp);
        let median = sorted.get(sorted.len() / 2).copied().unwrap_or(0.0);
        let limit = (median * 3.0).max(2.0);
        let before = kept.len();
        let mut i = 0;
        kept.retain(|_| {
            let keep = res[i] <= limit;
            i += 1;
            keep
        });
        res.clear();
        if kept.len() == before || kept.len() < 6 {
            break;
        }
        fit = circle(&kept);
    }
    if let Some((cx, cy, r, _)) = fit
        && r > 3.0
        && kept.len() * 2 >= pts.len()
    {
        // The share of the circle the pixels cover, by angle.
        let mut seen = [false; 360];
        for p in &kept {
            let a = (p[1] - cy).atan2(p[0] - cx).to_degrees().rem_euclid(360.0) as usize % 360;
            seen[a] = true;
        }
        let cover = seen.iter().filter(|s| **s).count() as f32 / 360.0;
        let width =
            (kept.len() as f32 / (2.0 * std::f32::consts::PI * r * cover.max(0.05))).max(0.8);
        if width < r {
            let s = Shape::Ring { cx, cy, r, width };
            let score = overlap(&s.path(), mask, w, clip(around));
            out.push((s, score));
        }
    }
    if let Some(rect) = round_rect(&pts, c, angle, &judge, around) {
        out.push(rect);
    }
    if let Some(tri) = triangle(&pts, c, &judge, around) {
        out.push(tri);
    }
    // Star: peaks of the pixels' farthest reach from the centre, angle by
    // angle (the pixels, not a smoothed outline, so the tips stay sharp).
    if let Some(o) = outline {
        {
            let bins = 180usize;
            let mut rad = vec![0.0f32; bins];
            for p in &pts {
                let a = (p[1] - c[1]).atan2(p[0] - c[0]);
                let k = ((a / std::f32::consts::TAU + 1.0).fract() * bins as f32) as usize % bins;
                let d = ((p[0] - c[0]).powi(2) + (p[1] - c[1]).powi(2)).sqrt() + 0.5;
                rad[k] = rad[k].max(d);
            }
            // Fill empty bins from their neighbours, smooth a little.
            for k in 0..bins {
                if rad[k] == 0.0 {
                    rad[k] = rad[(k + bins - 1) % bins].max(rad[(k + 1) % bins]);
                }
            }
            let sm: Vec<f32> = (0..bins)
                .map(|k| (rad[(k + bins - 1) % bins] + rad[k] + rad[(k + 1) % bins]) / 3.0)
                .collect();
            let hi = sm.iter().copied().fold(0.0f32, f32::max);
            let lo = sm.iter().copied().fold(f32::MAX, f32::min);
            let peaks: Vec<usize> = (0..bins)
                .filter(|&k| {
                    let v = sm[k];
                    v > lo + (hi - lo) * 0.6
                        && (1..=6)
                            .all(|d| v >= sm[(k + d) % bins] && v >= sm[(k + bins - d) % bins])
                })
                .collect();
            // Peaks one bin apart are one.
            let mut tips: Vec<usize> = Vec::new();
            for p in peaks {
                if tips.last().is_none_or(|&t| p - t > 3) {
                    tips.push(p);
                }
            }
            if tips.len() >= 2
                && tips
                    .first()
                    .zip(tips.last())
                    .is_some_and(|(f, l)| f + bins - l <= 3)
            {
                tips.pop();
            }
            if (3..=12).contains(&tips.len()) && hi > lo * 1.4 {
                let angle = tips[0] as f32 / bins as f32 * std::f32::consts::TAU;
                let outer = tips.iter().map(|&k| rad[k]).sum::<f32>() / tips.len() as f32;
                // The pixels give the tips well, the notches poorly (few
                // pixels per angle there): settle both, and the turn, by
                // how well the star covers the object.
                let star = |outer: f32, inner: f32, turn: f32| Shape::Star {
                    cx: c[0],
                    cy: c[1],
                    outer,
                    inner,
                    points: tips.len() as u32,
                    angle: angle + turn,
                };
                let mut best = judge(star(outer, (outer * 0.4).max(lo), 0.0), around);
                for ko in [0.94f32, 0.97, 1.0, 1.03] {
                    for ki in [0.3f32, 0.35, 0.4, 0.45, 0.5, 0.55, 0.6] {
                        for turn in [-0.04f32, 0.0, 0.04] {
                            let cand = judge(star(outer * ko, outer * ko * ki, turn), around);
                            if cand.1 > best.1 {
                                best = cand;
                            }
                        }
                    }
                }
                out.push(best);
            }
        }
        if let Some(g) = gear(&pts, c, mask, w, around) {
            out.push(g);
        }
        // Polygon: the outline's corners joined straight.
        let corners: Vec<[f32; 2]> = o
            .nodes
            .iter()
            .filter(|n| n.kind == iai_doc::vector::path::NodeKind::Cusp)
            .map(|n| [n.anchor.x, n.anchor.y])
            .collect();
        if (3..=24).contains(&corners.len()) {
            out.push(judge(Shape::Polygon { corners }, around));
        }
    }
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
    out
}

/// A rectangle, square-cornered or rounded: the pixels' reach along the
/// main axis and across it (a sliver cut off each end for stray pixels),
/// tried at the axis of the moments and level, then the corner radius
/// settled by how well it covers the mask.
fn round_rect(
    pts: &[[f32; 2]],
    c: [f32; 2],
    angle: f32,
    judge: &dyn Fn(Shape, (u32, u32, u32, u32)) -> (Shape, f32),
    around: (u32, u32, u32, u32),
) -> Option<(Shape, f32)> {
    if pts.len() < 12 {
        return None;
    }
    let frame = |a: f32| -> Option<Shape> {
        let (s, co) = a.sin_cos();
        let mut us: Vec<f32> = Vec::with_capacity(pts.len());
        let mut vs: Vec<f32> = Vec::with_capacity(pts.len());
        for p in pts {
            let (x, y) = (p[0] - c[0], p[1] - c[1]);
            us.push(x * co + y * s);
            vs.push(-x * s + y * co);
        }
        us.sort_by(f32::total_cmp);
        vs.sort_by(f32::total_cmp);
        let cut = pts.len() / 500;
        let span = |v: &[f32]| (v[cut] - 0.5, v[v.len() - 1 - cut] + 0.5);
        let ((u0, u1), (v0, v1)) = (span(&us), span(&vs));
        let (w, h) = (u1 - u0, v1 - v0);
        if w < 2.0 || h < 2.0 {
            return None;
        }
        let (mu, mv) = ((u0 + u1) / 2.0, (v0 + v1) / 2.0);
        Some(Shape::RoundRect {
            cx: c[0] + mu * co - mv * s,
            cy: c[1] + mu * s + mv * co,
            w,
            h,
            r: 0.0,
            angle: a,
        })
    };
    fn keep(best: &mut Option<(Shape, f32)>, cand: (Shape, f32)) {
        if best.as_ref().is_none_or(|b| cand.1 > b.1) {
            *best = Some(cand);
        }
    }
    let mut best: Option<(Shape, f32)> = None;
    for a in [angle, 0.0] {
        if let Some(sh) = frame(a) {
            keep(&mut best, judge(sh, around));
        }
    }
    let Some((
        Shape::RoundRect {
            cx,
            cy,
            w,
            h,
            angle,
            ..
        },
        _,
    )) = best.clone()
    else {
        return None;
    };
    let most = w.min(h) / 2.0;
    for k in [0.08f32, 0.15, 0.25, 0.35, 0.5, 0.7, 1.0] {
        keep(
            &mut best,
            judge(
                Shape::RoundRect {
                    cx,
                    cy,
                    w,
                    h,
                    r: most * k,
                    angle,
                },
                around,
            ),
        );
    }
    best
}

/// A triangle: the pixel farthest from the centre, the one farthest from
/// that, and the one farthest from the line through both; grown a little
/// about its middle for the pixels' own size.
fn triangle(
    pts: &[[f32; 2]],
    c: [f32; 2],
    judge: &dyn Fn(Shape, (u32, u32, u32, u32)) -> (Shape, f32),
    around: (u32, u32, u32, u32),
) -> Option<(Shape, f32)> {
    let d2 = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2);
    let far = |from: [f32; 2]| {
        pts.iter()
            .copied()
            .max_by(|a, b| d2(*a, from).total_cmp(&d2(*b, from)))
    };
    let a = far(c)?;
    let b = far(a)?;
    let (ux, uy) = (b[0] - a[0], b[1] - a[1]);
    let len = (ux * ux + uy * uy).sqrt();
    if len < 4.0 {
        return None;
    }
    let off = |p: [f32; 2]| ((p[0] - a[0]) * uy - (p[1] - a[1]) * ux).abs() / len;
    let k = pts
        .iter()
        .copied()
        .max_by(|p, q| off(*p).total_cmp(&off(*q)))?;
    let area = 0.5 * len * off(k);
    // Pixels much fewer than the triangle's area: not a triangle.
    if area < 8.0 || (pts.len() as f32) < area * 0.6 {
        return None;
    }
    let mid = [(a[0] + b[0] + k[0]) / 3.0, (a[1] + b[1] + k[1]) / 3.0];
    let grow = |p: [f32; 2], g: f32| [mid[0] + (p[0] - mid[0]) * g, mid[1] + (p[1] - mid[1]) * g];
    [1.0f32, 1.02, 1.04, 1.07]
        .into_iter()
        .map(|g| {
            judge(
                Shape::Triangle {
                    corners: [grow(a, g), grow(b, g), grow(k, g)],
                },
                around,
            )
        })
        .max_by(|x, y| x.1.total_cmp(&y.1))
}

/// A gear, when the pixels make one: their farthest reach from the centre,
/// angle by angle, rises and falls between two radii, six times or more,
/// evenly. The widths of the teeth, the turn and the radii are then
/// settled by how well the gear covers the mask.
fn gear(
    pts: &[[f32; 2]],
    c: [f32; 2],
    mask: &[u8],
    w: u32,
    around: (u32, u32, u32, u32),
) -> Option<(Shape, f32)> {
    use std::f32::consts::TAU;
    // About a pixel of the rim per bin: finer, and the bins at the roots
    // see only pixels inside.
    let reach = pts
        .iter()
        .map(|p| ((p[0] - c[0]).powi(2) + (p[1] - c[1]).powi(2)).sqrt())
        .fold(0.0f32, f32::max);
    let bins = ((TAU * reach / 1.2) as usize).clamp(64, 720);
    let mut rad = vec![0.0f32; bins];
    let mut near = f32::MAX;
    for p in pts {
        let (dx, dy) = (p[0] - c[0], p[1] - c[1]);
        let k = ((dy.atan2(dx) / TAU + 1.0).fract() * bins as f32) as usize % bins;
        let d = (dx * dx + dy * dy).sqrt();
        rad[k] = rad[k].max(d + 0.5);
        near = near.min(d);
    }
    for _ in 0..3 {
        for k in 0..bins {
            if rad[k] == 0.0 {
                rad[k] = rad[(k + bins - 1) % bins].max(rad[(k + 1) % bins]);
            }
        }
    }
    let sm: Vec<f32> = (0..bins)
        .map(|k| (rad[(k + bins - 1) % bins] + rad[k] + rad[(k + 1) % bins]) / 3.0)
        .collect();
    let hi = sm.iter().copied().fold(0.0f32, f32::max);
    let lo = sm.iter().copied().fold(f32::MAX, f32::min);
    if hi < 8.0 || lo < hi * 0.45 || hi - lo < hi * 0.05 {
        return None;
    }
    let mid = (hi + lo) / 2.0;
    // Above or below the middle, with a margin either way so a ragged
    // root does not count as a tooth.
    let margin = (hi - lo) * 0.15;
    let mut up = vec![false; bins];
    let start_at = (0..bins)
        .min_by(|a, b| sm[*a].total_cmp(&sm[*b]))
        .unwrap_or(0);
    let mut state = false;
    for i in 0..bins {
        let k = (start_at + i) % bins;
        if state && sm[k] < mid - margin {
            state = false;
        } else if !state && sm[k] > mid + margin {
            state = true;
        }
        up[k] = state;
    }
    // Teeth: runs above the middle, around the circle.
    let starts: Vec<usize> = (0..bins)
        .filter(|&k| up[k] && !up[(k + bins - 1) % bins])
        .collect();
    let teeth = starts.len();
    if !(6..=90).contains(&teeth) {
        return None;
    }
    // Evenly: the starts a pitch apart, give or take.
    let pitch = bins as f32 / teeth as f32;
    let even = starts.windows(2).all(|p| {
        let d = (p[1] - p[0]) as f32;
        (d - pitch).abs() < pitch * 0.3
    });
    if !even {
        return None;
    }
    let share = up.iter().filter(|u| **u).count() as f32 / bins as f32;
    let band = (hi - lo) * 0.25;
    let mean = |f: &dyn Fn(f32) -> bool| {
        let v: Vec<f32> = sm.iter().copied().filter(|r| f(*r)).collect();
        v.iter().sum::<f32>() / v.len().max(1) as f32
    };
    let outer = mean(&|r| r > hi - band);
    let root = mean(&|r| r < lo + band);
    // The first tooth's middle.
    let first = starts[0];
    let mut len = 0;
    while len < bins && up[(first + len) % bins] {
        len += 1;
    }
    let angle = (first as f32 + len as f32 / 2.0) / bins as f32 * TAU;
    let hole = if near > root * 0.12 {
        (near - 0.5).max(0.0)
    } else {
        0.0
    };
    let make = |outer: f32, top: f32, base: f32, turn: f32| Shape::Gear {
        cx: c[0],
        cy: c[1],
        outer,
        root,
        teeth: teeth as u32,
        top,
        base,
        angle: angle + turn,
        hole,
    };
    let judge = |s: Shape| {
        let v = overlap(&s.path(), mask, w, around);
        (s, v)
    };
    let mut best = judge(make(outer, share * 0.8, (share * 1.2).min(0.95), 0.0));
    let step = TAU / teeth as f32;
    for ko in [0.98f32, 1.0, 1.02] {
        for kt in [0.6f32, 0.75, 0.9] {
            for kb in [1.05f32, 1.2, 1.35] {
                for turn in [-0.03f32, 0.0, 0.03] {
                    let cand = judge(make(
                        outer * ko,
                        share * kt,
                        (share * kb).min(0.95),
                        turn * step,
                    ));
                    if cand.1 > best.1 {
                        best = cand;
                    }
                }
            }
        }
    }
    Some(best)
}

/// The traced outline of a mask (its largest ring), smoothed for an object.
pub fn outline_of(mask: &[u8], w: u32, h: u32, area: (u32, u32, u32, u32)) -> Option<Contour> {
    let scan = (
        area.0.saturating_sub(2),
        area.1.saturating_sub(2),
        (area.2 + 2).min(w),
        (area.3 + 2).min(h),
    );
    let field = soft_in(mask, w, h, scan);
    let f = Field {
        values: &field,
        w,
        h,
        scan,
    };
    let rs = rings(&f, 110.0);
    let biggest = rs.into_iter().max_by(|a, b| a.area.total_cmp(&b.area))?;
    let opts = super::TraceOptions {
        tolerance: 0.8,
        smooth: 0.8,
        ..super::TraceOptions::default()
    };
    super::outline_ring(&biggest.pts, &opts)
}

/// A similarity (scale, turn, maybe a flip, move) taking `from` onto `to`
/// (masks, `w` wide), from their moments: the four ways the principal axes
/// can line up are all given, for the caller to judge.
pub fn similarity(
    from: &[u8],
    from_area: (u32, u32, u32, u32),
    to: &[u8],
    to_area: (u32, u32, u32, u32),
    w: u32,
) -> Vec<iai_geom::vector::affine::AffineTransform> {
    use iai_geom::vector::affine::AffineTransform as A;
    let pa = points(from, w, from_area);
    let pb = points(to, w, to_area);
    if pa.len() < 6 || pb.len() < 6 {
        return Vec::new();
    }
    let (ca, ma) = moments(&pa);
    let (cb, mb) = moments(&pb);
    let (_, _, ta) = axes(ma);
    let (_, _, tb) = axes(mb);
    let s = (pb.len() as f32 / pa.len() as f32).sqrt();
    let mut out = Vec::new();
    for flip in [false, true] {
        for half in [0.0f32, std::f32::consts::PI] {
            // Move A's centre to the origin, turn its axis to x, maybe
            // flip, turn to B's axis, scale, move to B's centre (`then`
            // applies its argument first).
            let flip_t = if flip {
                A::scale(1.0, -1.0)
            } else {
                A::IDENTITY
            };
            let t = A::translate(cb[0], cb[1])
                .then(&A::scale(s, s))
                .then(&A::rotate(tb + half))
                .then(&flip_t)
                .then(&A::rotate(-ta))
                .then(&A::translate(-ca[0], -ca[1]));
            out.push(t);
        }
    }
    out
}

// ---- a numbered picture ----------------------------------------------------

/// 3×5 digits.
pub(crate) const DIGITS: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b010, 0b010, 0b010],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
];

/// The picture with each object's number on it, enlarged `k` times: the
/// picture faded, each object tinted by its own colour, its number in a
/// white box at its middle.
pub fn numbered(
    rgba: &[u8],
    objs: &Objects,
    area: (u32, u32, u32, u32),
    k: u32,
) -> (Vec<u8>, u32, u32) {
    let (x0, y0, x1, y1) = area;
    let (aw, ah) = (x1 - x0, y1 - y0);
    let (dw, dh) = (aw * k, ah * k);
    let w = objs.w;
    let mut out = vec![255u8; (dw * dh * 4) as usize];
    for y in 0..dh {
        for x in 0..dw {
            let (sx, sy) = (x0 + x / k, y0 + y / k);
            let i = sy as usize * w as usize + sx as usize;
            let p = rgba.get(i * 4..i * 4 + 4).unwrap_or(&[255, 255, 255, 255]);
            let id = objs.of.get(i).copied().unwrap_or(0);
            // Object pixels as they are, the rest faded; an object's edge
            // (a neighbour of another id) drawn dark.
            let edge = id != 0 && {
                let at = |xx: i64, yy: i64| {
                    if xx < 0 || yy < 0 || xx >= i64::from(w) || yy >= i64::from(objs.h) {
                        0
                    } else {
                        objs.of[yy as usize * w as usize + xx as usize]
                    }
                };
                let (fx, fy) = (i64::from(sx), i64::from(sy));
                x % k == 0 && at(fx - 1, fy) != id || y % k == 0 && at(fx, fy - 1) != id
            };
            let c = if edge {
                [40, 40, 40]
            } else if id != 0 {
                [p[0], p[1], p[2]]
            } else {
                let f = |c: u8| (255.0 - (255.0 - f32::from(c)) * 0.3) as u8;
                [f(p[0]), f(p[1]), f(p[2])]
            };
            let o = ((y * dw + x) * 4) as usize;
            out[o..o + 3].copy_from_slice(&c);
        }
    }
    // Numbers: 3×5 digits at scale 2 (6×10 pixels each), in a white box
    // with a dark frame, at the object's middle pixel nearest its centre.
    let s = 2u32;
    for o in &objs.objects {
        let text = o.id.to_string();
        let tw = text.len() as u32 * 4 * s + s;
        let th = 7 * s;
        let (bx, by) = (
            ((o.bounds.0 + o.bounds.2) / 2).saturating_sub(x0) * k,
            ((o.bounds.1 + o.bounds.3) / 2).saturating_sub(y0) * k,
        );
        let (bx, by) = (
            bx.saturating_sub(tw / 2).min(dw.saturating_sub(tw)),
            by.saturating_sub(th / 2).min(dh.saturating_sub(th)),
        );
        let mut put = |x: u32, y: u32, c: [u8; 3]| {
            if x < dw && y < dh {
                let o = ((y * dw + x) * 4) as usize;
                out[o..o + 3].copy_from_slice(&c);
            }
        };
        for y in 0..th {
            for x in 0..tw {
                let frame = x == 0 || y == 0 || x == tw - 1 || y == th - 1;
                put(
                    bx + x,
                    by + y,
                    if frame { [200, 0, 0] } else { [255, 255, 255] },
                );
            }
        }
        for (ci, ch) in text.bytes().enumerate() {
            let d = DIGITS[usize::from(ch - b'0')];
            for (row, bits) in d.iter().enumerate() {
                for col in 0..3u32 {
                    if bits >> (2 - col) & 1 == 1 {
                        for yy in 0..s {
                            for xx in 0..s {
                                put(
                                    bx + s + ci as u32 * 4 * s + col * s + xx,
                                    by + s + row as u32 * s + yy,
                                    [200, 0, 0],
                                );
                            }
                        }
                    }
                }
            }
        }
    }
    (out, dw, dh)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::trace::color::{Swatch, palette};

    /// White page: a green band with a one-pixel teal halo along its top
    /// edge, a yellow star, a teal ring (thin), two yellow ellipses alike.
    fn picture(w: u32, h: u32) -> Vec<u8> {
        let mut v = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                let mut c = [255u8, 255, 255];
                if (fy - 40.0).abs() < 8.0 && fx > 10.0 && fx < 110.0 {
                    c = [0, 170, 10];
                } else if (fy - 31.5).abs() < 0.6 && fx > 10.0 && fx < 110.0 {
                    c = [55, 150, 155];
                }
                let d = ((fx - 160.0).powi(2) + (fy - 40.0).powi(2)).sqrt();
                if (d - 30.0).abs() < 1.0 {
                    c = [55, 150, 155];
                }
                let e1 = ((fx - 40.0) / 12.0).powi(2) + ((fy - 90.0) / 6.0).powi(2) < 1.0;
                let e2 = ((fx - 90.0) / 12.0).powi(2) + ((fy - 90.0) / 6.0).powi(2) < 1.0;
                if e1 || e2 {
                    c = [250, 240, 10];
                }
                v.extend_from_slice(&[c[0], c[1], c[2], 255]);
            }
        }
        v
    }

    /// 10/11: a white bar cut out of an orange label is an object of the
    /// paper's colour; the white inside a thin dark ring on the paper (the
    /// eye of an «o») stays paper.
    #[test]
    fn paper_cut_out_of_a_solid_shape_is_an_object() {
        let (w, h) = (160u32, 80u32);
        let mut v = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                let mut c = [255u8, 255, 255];
                // The label, a white bar (a word) cut out of it.
                if fx > 10.0 && fx < 90.0 && fy > 10.0 && fy < 70.0 {
                    c = [240, 128, 32];
                    if fx > 25.0 && fx < 75.0 && fy > 32.0 && fy < 46.0 {
                        c = [255, 255, 255];
                    }
                }
                // An «o» of ink on the paper.
                let d = ((fx - 125.0).powi(2) + (fy - 40.0).powi(2)).sqrt();
                if (d - 10.0).abs() < 2.0 {
                    c = [20, 20, 20];
                }
                v.extend_from_slice(&[c[0], c[1], c[2], 255]);
            }
        }
        let p = palette(&v, w, (0, 0, w, h), 8).expect("palette");
        let objs = find(&v, w, h, (0, 0, w, h), &p);
        let white: Vec<&Object> = objs
            .objects
            .iter()
            .filter(|o| o.rgb[0] > 200 && o.rgb[1] > 200 && o.rgb[2] > 200)
            .collect();
        assert_eq!(white.len(), 1, "{:?}", objs.objects);
        let b = white[0].bounds;
        assert!(b.0 >= 24 && b.2 <= 76 && b.1 >= 31 && b.3 <= 47, "{b:?}");
    }

    #[test]
    fn a_halo_goes_to_its_object_and_a_thin_ring_stays_a_ring() {
        let (w, h) = (200, 110);
        let v = picture(w, h);
        let p = palette(&v, w, (0, 0, w, h), 8).expect("palette");
        let objs = find(&v, w, h, (0, 0, w, h), &p);
        // The band (halo given to it), the ring, two ellipses.
        assert_eq!(objs.objects.len(), 4, "{:?}", objs.objects);
        let band = objs
            .objects
            .iter()
            .find(|o| o.rgb[1] > 150 && o.rgb[0] < 30)
            .expect("band");
        assert!(band.bounds.1 <= 31, "the halo is the band's: {band:?}");
        let ring = objs
            .objects
            .iter()
            .find(|o| o.bounds.0 > 120)
            .expect("ring");
        assert!(ring.width < 3.0);
        let ids = [ring.id];
        let mask = objs.mask(&ids);
        let f = fits(&mask, w, ring.bounds, None);
        match &f[0].0 {
            Shape::Ring { cx, cy, r, .. } => {
                assert!(
                    (cx - 160.0).abs() < 0.5 && (cy - 40.0).abs() < 0.5 && (r - 30.0).abs() < 0.5,
                    "{f:?}"
                )
            }
            other => panic!("{other:?}"),
        }
        let _ = Swatch {
            rgb: [0, 0, 0],
            share: 0.0,
        };
    }

    #[test]
    fn a_gear_is_read_as_a_gear() {
        let (w, h) = (140u32, 140u32);
        let truth = gear_path(70.0, 70.0, 60.0, 48.0, 12, 0.35, 0.55, 0.2, 15.0);
        let polys: Vec<Vec<Point>> = flatten_path(&truth, 0.1);
        let cov = iai_vector::vector::raster::coverage_mask(&polys, w, h, true);
        let mask: Vec<u8> = cov.iter().map(|c| if *c > 0.5 { 255 } else { 0 }).collect();
        let outline = outline_of(&mask, w, h, (0, 0, w, h));
        let f = fits(&mask, w, (5, 5, 135, 135), outline.as_ref());
        match &f[0] {
            (
                Shape::Gear {
                    teeth,
                    outer,
                    root,
                    hole,
                    ..
                },
                score,
            ) => {
                assert_eq!(*teeth, 12);
                assert!((outer - 60.0).abs() < 2.0, "{outer}");
                assert!((root - 48.0).abs() < 2.0, "{root}");
                assert!((hole - 15.0).abs() < 1.5, "{hole}");
                assert!(*score > 0.95, "{score}");
            }
            other => panic!("{other:?}"),
        }
    }

    fn mask_of(truth: &PathData, w: u32, h: u32) -> Vec<u8> {
        let polys: Vec<Vec<Point>> = flatten_path(truth, 0.1);
        let cov = iai_vector::vector::raster::coverage_mask(&polys, w, h, true);
        cov.iter().map(|c| if *c > 0.5 { 255 } else { 0 }).collect()
    }

    /// M1.2: a label with rounded corners, turned a little, and a plain
    /// triangle are read as such (IoU 0.95 and up), measures near the truth.
    #[test]
    fn a_rounded_label_and_a_triangle_are_read_as_such() {
        let (w, h) = (200u32, 140u32);
        let truth = Shape::RoundRect {
            cx: 100.0,
            cy: 70.0,
            w: 150.0,
            h: 60.0,
            r: 18.0,
            angle: 0.12,
        };
        let mask = mask_of(&truth.path(), w, h);
        let outline = outline_of(&mask, w, h, (0, 0, w, h));
        let f = fits(&mask, w, (0, 0, w, h), outline.as_ref());
        match &f[0] {
            (
                Shape::RoundRect {
                    w: rw,
                    h: rh,
                    r,
                    angle,
                    ..
                },
                score,
            ) => {
                assert!((rw - 150.0).abs() < 2.0 && (rh - 60.0).abs() < 2.0, "{f:?}");
                assert!((r - 18.0).abs() < 5.0, "{r}");
                assert!((angle - 0.12).abs() < 0.02, "{angle}");
                assert!(*score > 0.95, "{score}");
            }
            other => panic!("{other:?}"),
        }
        let tri = Shape::Triangle {
            corners: [[30.0, 120.0], [170.0, 110.0], [90.0, 15.0]],
        };
        let mask = mask_of(&tri.path(), w, h);
        let outline = outline_of(&mask, w, h, (0, 0, w, h));
        let f = fits(&mask, w, (0, 0, w, h), outline.as_ref());
        let best = f
            .iter()
            .find(|(s, _)| matches!(s, Shape::Triangle { .. }))
            .expect("a triangle");
        assert!(best.1 > 0.95, "{f:?}");
        assert!(f[0].1 - best.1 < 0.01, "{f:?}");
    }

    #[test]
    fn one_ellipse_maps_onto_its_twin() {
        let (w, h) = (200, 110);
        let v = picture(w, h);
        let p = palette(&v, w, (0, 0, w, h), 8).expect("palette");
        let objs = find(&v, w, h, (0, 0, w, h), &p);
        let mut yellow: Vec<&Object> = objs
            .objects
            .iter()
            .filter(|o| o.rgb[2] < 100 && o.rgb[0] > 200)
            .collect();
        yellow.sort_by_key(|o| o.bounds.0);
        assert_eq!(yellow.len(), 2);
        let (a, b) = (yellow[0], yellow[1]);
        let ts = similarity(
            &objs.mask(&[a.id]),
            a.bounds,
            &objs.mask(&[b.id]),
            b.bounds,
            w,
        );
        let p0 = ts[0].apply_point(Point::new(40.0, 90.0));
        assert!(
            (p0.x - 90.0).abs() < 0.5 && (p0.y - 90.0).abs() < 0.5,
            "{p0:?}"
        );
        let f = fits(&objs.mask(&[a.id]), w, a.bounds, None);
        assert!(matches!(f[0].0, Shape::Ellipse { .. }), "{f:?}");
        assert!(f[0].1 > 0.85, "{f:?}");
    }
}
