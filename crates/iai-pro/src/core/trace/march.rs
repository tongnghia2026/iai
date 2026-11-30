//! Marching squares over an ink field: the closed outlines of where the ink
//! is at least `iso`, at sub-pixel precision (each crossing is placed by
//! linear interpolation between two samples, so anti-aliased edges trace
//! where they really are, not on the pixel grid).
//!
//! Sample `(i, j)` stands at the pixel's centre `(i + 0.5, j + 0.5)`; the
//! field is 0 outside the scanned rectangle, so every outline closes.
//! Every segment is laid with the ink on its left (positive cross product),
//! so outlines of ink come out with a positive area and the outlines of
//! holes with a negative one.

use std::collections::HashMap;

use iai_geom::geometry::Point;

/// A closed outline: its points in order, and its signed area (positive for
/// ink, negative for a hole).
#[derive(Clone, Debug)]
pub struct Ring {
    pub pts: Vec<Point>,
    pub area: f32,
}

/// The field to trace: `w × h` values, the part inside `(x0, y0, x1, y1)`
/// (pixels, end exclusive) read, the rest taken as 0.
pub struct Field<'a> {
    pub values: &'a [u8],
    pub w: u32,
    pub h: u32,
    pub scan: (u32, u32, u32, u32),
}

impl Field<'_> {
    fn at(&self, i: i64, j: i64) -> f32 {
        let (x0, y0, x1, y1) = self.scan;
        if i < i64::from(x0) || j < i64::from(y0) || i >= i64::from(x1) || j >= i64::from(y1) {
            return 0.0;
        }
        let k = j as usize * self.w as usize + i as usize;
        self.values.get(k).copied().map_or(0.0, f32::from)
    }
}

#[derive(Clone, Copy)]
enum Edge {
    Top,
    Right,
    Bottom,
    Left,
}

/// An edge of the sample grid: horizontal (between `(i, j)` and `(i+1, j)`)
/// or vertical (between `(i, j)` and `(i, j+1)`), packed.
fn key(vertical: bool, i: i64, j: i64) -> u64 {
    let i = (i + 2) as u64 & 0x7FFF_FFFF;
    let j = (j + 2) as u64 & 0x7FFF_FFFF;
    (i << 32) | (j << 1) | u64::from(vertical)
}

fn unkey(k: u64) -> (bool, i64, i64) {
    let vertical = k & 1 == 1;
    let j = ((k >> 1) & 0x7FFF_FFFF) as i64 - 2;
    let i = ((k >> 32) & 0x7FFF_FFFF) as i64 - 2;
    (vertical, i, j)
}

fn cell_edge(i: i64, j: i64, e: Edge) -> u64 {
    match e {
        Edge::Top => key(false, i, j),
        Edge::Bottom => key(false, i, j + 1),
        Edge::Left => key(true, i, j),
        Edge::Right => key(true, i + 1, j),
    }
}

/// Every outline of the field at `iso`.
pub fn rings(field: &Field<'_>, iso: f32) -> Vec<Ring> {
    let (x0, y0, x1, y1) = field.scan;
    if x1 <= x0 || y1 <= y0 {
        return Vec::new();
    }
    let crossing = |a: f32, b: f32| -> f32 {
        let d = b - a;
        if d.abs() < 1e-6 {
            0.5
        } else {
            ((iso - a) / d).clamp(0.0, 1.0)
        }
    };
    let point = |k: u64| -> Point {
        let (vertical, i, j) = unkey(k);
        if vertical {
            let t = crossing(field.at(i, j), field.at(i, j + 1));
            Point::new(i as f32 + 0.5, j as f32 + t + 0.5)
        } else {
            let t = crossing(field.at(i, j), field.at(i + 1, j));
            Point::new(i as f32 + t + 0.5, j as f32 + 0.5)
        }
    };

    // Each crossing's next crossing along its outline.
    let mut next: HashMap<u64, u64> = HashMap::new();
    for j in i64::from(y0) - 1..i64::from(y1) {
        for i in i64::from(x0) - 1..i64::from(x1) {
            let tl = field.at(i, j);
            let tr = field.at(i + 1, j);
            let br = field.at(i + 1, j + 1);
            let bl = field.at(i, j + 1);
            let ink = |v: f32| v >= iso;
            let case = u8::from(ink(tl))
                | (u8::from(ink(tr)) << 1)
                | (u8::from(ink(br)) << 2)
                | (u8::from(ink(bl)) << 3);
            if case == 0 || case == 15 {
                continue;
            }
            let centre = ink((tl + tr + br + bl) / 4.0);
            let pairs: &[(Edge, Edge)] = match case {
                1 | 14 => &[(Edge::Top, Edge::Left)],
                2 | 13 => &[(Edge::Top, Edge::Right)],
                3 | 12 => &[(Edge::Left, Edge::Right)],
                4 | 11 => &[(Edge::Right, Edge::Bottom)],
                6 | 9 => &[(Edge::Top, Edge::Bottom)],
                7 | 8 => &[(Edge::Left, Edge::Bottom)],
                5 if centre => &[(Edge::Top, Edge::Right), (Edge::Left, Edge::Bottom)],
                5 => &[(Edge::Top, Edge::Left), (Edge::Right, Edge::Bottom)],
                10 if centre => &[(Edge::Top, Edge::Left), (Edge::Right, Edge::Bottom)],
                _ => &[(Edge::Top, Edge::Right), (Edge::Left, Edge::Bottom)],
            };
            let corners = [
                (Point::new(i as f32 + 0.5, j as f32 + 0.5), ink(tl)),
                (Point::new(i as f32 + 1.5, j as f32 + 0.5), ink(tr)),
                (Point::new(i as f32 + 1.5, j as f32 + 1.5), ink(br)),
                (Point::new(i as f32 + 0.5, j as f32 + 1.5), ink(bl)),
            ];
            for &(ea, eb) in pairs {
                let ka = cell_edge(i, j, ea);
                let kb = cell_edge(i, j, eb);
                let (a, b) = (point(ka), point(kb));
                let (dx, dy) = (b.x - a.x, b.y - a.y);
                // The corner the two edges share (for a cut across the
                // cell, the top-left one) says which side the ink is on: it
                // is the one on this segment's side even in a saddle.
                let (c, is_ink) = match (ea, eb) {
                    (Edge::Top, Edge::Right) | (Edge::Right, Edge::Top) => corners[1],
                    (Edge::Right, Edge::Bottom) | (Edge::Bottom, Edge::Right) => corners[2],
                    (Edge::Left, Edge::Bottom) | (Edge::Bottom, Edge::Left) => corners[3],
                    _ => corners[0],
                };
                let cross = dx * (c.y - a.y) - dy * (c.x - a.x);
                let best = (cross, is_ink);
                let ink_left = (best.0 > 0.0) == best.1;
                if ink_left {
                    next.insert(ka, kb);
                } else {
                    next.insert(kb, ka);
                }
            }
        }
    }

    let mut out = Vec::new();
    while let Some(&start) = next.keys().next() {
        let mut pts = Vec::new();
        let mut k = start;
        let mut guard = 0usize;
        while let Some(n) = next.remove(&k) {
            pts.push(point(k));
            k = n;
            guard += 1;
            if k == start || guard > 50_000_000 {
                break;
            }
        }
        if pts.len() >= 3 {
            let area = signed_area(&pts);
            out.push(Ring { pts, area });
        }
    }
    out
}

/// The shoelace area of a closed polygon.
pub fn signed_area(pts: &[Point]) -> f32 {
    let n = pts.len();
    let mut s = 0.0f64;
    for i in 0..n {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        s += f64::from(a.x) * f64::from(b.y) - f64::from(b.x) * f64::from(a.y);
    }
    (s / 2.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field_of(w: u32, h: u32, ink: impl Fn(u32, u32) -> bool) -> Vec<u8> {
        (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .map(|(x, y)| if ink(x, y) { 255 } else { 0 })
            .collect()
    }

    #[test]
    fn a_block_of_ink_traces_on_its_pixel_edges_with_a_positive_area() {
        let v = field_of(20, 20, |x, y| (5..15).contains(&x) && (4..10).contains(&y));
        let f = Field {
            values: &v,
            w: 20,
            h: 20,
            scan: (0, 0, 20, 20),
        };
        let r = rings(&f, 127.5);
        assert_eq!(r.len(), 1);
        // The square's edges are at 5..15 × 4..10 (corners cut by half a pixel).
        assert!((r[0].area - 60.0).abs() < 1.0, "{}", r[0].area);
        let xs: Vec<f32> = r[0].pts.iter().map(|p| p.x).collect();
        let min = xs.iter().copied().fold(f32::MAX, f32::min);
        let max = xs.iter().copied().fold(f32::MIN, f32::max);
        assert!(
            (min - 5.0).abs() < 0.01 && (max - 15.0).abs() < 0.01,
            "{min} {max}"
        );
    }

    #[test]
    fn a_ring_of_ink_has_an_outer_outline_and_a_hole() {
        let v = field_of(30, 30, |x, y| {
            let (dx, dy) = (x as f32 - 15.0, y as f32 - 15.0);
            let r = (dx * dx + dy * dy).sqrt();
            (6.0..11.0).contains(&r)
        });
        let f = Field {
            values: &v,
            w: 30,
            h: 30,
            scan: (0, 0, 30, 30),
        };
        let mut r = rings(&f, 127.5);
        r.sort_by(|a, b| b.area.total_cmp(&a.area));
        assert_eq!(r.len(), 2);
        assert!(r[0].area > 0.0 && r[1].area < 0.0);
    }

    #[test]
    fn ink_at_the_edge_of_the_scan_still_closes() {
        let v = field_of(10, 10, |_, _| true);
        let f = Field {
            values: &v,
            w: 10,
            h: 10,
            scan: (2, 2, 8, 8),
        };
        let r = rings(&f, 127.5);
        assert_eq!(r.len(), 1);
        assert!((r[0].area - 36.0).abs() < 1.0);
    }
}
