//! Tracing in colour: a logo or a drawing of flat colours is cut into its
//! few colours, each traced as its own shape.
//!
//! 1. The palette ([`palette`]): k-means on a sample of the pixels, then
//!    near colours merged, rare ones dropped, and the in-between colours an
//!    anti-aliased or JPEG edge makes (lying on the line between two real
//!    colours) folded into them. The background is the colour most of the
//!    picture's edge has.
//! 2. Each colour's field ([`membership`]): how much nearer a pixel is to
//!    that colour than to any other, so the edge between two colours falls
//!    half way, at sub-pixel precision, for the tracer of `super`.
//! 3. Stacked: the colours are laid largest first, and each colour's shape
//!    also covers the colours laid above it, so no paper shows through
//!    between two colours that touch.
//!
//! [`agreement`] compares a picture with a drawing by colour, for the agent
//! to see a colour missing or wrong where the ink alone would not tell.

/// An RGB colour.
pub type Rgb = [u8; 3];

/// A colour of the picture and its share of the pixels (0 to 1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Swatch {
    pub rgb: Rgb,
    pub share: f32,
}

/// The colours found: the background, then the others largest first.
#[derive(Clone, Debug, PartialEq)]
pub struct Palette {
    pub background: Swatch,
    pub colours: Vec<Swatch>,
}

impl Palette {
    /// Every colour a pixel is matched to: the background first.
    pub fn all(&self) -> Vec<Rgb> {
        std::iter::once(self.background.rgb)
            .chain(self.colours.iter().map(|s| s.rgb))
            .collect()
    }

    /// A picture of dark ink on a light ground (one colour, or greys): the
    /// tracing by ink is the one for it.
    pub fn is_ink(&self) -> bool {
        let grey = |c: Rgb| {
            let hi = c.iter().copied().max().unwrap_or(0);
            let lo = c.iter().copied().min().unwrap_or(0);
            hi - lo < 40
        };
        let real: Vec<&Swatch> = self.colours.iter().filter(|s| s.share >= 0.01).collect();
        real.len() <= 1 || (grey(self.background.rgb) && real.iter().all(|s| grey(s.rgb)))
    }
}

fn dist2(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)
}

fn f(c: Rgb) -> [f32; 3] {
    [f32::from(c[0]), f32::from(c[1]), f32::from(c[2])]
}

fn rgb(c: [f32; 3]) -> Rgb {
    [
        c[0].round().clamp(0.0, 255.0) as u8,
        c[1].round().clamp(0.0, 255.0) as u8,
        c[2].round().clamp(0.0, 255.0) as u8,
    ]
}

/// How far `p` is from the segment `a`–`b`, and where along it (0 to 1).
fn off_segment(p: [f32; 3], a: [f32; 3], b: [f32; 3]) -> (f32, f32) {
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ap = [p[0] - a[0], p[1] - a[1], p[2] - a[2]];
    let len2 = ab[0] * ab[0] + ab[1] * ab[1] + ab[2] * ab[2];
    if len2 < 1e-6 {
        return (dist2(p, a).sqrt(), 0.0);
    }
    let t = ((ap[0] * ab[0] + ap[1] * ab[1] + ap[2] * ab[2]) / len2).clamp(0.0, 1.0);
    let q = [a[0] + ab[0] * t, a[1] + ab[1] * t, a[2] + ab[2] * t];
    (dist2(p, q).sqrt(), t)
}

/// Colours nearer than this (RGB distance) are one.
const SAME: f32 = 30.0;

/// The palette of the picture's `scan` area (RGBA `w` wide; transparency
/// counts as white), at most `max` colours besides the background.
pub fn palette(rgba: &[u8], w: u32, scan: (u32, u32, u32, u32), max: usize) -> Option<Palette> {
    let (x0, y0, x1, y1) = scan;
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let max = max.clamp(1, 16);
    let px = |x: u32, y: u32| -> [f32; 3] {
        let i = (y as usize * w as usize + x as usize) * 4;
        let p = rgba.get(i..i + 4).unwrap_or(&[255, 255, 255, 0]);
        let a = f32::from(p[3]) / 255.0;
        [
            f32::from(p[0]) * a + 255.0 * (1.0 - a),
            f32::from(p[1]) * a + 255.0 * (1.0 - a),
            f32::from(p[2]) * a + 255.0 * (1.0 - a),
        ]
    };
    // A sample of about 80 000 pixels, on a grid.
    let area = u64::from(x1 - x0) * u64::from(y1 - y0);
    let step = ((area as f64 / 80_000.0).sqrt().floor() as u32).max(1);
    let mut sample = Vec::new();
    for y in (y0..y1).step_by(step as usize) {
        for x in (x0..x1).step_by(step as usize) {
            sample.push(px(x, y));
        }
    }
    if sample.is_empty() {
        return None;
    }
    // k-means++, k a little above what is wanted: merging comes after.
    let k = (max + 6).min(sample.len());
    let mut centres: Vec<[f32; 3]> = vec![sample[sample.len() / 2]];
    // Each sample point's distance to its nearest centre so far.
    let mut gap: Vec<f32> = sample.iter().map(|p| dist2(*p, centres[0])).collect();
    while centres.len() < k {
        // The sample point farthest from every centre (deterministic).
        let Some((far, d)) = gap
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(i, d)| (sample[i], *d))
        else {
            break;
        };
        if d <= 1.0 {
            break;
        }
        centres.push(far);
        for (g, p) in gap.iter_mut().zip(&sample) {
            *g = g.min(dist2(*p, far));
        }
    }
    let nearest = |p: [f32; 3], cs: &[[f32; 3]]| -> usize {
        let mut best = (0usize, f32::MAX);
        for (i, c) in cs.iter().enumerate() {
            let d = dist2(p, *c);
            if d < best.1 {
                best = (i, d);
            }
        }
        best.0
    };
    let mut counts = vec![0usize; centres.len()];
    for _ in 0..12 {
        let mut sums = vec![[0.0f64; 3]; centres.len()];
        counts = vec![0usize; centres.len()];
        for p in &sample {
            let i = nearest(*p, &centres);
            counts[i] += 1;
            for c in 0..3 {
                sums[i][c] += f64::from(p[c]);
            }
        }
        for (i, c) in centres.iter_mut().enumerate() {
            if counts[i] > 0 {
                let n = counts[i] as f64;
                *c = [
                    (sums[i][0] / n) as f32,
                    (sums[i][1] / n) as f32,
                    (sums[i][2] / n) as f32,
                ];
            }
        }
    }
    let total = sample.len() as f32;
    let mut sw: Vec<([f32; 3], f32)> = centres
        .iter()
        .zip(&counts)
        .filter(|(_, n)| **n > 0)
        .map(|(c, n)| (*c, *n as f32 / total))
        .collect();
    // Merge colours that are one.
    loop {
        let mut pair = None;
        let mut best = SAME * SAME;
        for i in 0..sw.len() {
            for j in i + 1..sw.len() {
                let d = dist2(sw[i].0, sw[j].0);
                if d < best {
                    best = d;
                    pair = Some((i, j));
                }
            }
        }
        let Some((i, j)) = pair else { break };
        let (a, b) = (sw[i], sw[j]);
        // The larger one's colour wins: a merge is mostly its pixels.
        sw[i] = (if a.1 >= b.1 { a.0 } else { b.0 }, a.1 + b.1);
        sw.remove(j);
    }
    // Fold edge colours (rare, between two others) and specks into a
    // neighbour.
    loop {
        sw.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut fold = None;
        for i in (0..sw.len()).rev() {
            let (c, share) = sw[i];
            if share < 0.002 {
                fold = Some(i);
                break;
            }
            if share >= 0.04 {
                continue;
            }
            let between = (0..sw.len()).any(|a| {
                (0..sw.len()).any(|b| {
                    a != b && a != i && b != i && sw[a].1 > share && sw[b].1 > share && {
                        let (off, t) = off_segment(c, sw[a].0, sw[b].0);
                        off < 18.0 && t > 0.15 && t < 0.85
                    }
                })
            });
            if between {
                fold = Some(i);
                break;
            }
        }
        let Some(i) = fold else { break };
        let (c, share) = sw.remove(i);
        if let Some(j) =
            (0..sw.len()).min_by(|&a, &b| dist2(c, sw[a].0).total_cmp(&dist2(c, sw[b].0)))
        {
            sw[j].1 += share;
        }
    }
    // The background: the colour most of the area's edge has.
    let mut edge = vec![0usize; sw.len()];
    let centres: Vec<[f32; 3]> = sw.iter().map(|s| s.0).collect();
    let mut count_edge = |x: u32, y: u32| {
        if !centres.is_empty() {
            edge[nearest(px(x, y), &centres)] += 1;
        }
    };
    for x in (x0..x1).step_by(step as usize) {
        count_edge(x, y0);
        count_edge(x, y1 - 1);
    }
    for y in (y0..y1).step_by(step as usize) {
        count_edge(x0, y);
        count_edge(x1 - 1, y);
    }
    let bg = (0..sw.len()).max_by_key(|&i| edge[i])?;
    let background = Swatch {
        rgb: rgb(sw[bg].0),
        share: sw[bg].1,
    };
    let mut colours: Vec<Swatch> = sw
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != bg)
        .map(|(_, s)| Swatch {
            rgb: rgb(s.0),
            share: s.1,
        })
        .collect();
    colours.sort_by(|a, b| b.share.total_cmp(&a.share));
    colours.truncate(max);
    Some(Palette {
        background,
        colours,
    })
}

/// The field of the colours `set` (indices into `all`) over the picture's
/// `scan` area: 255 where a pixel is one of them, 0 where it is another
/// colour, half way where it is as near to both.
pub fn membership(
    rgba: &[u8],
    w: u32,
    h: u32,
    scan: (u32, u32, u32, u32),
    all: &[Rgb],
    set: &[usize],
) -> Vec<u8> {
    let mut out = vec![0u8; w as usize * h as usize];
    let (x0, y0, x1, y1) = scan;
    let colours: Vec<[f32; 3]> = all.iter().map(|c| f(*c)).collect();
    for y in y0..y1 {
        for x in x0..x1 {
            let i = y as usize * w as usize + x as usize;
            let Some(p) = rgba.get(i * 4..i * 4 + 4) else {
                continue;
            };
            let a = f32::from(p[3]) / 255.0;
            let q = [
                f32::from(p[0]) * a + 255.0 * (1.0 - a),
                f32::from(p[1]) * a + 255.0 * (1.0 - a),
                f32::from(p[2]) * a + 255.0 * (1.0 - a),
            ];
            let (mut inside, mut outside) = (f32::MAX, f32::MAX);
            for (k, c) in colours.iter().enumerate() {
                let d = dist2(q, *c).sqrt();
                if set.contains(&k) {
                    inside = inside.min(d);
                } else {
                    outside = outside.min(d);
                }
            }
            let m = if inside + outside > 0.0 {
                outside / (inside + outside)
            } else {
                0.5
            };
            if let Some(slot) = out.get_mut(i) {
                *slot = (m * 255.0).round() as u8;
            }
        }
    }
    out
}

/// How a drawing agrees with the picture by colour.
#[derive(Clone, Debug, PartialEq)]
pub struct ColourAgreement {
    /// The share of the picture's coloured pixels (and the drawing's) that
    /// have the right colour within a pixel, 0 to 1.
    pub score: f32,
    /// Pixels whose colour is wrong (or missing, or added).
    pub wrong: u64,
    /// The worst cells: `(x, y, size, wrong)`.
    pub worst: Vec<(u32, u32, u32, u64)>,
    /// Which pixels are wrong (`w` wide, the whole page), when asked for.
    pub mask: Option<Vec<bool>>,
}

/// Colours further apart than this (RGB distance) differ.
const DIFFERENT: f32 = 70.0;

/// Compare the picture (`source`, RGBA) with the drawing laid on the
/// background (`drawn`, RGB), both `w` wide, inside `area`; pixels that are
/// background in both do not count.
pub fn agreement(
    source: &[u8],
    drawn: &[u8],
    w: u32,
    area: (u32, u32, u32, u32),
    background: Rgb,
    want_mask: bool,
) -> ColourAgreement {
    let (x0, y0, x1, y1) = area;
    let rows_total = (source.len() / 4) / (w.max(1) as usize);
    let mut mask = want_mask.then(|| vec![false; w as usize * rows_total]);
    let bg = f(background);
    let src = |x: u32, y: u32| -> [f32; 3] {
        let i = (y as usize * w as usize + x as usize) * 4;
        let p = source.get(i..i + 4).unwrap_or(&[0, 0, 0, 0]);
        let a = f32::from(p[3]) / 255.0;
        [
            f32::from(p[0]) * a + bg[0] * (1.0 - a),
            f32::from(p[1]) * a + bg[1] * (1.0 - a),
            f32::from(p[2]) * a + bg[2] * (1.0 - a),
        ]
    };
    let drw = |x: u32, y: u32| -> [f32; 3] {
        let i = (y as usize * w as usize + x as usize) * 3;
        match drawn.get(i..i + 3) {
            Some(p) => [f32::from(p[0]), f32::from(p[1]), f32::from(p[2])],
            None => bg,
        }
    };
    let lim = DIFFERENT * DIFFERENT;
    // `c` has a match in `other` within a pixel of (x, y): a colour there,
    // or a blend of two colours there (an edge between them).
    let matched = |c: [f32; 3], other: &dyn Fn(u32, u32) -> [f32; 3], x: u32, y: u32| -> bool {
        let mut near: Vec<[f32; 3]> = Vec::with_capacity(9);
        for yy in y.saturating_sub(1).max(y0)..=(y + 1).min(y1 - 1) {
            for xx in x.saturating_sub(1).max(x0)..=(x + 1).min(x1 - 1) {
                let o = other(xx, yy);
                if dist2(c, o) <= lim {
                    return true;
                }
                near.push(o);
            }
        }
        near.iter().enumerate().any(|(i, a)| {
            near[i + 1..]
                .iter()
                .any(|b| dist2(*a, *b) > lim && off_segment(c, *a, *b).0 <= DIFFERENT * 0.5)
        })
    };
    let cell = (((x1 - x0).max(y1 - y0)) / 24).clamp(12, 96);
    let cols = (x1 - x0).div_ceil(cell) as usize;
    let rows = (y1 - y0).div_ceil(cell) as usize;
    let mut cells = vec![0u64; cols * rows];
    let (mut counted, mut wrong) = (0u64, 0u64);
    for y in y0..y1 {
        for x in x0..x1 {
            let (s, d) = (src(x, y), drw(x, y));
            let s_bg = dist2(s, bg) <= lim;
            let d_bg = dist2(d, bg) <= lim;
            if s_bg && d_bg {
                continue;
            }
            counted += 1;
            if dist2(s, d) <= lim {
                continue;
            }
            if matched(s, &drw, x, y) && matched(d, &src, x, y) {
                continue;
            }
            wrong += 1;
            if let Some(m) = mask
                .as_mut()
                .and_then(|m| m.get_mut(y as usize * w as usize + x as usize))
            {
                *m = true;
            }
            let c = ((y - y0) / cell) as usize * cols + ((x - x0) / cell) as usize;
            if let Some(slot) = cells.get_mut(c) {
                *slot += 1;
            }
        }
    }
    let mut worst: Vec<(u32, u32, u32, u64)> = cells
        .iter()
        .enumerate()
        .filter(|(_, n)| **n > 0)
        .map(|(k, n)| {
            (
                x0 + (k % cols) as u32 * cell,
                y0 + (k / cols) as u32 * cell,
                cell,
                *n,
            )
        })
        .collect();
    worst.sort_by_key(|c| std::cmp::Reverse(c.3));
    worst.truncate(5);
    ColourAgreement {
        score: if counted > 0 {
            1.0 - (wrong as f64 / counted as f64) as f32
        } else {
            1.0
        },
        wrong,
        worst,
        mask,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// White page; a red disc, a blue square, a black bar; edges blended.
    fn picture(w: u32, h: u32) -> Vec<u8> {
        let mut v = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                let mut c = [255.0f32, 255.0, 255.0];
                let mut lay = |cov: f32, col: [f32; 3]| {
                    let cov = cov.clamp(0.0, 1.0);
                    for k in 0..3 {
                        c[k] = c[k] * (1.0 - cov) + col[k] * cov;
                    }
                };
                let d = ((fx - 30.0).powi(2) + (fy - 30.0).powi(2)).sqrt();
                lay(20.5 - d, [220.0, 30.0, 30.0]);
                let sq = (10.5 - (fx - 70.0).abs()).min(10.5 - (fy - 30.0).abs());
                lay(sq, [30.0, 60.0, 200.0]);
                let bar = (3.5 - (fy - 60.0).abs()).min(40.5 - (fx - 50.0).abs());
                lay(bar, [10.0, 10.0, 10.0]);
                v.extend_from_slice(&[c[0] as u8, c[1] as u8, c[2] as u8, 255]);
            }
        }
        v
    }

    #[test]
    fn the_palette_is_the_flat_colours_and_the_paper_without_edge_blends() {
        let (w, h) = (100, 80);
        let v = picture(w, h);
        let p = palette(&v, w, (0, 0, w, h), 8).expect("palette");
        assert!(dist2(f(p.background.rgb), [255.0; 3]) < 100.0, "{p:?}");
        assert_eq!(p.colours.len(), 3, "{p:?}");
        assert!(!p.is_ink());
        for want in [[220.0, 30.0, 30.0], [30.0, 60.0, 200.0], [10.0, 10.0, 10.0]] {
            assert!(
                p.colours.iter().any(|s| dist2(f(s.rgb), want) < 400.0),
                "{want:?} in {p:?}"
            );
        }
    }

    #[test]
    fn a_colours_field_is_full_inside_it_and_half_way_at_its_edge() {
        let (w, h) = (100, 80);
        let v = picture(w, h);
        let all = vec![[255, 255, 255], [220, 30, 30], [30, 60, 200], [10, 10, 10]];
        let red = membership(&v, w, h, (0, 0, w, h), &all, &[1]);
        assert!(red[30 * 100 + 30] > 240);
        assert!(red[30 * 100 + 70] < 20);
        assert!(red[5 * 100 + 5] < 20);
    }

    #[test]
    fn a_drawing_in_the_wrong_colour_scores_low() {
        let (w, h) = (100, 80);
        let v = picture(w, h);
        let same: Vec<u8> = v.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        assert!(agreement(&v, &same, w, (0, 0, w, h), [255, 255, 255], false).score > 0.999);
        // All of it black.
        let black: Vec<u8> = v
            .chunks_exact(4)
            .flat_map(|p| {
                if p[0] > 240 && p[1] > 240 {
                    [255, 255, 255]
                } else {
                    [0, 0, 0]
                }
            })
            .collect();
        let a = agreement(&v, &black, w, (0, 0, w, h), [255, 255, 255], false);
        assert!(a.score < 0.5, "{a:?}");
    }
}
