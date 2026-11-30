//! `vector.repeats`: the motifs a picture repeats, found in the whole of it
//! at once (Chặng 4): objects of one colour, size and shape, whatever way
//! each is turned or flipped, gathered into sets; for each set, how a
//! designer would build it — copies turned round a centre (petals, rays,
//! teeth: vector.repeat), a grid (tiles, dots: vector.grid), or copies
//! placed one by one (vector.clone).

use iai_engine::cmds::common::{Bounds, RectPx};
use iai_engine::{CmdError, Command, CommandMeta, Effect, Plan, Session, Validate};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::vector_draw::{Picture, cut, hex};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RepeatsParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The picture layer; as for vector.objects when omitted.
    pub source: Option<u32>,
    /// Only this part of the page (the same on every command of one redraw).
    pub rect: Option<RectPx>,
    /// The most colours to tell apart, 2 to 16 (12 when omitted; the same
    /// as on vector.objects, so the numbers agree).
    #[schemars(range(min = 2, max = 16))]
    pub colors: Option<u8>,
    /// Objects smaller than this many pixels are left out (40 when omitted).
    pub min_area: Option<u32>,
}
impl Validate for RepeatsParams {}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Arrangement {
    /// "round": turned copies round a centre; "grid": rows and columns;
    /// "scattered": placed one by one.
    pub kind: String,
    /// round: the centre and the radius the copies sit at.
    pub cx: Option<f32>,
    pub cy: Option<f32>,
    pub r: Option<f32>,
    /// grid: rows, columns and the steps between them.
    pub rows: Option<u32>,
    pub columns: Option<u32>,
    pub dx: Option<f32>,
    pub dy: Option<f32>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MotifSet {
    pub color: String,
    /// The objects that are copies of one motif, the clearest (largest)
    /// first: draw it, then copy it onto the others.
    pub objects: Vec<u32>,
    /// The motif's box (the first object).
    pub bounds: Bounds,
    pub arrangement: Arrangement,
    /// What to call, in a word.
    pub how: String,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Repeats {
    pub sets: Vec<MotifSet>,
}

static REPEATS: CommandMeta = CommandMeta {
    id: "vector.repeats",
    label_vi: "Tìm họa tiết lặp",
    label_en: "Find Repeats",
    doc: "Find, in the whole picture at once, the motifs it repeats: objects of one colour, size \
          and shape (each may be turned or flipped) gathered into sets, the clearest first, and \
          how each set is laid out — round a centre (petals, rays, gear teeth: draw one, then \
          vector.repeat with cx, cy and the count), a grid (tiles, dots: vector.grid), or \
          scattered (vector.clone from the first onto the others). Uses the numbers of \
          vector.objects (give the same `colors`).",
    effects: &[Effect::Query],
    featured: false,
};

pub struct RepeatsCmd;

/// An object's place and shape, turned or flipped alike.
struct Stat {
    id: u32,
    rgb: [u8; 3],
    area: f32,
    cx: f32,
    cy: f32,
    /// The narrow axis over the long one (1: round, 0: a line).
    elong: f32,
    /// The spread about the centre over the area (scale-free).
    spread: f32,
    bounds: (u32, u32, u32, u32),
}

fn stats(objs: &crate::core::trace::objects::Objects, min_area: u32) -> Vec<Stat> {
    use std::collections::HashMap;
    // Sums of x, y, xx, yy, xy per object, in one pass.
    let mut sums: HashMap<u32, [f64; 6]> = HashMap::new();
    let w = objs.w as usize;
    for (i, &id) in objs.of.iter().enumerate() {
        if id == 0 {
            continue;
        }
        let (x, y) = ((i % w) as f64, (i / w) as f64);
        let e = sums.entry(id).or_insert([0.0; 6]);
        e[0] += 1.0;
        e[1] += x;
        e[2] += y;
        e[3] += x * x;
        e[4] += y * y;
        e[5] += x * y;
    }
    objs.objects
        .iter()
        .filter(|o| o.area >= min_area)
        .filter_map(|o| {
            let s = sums.get(&o.id)?;
            let n = s[0];
            let (mx, my) = (s[1] / n, s[2] / n);
            let (vxx, vyy, vxy) = (s[3] / n - mx * mx, s[4] / n - my * my, s[5] / n - mx * my);
            let tr = vxx + vyy;
            let det = vxx * vyy - vxy * vxy;
            let disc = (tr * tr / 4.0 - det).max(0.0).sqrt();
            let (l1, l2) = (tr / 2.0 + disc, (tr / 2.0 - disc).max(0.0));
            Some(Stat {
                id: o.id,
                rgb: o.rgb,
                area: n as f32,
                cx: mx as f32,
                cy: my as f32,
                elong: if l1 > 0.0 {
                    (l2 / l1).sqrt() as f32
                } else {
                    1.0
                },
                spread: (tr / n) as f32,
                bounds: o.bounds,
            })
        })
        .collect()
}

/// Whether two objects look like copies of one motif.
fn alike(a: &Stat, b: &Stat) -> bool {
    let near = |x: f32, y: f32, tol: f32| (x - y).abs() <= tol * x.abs().max(y.abs()).max(1e-6);
    a.rgb == b.rgb
        && near(a.area, b.area, 0.2)
        && (a.elong - b.elong).abs() < 0.12
        && near(a.spread, b.spread, 0.2)
}

/// How a set of copies is laid out.
fn arrangement(set: &[&Stat]) -> (Arrangement, String) {
    let n = set.len() as f32;
    let (cx, cy) = (
        set.iter().map(|s| s.cx).sum::<f32>() / n,
        set.iter().map(|s| s.cy).sum::<f32>() / n,
    );
    let dists: Vec<f32> = set.iter().map(|s| (s.cx - cx).hypot(s.cy - cy)).collect();
    let r = dists.iter().sum::<f32>() / n;
    let none = Arrangement {
        kind: "scattered".into(),
        cx: None,
        cy: None,
        r: None,
        rows: None,
        columns: None,
        dx: None,
        dy: None,
    };
    if set.len() >= 3 && r > 2.0 {
        // Round: all as far from the middle, evenly spaced angles.
        let same_r = dists.iter().all(|d| (d - r).abs() <= r * 0.08 + 1.0);
        let mut angles: Vec<f32> = set.iter().map(|s| (s.cy - cy).atan2(s.cx - cx)).collect();
        angles.sort_by(f32::total_cmp);
        let step = std::f32::consts::TAU / n;
        let even = (0..angles.len()).all(|i| {
            let next = if i + 1 < angles.len() {
                angles[i + 1]
            } else {
                angles[0] + std::f32::consts::TAU
            };
            ((next - angles[i]) - step).abs() <= step * 0.15
        });
        if same_r && even {
            let a = Arrangement {
                kind: "round".into(),
                cx: Some((cx * 10.0).round() / 10.0),
                cy: Some((cy * 10.0).round() / 10.0),
                r: Some((r * 10.0).round() / 10.0),
                ..none
            };
            return (
                a,
                format!(
                    "vector.repeat count {} round ({:.1}, {:.1})",
                    set.len(),
                    cx,
                    cy
                ),
            );
        }
    }
    if set.len() >= 4 {
        // A grid: the centres fall on a few distinct rows and columns,
        // evenly stepped.
        let lines = |mut v: Vec<f32>, tol: f32| {
            v.sort_by(f32::total_cmp);
            let mut out: Vec<f32> = Vec::new();
            for x in v {
                if out.last().is_none_or(|l| (x - l).abs() > tol) {
                    out.push(x);
                }
            }
            out
        };
        let size = set[0].area.sqrt();
        let xs = lines(set.iter().map(|s| s.cx).collect(), size * 0.3);
        let ys = lines(set.iter().map(|s| s.cy).collect(), size * 0.3);
        let even = |v: &[f32]| {
            v.len() < 2 || {
                let step = (v[v.len() - 1] - v[0]) / (v.len() - 1) as f32;
                v.windows(2)
                    .all(|p| ((p[1] - p[0]) - step).abs() <= step.abs() * 0.12 + 1.0)
            }
        };
        if xs.len() * ys.len() == set.len()
            && even(&xs)
            && even(&ys)
            && (xs.len() > 1 || ys.len() > 1)
        {
            let step = |v: &[f32]| {
                if v.len() > 1 {
                    (v[v.len() - 1] - v[0]) / (v.len() - 1) as f32
                } else {
                    0.0
                }
            };
            let a = Arrangement {
                kind: "grid".into(),
                rows: Some(ys.len() as u32),
                columns: Some(xs.len() as u32),
                dx: Some((step(&xs) * 10.0).round() / 10.0),
                dy: Some((step(&ys) * 10.0).round() / 10.0),
                ..none
            };
            return (a, format!("vector.grid {} × {}", ys.len(), xs.len()));
        }
    }
    (none, "vector.clone".into())
}

impl Command for RepeatsCmd {
    type Params = RepeatsParams;
    type Output = Repeats;
    fn meta(&self) -> &'static CommandMeta {
        &REPEATS
    }
    fn plan(&self, s: &mut Session<'_>, p: RepeatsParams) -> Result<Plan<Repeats>, CmdError> {
        let pic = Picture {
            doc: p.doc,
            source: p.source,
            rect: p.rect,
            colors: p.colors,
        };
        let (_, _, _, objs) = cut(s, &pic)?;
        let mut all = stats(&objs, p.min_area.unwrap_or(40));
        // The largest first, so each set starts with its clearest copy.
        all.sort_by(|a, b| b.area.total_cmp(&a.area));
        let mut taken = vec![false; all.len()];
        let mut sets = Vec::new();
        for i in 0..all.len() {
            if taken[i] {
                continue;
            }
            let members: Vec<usize> = (i..all.len())
                .filter(|&j| !taken[j] && alike(&all[i], &all[j]))
                .collect();
            if members.len() < 2 {
                continue;
            }
            for &j in &members {
                taken[j] = true;
            }
            let set: Vec<&Stat> = members.iter().map(|&j| &all[j]).collect();
            let (arrangement, how) = arrangement(&set);
            let b = set[0].bounds;
            sets.push(MotifSet {
                color: hex(set[0].rgb),
                objects: set.iter().map(|s| s.id).collect(),
                bounds: Bounds {
                    x: b.0 as i32,
                    y: b.1 as i32,
                    w: b.2.saturating_sub(b.0).max(1),
                    h: b.3.saturating_sub(b.1).max(1),
                },
                arrangement,
                how,
            });
        }
        Ok(Plan::Done(Repeats { sets }))
    }
}

#[cfg(test)]
mod tests {
    use iai_engine::{CommandCall, Engine, HeadlessWorkspace, Policy, Reply, Source, Workspace};
    use serde_json::{Value, json};

    fn run(e: &mut Engine, ws: &mut HeadlessWorkspace, cmd: &str, args: Value) -> Value {
        match e.session(ws).execute(CommandCall::new(cmd, args)) {
            Ok(Reply::Done { result, .. }) => result,
            other => panic!("{cmd}: {other:?}"),
        }
    }

    #[test]
    fn petals_round_a_centre_and_tiles_in_a_grid_are_found() {
        let mut e = Engine::new(crate::pro::cmds::registry(), Source::Test, Policy::all());
        let mut ws = HeadlessWorkspace::new();
        let (w, h) = (400u32, 200u32);
        run(
            &mut e,
            &mut ws,
            "file.new",
            json!({"widthPx": w, "heightPx": h}),
        );
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                let mut c = [255u8, 255, 255];
                // Six red dots round (100, 100), 60 out.
                for k in 0..6 {
                    let a = k as f32 * std::f32::consts::TAU / 6.0;
                    let (dx, dy) = (100.0 + 60.0 * a.cos(), 100.0 + 60.0 * a.sin());
                    if (fx - dx).hypot(fy - dy) < 14.0 {
                        c = [220, 20, 20];
                    }
                }
                // Blue squares, 2 rows × 3 columns, 50 apart.
                for r in 0..2 {
                    for q in 0..3 {
                        let (sx, sy) = (230.0 + q as f32 * 50.0, 60.0 + r as f32 * 50.0);
                        if (fx - sx).abs() < 15.0 && (fy - sy).abs() < 15.0 {
                            c = [20, 40, 200];
                        }
                    }
                }
                rgba.extend_from_slice(&[c[0], c[1], c[2], 255]);
            }
        }
        let canvas = &mut ws.documents_mut()[0].canvas;
        canvas.layer_stack.layers[0].tiles = iai_raster::tile::TileMap::from_rgba(&rgba, w, h);
        canvas.flatten_full();
        let r = run(&mut e, &mut ws, "vector.repeats", json!({}));
        let sets = r["sets"].as_array().cloned().unwrap_or_default();
        let round = sets.iter().find(|s| s["arrangement"]["kind"] == "round");
        let Some(round) = round else { panic!("{r}") };
        assert_eq!(round["objects"].as_array().map(Vec::len), Some(6));
        assert!((round["arrangement"]["cx"].as_f64().unwrap_or(0.0) - 100.0).abs() < 2.0);
        let grid = sets.iter().find(|s| s["arrangement"]["kind"] == "grid");
        let Some(grid) = grid else { panic!("{r}") };
        assert_eq!(grid["arrangement"]["rows"], json!(2));
        assert_eq!(grid["arrangement"]["columns"], json!(3));
        assert!((grid["arrangement"]["dx"].as_f64().unwrap_or(0.0) - 50.0).abs() < 2.0);
    }
}
