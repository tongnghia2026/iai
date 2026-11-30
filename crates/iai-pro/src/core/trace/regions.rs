//! A picture cut into the regions a designer redraws one by one (plan
//! 08/11, §2.1, after the review's «five kinds first»): its background,
//! its lines of words, its frames, rules and ruled grids, its flat shapes
//! and its illustrations. Each is drawn its own way: words set by measure,
//! frames built as measured, shapes fitted, illustrations generated and
//! placed. Read by rule, no model: the agent, which sees the picture, puts
//! a wrong kind right.

use std::collections::HashMap;

use super::frames::{self, Found as Frames};
use super::letters::Line;
use super::objects::Objects;

/// What a region is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    /// The page's own colour, when it is not white.
    Background,
    /// A flat shape (a band, a label, a badge): fitted and built.
    Graphic,
    /// A box drawn with a line.
    Frame,
    /// Ruled lines in rows and columns (an exercise book's ô ly).
    Grid,
    /// A straight line.
    Rule,
    /// A detailed drawing (a person, an animal, a flower): generated and
    /// placed.
    Illustration,
    /// A photograph of the customer's own: kept as it is. Only the agent
    /// tells one (the app reads it as an illustration).
    Photo,
    /// A line of words.
    Text,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Background => "background",
            Kind::Graphic => "graphic",
            Kind::Frame => "frame",
            Kind::Grid => "grid",
            Kind::Rule => "rule",
            Kind::Illustration => "illustration",
            Kind::Photo => "photo",
            Kind::Text => "text",
        }
    }

    pub fn from_name(s: &str) -> Option<Kind> {
        Some(match s {
            "background" => Kind::Background,
            "graphic" => Kind::Graphic,
            "frame" => Kind::Frame,
            "grid" => Kind::Grid,
            "rule" => Kind::Rule,
            "illustration" => Kind::Illustration,
            "photo" => Kind::Photo,
            "text" => Kind::Text,
            _ => return None,
        })
    }
}

/// Where a region came from, to build it.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// The page itself.
    Page([u8; 3]),
    /// A line of words, its pieces' colours left to right (one, or a line
    /// in several colours: «Bài 1: Điền tr / ch vào…»).
    Line(Vec<[u8; 3]>),
    Frame(frames::Frame),
    Grid(frames::Grid),
    Rule(frames::Rule),
    /// Objects of the picture (`vector.objects`' numbers), their colours.
    Objects {
        ids: Vec<u32>,
        colours: usize,
    },
}

/// One region: `(x0, y0, x1, y1)` on the page, end exclusive.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub kind: Kind,
    pub bounds: (u32, u32, u32, u32),
    pub source: Source,
}

fn union(a: (u32, u32, u32, u32), b: (u32, u32, u32, u32)) -> (u32, u32, u32, u32) {
    (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3))
}

fn fbox(x0: f32, y0: f32, x1: f32, y1: f32, pad: f32) -> (u32, u32, u32, u32) {
    (
        (x0 - pad).max(0.0).floor() as u32,
        (y0 - pad).max(0.0).floor() as u32,
        (x1 + pad).ceil().max(0.0) as u32,
        (y1 + pad).ceil().max(0.0) as u32,
    )
}

fn inside(a: (u32, u32, u32, u32), b: (u32, u32, u32, u32)) -> bool {
    a.0 >= b.0 && a.1 >= b.1 && a.2 <= b.2 && a.3 <= b.3
}

/// Whether the object box `b` is a piece of a line `t` thick running from
/// `(x0, y0)` to `(x1, y1)` (across or down).
fn on_line(b: (u32, u32, u32, u32), x0: f32, y0: f32, x1: f32, y1: f32, t: f32) -> bool {
    let pad = t / 2.0 + 4.0;
    inside(b, fbox(x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1), pad))
}

/// The regions of the page `rgba` (`w` wide) in `scan`, from its objects
/// `objs` and lines of words `lines` (the letters' lines the redraw sets as
/// text). In the order a designer draws them: background, shapes, frames
/// and rules, illustrations, words.
/// Large, box-like white areas of the coloured page `rgba` within `scan`:
/// their bounds.
fn white_panels(rgba: &[u8], w: u32, scan: (u32, u32, u32, u32)) -> Vec<(u32, u32, u32, u32)> {
    let (sw, sh) = (scan.2 - scan.0, scan.3 - scan.1);
    let (sw_u, sh_u) = (sw as usize, sh as usize);
    let at = |x: usize, y: usize| {
        let i = ((y + scan.1 as usize) * w as usize + x + scan.0 as usize) * 4;
        rgba.get(i..i + 3)
            .is_some_and(|p| p.iter().all(|c| *c >= 232))
    };
    let mut seen = vec![false; sw_u * sh_u];
    let mut out = Vec::new();
    let least = (u64::from(sw) * u64::from(sh) / 50).max(64);
    for y0 in 0..sh_u {
        for x0 in 0..sw_u {
            if seen[y0 * sw_u + x0] || !at(x0, y0) {
                continue;
            }
            let (mut n, mut b) = (0u64, (x0, y0, x0, y0));
            let mut stack = vec![(x0, y0)];
            seen[y0 * sw_u + x0] = true;
            while let Some((x, y)) = stack.pop() {
                n += 1;
                b = (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y));
                let near = [
                    (x.wrapping_sub(1), y),
                    (x + 1, y),
                    (x, y.wrapping_sub(1)),
                    (x, y + 1),
                ];
                for (nx, ny) in near {
                    if nx < sw_u && ny < sh_u && !seen[ny * sw_u + nx] && at(nx, ny) {
                        seen[ny * sw_u + nx] = true;
                        stack.push((nx, ny));
                    }
                }
            }
            let (bw, bh) = ((b.2 - b.0 + 1) as u64, (b.3 - b.1 + 1) as u64);
            // Box-like (the words in it are holes) and not the whole page.
            if n >= least && n * 10 >= bw * bh * 7 && (bw < u64::from(sw) || bh < u64::from(sh)) {
                out.push((
                    scan.0 + b.0 as u32,
                    scan.1 + b.1 as u32,
                    scan.0 + b.2 as u32 + 1,
                    scan.1 + b.3 as u32 + 1,
                ));
            }
        }
    }
    out
}

pub fn find(
    rgba: &[u8],
    w: u32,
    scan: (u32, u32, u32, u32),
    objs: &Objects,
    lines: &[Line],
) -> Vec<Part> {
    let mut parts = Vec::new();
    let paper = frames::paper(rgba, w, scan);
    let white = [255u8; 3];
    let dist = |a: [u8; 3], b: [u8; 3]| {
        (0..3)
            .map(|k| (f32::from(a[k]) - f32::from(b[k])).powi(2))
            .sum::<f32>()
            .sqrt()
    };
    if dist(paper, white) > 30.0 {
        parts.push(Part {
            kind: Kind::Background,
            bounds: scan,
            source: Source::Page(paper),
        });
        // White panels on it (a price list's table): white is no object
        // (it is the objects' background), so they were no region and the
        // drawing left them yellow (10/11 audit, once colours were scored).
        for b in white_panels(rgba, w, scan) {
            parts.push(Part {
                kind: Kind::Graphic,
                bounds: b,
                source: Source::Page(white),
            });
        }
    }
    let found: Frames = frames::find(rgba, w, scan);
    // The objects that are letters, or pieces of a frame, a grid or a rule.
    let mut taken: std::collections::HashSet<u32> =
        lines.iter().flat_map(|l| l.ids.clone()).collect();
    for o in &objs.objects {
        let b = o.bounds;
        let thin = o.width <= 6.0;
        let framed = found.frames.iter().any(|f| {
            let t = f.width.max(1.0);
            let r = f.corner + t + 4.0;
            let sides = [
                (f.x0, f.y0, f.x1, f.y0),
                (f.x0, f.y1, f.x1, f.y1),
                (f.x0, f.y0, f.x0, f.y1),
                (f.x1, f.y0, f.x1, f.y1),
            ];
            let corners = [
                fbox(f.x0, f.y0, f.x0 + r, f.y0 + r, t),
                fbox(f.x1 - r, f.y0, f.x1, f.y0 + r, t),
                fbox(f.x0, f.y1 - r, f.x0 + r, f.y1, t),
                fbox(f.x1 - r, f.y1 - r, f.x1, f.y1, t),
            ];
            // A solid frame is one object, a ring round its box.
            let whole = inside(b, fbox(f.x0, f.y0, f.x1, f.y1, t + 4.0))
                && thin
                && (b.2 - b.0) as f32 >= 0.8 * (f.x1 - f.x0);
            whole
                || sides.iter().any(|s| on_line(b, s.0, s.1, s.2, s.3, t))
                || corners.iter().any(|c| inside(b, *c))
        });
        let gridded = found.grids.iter().any(|g| {
            thin && inside(
                b,
                fbox(g.x0, g.y0, g.x1, g.y1, g.width.max(g.bold_width) + 4.0),
            )
        });
        let ruled = found.rules.iter().any(|r| {
            let (x0, y0, x1, y1) = if r.vertical {
                (r.at, r.from, r.at, r.to)
            } else {
                (r.from, r.at, r.to, r.at)
            };
            on_line(b, x0, y0, x1, y1, r.width.max(1.0))
        });
        if framed || gridded || ruled {
            taken.insert(o.id);
        }
    }
    for f in &found.frames {
        let t = f.width / 2.0;
        parts.push(Part {
            kind: Kind::Frame,
            bounds: fbox(f.x0, f.y0, f.x1, f.y1, t),
            source: Source::Frame(f.clone()),
        });
    }
    for g in &found.grids {
        parts.push(Part {
            kind: Kind::Grid,
            bounds: fbox(g.x0, g.y0, g.x1, g.y1, g.width / 2.0),
            source: Source::Grid(g.clone()),
        });
    }
    for r in &found.rules {
        // Rules among letters are a word's dots ("......"): the line's own.
        let (x0, y0, x1, y1) = if r.vertical {
            (r.at, r.from, r.at, r.to)
        } else {
            (r.from, r.at, r.to, r.at)
        };
        let b = fbox(x0, y0, x1, y1, r.width / 2.0 + 1.0);
        // The edge of a photographed page, along the picture's border.
        let near_edge = |v: u32, e: u32| v.abs_diff(e) <= 8;
        if (!r.vertical && (near_edge(b.1, scan.1) || near_edge(b.3, scan.3)))
            || (r.vertical && (near_edge(b.0, scan.0) || near_edge(b.2, scan.2)))
        {
            continue;
        }
        if lines.iter().any(|l| {
            let lb = (
                l.bounds.0,
                l.bounds.1.saturating_sub(4),
                l.bounds.2,
                l.bounds.3 + 4,
            );
            b.0 < lb.2 && b.2 > lb.0 && b.1 < lb.3 && b.3 > lb.1 && (b.2 - b.0) < 2 * (lb.2 - lb.0)
        }) && (x1 - x0).abs() < 400.0
        {
            continue;
        }
        parts.push(Part {
            kind: Kind::Rule,
            bounds: b,
            source: Source::Rule(r.clone()),
        });
    }
    // The dark edge round a photographed page (09/11, the worksheet: one
    // object round the whole picture) is no part of the design: left out
    // before the rest is clustered, or it ties everything into one.
    let (sw, sh) = ((scan.2 - scan.0) as f32, (scan.3 - scan.1) as f32);
    let edge = |o: &super::objects::Object| {
        let (bw, bh) = (
            (o.bounds.2 - o.bounds.0) as f32,
            (o.bounds.3 - o.bounds.1) as f32,
        );
        bw >= 0.85 * sw && bh >= 0.85 * sh && (o.area as f32) < 0.35 * bw * bh
    };
    // A coloured page (the yellow of a price list, 10/11): its large pieces
    // of that colour are the background, drawn by it; left in, they touch
    // everything and tie the whole page into one «illustration».
    let coloured_page = dist(paper, white) > 30.0;
    let page_piece = |o: &super::objects::Object| {
        coloured_page && dist(o.rgb, paper) < 40.0 && o.area as f32 >= 0.01 * sw * sh
    };
    // The other objects in clusters: those touching, or within 4 px.
    let rest: Vec<&super::objects::Object> = objs
        .objects
        .iter()
        .filter(|o| !taken.contains(&o.id) && inside(o.bounds, scan) && !edge(o) && !page_piece(o))
        .collect();
    let index: HashMap<u32, usize> = rest.iter().enumerate().map(|(i, o)| (o.id, i)).collect();
    let mut root: Vec<usize> = (0..rest.len()).collect();
    fn top(root: &mut [usize], i: usize) -> usize {
        let mut i = i;
        while root[i] != i {
            root[i] = root[root[i]];
            i = root[i];
        }
        i
    }
    let join = |root: &mut Vec<usize>, a: usize, b: usize| {
        let (ra, rb) = (top(root, a), top(root, b));
        if ra != rb {
            root[ra] = rb;
        }
    };
    // What may not tie things together: a long thin line (an arrow, a
    // stick) running from one thing to the next, and a large solid shape
    // (a label) to something only touching it from outside (the flower
    // drawn over the label's corner).
    let liney = |o: &super::objects::Object| {
        let (bw, bh) = (o.bounds.2 - o.bounds.0, o.bounds.3 - o.bounds.1);
        o.width <= 3.0 && bw.max(bh) >= 60
    };
    let solid = |o: &super::objects::Object| {
        let a = (o.bounds.2 - o.bounds.0) * (o.bounds.3 - o.bounds.1);
        o.area >= 1200 && o.area as f32 >= 0.6 * a as f32
    };
    // A band across the page (a header's bar, 10/11: the price list's pink
    // band tied its words, its phones and its lettering into one).
    let band = |o: &super::objects::Object| {
        let (bw, bh) = (
            (o.bounds.2 - o.bounds.0) as f32,
            (o.bounds.3 - o.bounds.1) as f32,
        );
        // A band, or a frame's thin outline round a wide box (the offer's
        // pink frame round its words).
        bw >= 0.5 * sw && bh <= 0.3 * sh && (o.area as f32 >= 0.01 * sw * sh || o.width <= 6.0)
    };
    let may_join = |a: &super::objects::Object, b: &super::objects::Object| {
        if liney(a) || liney(b) || band(a) || band(b) {
            return false;
        }
        !(solid(a) && !inside(b.bounds, a.bounds) || solid(b) && !inside(a.bounds, b.bounds))
    };
    for (i, o) in rest.iter().enumerate() {
        for t in &o.touches {
            if let Some(&j) = index.get(t)
                && may_join(o, rest[j])
            {
                join(&mut root, i, j);
            }
        }
    }
    // Near ones: sorted along x, each against those starting before it ends.
    let mut by_x: Vec<usize> = (0..rest.len()).collect();
    by_x.sort_by_key(|&i| rest[i].bounds.0);
    for (k, &i) in by_x.iter().enumerate() {
        let a = rest[i].bounds;
        for &j in &by_x[k + 1..] {
            let b = rest[j].bounds;
            if b.0 > a.2 + 4 {
                break;
            }
            let gap_y = b.1.saturating_sub(a.3).max(a.1.saturating_sub(b.3));
            if gap_y <= 4 && may_join(rest[i], rest[j]) {
                join(&mut root, i, j);
            }
        }
    }
    let mut clusters: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..rest.len() {
        let r = top(&mut root, i);
        clusters.entry(r).or_default().push(i);
    }
    let mut found_parts: Vec<Part> = Vec::new();
    for members in clusters.into_values() {
        let mut b = rest[members[0]].bounds;
        let mut area = 0u32;
        let mut by_colour: HashMap<[u8; 3], u32> = HashMap::new();
        for &i in &members {
            let o = rest[i];
            b = union(b, o.bounds);
            area += o.area;
            *by_colour.entry(o.rgb).or_default() += o.area;
        }
        let (bw, bh) = ((b.2 - b.0) as f32, (b.3 - b.1) as f32);
        let fill = area as f32 / (bw * bh).max(1.0);
        // Specks, and the dark edge round a photographed page.
        if area < 40 || (bw < 10.0 && bh < 10.0) {
            continue;
        }
        if bw >= 0.85 * sw && bh >= 0.85 * sh && fill < 0.35 {
            continue;
        }
        // A flat shape is of one or two colours and fills much of its box
        // (a label, a band, a ring); anything of more colours is drawn
        // with detail (a cat's head, a book), and so is a light shape with
        // small dark marks drawn on it (a star's or a flower's face: 09/11).
        let colours = by_colour
            .values()
            .filter(|a| **a as f32 >= 0.03 * area as f32)
            .count();
        let luma =
            |c: [u8; 3]| 0.3 * f32::from(c[0]) + 0.59 * f32::from(c[1]) + 0.11 * f32::from(c[2]);
        let main_colour = by_colour
            .iter()
            .max_by_key(|(_, a)| **a)
            .map_or([0, 0, 0], |(c, _)| *c);
        // The face's eyes and mouth are often taken into the shape's own
        // objects (they are small): counted on the pixels, the words on it
        // left out.
        let dark = {
            let (mut n, mut d) = (0u32, 0u32);
            for y in b.1..b.3 {
                for x in b.0..b.2 {
                    if lines.iter().any(|l| {
                        x >= l.bounds.0 && x < l.bounds.2 && y >= l.bounds.1 && y < l.bounds.3
                    }) {
                        continue;
                    }
                    let i = (y as usize * w as usize + x as usize) * 4;
                    let Some(p) = rgba.get(i..i + 3) else {
                        continue;
                    };
                    n += 1;
                    if luma([p[0], p[1], p[2]]) < 90.0 {
                        d += 1;
                    }
                }
            }
            d as f32 / n.max(1) as f32
        };
        // A label fills its box; a face drawn on a star or a bear does not.
        let face = luma(main_colour) >= 110.0 && fill < 0.8 && (0.004..0.2).contains(&dark);
        // Only thin lines: the rules found already draw them.
        let thin = members.iter().all(|&i| rest[i].width <= 3.5);
        if thin
            && found.rules.iter().any(|r| {
                let (x0, y0, x1, y1) = if r.vertical {
                    (r.at, r.from, r.at, r.to)
                } else {
                    (r.from, r.at, r.to, r.at)
                };
                inside(
                    fbox(x0, y0, x1, y1, 0.0),
                    fbox(b.0 as f32, b.1 as f32, b.2 as f32, b.3 as f32, 4.0),
                )
            })
        {
            continue;
        }
        let kind = if face || colours >= 3 || (colours == 2 && fill < 0.55) {
            Kind::Illustration
        } else {
            Kind::Graphic
        };
        let mut ids: Vec<u32> = members.iter().map(|&i| rest[i].id).collect();
        ids.sort_unstable();
        found_parts.push(Part {
            kind,
            bounds: b,
            source: Source::Objects { ids, colours },
        });
    }
    // A shape inside an illustration is part of it.
    let pictures: Vec<(u32, u32, u32, u32)> = found_parts
        .iter()
        .filter(|p| p.kind == Kind::Illustration)
        .map(|p| p.bounds)
        .collect();
    found_parts.retain(|p| {
        p.kind != Kind::Graphic
            || !pictures
                .iter()
                .any(|q| *q != p.bounds && inside(p.bounds, *q))
    });
    // Lines of words: a dotted line to write on («Họ tên ......») is a
    // rule; words inside an illustration are part of it; pieces of one
    // line in other colours side by side are one line («Bài 1: Điền» «tr /
    // ch» «vào chỗ chấm»); a letter or two the finder missed beside a
    // line join it.
    let mut rows: Vec<((u32, u32, u32, u32), Vec<[u8; 3]>, f32)> = Vec::new();
    let mut sorted: Vec<&Line> = lines.iter().collect();
    sorted.sort_by_key(|l| (l.bounds.1 / 8, l.bounds.0));
    for l in sorted {
        let (lw, lh) = (l.bounds.2 - l.bounds.0, l.bounds.3 - l.bounds.1);
        if lh <= 8 && lw >= 5 * lh.max(1) {
            parts.push(Part {
                kind: Kind::Rule,
                bounds: l.bounds,
                source: Source::Rule(frames::Rule::dotted(
                    l.bounds.0 as f32,
                    l.bounds.2 as f32,
                    (l.bounds.1 + l.bounds.3) as f32 / 2.0,
                    lh as f32,
                    l.rgb,
                )),
            });
            continue;
        }
        // Small words in a drawing (a book's title) go with it; a line as
        // tall as a good part of it is on it, not in it.
        if found_parts.iter().any(|p| {
            p.kind == Kind::Illustration
                && inside(l.bounds, p.bounds)
                && (lh as f32) < 0.4 * (p.bounds.3 - p.bounds.1) as f32
        }) {
            continue;
        }
        let same_row = rows.iter_mut().rev().find(|(b, cs, tall)| {
            let colours_last = |_: &(u32, u32, u32, u32), c: &[u8; 3]| cs.last() == Some(c);
            let overlap = b.3.min(l.bounds.3).saturating_sub(b.1.max(l.bounds.1));
            let gap = l
                .bounds
                .0
                .saturating_sub(b.2)
                .max(b.0.saturating_sub(l.bounds.2));
            // Words of one colour may stand far apart with dots to fill in
            // between («th...... bóng»).
            let reach = if colours_last(b, &l.rgb) { 3.0 } else { 1.2 };
            overlap as f32 >= 0.5 * lh.min(b.3 - b.1) as f32
                && (gap as f32) <= reach * tall.max(l.tall)
                && (l.tall - *tall).abs() <= 0.35 * tall.max(l.tall)
        });
        match same_row {
            Some((b, colours, _)) => {
                *b = union(*b, l.bounds);
                if colours.last() != Some(&l.rgb) {
                    colours.push(l.rgb);
                }
            }
            None => rows.push((l.bounds, vec![l.rgb], l.tall)),
        }
    }
    // A small shape on a line's row, near it, is a letter of it.
    let mut keep = vec![true; found_parts.len()];
    for (k, p) in found_parts.iter().enumerate() {
        let (pw, ph) = (p.bounds.2 - p.bounds.0, p.bounds.3 - p.bounds.1);
        // An «illustration» that small is a letter in JPEG colours.
        if !matches!(p.kind, Kind::Graphic | Kind::Illustration) {
            continue;
        }
        if let Some((b, _, tall)) = rows.iter_mut().find(|(b, _, tall)| {
            let overlap = b.3.min(p.bounds.3).saturating_sub(b.1.max(p.bounds.1));
            let gap = p
                .bounds
                .0
                .saturating_sub(b.2)
                .max(b.0.saturating_sub(p.bounds.2));
            (pw as f32) <= 2.0 * tall
                && (ph as f32) <= 1.6 * tall
                && overlap as f32 >= 0.5 * ph as f32
                && (gap as f32) <= 1.5 * tall
        }) {
            let _ = tall;
            *b = union(*b, p.bounds);
            keep[k] = false;
        }
    }
    let mut k = 0;
    found_parts.retain(|_| {
        k += 1;
        keep[k - 1]
    });
    parts.extend(found_parts);
    for (b, colours, _) in rows {
        parts.push(Part {
            kind: Kind::Text,
            bounds: b,
            source: Source::Line(colours),
        });
    }
    // Back to front, then top to bottom, left to right.
    let order = |k: Kind| match k {
        Kind::Background => 0,
        Kind::Graphic => 1,
        Kind::Frame | Kind::Grid | Kind::Rule => 2,
        Kind::Illustration | Kind::Photo => 3,
        Kind::Text => 4,
    };
    parts.sort_by_key(|p| {
        // Large shapes before the small ones on them.
        let size = if p.kind == Kind::Graphic {
            u64::MAX - u64::from(p.bounds.2 - p.bounds.0) * u64::from(p.bounds.3 - p.bounds.1)
        } else {
            0
        };
        (order(p.kind), size, p.bounds.1 / 24, p.bounds.0)
    });
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::trace::{color, objects};

    fn paint(img: &mut [u8], w: u32, b: (u32, u32, u32, u32), c: [u8; 3]) {
        for y in b.1..b.3 {
            for x in b.0..b.2 {
                let i = ((y * w + x) * 4) as usize;
                img[i..i + 3].copy_from_slice(&c);
            }
        }
    }

    /// A yellow label, a dashed green frame, a cluster of many colours and
    /// a row of letters: a graphic, a frame, an illustration, a line.
    /// 10/11, the price list: a yellow page with a pink band across its
    /// top, a white panel with a red and a blue mark in it, a thin pink
    /// frame round the foot: no one «illustration» ties it all together.
    #[test]
    fn a_coloured_page_is_not_one_illustration() {
        let (w, h) = (400u32, 300u32);
        let mut img = vec![255u8; (w * h * 4) as usize];
        paint(&mut img, w, (0, 0, w, h), [252, 229, 5]);
        paint(&mut img, w, (100, 20, 380, 80), [238, 6, 110]);
        paint(&mut img, w, (30, 100, 370, 200), [255, 255, 255]);
        paint(&mut img, w, (60, 130, 90, 160), [220, 40, 40]);
        paint(&mut img, w, (300, 130, 330, 160), [12, 90, 203]);
        // The frame: a 3 px outline round (20, 220)–(380, 290).
        paint(&mut img, w, (20, 220, 380, 223), [238, 6, 110]);
        paint(&mut img, w, (20, 287, 380, 290), [238, 6, 110]);
        paint(&mut img, w, (20, 220, 23, 290), [238, 6, 110]);
        paint(&mut img, w, (377, 220, 380, 290), [238, 6, 110]);
        let scan = (0, 0, w, h);
        let pal = color::palette(&img, w, scan, 12).unwrap();
        let objs = objects::find(&img, w, h, scan, &pal);
        let parts = find(&img, w, scan, &objs, &[]);
        let page = (w * h) as f32;
        for p in &parts {
            let a = ((p.bounds.2 - p.bounds.0) * (p.bounds.3 - p.bounds.1)) as f32;
            assert!(
                p.kind == Kind::Background || p.kind != Kind::Illustration || a < 0.3 * page,
                "{:?} {:?}",
                p.kind,
                p.bounds
            );
        }
        assert!(
            parts.iter().any(|p| p.kind == Kind::Background),
            "{parts:?}"
        );
        assert!(parts.iter().any(|p| p.kind == Kind::Frame), "{parts:?}");
        assert!(
            parts.iter().filter(|p| p.kind == Kind::Graphic).count() >= 2,
            "{parts:?}"
        );
        // The white panel is drawn, white (10/11 audit).
        assert!(
            parts.iter().any(|p| p.bounds == (30, 100, 370, 200)
                && matches!(p.source, Source::Page(c) if c == [255, 255, 255])),
            "{parts:?}"
        );
    }

    #[test]
    fn a_page_is_cut_into_its_kinds() {
        let (w, h) = (400u32, 300u32);
        let mut img = vec![255u8; (w * h * 4) as usize];
        paint(&mut img, w, (20, 20, 140, 60), [230, 240, 30]);
        // The dashed frame.
        for x in (200..380).step_by(12) {
            paint(&mut img, w, (x, 20, x + 8, 22), [20, 160, 90]);
            paint(&mut img, w, (x, 98, x + 8, 100), [20, 160, 90]);
        }
        for y in (20..100).step_by(12) {
            paint(&mut img, w, (200, y, 202, y + 8), [20, 160, 90]);
            paint(&mut img, w, (378, y, 380, y + 8), [20, 160, 90]);
        }
        // A flower: petals of three colours round a heart.
        paint(&mut img, w, (60, 150, 80, 170), [240, 200, 40]);
        paint(&mut img, w, (40, 150, 60, 170), [230, 60, 120]);
        paint(&mut img, w, (80, 150, 100, 170), [230, 60, 120]);
        paint(&mut img, w, (60, 130, 80, 150), [120, 60, 200]);
        paint(&mut img, w, (60, 170, 80, 190), [60, 160, 60]);
        let scan = (0, 0, w, h);
        let pal = color::palette(&img, w, scan, 12).unwrap();
        let objs = objects::find(&img, w, h, scan, &pal);
        let line = Line {
            ids: Vec::new(),
            bounds: (200, 200, 360, 230),
            rgb: [0, 0, 0],
            tall: 20.0,
        };
        let parts = find(&img, w, scan, &objs, &[line]);
        let kinds: Vec<Kind> = parts.iter().map(|p| p.kind).collect();
        assert!(kinds.contains(&Kind::Frame), "{parts:#?}");
        assert!(kinds.contains(&Kind::Graphic), "{parts:#?}");
        assert!(kinds.contains(&Kind::Illustration), "{parts:#?}");
        assert_eq!(kinds.last(), Some(&Kind::Text));
        // The frame's dashes are not shapes of their own.
        assert!(
            !parts
                .iter()
                .any(|p| p.kind == Kind::Graphic && p.bounds.0 >= 195),
            "{parts:#?}"
        );
        let flower = parts.iter().find(|p| p.kind == Kind::Illustration).unwrap();
        assert_eq!(flower.bounds, (40, 130, 100, 190));
    }
}
