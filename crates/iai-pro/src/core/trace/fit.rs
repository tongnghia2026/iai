//! Fitting cubic Béziers to a run of points (Schneider's algorithm, Graphics
//! Gems I): least squares for the two handle lengths with the end tangents
//! fixed, Newton steps on the parameters, a split where the error is worst.
//! The free core has its own copy for the vector boolean; this one is the
//! tracer's, tuned for it and free to change with it.

use iai_geom::geometry::Point;

pub type Cubic = [Point; 4];

/// Splits stop this deep: a run that will not fit by then keeps its last try.
const MAX_DEPTH: u32 = 14;

pub fn sub(a: Point, b: Point) -> Point {
    Point::new(a.x - b.x, a.y - b.y)
}

pub fn add(a: Point, b: Point) -> Point {
    Point::new(a.x + b.x, a.y + b.y)
}

pub fn mul(a: Point, s: f32) -> Point {
    Point::new(a.x * s, a.y * s)
}

pub fn dot(a: Point, b: Point) -> f32 {
    a.x * b.x + a.y * b.y
}

pub fn len(a: Point) -> f32 {
    dot(a, a).sqrt()
}

/// `a` as a unit vector; zero stays zero.
pub fn unit(a: Point) -> Point {
    let l = len(a);
    if l > 1e-9 {
        mul(a, 1.0 / l)
    } else {
        Point::new(0.0, 0.0)
    }
}

/// Fit `pts` (two or more) with cubics, appended to `out`. `left_t` points
/// from the first point into the run, `right_t` from the last point back
/// into it; `tol` is the farthest a point may lie from the curve.
pub fn fit_run(pts: &[Point], left_t: Point, right_t: Point, tol: f32, out: &mut Vec<Cubic>) {
    if pts.len() < 2 {
        return;
    }
    fit(pts, left_t, right_t, tol.max(1e-3), 0, out);
}

fn straight(p0: Point, p3: Point, left_t: Point, right_t: Point) -> Cubic {
    let d = p0.distance_to(p3) / 3.0;
    [p0, add(p0, mul(left_t, d)), add(p3, mul(right_t, d)), p3]
}

fn fit(pts: &[Point], left_t: Point, right_t: Point, tol: f32, depth: u32, out: &mut Vec<Cubic>) {
    let n = pts.len();
    let (Some(&first), Some(&last)) = (pts.first(), pts.last()) else {
        return;
    };
    if n == 2 {
        out.push(straight(first, last, left_t, right_t));
        return;
    }
    let mut u = chord_params(pts);
    let mut bez = generate(pts, &u, left_t, right_t);
    let (mut err, mut split) = max_error(pts, &bez, &u);
    if err <= tol {
        out.push(bez);
        return;
    }
    if err <= tol * 4.0 {
        for _ in 0..6 {
            reparameterize(pts, &bez, &mut u);
            bez = generate(pts, &u, left_t, right_t);
            let (e, s) = max_error(pts, &bez, &u);
            err = e;
            split = s;
            if err <= tol {
                out.push(bez);
                return;
            }
        }
    }
    if depth >= MAX_DEPTH {
        out.push(bez);
        return;
    }
    let split = split.clamp(1, n - 2);
    let center = center_tangent(pts, split);
    fit(&pts[..=split], left_t, center, tol, depth + 1, out);
    fit(
        &pts[split..],
        mul(center, -1.0),
        right_t,
        tol,
        depth + 1,
        out,
    );
}

/// Each point's place along the run, 0 to 1, by distance.
fn chord_params(pts: &[Point]) -> Vec<f32> {
    let mut u = Vec::with_capacity(pts.len());
    let mut acc = 0.0f32;
    u.push(0.0);
    for w in pts.windows(2) {
        acc += w[0].distance_to(w[1]);
        u.push(acc);
    }
    if acc > 0.0 {
        for v in &mut u {
            *v /= acc;
        }
    }
    u
}

fn bernstein(t: f32) -> [f32; 4] {
    let mt = 1.0 - t;
    [mt * mt * mt, 3.0 * t * mt * mt, 3.0 * t * t * mt, t * t * t]
}

fn generate(pts: &[Point], u: &[f32], left_t: Point, right_t: Point) -> Cubic {
    let (Some(&p0), Some(&p3)) = (pts.first(), pts.last()) else {
        return [Point::default(); 4];
    };
    let mut c = [[0.0f32; 2]; 2];
    let mut x = [0.0f32; 2];
    for (p, &t) in pts.iter().zip(u) {
        let b = bernstein(t);
        let a0 = mul(left_t, b[1]);
        let a1 = mul(right_t, b[2]);
        c[0][0] += dot(a0, a0);
        c[0][1] += dot(a0, a1);
        c[1][1] += dot(a1, a1);
        // What the ends alone draw at t; the handles make up the rest.
        let base = add(mul(p0, b[0] + b[1]), mul(p3, b[2] + b[3]));
        let tmp = sub(*p, base);
        x[0] += dot(a0, tmp);
        x[1] += dot(a1, tmp);
    }
    c[1][0] = c[0][1];
    let det = c[0][0] * c[1][1] - c[1][0] * c[0][1];
    let seg = p0.distance_to(p3);
    let (mut al, mut ar) = if det.abs() > 1e-12 {
        (
            (x[0] * c[1][1] - x[1] * c[0][1]) / det,
            (c[0][0] * x[1] - c[1][0] * x[0]) / det,
        )
    } else {
        (0.0, 0.0)
    };
    let eps = 1e-6 * seg;
    let wild = |a: f32| !a.is_finite() || a < eps || a > seg * 3.0;
    if wild(al) || wild(ar) {
        al = seg / 3.0;
        ar = seg / 3.0;
    }
    [p0, add(p0, mul(left_t, al)), add(p3, mul(right_t, ar)), p3]
}

pub fn point_at(b: &Cubic, t: f32) -> Point {
    let w = bernstein(t);
    Point::new(
        b[0].x * w[0] + b[1].x * w[1] + b[2].x * w[2] + b[3].x * w[3],
        b[0].y * w[0] + b[1].y * w[1] + b[2].y * w[2] + b[3].y * w[3],
    )
}

fn max_error(pts: &[Point], b: &Cubic, u: &[f32]) -> (f32, usize) {
    let mut worst = 0.0f32;
    let mut at = pts.len() / 2;
    for (i, (p, &t)) in pts.iter().zip(u).enumerate() {
        let d = point_at(b, t).distance_to(*p);
        if d > worst {
            worst = d;
            at = i;
        }
    }
    (worst, at)
}

fn reparameterize(pts: &[Point], b: &Cubic, u: &mut [f32]) {
    for (p, t) in pts.iter().zip(u.iter_mut()) {
        *t = newton(b, *p, *t);
    }
}

fn newton(b: &Cubic, p: Point, t: f32) -> f32 {
    let q = point_at(b, t);
    let d1 = [
        mul(sub(b[1], b[0]), 3.0),
        mul(sub(b[2], b[1]), 3.0),
        mul(sub(b[3], b[2]), 3.0),
    ];
    let d2 = [mul(sub(d1[1], d1[0]), 2.0), mul(sub(d1[2], d1[1]), 2.0)];
    let mt = 1.0 - t;
    let q1 = add(
        add(mul(d1[0], mt * mt), mul(d1[1], 2.0 * t * mt)),
        mul(d1[2], t * t),
    );
    let q2 = add(mul(d2[0], mt), mul(d2[1], t));
    let diff = sub(q, p);
    let num = dot(diff, q1);
    let den = dot(q1, q1) + dot(diff, q2);
    if den.abs() < 1e-12 {
        return t;
    }
    let next = t - num / den;
    if next.is_finite() {
        next.clamp(0.0, 1.0)
    } else {
        t
    }
}

fn center_tangent(pts: &[Point], i: usize) -> Point {
    let before = pts.get(i.saturating_sub(1)).copied().unwrap_or_default();
    let after = pts.get(i + 1).copied().unwrap_or_default();
    let t = unit(sub(before, after));
    if len(t) > 0.0 {
        t
    } else {
        unit(sub(before, pts.get(i).copied().unwrap_or_default()))
    }
}

/// The cubic is a straight line, to `tol`: its handles lie on the chord,
/// between its ends.
pub fn is_line(b: &Cubic, tol: f32) -> bool {
    let chord = sub(b[3], b[0]);
    let l = len(chord);
    if l < 1e-6 {
        return b[1].distance_to(b[0]) < tol && b[2].distance_to(b[3]) < tol;
    }
    let dir = mul(chord, 1.0 / l);
    [b[1], b[2]].iter().all(|&h| {
        let v = sub(h, b[0]);
        let along = dot(v, dir);
        let off = (v.x * dir.y - v.y * dir.x).abs();
        off <= tol && along >= -tol && along <= l + tol
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quarter_circle_fits_in_one_or_two_cubics_within_tolerance() {
        let pts: Vec<Point> = (0..=90)
            .map(|d| {
                let a = (d as f32).to_radians();
                Point::new(100.0 * a.cos(), 100.0 * a.sin())
            })
            .collect();
        let mut out = Vec::new();
        fit_run(
            &pts,
            Point::new(0.0, 1.0),
            Point::new(1.0, 0.0),
            0.5,
            &mut out,
        );
        assert!((1..=2).contains(&out.len()), "{} cubics", out.len());
        for p in &pts {
            let near = out
                .iter()
                .flat_map(|b| (0..=200).map(move |k| point_at(b, k as f32 / 200.0)))
                .map(|q| q.distance_to(*p))
                .fold(f32::MAX, f32::min);
            assert!(near < 0.8, "{near}");
        }
    }

    #[test]
    fn points_on_a_line_make_a_line() {
        let pts: Vec<Point> = (0..20)
            .map(|i| Point::new(i as f32, 2.0 * i as f32))
            .collect();
        let t = unit(Point::new(1.0, 2.0));
        let mut out = Vec::new();
        fit_run(&pts, t, mul(t, -1.0), 0.3, &mut out);
        assert_eq!(out.len(), 1);
        assert!(is_line(&out[0], 0.1));
    }
}
