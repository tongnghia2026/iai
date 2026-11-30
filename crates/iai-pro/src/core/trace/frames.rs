//! Frames and rules as a designer drew them: a box round a title in
//! orange dashes, a dotted line to write on, a thin blue outline round a
//! word. On the picture a dashed frame is dozens of small pieces (the dots
//! of a dotted one are even too small to be objects), so an agent reading
//! the objects saw no frame and guessed its colour and kind (09/11, third
//! try: an orange dashed table frame redrawn solid black). Here the
//! pixels are read directly: the thin straight pieces, the pieces in a row
//! at even steps joined into one rule, and two rules facing each other
//! with ink at both ends into one frame, with its colour, line width, dash
//! and corner measured.

/// Lines thicker than this (pixels) are not rules but bands or letters.
const THIN: usize = 5;
/// How far a pixel is from the paper to count as ink (RGB distance).
const INK: f32 = 60.0;
/// The shortest rule worth a line of its own (pixels).
const LONG: f32 = 60.0;

/// A straight line, solid, dashed or dotted.
#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    /// Up and down (else across).
    pub vertical: bool,
    /// Where its middle runs (y for a line across, x for one up and
    /// down), pixels on the page (a pixel's middle is at +0.5).
    pub at: f32,
    /// Where it starts and ends along itself.
    pub from: f32,
    pub to: f32,
    /// Its thickness.
    pub width: f32,
    pub rgb: [u8; 3],
    /// Dash and gap lengths, when it is broken.
    pub dash: Option<(f32, f32)>,
    /// Round dots rather than dashes.
    pub dotted: bool,
    pieces: Vec<Piece>,
}

impl Rule {
    /// A dotted line across from `from` to `to` at `at`, its dots `size`
    /// pixels (a line to write on, found as a row of dots).
    pub fn dotted(from: f32, to: f32, at: f32, size: f32, rgb: [u8; 3]) -> Rule {
        Rule {
            vertical: false,
            at,
            from,
            to,
            width: size.max(1.0),
            rgb,
            dash: Some((size.max(1.0), (size * 1.5).max(2.0))),
            dotted: true,
            pieces: Vec::new(),
        }
    }
}

/// Four rules round a box. The box is the lines' middle.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    /// Its corners' rounding.
    pub corner: f32,
    pub width: f32,
    pub rgb: [u8; 3],
    pub dash: Option<(f32, f32)>,
    pub dotted: bool,
}

/// Rules in rows and columns at even steps: an exercise book's ruling (ô
/// ly), a table's lines. The box is the outer lines' middle.
#[derive(Clone, Debug, PartialEq)]
pub struct Grid {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    /// The lines across, top to bottom (y of each), and up and down, left
    /// to right (x of each).
    pub rows: Vec<f32>,
    pub columns: Vec<f32>,
    /// The commonest line's width and colour, and the boldest line's
    /// (an exercise book has every fifth line darker).
    pub width: f32,
    pub rgb: [u8; 3],
    pub bold_width: f32,
    pub bold_rgb: [u8; 3],
}

/// What was found: the frames, grids, and the rules that are part of
/// neither.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub frames: Vec<Frame>,
    pub grids: Vec<Grid>,
    pub rules: Vec<Rule>,
}

/// Rules found twice (a thick line read as two thin ones a pixel or two
/// apart, 09/11): the longer kept.
fn dedupe(mut rs: Vec<Rule>, paper: [u8; 3]) -> Vec<Rule> {
    rs.sort_by(|a, b| (b.to - b.from).total_cmp(&(a.to - a.from)));
    let mut out: Vec<Rule> = Vec::new();
    for r in rs {
        let twin = out.iter().any(|o| {
            let over = o.to.min(r.to) - o.from.max(r.from);
            (o.at - r.at).abs() <= 3.0
                && over >= 0.5 * (r.to - r.from)
                && same_hue(o.rgb, r.rgb, paper, 0.95, 4.0)
        });
        if !twin {
            out.push(r);
        }
    }
    out
}

/// Five rules or more across, each within 40 px of the next and over one
/// another, crossed by three or more going down: a grid. Its rules are
/// marked used.
fn grids(across: &[Rule], down: &[Rule], ua: &mut [bool], ud: &mut [bool]) -> Vec<Grid> {
    let mut out = Vec::new();
    let mut order: Vec<usize> = (0..across.len()).collect();
    order.sort_by(|a, b| across[*a].at.total_cmp(&across[*b].at));
    let mut k = 0;
    while k < order.len() {
        let first = &across[order[k]];
        // A grid's lines are solid (a dashed frame next to it is not one).
        if first.dash.is_some() {
            k += 1;
            continue;
        }
        let mut band = vec![order[k]];
        for &j in &order[k + 1..] {
            let (r, last) = (&across[j], &across[band[band.len() - 1]]);
            if r.at - last.at > 40.0 {
                break;
            }
            let over = r.to.min(first.to) - r.from.max(first.from);
            if r.dash.is_none() && over >= 0.6 * (r.to - r.from).min(first.to - first.from) {
                band.push(j);
            }
        }
        if band.len() < 5 {
            k += 1;
            continue;
        }
        let x0 = band
            .iter()
            .map(|&j| across[j].from)
            .fold(f32::MAX, f32::min);
        let x1 = band.iter().map(|&j| across[j].to).fold(f32::MIN, f32::max);
        let y0 = across[band[0]].at;
        let y1 = across[band[band.len() - 1]].at;
        let cols: Vec<usize> = (0..down.len())
            .filter(|&i| {
                let r = &down[i];
                let over = r.to.min(y1) - r.from.max(y0);
                r.at >= x0 - 4.0 && r.at <= x1 + 4.0 && over >= 0.5 * (y1 - y0)
            })
            .collect();
        if cols.len() < 3 {
            k += 1;
            continue;
        }
        let mut all: Vec<&Rule> = band.iter().map(|&j| &across[j]).collect();
        all.extend(cols.iter().map(|&i| &down[i]));
        let commonest = {
            let mut ws: Vec<&Rule> = all.clone();
            ws.sort_by(|a, b| a.width.total_cmp(&b.width));
            ws[ws.len() / 2]
        };
        let boldest = all
            .iter()
            .max_by(|a, b| {
                (a.width * dist(a.rgb, [255; 3])).total_cmp(&(b.width * dist(b.rgb, [255; 3])))
            })
            .copied()
            .unwrap_or(commonest);
        let mut columns: Vec<f32> = cols.iter().map(|&i| down[i].at).collect();
        let mut rows: Vec<f32> = band.iter().map(|&j| across[j].at).collect();
        // The grid's other lines, fainter or broken more where they cross
        // (an exercise book's thin lines between the bold ones).
        for (j, r) in across.iter().enumerate() {
            let over = r.to.min(x1) - r.from.max(x0);
            if !ua[j]
                && !band.contains(&j)
                && r.at >= y0 - 4.0
                && r.at <= y1 + 4.0
                && over >= 0.5 * (r.to - r.from)
            {
                ua[j] = true;
                rows.push(r.at);
            }
        }
        for (i, r) in down.iter().enumerate() {
            let over = r.to.min(y1) - r.from.max(y0);
            if !ud[i]
                && !cols.contains(&i)
                && r.at >= x0 - 4.0
                && r.at <= x1 + 4.0
                && over >= 0.5 * (r.to - r.from)
            {
                ud[i] = true;
                columns.push(r.at);
            }
        }
        let tidy = |v: &mut Vec<f32>| {
            v.sort_by(f32::total_cmp);
            v.dedup_by(|a, b| (*a - *b).abs() <= 1.5);
        };
        tidy(&mut rows);
        tidy(&mut columns);
        let x0 = columns.first().copied().unwrap_or(x0).min(x0);
        let x1 = columns.last().copied().unwrap_or(x1).max(x1);
        let y0 = rows.first().copied().unwrap_or(y0).min(y0);
        let y1 = rows.last().copied().unwrap_or(y1).max(y1);
        out.push(Grid {
            x0,
            y0,
            x1,
            y1,
            rows,
            columns,
            width: commonest.width,
            rgb: commonest.rgb,
            bold_width: boldest.width,
            bold_rgb: boldest.rgb,
        });
        for &j in &band {
            ua[j] = true;
        }
        for &i in &cols {
            ud[i] = true;
        }
        k += band.len();
        // The next band starts after this one.
        while k < order.len() && across[order[k]].at <= y1 {
            k += 1;
        }
    }
    out
}

/// One thin straight piece: a dash, a dot or a whole solid line.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Piece {
    /// Along the line, end exclusive.
    from: f32,
    to: f32,
    /// Its middle across the line, and its thickness.
    at: f32,
    width: f32,
    rgb: [u8; 3],
}

impl Piece {
    fn len(&self) -> f32 {
        self.to - self.from
    }
}

fn dist(a: [u8; 3], b: [u8; 3]) -> f32 {
    (0..3)
        .map(|k| (f32::from(a[k]) - f32::from(b[k])).powi(2))
        .sum::<f32>()
        .sqrt()
}

/// Whether two inks are one colour, one fainter: a dotted line's dots in a
/// JPG run from dark to light grey (09/11), a thin orange dash is paler at
/// its ends. Their ways from the paper point alike, or they are close.
fn same_ink(a: [u8; 3], b: [u8; 3], paper: [u8; 3]) -> bool {
    same_hue(a, b, paper, 0.98, 1.8)
}

/// [`same_ink`] with how alike the ways must be (`cos`) and how much
/// fainter one may be (`fainter`).
fn same_hue(a: [u8; 3], b: [u8; 3], paper: [u8; 3], cos: f32, fainter: f32) -> bool {
    if dist(a, b) <= 60.0 {
        return true;
    }
    let way = |c: [u8; 3]| [0, 1, 2].map(|k| f32::from(c[k]) - f32::from(paper[k]));
    let (u, v) = (way(a), way(b));
    let dot: f32 = (0..3).map(|k| u[k] * v[k]).sum();
    let (lu, lv) = (
        u.iter().map(|x| x * x).sum::<f32>().sqrt(),
        v.iter().map(|x| x * x).sum::<f32>().sqrt(),
    );
    // Not black letters against a pale grey line: one grey, but far
    // fainter.
    lu > 0.0 && lv > 0.0 && dot / (lu * lv) >= cos && lu.max(lv) <= fainter * lu.min(lv)
}

/// The paper: the commonest colour of the area.
pub fn paper(rgba: &[u8], w: u32, scan: (u32, u32, u32, u32)) -> [u8; 3] {
    let mut counts: std::collections::HashMap<[u8; 3], (u32, [u32; 3])> =
        std::collections::HashMap::new();
    let step = (((scan.2 - scan.0) * (scan.3 - scan.1)) / 40_000).max(1) as usize;
    for y in scan.1..scan.3 {
        for x in (scan.0..scan.2).step_by(step) {
            let i = (y as usize * w as usize + x as usize) * 4;
            let p = [rgba[i], rgba[i + 1], rgba[i + 2]];
            let e = counts
                .entry([p[0] >> 4, p[1] >> 4, p[2] >> 4])
                .or_insert((0, [0; 3]));
            e.0 += 1;
            for k in 0..3 {
                e.1[k] += u32::from(p[k]);
            }
        }
    }
    counts
        .values()
        .max_by_key(|(n, _)| *n)
        .map_or([255; 3], |(n, s)| {
            [(s[0] / n) as u8, (s[1] / n) as u8, (s[2] / n) as u8]
        })
}

/// The thin pieces running along one way: `across` lines, each `along`
/// long; `at(a, c)` the pixel at `a` along and `c` across.
fn pieces(
    along: (u32, u32),
    across: (u32, u32),
    at: impl Fn(u32, u32) -> [u8; 3],
    paper: [u8; 3],
) -> Vec<Piece> {
    struct Open {
        piece: Piece,
        last: u32,
        cover: f32,
        /// Its most inked pixel, and how far from the paper.
        core: ([u8; 3], f32),
        n: f32,
    }
    let mut done: Vec<Piece> = Vec::new();
    let mut open: Vec<Open> = Vec::new();
    let close = |o: Open, done: &mut Vec<Piece>| {
        let n = o.n.max(1.0);
        done.push(Piece {
            width: o.cover / n,
            rgb: o.core.0,
            ..o.piece
        });
    };
    for a in along.0..along.1 {
        // The thin runs of ink across this step.
        let mut runs: Vec<(f32, f32, [u8; 3], f32)> = Vec::new();
        let mut c = across.0;
        while c < across.1 {
            if dist(at(a, c), paper) < INK {
                c += 1;
                continue;
            }
            let start = c;
            let (mut cover, mut mid, mut best, mut core) = (0.0f32, 0.0f32, 0.0f32, [0u8; 3]);
            while c < across.1 {
                let p = at(a, c);
                let d = dist(p, paper);
                if d < INK {
                    break;
                }
                cover += d;
                mid += d * (c as f32 + 0.5);
                if d > best {
                    best = d;
                    core = p;
                }
                c += 1;
            }
            // Soft edges count by how much ink they hold.
            let edge = |c: i64| {
                if c < i64::from(across.0) || c >= i64::from(across.1) {
                    0.0
                } else {
                    dist(at(a, c as u32), paper)
                }
            };
            let (e0, e1) = (edge(i64::from(start) - 1), edge(i64::from(c)));
            cover += e0 + e1;
            mid += e0 * (start as f32 - 0.5) + e1 * (c as f32 + 0.5);
            if (c - start) as usize <= THIN && best > 0.0 {
                runs.push((mid / cover, cover / best, core, best));
            }
        }
        // Each run carries on the piece it lines up with, or starts one.
        let mut next: Vec<Open> = Vec::new();
        for (mid, thick, core, ink) in runs {
            // Along one dash its ink fades to its ends (a JPG): any
            // fainter shade of it carries it on.
            let pos = open.iter().position(|o| {
                o.last + 1 == a
                    && (o.piece.at - mid).abs() <= 1.0
                    && same_hue(o.piece.rgb, core, paper, 0.95, 8.0)
            });
            let mut o = match pos {
                Some(i) => open.swap_remove(i),
                None => Open {
                    piece: Piece {
                        from: a as f32,
                        to: a as f32,
                        at: mid,
                        width: 0.0,
                        rgb: core,
                    },
                    last: a,
                    cover: 0.0,
                    core: (core, 0.0),
                    n: 0.0,
                },
            };
            let n = o.n;
            o.piece.at = (o.piece.at * n + mid) / (n + 1.0);
            o.piece.to = a as f32 + 1.0;
            o.last = a;
            o.cover += thick;
            if ink > o.core.1 {
                o.core = (core, ink);
                o.piece.rgb = core;
            }
            o.n += 1.0;
            next.push(o);
        }
        for o in open.drain(..) {
            close(o, &mut done);
        }
        open = next;
    }
    for o in open {
        close(o, &mut done);
    }
    done
}

fn median(mut v: Vec<f32>) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(f32::total_cmp);
    v[v.len() / 2]
}

/// How spread `v` is about its mean, as a share of it.
fn spread(v: &[f32]) -> f32 {
    if v.len() < 2 {
        return 0.0;
    }
    let m = v.iter().sum::<f32>() / v.len() as f32;
    if m <= 0.0 {
        return 1.0;
    }
    let var = v.iter().map(|x| (x - m).powi(2)).sum::<f32>() / v.len() as f32;
    var.sqrt() / m
}

/// The pieces in a row at even steps joined into rules; `ink(a, at)` is
/// how inked the line is `a` along it, its middle at `at`.
fn rules(
    mut ps: Vec<Piece>,
    vertical: bool,
    paper: [u8; 3],
    ink: &dyn Fn(u32, f32) -> f32,
) -> Vec<Rule> {
    ps.retain(|p| p.len() >= 1.0);
    ps.sort_by(|a, b| a.from.total_cmp(&b.from));
    // Chains still open (one can reach the next piece) and those done:
    // the pieces come in order along, so a chain left 40 px behind is done.
    let mut chains: Vec<Vec<Piece>> = Vec::new();
    let mut active: Vec<Vec<Piece>> = Vec::new();
    for p in ps {
        let mut k = 0;
        while k < active.len() {
            if active[k].last().is_some_and(|l| l.to + 40.0 < p.from) {
                chains.push(active.swap_remove(k));
            } else {
                k += 1;
            }
        }
        let fits = active.iter_mut().find(|c| {
            let Some(last) = c.last() else { return false };
            let gap = p.from - last.to;
            let typical = if c.len() >= 2 {
                c.windows(2).map(|w| w[1].from - w[0].to).sum::<f32>() / (c.len() - 1) as f32
            } else {
                last.len().max(3.0)
            };
            gap >= 0.0
                && gap <= (2.5 * typical).max(4.0).min(40.0)
                && (last.at - p.at).abs() <= 1.5
                && same_ink(last.rgb, p.rgb, paper)
                && p.width <= 2.0 * last.width + 1.0
                && last.width <= 2.0 * p.width + 1.0
        });
        match fits {
            Some(c) => c.push(p),
            None => active.push(vec![p]),
        }
    }
    chains.append(&mut active);
    // Pieces of one rule split in two chains (a dot too faint, a letter
    // touching the line): joined again when in line, alike and near.
    chains.sort_by(|a, b| {
        a[0].at
            .round()
            .total_cmp(&b[0].at.round())
            .then(a[0].from.total_cmp(&b[0].from))
    });
    let mut joined: Vec<Vec<Piece>> = Vec::new();
    for c in chains {
        let at = c.iter().map(|p| p.at).sum::<f32>() / c.len() as f32;
        let (c0, c1) = (c[0].from, c.iter().map(|p| p.to).fold(f32::MIN, f32::max));
        // The chains just before in the order are those about as high.
        let near = joined
            .iter_mut()
            .rev()
            .take_while(|j| j[0].at.round() >= at.round() - 2.0)
            .find(|j| {
                let jat = j.iter().map(|p| p.at).sum::<f32>() / j.len() as f32;
                let (j0, j1) = (j[0].from, j.iter().map(|p| p.to).fold(f32::MIN, f32::max));
                // Over each other or less than 40 px apart, either way
                // (the boxes of a row of words stand 60 px apart).
                (jat - at).abs() <= 1.5
                    && (c0 - j1).max(j0 - c1) <= 40.0
                    && same_ink(j[0].rgb, c[0].rgb, paper)
            });
        match near {
            Some(j) => {
                j.extend(c);
                j.sort_by(|a, b| a.from.total_cmp(&b.from));
            }
            // Kept in the order of their height for the look back above.
            None => joined.push(c),
        }
    }
    let chains = joined;
    let mut out = Vec::new();
    for c in chains {
        let (from, to) = (c[0].from, c[c.len() - 1].to);
        if to - from < LONG {
            continue;
        }
        let lens: Vec<f32> = c.iter().map(Piece::len).collect();
        let width = median(c.iter().map(|p| p.width).collect());
        let rgb = {
            // The inkiest half of the pieces: a thin line's pixels are
            // mixed with the paper, its truest colour is where it is most
            // inked.
            let mut by: Vec<(f32, [u8; 3])> =
                c.iter().map(|p| (dist(p.rgb, paper), p.rgb)).collect();
            by.sort_by(|a, b| b.0.total_cmp(&a.0));
            let half = &by[..by.len().div_ceil(2)];
            let mut s = [0.0f32; 3];
            for (_, c) in half {
                for k in 0..3 {
                    s[k] += f32::from(c[k]);
                }
            }
            s.map(|v| (v / half.len() as f32).round() as u8)
        };
        let at = c.iter().map(|p| p.at * p.len()).sum::<f32>() / lens.iter().sum::<f32>().max(1.0);
        // The dashes and gaps as the ink along the line has them, half
        // way between the paper and the line's full ink (09/11: a fine
        // dotted line, a dot every 3 px, has its gaps half filled in a JPG;
        // the pieces ran into one another one time in two).
        let prof: Vec<f32> = (from as u32..to as u32).map(|a| ink(a, at)).collect();
        let full = {
            let mut v = prof.clone();
            v.sort_by(f32::total_cmp);
            v.get(v.len() * 3 / 4).copied().unwrap_or(0.0)
        };
        let half = (full * 0.5).max(INK * 0.5);
        let (mut dashes, mut gaps) = (Vec::new(), Vec::new());
        let mut on = prof.first().is_some_and(|v| *v >= half);
        let mut run = 0.0f32;
        let mut first = true;
        for v in &prof {
            if (*v >= half) == on {
                run += 1.0;
                continue;
            }
            if on {
                dashes.push(run);
            } else if !first {
                gaps.push(run);
            }
            first = false;
            on = !on;
            run = 1.0;
        }
        if on {
            dashes.push(run);
        }
        let (md, mg) = (median(dashes.clone()), median(gaps.clone()));
        let off: f32 = gaps.iter().sum();
        // Solid: no gap, or only where other lines cross it (a grid's
        // lines are broken by 2 px where they cross).
        let solid = off <= 0.1 * (to - from)
            || (mg <= 3.0 && md >= 8.0f32.max(4.0 * mg) && gaps.iter().all(|g| *g <= 4.0));
        let (dash, dotted) = if solid {
            (None, false)
        } else {
            // A row of even dashes, not letters that happen to line up.
            if dashes.len() < 6 || spread(&dashes) > 0.45 || spread(&gaps) > 0.45 {
                continue;
            }
            (Some((md, mg)), md <= 1.6 * width.max(1.0))
        };
        out.push(Rule {
            vertical,
            at,
            from,
            to,
            width,
            rgb,
            dash,
            dotted,
            pieces: c,
        });
    }
    out
}

/// Whether `a` and `b` are drawn alike (colour, width, kind of line).
fn alike(a: &Rule, b: &Rule, paper: [u8; 3]) -> bool {
    let style = match (a.dash, b.dash) {
        (None, None) => true,
        (Some(x), Some(y)) => {
            a.dotted == b.dotted
                && (x.0 + x.1 - y.0 - y.1).abs() <= 0.35 * (x.0 + x.1).max(y.0 + y.1)
        }
        _ => false,
    };
    style && same_ink(a.rgb, b.rgb, paper) && (a.width - b.width).abs() <= 1.5
}

/// The frames, and the rules not part of one, in the area `scan`
/// (`(x0, y0, x1, y1)`, end exclusive) of a page `w` wide.
pub fn find(rgba: &[u8], w: u32, scan: (u32, u32, u32, u32)) -> Found {
    let paper = paper(rgba, w, scan);
    let px = |x: u32, y: u32| {
        let i = (y as usize * w as usize + x as usize) * 4;
        [rgba[i], rgba[i + 1], rgba[i + 2]]
    };
    // The most ink within a pixel and a half of a line's middle.
    let band = |at: f32, lo: u32, hi: u32| {
        ((at - 1.5).floor().max(lo as f32) as u32)..(((at + 1.5).ceil() as u32).min(hi))
    };
    let across = rules(
        pieces((scan.0, scan.2), (scan.1, scan.3), px, paper),
        false,
        paper,
        &|a, at| {
            band(at, scan.1, scan.3)
                .map(|c| dist(px(a, c), paper))
                .fold(0.0, f32::max)
        },
    );
    let down = rules(
        pieces((scan.1, scan.3), (scan.0, scan.2), |a, c| px(c, a), paper),
        true,
        paper,
        &|a, at| {
            band(at, scan.0, scan.2)
                .map(|c| dist(px(c, a), paper))
                .fold(0.0, f32::max)
        },
    );
    let across = dedupe(across, paper);
    let down = dedupe(down, paper);
    let mut used_across = vec![false; across.len()];
    let mut used_down = vec![false; down.len()];
    let grids = grids(&across, &down, &mut used_across, &mut used_down);
    let mut frames = Vec::new();
    let mut order: Vec<usize> = (0..across.len()).collect();
    order.sort_by(|a, b| across[*a].at.total_cmp(&across[*b].at));
    for (k, &t) in order.iter().enumerate() {
        if used_across[t] {
            continue;
        }
        let top = &across[t];
        // The nearest rule below like it, about as long and over it (one
        // side may be partly hidden: a star drawn over the line).
        let Some(&b) = order[k + 1..].iter().find(|&&b| {
            let r = &across[b];
            let over = r.to.min(top.to) - r.from.max(top.from);
            let longer = (r.to - r.from).max(top.to - top.from);
            !used_across[b] && r.at > top.at + 8.0 && over >= 0.75 * longer && alike(top, r, paper)
        }) else {
            continue;
        };
        let bottom = &across[b];
        let (from, to) = (top.from.min(bottom.from), top.to.max(bottom.to));
        let (y0, y1) = (top.at, bottom.at);
        // Its sides: a rule going down near each end, or ink of its colour
        // there when the sides are too short for a rule of their own.
        let reach = ((y1 - y0) / 2.0).min(40.0) + 4.0;
        let side = |end: f32, left: bool| -> Option<(f32, Option<usize>)> {
            let found = down.iter().enumerate().find(|(i, r)| {
                !used_down[*i]
                    && (if left {
                        r.at >= end - reach && r.at <= end + 4.0
                    } else {
                        r.at <= end + reach && r.at >= end - 4.0
                    })
                    && r.from >= y0 - 4.0
                    && r.to <= y1 + 4.0
                    && alike(top, r, paper)
            });
            if let Some((i, r)) = found {
                return Some((r.at, Some(i)));
            }
            // The column with the most ink like the frame's between them.
            let (lo, hi) = if left {
                ((end - reach).max(scan.0 as f32), end + 2.0)
            } else {
                (end - 2.0, (end + reach).min(scan.2 as f32 - 1.0))
            };
            let (ya, yb) = ((y0 + 3.0) as u32, (y1 - 3.0).max(y0 + 3.0) as u32);
            let mut best = (0u32, 0.0f32);
            let mut x = lo.max(0.0) as u32;
            while (x as f32) <= hi {
                let n = (ya..yb)
                    .filter(|&y| {
                        dist(px(x, y), paper) >= INK
                            && same_hue(px(x, y), top.rgb, paper, 0.95, 4.0)
                    })
                    .count() as u32;
                if n > best.0 {
                    best = (n, x as f32 + 0.5);
                }
                x += 1;
            }
            let tall = (yb - ya) as f32;
            let needed = if top.dash.is_some() { 0.2 } else { 0.6 };
            (best.0 as f32 >= tall * needed && best.0 >= 2).then_some((best.1, None))
        };
        let (Some((x0, l)), Some((x1, r))) = (side(from, true), side(to, false)) else {
            continue;
        };
        used_across[t] = true;
        used_across[b] = true;
        for i in [l, r].into_iter().flatten() {
            used_down[i] = true;
        }
        // The rounding: the straight run starts after the corner's arc (a
        // dashed one up to a gap later).
        let step = top.dash.map_or(0.0, |(_, g)| g / 2.0);
        let offsets = [top.from - x0, x1 - top.to, bottom.from - x0, x1 - bottom.to];
        let corner = (median(offsets.to_vec()) - step)
            .max(0.0)
            .min((y1 - y0) / 2.0);
        frames.push(Frame {
            x0,
            y0,
            x1,
            y1,
            corner: (corner * 2.0).round() / 2.0,
            width: (top.width + bottom.width) / 2.0,
            rgb: top.rgb,
            dash: top.dash,
            dotted: top.dotted,
        });
    }
    let rules = across
        .into_iter()
        .zip(used_across)
        .chain(down.into_iter().zip(used_down))
        .filter(|(_, used)| !used)
        .map(|(r, _)| r)
        .collect();
    Found {
        frames,
        grids,
        rules,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(w: u32, h: u32) -> Vec<u8> {
        vec![255u8; (w * h * 4) as usize]
    }

    fn dot(img: &mut [u8], w: u32, x: u32, y: u32, c: [u8; 3]) {
        let i = ((y * w + x) * 4) as usize;
        img[i..i + 3].copy_from_slice(&c);
    }

    /// A box's outline, `t` thick, in dashes `on` long every `step` (solid
    /// when `on == step`), its corners left out by `r` (as a rounded
    /// corner's arc would be).
    #[allow(clippy::too_many_arguments)]
    fn outline(
        img: &mut [u8],
        w: u32,
        (x0, y0, x1, y1): (u32, u32, u32, u32),
        t: u32,
        on: u32,
        step: u32,
        r: u32,
        c: [u8; 3],
    ) {
        for x in x0 + r..x1 - r {
            if (x - x0 - r) % step < on {
                for k in 0..t {
                    dot(img, w, x, y0 + k, c);
                    dot(img, w, x, y1 - 1 - k, c);
                }
            }
        }
        for y in y0 + r..y1 - r {
            if (y - y0 - r) % step < on {
                for k in 0..t {
                    dot(img, w, x0 + k, y, c);
                    dot(img, w, x1 - 1 - k, y, c);
                }
            }
        }
    }

    /// An orange dashed box with round corners, a dotted dark one, a solid
    /// blue one and a solid line: each found with its colour and kind.
    #[test]
    fn dashed_dotted_and_solid_frames_are_found_as_drawn() {
        let (w, h) = (700u32, 420u32);
        let mut img = page(w, h);
        let orange = [240, 150, 70];
        outline(&mut img, w, (20, 20, 420, 120), 2, 9, 14, 12, orange);
        outline(&mut img, w, (20, 150, 660, 260), 1, 1, 4, 0, [40, 40, 40]);
        outline(
            &mut img,
            w,
            (450, 20, 650, 110),
            2,
            1,
            1,
            8,
            [120, 160, 200],
        );
        for x in 30..600 {
            for k in 0..2 {
                dot(&mut img, w, x, 330 + k, [200, 30, 30]);
            }
        }
        // Letters in a row are not a dashed line.
        for (i, x) in [50u32, 61, 75, 82, 99, 104, 120, 137, 141, 160]
            .iter()
            .enumerate()
        {
            for y in 360..360 + 10 + (i as u32 % 3) * 4 {
                dot(&mut img, w, *x, y, [0, 0, 0]);
                dot(&mut img, w, *x + 1, y, [0, 0, 0]);
            }
        }
        let f = find(&img, w, (0, 0, w, h));
        assert_eq!(f.frames.len(), 3, "{:#?}", f.frames);
        let dashed = f.frames.iter().find(|f| f.rgb == orange).unwrap();
        assert!(
            (dashed.x0 - 21.0).abs() <= 1.0 && (dashed.y0 - 21.0).abs() <= 1.0,
            "{dashed:?}"
        );
        assert!(
            (dashed.x1 - 419.0).abs() <= 1.0 && (dashed.y1 - 119.0).abs() <= 1.0,
            "{dashed:?}"
        );
        assert!(
            !dashed.dotted && (dashed.width - 2.0).abs() <= 0.5,
            "{dashed:?}"
        );
        let (d, g) = dashed.dash.unwrap();
        assert!(
            (d - 9.0).abs() <= 1.0 && (g - 5.0).abs() <= 1.0,
            "{dashed:?}"
        );
        assert!(dashed.corner >= 4.0 && dashed.corner <= 14.0, "{dashed:?}");
        let dotted = f.frames.iter().find(|f| f.dotted).unwrap();
        assert!(dist(dotted.rgb, [40, 40, 40]) < 20.0, "{dotted:?}");
        assert!(dotted.corner <= 1.0, "{dotted:?}");
        let solid = f.frames.iter().find(|f| f.dash.is_none()).unwrap();
        assert!(dist(solid.rgb, [120, 160, 200]) < 20.0, "{solid:?}");
        assert!(solid.corner >= 4.0, "{solid:?}");
        assert_eq!(f.rules.len(), 1, "{:#?}", f.rules);
        let line = &f.rules[0];
        assert!(
            !line.vertical && line.dash.is_none() && (line.at - 331.0).abs() <= 0.6,
            "{line:?}"
        );
    }
}

/// The frames of a real picture, printed:
/// `IAI_FRAMES_SAMPLE=<png/jpg> cargo test -p iai-pro --lib frames_of_a_sample -- --ignored --nocapture`.
#[cfg(test)]
#[test]
#[ignore]
fn frames_of_a_sample() {
    let Ok(path) = std::env::var("IAI_FRAMES_SAMPLE") else {
        return;
    };
    let img = iai_formats::decode_rgba_limited(std::path::Path::new(&path)).unwrap();
    let (w, h) = img.dimensions();
    let t = std::time::Instant::now();
    let f = find(img.as_raw(), w, (0, 0, w, h));
    println!("in {:?}", t.elapsed());
    for fr in &f.frames {
        println!(
            "FRAME {:.1} {:.1} {:.1} {:.1} r{:.1} w{:.1} #{:02X}{:02X}{:02X} {:?} dotted={}",
            fr.x0,
            fr.y0,
            fr.x1,
            fr.y1,
            fr.corner,
            fr.width,
            fr.rgb[0],
            fr.rgb[1],
            fr.rgb[2],
            fr.dash,
            fr.dotted
        );
    }
    for g in &f.grids {
        println!(
            "GRID {:.1} {:.1} {:.1} {:.1} rows {} cols {} w{:.1} #{:02X}{:02X}{:02X} bold w{:.1} #{:02X}{:02X}{:02X}",
            g.x0,
            g.y0,
            g.x1,
            g.y1,
            g.rows.len(),
            g.columns.len(),
            g.width,
            g.rgb[0],
            g.rgb[1],
            g.rgb[2],
            g.bold_width,
            g.bold_rgb[0],
            g.bold_rgb[1],
            g.bold_rgb[2]
        );
    }
    for r in &f.rules {
        println!(
            "RULE v={} at{:.1} {:.0}..{:.0} w{:.1} #{:02X}{:02X}{:02X} {:?} dotted={} n={}",
            r.vertical,
            r.at,
            r.from,
            r.to,
            r.width,
            r.rgb[0],
            r.rgb[1],
            r.rgb[2],
            r.dash,
            r.dotted,
            r.pieces.len()
        );
    }
}
