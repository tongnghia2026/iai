//! `vector.place_art`: a small, detailed illustration (a cartoon bee, a
//! teacher, a notebook) is not redrawn node by node: the agent has a clean
//! picture of it generated, and this puts it in its place on the redraw,
//! its plain background taken out, as one picture layer «Ảnh ghép · …»
//! that `vector.save` keeps (embedded in the SVG / PDF).

use iai_doc::layer::Layer;
use iai_engine::cmds::common::RectPx;
use iai_engine::{CmdError, Command, CommandMeta, Effect, ErrorCode, Plan, Session, Validate};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::vector_beside::ART_PREFIX;
use super::vector_draw::change;

/// Below this the placed picture is called soft at its printed size.
const SHARP_PPI: f32 = 200.0;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PlaceArtParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The picture file (PNG / JPG / WebP), e.g. one just generated.
    #[schemars(length(min = 1, max = 4096))]
    pub path: String,
    /// Where it goes, on the picture being redrawn (document pixels): the
    /// box around that illustration in the original.
    #[serde(rename = "box")]
    pub area: RectPx,
    /// Its name ("Chú ong"); the layer is called «Ảnh ghép · <name>».
    #[schemars(length(min = 1, max = 100))]
    pub name: String,
    /// Keep the picture's background; by default a plain background (the
    /// colour of its edges: white, a flat tint) is made transparent.
    #[serde(default)]
    pub keep_background: bool,
    /// How far from the edge colour still counts as background, 1 to 120.
    #[serde(default = "tolerance")]
    #[schemars(range(min = 1, max = 120))]
    pub tolerance: u8,
    /// The plain background colour the picture was generated on, "#RRGGBB"
    /// (a key colour far from the art's: magenta, green or cyan). Left
    /// out, it is read off the picture's edges, and a picture whose edges
    /// are not one plain colour is refused.
    pub key: Option<String>,
}

fn tolerance() -> u8 {
    28
}

impl Validate for PlaceArtParams {
    fn validate(&self) -> Result<(), CmdError> {
        if self.area.w == 0 || self.area.h == 0 {
            return Err(CmdError::bad_param(
                "box",
                "a box with a width and a height",
            ));
        }
        if !(1..=120).contains(&self.tolerance) {
            return Err(CmdError::bad_param("tolerance", "1 to 120"));
        }
        if let Some(k) = &self.key {
            iai_engine::cmds::common::parse_color("key", k)?;
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PlacedArt {
    pub layer: u32,
    /// Where it landed (before it moves beside the original).
    pub bounds: RectPx,
    /// The picture's own detail at its printed size, pixels per inch.
    pub ppi: f32,
    /// Detailed enough to print at this size (200 ppi and up: the SVG and
    /// PDF carry the picture at its own pixels); when not, generate it
    /// larger.
    pub sharp_enough: bool,
    /// Share of the picture made transparent as background, 0..1.
    pub background_removed: f32,
    /// How much of the old background's tint the figure's rim still has
    /// (about ΔE): 3 or less is clean, more is a halo of it.
    pub rim_clean: f32,
    /// The background colour taken out.
    pub key: String,
    /// On a redraw sheet: how alike the placed picture's shape is to the
    /// original's in the box (the parts of each that are not paper,
    /// overlap over union), 0..1. Under 0.5 it was drawn another pose or
    /// size: generate it again (plan M4.2).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shape_match: Option<f32>,
}

/// How alike the shape of `art` (`w × h`, at `(x, y)` on the page) is to
/// the picture's ink in the box `a`: overlap over union.
fn shape_match(
    canvas: &crate::core::canvas::Canvas,
    art: &[u8],
    (x, y, w, h): (i32, i32, u32, u32),
    a: RectPx,
) -> Option<f32> {
    let at = super::vector_beside::layout(canvas)?;
    let src = super::vector_trace::source_index(canvas, None).ok()?;
    let page = super::vector_trace::page_pixels(canvas, src);
    let cw = canvas.width;
    let (bx0, by0) = (a.x.max(0) as u32, a.y.max(0) as u32);
    let (bx1, by1) = (
        ((a.x + a.w as i32).max(0) as u32).min(cw),
        ((a.y + a.h as i32).max(0) as u32).min(canvas.height),
    );
    // The paper of the whole picture: a box the part fills has none.
    let paper = crate::core::trace::frames::paper(
        &page,
        cw,
        (
            at.x.max(0) as u32,
            at.y.max(0) as u32,
            ((at.x + at.w as i32).max(1) as u32).min(cw),
            ((at.y + at.h as i32).max(1) as u32).min(canvas.height),
        ),
    );
    let (mut both, mut either) = (0u32, 0u32);
    for py in by0..by1 {
        for px in bx0..bx1 {
            let i = (py as usize * cw as usize + px as usize) * 4;
            let theirs = page.get(i..i + 3).is_some_and(|q| {
                (0..3)
                    .map(|k| (f32::from(q[k]) - f32::from(paper[k])).powi(2))
                    .sum::<f32>()
                    > 40.0 * 40.0
            });
            let (lx, ly) = (px as i32 - x, py as i32 - y);
            let ours = lx >= 0
                && ly >= 0
                && (lx as u32) < w
                && (ly as u32) < h
                && art
                    .get(((ly as u32 * w + lx as u32) * 4 + 3) as usize)
                    .is_some_and(|al| *al >= 128);
            both += u32::from(ours && theirs);
            either += u32::from(ours || theirs);
        }
    }
    (either > 0).then(|| ((both as f32 / either as f32) * 100.0).round() / 100.0)
}

static PLACE_ART: CommandMeta = CommandMeta {
    id: "vector.place_art",
    label_vi: "Ghép hình minh họa",
    label_en: "Place Artwork",
    doc: "Put a picture file (a clean illustration generated for a small, detailed part of the \
          design: a cartoon animal, a person, an object) in its box on the picture being \
          redrawn, as large as fits, centred; its plain background (the colour at its edges) \
          becomes transparent and the empty margin is cut off. One picture layer «Ảnh ghép · \
          name» that joins the drawing and that vector.save embeds in the SVG / PDF. Answers \
          `ppi` at the printed size and `sharpEnough`: when false, generate the picture \
          larger. Not for geometry, gradients or text: those stay vectors. One undo step.",
    effects: &[Effect::Edit, Effect::ReadFiles],
    featured: false,
};

pub struct PlaceArtCmd;

/// What came of taking a plain background out.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Cleared {
    /// Share of the pixels made fully transparent.
    share: f32,
    /// Mean ΔE between the soft rim and the figure next to it.
    rim: f32,
    key: [u8; 3],
}

fn dist(p: [u8; 4], k: [u8; 3]) -> f32 {
    (0..3)
        .map(|c| (f32::from(p[c]) - f32::from(k[c])).powi(2))
        .sum::<f32>()
        .sqrt()
}

/// The pixels round the picture's edge.
fn border(img: &image::RgbaImage) -> Vec<[u8; 4]> {
    let (w, h) = img.dimensions();
    let mut out = Vec::with_capacity(2 * (w + h) as usize);
    for x in 0..w {
        out.push(img.get_pixel(x, 0).0);
        out.push(img.get_pixel(x, h - 1).0);
    }
    for y in 1..h.saturating_sub(1) {
        out.push(img.get_pixel(0, y).0);
        out.push(img.get_pixel(w - 1, y).0);
    }
    out
}

/// The edges' one colour, when 70 % of them or more are within `tol` of it
/// (08/11: the median of the edge said "background" of a figure that filled
/// half the edge).
fn edge_colour(img: &image::RgbaImage, tol: f32) -> Option<[u8; 3]> {
    let edge = border(img);
    // The most common colour, in steps of 8.
    let mut counts: std::collections::HashMap<[u8; 3], (u32, [u32; 3])> =
        std::collections::HashMap::new();
    for p in &edge {
        let q = [p[0] >> 3, p[1] >> 3, p[2] >> 3];
        let e = counts.entry(q).or_insert((0, [0; 3]));
        e.0 += 1;
        for c in 0..3 {
            e.1[c] += u32::from(p[c]);
        }
    }
    let (n, sum) = counts.values().max_by_key(|(n, _)| *n)?;
    let key = [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8];
    let near = edge.iter().filter(|p| dist(**p, key) <= tol).count();
    (near * 10 >= edge.len() * 7).then_some(key)
}

/// The key colour of magenta, green and cyan farthest from the picture's
/// own colours: what to have it generated on.
fn key_for(img: &image::RgbaImage) -> &'static str {
    let keys: [(&str, [u8; 3]); 3] = [
        ("#FF00FF", [255, 0, 255]),
        ("#00FF00", [0, 255, 0]),
        ("#00FFFF", [0, 255, 255]),
    ];
    let step = (img.width() * img.height() / 4000).max(1) as usize;
    let near = |k: [u8; 3]| {
        img.pixels()
            .step_by(step)
            .map(|p| dist(p.0, k))
            .fold(f32::MAX, f32::min)
    };
    keys.iter()
        .max_by(|a, b| near(a.1).total_cmp(&near(b.1)))
        .map_or("#FF00FF", |k| k.0)
}

/// Make the plain background `key` seen from the edges transparent: a
/// flood from the edge (eight ways) through colours within `tol` of it.
/// White inside the figure stays: the flood cannot cross its outline. The
/// figure's rim (two to six pixels in from what was cleared, by its size)
/// is a mix of the figure and the background: each pixel there is taken as
/// P = α·F + (1 − α)·K with F the solid figure nearest it, made that
/// see-through, and has the background's tint taken out
/// (C = (P − (1 − α)·K) / α), so no light or tinted halo is left.
fn clear_background(img: &mut image::RgbaImage, key: [u8; 3], tol: u8) -> Cleared {
    let (w, h) = img.dimensions();
    let (wu, hu) = (w as usize, h as usize);
    if wu == 0 || hu == 0 {
        return Cleared {
            share: 0.0,
            rim: 0.0,
            key,
        };
    }
    let tol = f32::from(tol);
    // How wide the figure's soft rim is: a pixel or two on a small
    // picture, up to six on a large generated one (09/11: the flower's
    // edge went from green to pink over six pixels of a 1264 × 848 JPG,
    // and the "solid figure" three pixels in was still half green).
    let rim = (wu.min(hu) / 150).clamp(2, 6) as u8;
    let deep = rim + 2;
    let reach = i64::from(deep) + 2;
    let at = |x: usize, y: usize| y * wu + x;
    // 1. The flood.
    let mut gone = vec![false; wu * hu];
    let mut seen = vec![false; wu * hu];
    let mut stack: Vec<(usize, usize)> = Vec::new();
    for x in 0..wu {
        stack.push((x, 0));
        stack.push((x, hu - 1));
    }
    for y in 0..hu {
        stack.push((0, y));
        stack.push((wu - 1, y));
    }
    while let Some((x, y)) = stack.pop() {
        let i = at(x, y);
        if seen[i] {
            continue;
        }
        seen[i] = true;
        if dist(img.get_pixel(x as u32, y as u32).0, key) > tol {
            continue;
        }
        gone[i] = true;
        for (dx, dy) in [
            (-1i64, -1i64),
            (0, -1),
            (1, -1),
            (-1, 0),
            (1, 0),
            (-1, 1),
            (0, 1),
            (1, 1),
        ] {
            let (nx, ny) = (x as i64 + dx, y as i64 + dy);
            if nx >= 0 && ny >= 0 && (nx as usize) < wu && (ny as usize) < hu {
                stack.push((nx as usize, ny as usize));
            }
        }
    }
    // 2. How far each pixel is from what was cleared (up to `deep`).
    let mut far = vec![u8::MAX; wu * hu];
    let mut queue = std::collections::VecDeque::new();
    for (i, g) in gone.iter().enumerate() {
        if *g {
            far[i] = 0;
            queue.push_back(i);
        }
    }
    while let Some(i) = queue.pop_front() {
        let d = far[i];
        if d >= deep {
            continue;
        }
        let (x, y) = (i % wu, i / wu);
        for (dx, dy) in [
            (-1i64, -1i64),
            (0, -1),
            (1, -1),
            (-1, 0),
            (1, 0),
            (-1, 1),
            (0, 1),
            (1, 1),
        ] {
            let (nx, ny) = (x as i64 + dx, y as i64 + dy);
            if nx < 0 || ny < 0 || nx as usize >= wu || ny as usize >= hu {
                continue;
            }
            let j = at(nx as usize, ny as usize);
            if far[j] > d + 1 {
                far[j] = d + 1;
                queue.push_back(j);
            }
        }
    }
    let src = img.clone();
    let kf = key.map(f32::from);
    let lab = |p: [f32; 3]| {
        iai_doc::selection::rgb_to_lab(
            p[0].round().clamp(0.0, 255.0) as u8,
            p[1].round().clamp(0.0, 255.0) as u8,
            p[2].round().clamp(0.0, 255.0) as u8,
        )
    };
    let (mut cleared, mut rims) = (0usize, Vec::<f32>::new());
    for y in 0..hu {
        for x in 0..wu {
            let i = at(x, y);
            let p = src.get_pixel(x as u32, y as u32).0;
            if gone[i] {
                img.put_pixel(x as u32, y as u32, image::Rgba([p[0], p[1], p[2], 0]));
                cleared += 1;
                continue;
            }
            if far[i] > rim {
                continue;
            }
            // 3. The rim: the solid figure nearest, a few pixels in.
            let mut figure: Option<(i64, [f32; 3])> = None;
            for dy in -reach..=reach {
                for dx in -reach..=reach {
                    let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                    if nx < 0 || ny < 0 || nx as usize >= wu || ny as usize >= hu {
                        continue;
                    }
                    let j = at(nx as usize, ny as usize);
                    if far[j] < deep {
                        continue;
                    }
                    let d2 = dx * dx + dy * dy;
                    if figure.is_none_or(|(b, _)| d2 < b) {
                        let q = src.get_pixel(nx as u32, ny as u32).0;
                        figure = Some((d2, [q[0], q[1], q[2]].map(f32::from)));
                    }
                }
            }
            let pf = [p[0], p[1], p[2]].map(f32::from);
            // The mix P = α·F + (1 − α)·K for a figure colour F, and how far
            // P lies off it (a pixel that is no mix of the two).
            let fit = |f: [f32; 3]| {
                let fk = [f[0] - kf[0], f[1] - kf[1], f[2] - kf[2]];
                let len2 = fk.iter().map(|v| v * v).sum::<f32>();
                let alpha = if len2 < 1.0 {
                    1.0
                } else {
                    ((pf[0] - kf[0]) * fk[0] + (pf[1] - kf[1]) * fk[1] + (pf[2] - kf[2]) * fk[2])
                        / len2
                }
                .clamp(0.0, 1.0);
                let off = (0..3)
                    .map(|k| (pf[k] - (kf[k] + alpha * fk[k])).powi(2))
                    .sum::<f32>()
                    .sqrt();
                (alpha, off)
            };
            // A line thinner than the rim (a black outline round a white
            // figure on magenta) has no inside of its own: the figure
            // farther in is another colour, and P is no mix of it and the
            // key (10/11 audit: the outline came out α = 0, cleared). Its
            // own colour then: the most solid pixel next to it.
            let line = {
                let mut best: Option<(f32, [f32; 3])> = None;
                for dy in -2i64..=2 {
                    for dx in -2i64..=2 {
                        let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                        if nx < 0 || ny < 0 || nx as usize >= wu || ny as usize >= hu {
                            continue;
                        }
                        if gone[at(nx as usize, ny as usize)] {
                            continue;
                        }
                        let q = src.get_pixel(nx as u32, ny as u32).0;
                        let d = dist(q, key);
                        if best.is_none_or(|(b, _)| d > b) {
                            best = Some((d, [q[0], q[1], q[2]].map(f32::from)));
                        }
                    }
                }
                best.map_or(pf, |(_, c)| c)
            };
            let inside = figure.map(|(_, f)| f);
            let (f, (alpha, _)) = match inside {
                Some(fi) => {
                    let (a1, o1) = fit(fi);
                    let (a2, o2) = fit(line);
                    if o2 + 12.0 < o1 {
                        (line, (a2, o2))
                    } else {
                        (fi, (a1, o1))
                    }
                }
                // A thin figure has no inside here: its own colour.
                None => (line, fit(line)),
            };
            let figure = figure.map(|(d, _)| (d, f));
            if alpha < 0.04 {
                img.put_pixel(x as u32, y as u32, image::Rgba([p[0], p[1], p[2], 0]));
                cleared += 1;
                continue;
            }
            let mixed =
                [0, 1, 2].map(|k| ((pf[k] - (1.0 - alpha) * kf[k]) / alpha).clamp(0.0, 255.0));
            let c = figure.map_or(mixed, |(_, f)| despill(mixed, f, key));
            let a = (f32::from(p[3]) * alpha).round() as u8;
            img.put_pixel(
                x as u32,
                y as u32,
                image::Rgba([
                    c[0].round() as u8,
                    c[1].round() as u8,
                    c[2].round() as u8,
                    a,
                ]),
            );
            // What shows: the rim pixels drawn half solid or more. On a
            // coloured key, how far each leans to the key's own hue (a
            // cartoon's dark outline is no halo: 10/11, the giraffe read
            // 9.8 against its orange inside, and the agent cleared harder
            // till it ate the figure); on white or black, how far it is
            // from the figure inside.
            if alpha >= 0.5 && figure.is_some() {
                let toward = key_lean(c, key);
                match toward {
                    Some(t) => rims.push((t - key_lean(f, key).unwrap_or(0.0).max(0.0)).max(0.0)),
                    None => {
                        let (a, b) = (lab(c), lab(f));
                        rims.push(
                            ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2))
                                .sqrt(),
                        );
                    }
                }
            }
        }
    }
    Cleared {
        share: cleared as f32 / (wu * hu) as f32,
        rim: {
            // The middle of them: a speck in a corner says nothing of the rim.
            rims.sort_by(f32::total_cmp);
            rims.get(rims.len() / 2).copied().unwrap_or(0.0)
        },
        key,
    }
}

/// The key's tint taken out of a rim colour: a generated JPG blurs its
/// colours wider than its light, so the figure's rim keeps a line of the
/// key (09/11, third try: green round the flower, pink round the star) that
/// the mixing above misses. Against the figure `f` inside it, the channels
/// the key is high in are brought down by what they rose above the others;
/// a white or black key has nothing to take out. A dark outline darkens
/// every channel: nothing is taken.
fn despill(c: [f32; 3], f: [f32; 3], key: [u8; 3]) -> [f32; 3] {
    let hi: Vec<usize> = (0..3).filter(|k| key[*k] >= 128).collect();
    let lo: Vec<usize> = (0..3).filter(|k| key[*k] < 128).collect();
    if hi.is_empty() || lo.is_empty() {
        return c;
    }
    let d = |k: usize| c[k] - f[k];
    let top_lo = lo.iter().map(|k| d(*k)).fold(f32::MIN, f32::max);
    let low_hi = hi.iter().map(|k| d(*k)).fold(f32::MAX, f32::min);
    let spill = low_hi - top_lo;
    if spill <= 0.0 {
        return c;
    }
    let mut out = c;
    for k in hi {
        out[k] -= spill;
    }
    out
}

/// How much a colour leans to a coloured key's hue: its channels the key is
/// high in over the highest of the others (positive: tinted with the key),
/// a third of it so a clear halo reads like the ΔE it looks. `None` for a
/// white or black key.
fn key_lean(c: [f32; 3], key: [u8; 3]) -> Option<f32> {
    let hi: Vec<usize> = (0..3).filter(|k| key[*k] >= 128).collect();
    let lo: Vec<usize> = (0..3).filter(|k| key[*k] < 128).collect();
    if hi.is_empty() || lo.is_empty() {
        return None;
    }
    let low_hi = hi.iter().map(|k| c[*k]).fold(f32::MAX, f32::min);
    let top_lo = lo.iter().map(|k| c[*k]).fold(f32::MIN, f32::max);
    Some((low_hi - top_lo) / 3.0)
}

/// The box around what is not transparent.
fn ink_box(img: &image::RgbaImage) -> Option<(u32, u32, u32, u32)> {
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
    for (x, y, p) in img.enumerate_pixels() {
        if p.0[3] > 8 {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
    }
    (x0 <= x1 && y0 <= y1).then(|| (x0, y0, x1 - x0 + 1, y1 - y0 + 1))
}

impl Command for PlaceArtCmd {
    type Params = PlaceArtParams;
    type Output = PlacedArt;
    fn meta(&self) -> &'static CommandMeta {
        &PLACE_ART
    }
    fn plan(&self, s: &mut Session<'_>, p: PlaceArtParams) -> Result<Plan<PlacedArt>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        let path = std::path::Path::new(&p.path);
        let mut img = iai_formats::decode_srgb(path).map_err(|e| {
            CmdError::new(ErrorCode::NotFound, format!("{}: {e}", path.display()))
                .vi(format!("Không mở được ảnh {}", path.display()))
        })?;
        let cleared = if p.keep_background {
            None
        } else {
            let key = match &p.key {
                Some(k) => {
                    let c = iai_engine::cmds::common::parse_color("key", k)?;
                    [c[0], c[1], c[2]]
                }
                None => edge_colour(&img, f32::from(p.tolerance)).ok_or_else(|| {
                    let key = key_for(&img);
                    super::vector_guard::refuse(
                        "background_unclear",
                        &format!(
                            "the picture's edges are not one plain colour: generate it again on \
                             a plain {key} background (or give its background as key)"
                        ),
                        &format!("Nền ảnh không phải một màu: hãy sinh lại trên nền {key}"),
                        serde_json::json!({"key": key}),
                    )
                })?,
            };
            Some(clear_background(&mut img, key, p.tolerance))
        };
        let removed = cleared.map_or(0.0, |c| c.share);
        if let Some((x, y, w, h)) = ink_box(&img)
            && (w, h) != img.dimensions()
        {
            img = image::imageops::crop_imm(&img, x, y, w, h).to_image();
        }
        let (pw, ph) = (img.width().max(1), img.height().max(1));
        let a = p.area;
        let scale = (a.w as f32 / pw as f32).min(a.h as f32 / ph as f32);
        let (sw, sh) = (
            ((pw as f32 * scale).round() as u32).max(1),
            ((ph as f32 * scale).round() as u32).max(1),
        );
        if sw > iai_canvas::canvas::MAX_DIMENSION || sh > iai_canvas::canvas::MAX_DIMENSION {
            return Err(CmdError::new(ErrorCode::TooLarge, "the box is too large"));
        }
        let scaled = if (sw, sh) == (pw, ph) {
            img.clone()
        } else {
            image::imageops::resize(&img, sw, sh, image::imageops::FilterType::Lanczos3)
        };
        // The picture itself, finer than the page, for the files written
        // (plan M0.5b): a 1 MP picture in a 4 cm box prints sharp, where the
        // page's own pixels (160 ppi on the worksheet) would not.
        let fine = {
            let long = pw.max(ph);
            let fine = if long > 4096 {
                let k = 4096.0 / long as f32;
                image::imageops::resize(
                    &img,
                    ((pw as f32 * k).round() as u32).max(1),
                    ((ph as f32 * k).round() as u32).max(1),
                    image::imageops::FilterType::Lanczos3,
                )
            } else {
                img
            };
            let sig = iai_doc::placed_image::pixels_sig(scaled.as_raw(), sw, sh);
            (fine.width() > sw || fine.height() > sh).then(|| {
                std::sync::Arc::new(iai_doc::placed_image::PlacedImage {
                    width: fine.width(),
                    height: fine.height(),
                    rgba: fine.into_raw(),
                    rect: [0.0, 0.0, sw as f32, sh as f32],
                    sig,
                })
            })
        };
        let x =
            a.x.saturating_add(i32::try_from((a.w - sw) / 2).unwrap_or(0));
        let y =
            a.y.saturating_add(i32::try_from((a.h - sh) / 2).unwrap_or(0));
        let name = format!("{ART_PREFIX}{}", p.name);
        let matched = shape_match(s.canvas(Some(doc))?, scaled.as_raw(), (x, y, sw, sh), a);
        let (layer, page_ppi) = change(s, doc, "Ghép hình minh họa", |canvas| {
            let ppi = canvas.metadata.resolution_ppi.max(1.0);
            let (w, h) = (canvas.width, canvas.height);
            // On a redraw sheet it goes straight to the drawing's side (the
            // after-edit move only shifts vector and text layers).
            let dx = super::vector_beside::layout(canvas).map_or(0, |at| at.dx);
            let stack = &mut canvas.layer_stack;
            let idx = stack.add_layer(w, h);
            let slot = stack
                .layers
                .get_mut(idx)
                .ok_or_else(|| CmdError::internal("new layer"))?;
            let id = slot.id;
            let parent = slot.parent_id;
            let mut placed = Layer::from_rgba(id, &name, scaled.into_raw(), sw, sh);
            placed.offset = (x.saturating_add(dx), y);
            placed.parent_id = parent;
            placed.placed = fine;
            *slot = placed;
            Ok((id, ppi))
        })?;
        // The picture's own pixels over the inches it is printed across:
        // the files carry it at its own grain.
        let inches = sw as f32 / page_ppi;
        let ppi = pw.min(4096) as f32 / inches.max(1e-3);
        let ppi = (ppi * 10.0).round() / 10.0;
        s.notice(format!("AI ghép: {}", p.name), format!("Placed {}", p.name));
        Ok(Plan::Done(PlacedArt {
            layer,
            bounds: RectPx { x, y, w: sw, h: sh },
            ppi,
            sharp_enough: ppi >= SHARP_PPI,
            background_removed: (removed * 1000.0).round() / 1000.0,
            rim_clean: cleared.map_or(0.0, |c| (c.rim * 10.0).round() / 10.0),
            key: cleared.map_or_else(String::new, |c| {
                format!("#{:02X}{:02X}{:02X}", c.key[0], c.key[1], c.key[2])
            }),
            shape_match: matched,
        }))
    }
}

// ---- vector.keep ---------------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct KeepParams {
    /// The redraw sheet (see `vector.sheet`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The part of the picture to keep, by the picture's places (as
    /// vector.objects tells them).
    #[serde(rename = "box")]
    pub area: RectPx,
    /// What it is ("Món phở", "Cô giáo"); the layer is «Ảnh giữ · <name>».
    #[schemars(length(min = 1, max = 100))]
    pub name: String,
    /// Keep the box whole; by default its plain background (the colour all
    /// round its edge, when there is one) is made transparent, so it sits
    /// on whatever the drawing has under it.
    #[serde(default)]
    pub keep_background: bool,
    /// Take out the words printed over the photo (a price on a dish), filled
    /// in from the photo around them (the LaMa model when it is here); set
    /// them again as real text over it with vector.text_line (`words` gives
    /// their boxes).
    #[serde(default)]
    pub remove_text: bool,
}

impl Validate for KeepParams {
    fn validate(&self) -> Result<(), CmdError> {
        if self.area.w < 2 || self.area.h < 2 {
            return Err(CmdError::bad_param("box", "a box of 2 × 2 pixels or more"));
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Kept {
    pub layer: u32,
    /// The part kept, on the picture.
    pub bounds: RectPx,
    /// Its detail at the printed size, pixels per inch.
    pub ppi: f32,
    /// Share of the box made transparent as background, 0..1.
    pub background_removed: f32,
    /// The box was widened to take in the whole of a part it cut through.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub grown: bool,
    /// The lines of words taken out of it (`removeText`), by the picture's
    /// places: set each as real text with vector.text_line.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<RectPx>,
}

/// The words in `area` (page pixels) of the objects `objs`, as a hole in an
/// image of `area`'s size (two pixels round each letter), and their lines'
/// boxes.
fn words_hole(
    objs: &crate::core::trace::objects::Objects,
    area: RectPx,
    img: &image::RgbaImage,
) -> (Vec<bool>, Vec<(u32, u32, u32, u32)>) {
    let (w, h) = (area.w as usize, area.h as usize);
    let mut hole = vec![false; w * h];
    let (ax, ay) = (area.x.max(0) as u32, area.y.max(0) as u32);
    let inside = |b: (u32, u32, u32, u32)| {
        b.0 >= ax && b.1 >= ay && b.2 <= ax + area.w && b.3 <= ay + area.h
    };
    let lines: Vec<_> = super::vector_guard::word_lines(objs)
        .into_iter()
        .filter(|l| inside(l.bounds))
        .collect();
    for l in &lines {
        for o in l.ids.iter().filter_map(|i| objs.get(*i)) {
            let b = o.bounds;
            for py in b.1..b.3 {
                for px in b.0..b.2 {
                    let i = py as usize * objs.w as usize + px as usize;
                    if objs.of.get(i) != Some(&o.id) {
                        continue;
                    }
                    for dy in -2i64..=2 {
                        for dx in -2i64..=2 {
                            let (x, y) = (i64::from(px - ax) + dx, i64::from(py - ay) + dy);
                            if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
                                hole[y as usize * w + x as usize] = true;
                            }
                        }
                    }
                }
            }
        }
    }
    // The letters' soft rims are pieces of their own: in each line's box,
    // every pixel near the words' colour goes too.
    for l in &lines {
        let near = |p: &image::Rgba<u8>| {
            (0..3)
                .map(|k| (f32::from(p.0[k]) - f32::from(l.rgb[k])).powi(2))
                .sum::<f32>()
                .sqrt()
                <= 110.0
        };
        let (x0, y0) = (
            l.bounds.0.saturating_sub(ax + 2),
            l.bounds.1.saturating_sub(ay + 2),
        );
        let (x1, y1) = (
            ((l.bounds.2 + 2).saturating_sub(ax) as usize).min(w),
            ((l.bounds.3 + 2).saturating_sub(ay) as usize).min(h),
        );
        for y in y0 as usize..y1 {
            for x in x0 as usize..x1 {
                if img.get_pixel_checked(x as u32, y as u32).is_some_and(near) {
                    for dy in -1i64..=1 {
                        for dx in -1i64..=1 {
                            let (xx, yy) = (x as i64 + dx, y as i64 + dy);
                            if xx >= 0 && yy >= 0 && (xx as usize) < w && (yy as usize) < h {
                                hole[yy as usize * w + xx as usize] = true;
                            }
                        }
                    }
                }
            }
        }
    }
    let boxes = lines
        .iter()
        .map(|l| {
            (
                l.bounds.0 - ax,
                l.bounds.1 - ay,
                l.bounds.2 - ax,
                l.bounds.3 - ay,
            )
        })
        .collect();
    (hole, boxes)
}

/// Fill `hole` in `img` line by line, in pieces about as wide as three
/// times the line is tall: the model works on a square, and a long line
/// squeezed into one comes out a smear (plan M4.1). The LaMa model when it
/// is here, else from the photo round each piece.
fn fill_words(img: &mut image::RgbaImage, hole: &[bool], lines: &[(u32, u32, u32, u32)]) {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let buf: &mut [u8] = img;
    for l in lines {
        let lh = (l.3 - l.1).max(1) as usize;
        let step = (3 * lh).max(48);
        let (y0, y1) = (l.1.saturating_sub(3) as usize, ((l.3 + 3) as usize).min(h));
        let mut x = l.0.saturating_sub(3) as usize;
        let end = ((l.2 + 3) as usize).min(w);
        while x < end {
            let x1 = (x + step).min(end);
            let mut piece = vec![false; w * h];
            let mut any = false;
            for yy in y0..y1 {
                for xx in x..x1 {
                    let i = yy * w + xx;
                    if hole[i] {
                        piece[i] = true;
                        any = true;
                    }
                }
            }
            if any && !iai_ai::lama::inpaint(buf, w, h, &piece) {
                iai_ai::smart_fill::fill(buf, w, h, &piece);
            }
            x = x1;
        }
    }
}

/// The box `a` widened to take in whole the parts it cuts through (a
/// bee's wing, a book's corner: 09/11, boxes given by eye cut them), by a
/// third of its size at most each way. A part counts when it hangs on one
/// mostly in the box, so the next word or a frame passing by stays out.
fn grown(objs: &crate::core::trace::objects::Objects, a: RectPx) -> RectPx {
    let (mut x0, mut y0) = (a.x as f32, a.y as f32);
    let (mut x1, mut y1) = (x0 + a.w as f32, y0 + a.h as f32);
    let (mx, my) = (a.w as f32 * 0.35, a.h as f32 * 0.35);
    let lim = (x0 - mx, y0 - my, x1 + mx, y1 + my);
    let bounds = |o: &crate::core::trace::objects::Object| {
        let b = o.bounds;
        (b.0 as f32, b.1 as f32, b.2 as f32, b.3 as f32)
    };
    for _ in 0..3 {
        let share = |b: (f32, f32, f32, f32), x0: f32, y0: f32, x1: f32, y1: f32| {
            let ix = (b.2.min(x1) - b.0.max(x0)).max(0.0);
            let iy = (b.3.min(y1) - b.1.max(y0)).max(0.0);
            ix * iy / ((b.2 - b.0) * (b.3 - b.1)).max(1.0)
        };
        let mostly_in: Vec<u32> = objs
            .objects
            .iter()
            .filter(|o| share(bounds(o), x0, y0, x1, y1) >= 0.6)
            .map(|o| o.id)
            .collect();
        let mut wider = (x0, y0, x1, y1);
        for o in &objs.objects {
            let b = bounds(o);
            let part = share(b, x0, y0, x1, y1);
            if part <= 0.0 || part >= 0.999 {
                continue;
            }
            if b.0 < lim.0 || b.1 < lim.1 || b.2 > lim.2 || b.3 > lim.3 {
                continue;
            }
            if !o.touches.iter().any(|t| mostly_in.contains(t)) && part < 0.6 {
                continue;
            }
            wider = (
                wider.0.min(b.0),
                wider.1.min(b.1),
                wider.2.max(b.2),
                wider.3.max(b.3),
            );
        }
        if wider == (x0, y0, x1, y1) {
            break;
        }
        (x0, y0, x1, y1) = wider;
    }
    RectPx {
        x: x0.floor() as i32,
        y: y0.floor() as i32,
        w: (x1.ceil() - x0.floor()).max(1.0) as u32,
        h: (y1.ceil() - y0.floor()).max(1.0) as u32,
    }
}

static KEEP: CommandMeta = CommandMeta {
    id: "vector.keep",
    label_vi: "Giữ phần ảnh gốc",
    label_en: "Keep Part of Original",
    doc: "On a redraw sheet: keep a part of the original as it is, in the drawing: a photo of \
          the customer's own food or product, or an illustration whose clean picture could \
          not be generated. Its pixels are copied, at their own resolution, into one picture \
          layer «Ảnh giữ · name» on the drawing's side, its plain background made transparent \
          (`keepBackground` keeps the box whole); vector.save embeds it. `box` by the \
          picture's places; a part it cuts through is taken in whole (`grown`). Never for \
          text, frames, backgrounds or shapes: those are drawn. One undo step.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct KeepCmd;

impl Command for KeepCmd {
    type Params = KeepParams;
    type Output = Kept;
    fn meta(&self) -> &'static CommandMeta {
        &KEEP
    }
    fn plan(&self, s: &mut Session<'_>, p: KeepParams) -> Result<Plan<Kept>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        let objs = if p.keep_background && !p.remove_text {
            None
        } else {
            Some(
                super::vector_draw::cut(
                    s,
                    &super::vector_draw::Picture {
                        doc: Some(doc),
                        ..Default::default()
                    },
                )?
                .3,
            )
        };
        let area = match (&objs, p.keep_background) {
            (Some(objs), false) => grown(objs, p.area),
            _ => p.area,
        };
        let widened = area != p.area;
        let (mut img, x, y, dx, ppi) = {
            let canvas = s.canvas(Some(doc))?;
            let (Some(at), Some(pi)) = (
                super::vector_beside::layout(canvas),
                super::vector_beside::sheet_picture(canvas),
            ) else {
                return Err(CmdError::new(ErrorCode::NotEnabled, "not a redraw sheet")
                    .vi("Chỉ dùng trên tờ vẽ lại (vector.sheet)"));
            };
            let pic = &canvas.layer_stack.layers[pi];
            // The box clamped to the picture, in its own pixels.
            let a = area;
            let x0 = (a.x - at.x).clamp(0, at.w as i32) as u32;
            let y0 = (a.y - at.y).clamp(0, at.h as i32) as u32;
            let x1 = (a.x.saturating_add(a.w as i32) - at.x).clamp(0, at.w as i32) as u32;
            let y1 = (a.y.saturating_add(a.h as i32) - at.y).clamp(0, at.h as i32) as u32;
            if x1 <= x0 + 1 || y1 <= y0 + 1 {
                return Err(
                    CmdError::bad_param("box", "a part of the picture").vi("Hộp nằm ngoài ảnh gốc")
                );
            }
            let (w, h) = (x1 - x0, y1 - y0);
            let out = pic.tiles.extract_region(x0, y0, w, h);
            let img =
                image::RgbaImage::from_raw(w, h, out).ok_or_else(|| CmdError::internal("keep"))?;
            (
                img,
                at.x + x0 as i32,
                at.y + y0 as i32,
                at.dx,
                canvas.metadata.resolution_ppi.max(1.0),
            )
        };
        let (w, h) = img.dimensions();
        let (hole, lines) = match (&objs, p.remove_text) {
            (Some(objs), true) => words_hole(objs, RectPx { x, y, w, h }, &img),
            _ => (Vec::new(), Vec::new()),
        };
        let words: Vec<RectPx> = lines
            .iter()
            .map(|b| RectPx {
                x: x + b.0 as i32,
                y: y + b.1 as i32,
                w: b.2 - b.0,
                h: b.3 - b.1,
            })
            .collect();
        let keep_background = p.keep_background;
        let name = format!("{}{}", super::vector_beside::KEPT_PREFIX, p.name);
        let finish =
            move |s: &mut Session<'_>, mut img: image::RgbaImage| -> Result<Kept, CmdError> {
                let removed = if keep_background {
                    0.0
                } else {
                    match edge_colour(&img, f32::from(tolerance())) {
                        Some(key) => clear_background(&mut img, key, tolerance()).share,
                        None => 0.0,
                    }
                };
                keep_layer(s, doc, img, &name, (x, y, dx), ppi, removed, widened, words)
            };
        if lines.is_empty() {
            return finish(s, img).map(Plan::Done);
        }
        // Taking words out runs the model: on a worker.
        Ok(Plan::Job(iai_engine::Job {
            doc: Some(doc),
            label_vi: "Đang xóa chữ in trên ảnh".into(),
            work: Box::new(move |cx| {
                cx.progress(0.2, "Đang xóa chữ in trên ảnh…");
                fill_words(&mut img, &hole, &lines);
                Ok(Box::new(move |s: &mut Session<'_>| finish(s, img)) as iai_engine::Apply<Kept>)
            }),
        }))
    }
}

/// The kept part `img` as a layer «Ảnh giữ · …» at `(x, y)` on the picture,
/// on the drawing's side (`dx` to the right).
#[allow(clippy::too_many_arguments)]
fn keep_layer(
    s: &mut Session<'_>,
    doc: u32,
    img: image::RgbaImage,
    name: &str,
    (x, y, dx): (i32, i32, i32),
    ppi: f32,
    removed: f32,
    widened: bool,
    words: Vec<RectPx>,
) -> Result<Kept, CmdError> {
    {
        let (w, h) = img.dimensions();
        let layer = change(s, doc, "Giữ phần ảnh gốc", |canvas| {
            let (cw, ch) = (canvas.width, canvas.height);
            let stack = &mut canvas.layer_stack;
            let idx = stack.add_layer(cw, ch);
            let slot = stack
                .layers
                .get_mut(idx)
                .ok_or_else(|| CmdError::internal("new layer"))?;
            let id = slot.id;
            let parent = slot.parent_id;
            let mut kept = Layer::from_rgba(id, name, img.into_raw(), w, h);
            kept.offset = (x.saturating_add(dx), y);
            kept.parent_id = parent;
            *slot = kept;
            Ok(id)
        })?;
        s.notice(format!("Giữ ảnh gốc: {name}"), format!("Kept {name}"));
        Ok(Kept {
            layer,
            bounds: RectPx { x, y, w, h },
            ppi: (ppi * 10.0).round() / 10.0,
            background_removed: (removed * 1000.0).round() / 1000.0,
            grown: widened,
            words,
        })
    }
}

// ---- vector.art_sample ---------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ArtSampleParams {
    /// The redraw sheet (see `vector.sheet`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The illustration's box, by the picture's places.
    #[serde(rename = "box")]
    pub area: RectPx,
    /// What it is, in Vietnamese ("Cô giáo", "Ngôi sao mặt cười").
    #[schemars(length(min = 1, max = 100))]
    pub name: String,
    /// The folder the results go to (the one the SVG is saved in): the
    /// sample is written in its «_ve_lai» folder.
    #[schemars(length(min = 1, max = 4096))]
    pub folder: String,
}
impl Validate for ArtSampleParams {
    fn validate(&self) -> Result<(), CmdError> {
        if self.area.w < 4 || self.area.h < 4 {
            return Err(CmdError::bad_param("box", "a box of 4 × 4 pixels or more"));
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtSample {
    /// The illustration cut from the original, enlarged: give it to the
    /// image assistant.
    pub path: String,
    /// The plain background to have it drawn on (then given to place_art).
    pub key: String,
    /// The frame's shape nearest the box.
    pub aspect: String,
    /// What to tell the image assistant, word for word.
    pub prompt: String,
    /// The call that puts the drawn picture in: fill `path` with it.
    pub then: serde_json::Value,
}

static ART_SAMPLE: CommandMeta = CommandMeta {
    id: "vector.art_sample",
    label_vi: "Mẫu hình minh họa",
    label_en: "Illustration Sample",
    doc: "On a redraw sheet, for an illustration (a person, an animal, a flower, a cartoon \
          object, a star with a face): cut it from the original, enlarged, into \
          <folder>/_ve_lai/, and answer the prompt for the image assistant (image-generator) \
          with the plain key colour and frame to draw it on, and the vector.place_art call \
          that puts the result in its box. Generate a repeated illustration once and place it \
          in every box. Illustrations are never built of circles and boxes.",
    effects: &[Effect::Query, Effect::WriteFiles],
    featured: false,
};

pub struct ArtSampleCmd;

/// The image assistant's frames, by width over height.
const FRAMES: [(&str, f32); 9] = [
    ("1:1", 1.0),
    ("2:3", 2.0 / 3.0),
    ("3:2", 1.5),
    ("3:4", 0.75),
    ("4:3", 4.0 / 3.0),
    ("4:5", 0.8),
    ("5:4", 1.25),
    ("9:16", 9.0 / 16.0),
    ("16:9", 16.0 / 9.0),
];

impl Command for ArtSampleCmd {
    type Params = ArtSampleParams;
    type Output = ArtSample;
    fn meta(&self) -> &'static CommandMeta {
        &ART_SAMPLE
    }
    fn plan(&self, s: &mut Session<'_>, p: ArtSampleParams) -> Result<Plan<ArtSample>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        let img = {
            let canvas = s.canvas(Some(doc))?;
            let (Some(at), Some(pi)) = (
                super::vector_beside::layout(canvas),
                super::vector_beside::sheet_picture(canvas),
            ) else {
                return Err(CmdError::new(ErrorCode::NotEnabled, "not a redraw sheet")
                    .vi("Chỉ dùng trên tờ vẽ lại (vector.sheet)"));
            };
            let pic = &canvas.layer_stack.layers[pi];
            let a = p.area;
            let x0 = (a.x - at.x).clamp(0, at.w as i32) as u32;
            let y0 = (a.y - at.y).clamp(0, at.h as i32) as u32;
            let x1 = (a.x.saturating_add(a.w as i32) - at.x).clamp(0, at.w as i32) as u32;
            let y1 = (a.y.saturating_add(a.h as i32) - at.y).clamp(0, at.h as i32) as u32;
            if x1 <= x0 + 3 || y1 <= y0 + 3 {
                return Err(
                    CmdError::bad_param("box", "a part of the picture").vi("Hộp nằm ngoài ảnh gốc")
                );
            }
            let (w, h) = (x1 - x0, y1 - y0);
            image::RgbaImage::from_raw(w, h, pic.tiles.extract_region(x0, y0, w, h))
                .ok_or_else(|| CmdError::internal("sample"))?
        };
        // Large enough for the assistant to see its details: the long side
        // about 1024, never more than four times.
        let (w, h) = img.dimensions();
        let long = w.max(h) as f32;
        let scale = (1024.0 / long).clamp(1.0, 4.0);
        let img = if scale > 1.0 {
            image::imageops::resize(
                &img,
                (w as f32 * scale).round() as u32,
                (h as f32 * scale).round() as u32,
                image::imageops::FilterType::Lanczos3,
            )
        } else {
            img
        };
        let key = key_for(&img);
        let ratio = w as f32 / h as f32;
        let aspect = FRAMES
            .iter()
            .min_by(|a, b| {
                (a.1.ln() - ratio.ln())
                    .abs()
                    .total_cmp(&(b.1.ln() - ratio.ln()).abs())
            })
            .map_or("1:1", |f| f.0);
        let dir = std::path::Path::new(&p.folder).join("_ve_lai");
        std::fs::create_dir_all(&dir).map_err(|e| {
            CmdError::new(ErrorCode::Io, format!("{}: {e}", dir.display()))
                .vi("Không tạo được thư mục mẫu")
        })?;
        let file: String = p
            .name
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { '_' })
            .collect();
        let path = dir.join(format!("mau_{file}.png"));
        img.save(&path).map_err(|e| {
            CmdError::new(ErrorCode::Io, format!("{}: {e}", path.display()))
                .vi("Không ghi được ảnh mẫu")
        })?;
        let key_name = match key {
            "#00FF00" => "xanh lá #00FF00",
            "#00FFFF" => "xanh lơ #00FFFF",
            _ => "hồng sen #FF00FF",
        };
        let prompt = format!(
            "Vẽ lại hình «{name}» trong ảnh {path} (đưa ảnh này vào ImagePaths): đúng dáng, tư \
             thế, số lượng chi tiết và màu như ảnh, nét sạch sắc, kiểu minh họa phẳng như ảnh. \
             Nền một màu {key_name} trơn phủ kín khung, không bóng đổ xuống nền, không viền \
             trắng, không chữ, không thêm vật gì. Khung {aspect}, hình lớn và nằm TRỌN trong \
             khung, chừa lề nhỏ quanh hình, không chi tiết nào (tai, sừng, đuôi) chạm \
             mép khung.",
            name = p.name,
            path = path.display(),
        );
        Ok(Plan::Done(ArtSample {
            path: path.display().to_string(),
            key: key.to_string(),
            aspect: aspect.to_string(),
            prompt,
            then: serde_json::json!({"command": "vector.place_art", "args": {
                "doc": doc, "path": "<the picture image-generator made>",
                "box": {"x": p.area.x, "y": p.area.y, "w": p.area.w, "h": p.area.h},
                "name": p.name, "key": key}}),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_white_background_goes_and_the_figure_stays() {
        let mut img = image::RgbaImage::from_pixel(40, 40, image::Rgba([255, 255, 255, 255]));
        for y in 10..30 {
            for x in 10..30 {
                img.put_pixel(x, y, image::Rgba([200, 40, 40, 255]));
            }
        }
        // A white hole inside the figure is not background: no way in from
        // the edge.
        img.put_pixel(20, 20, image::Rgba([255, 255, 255, 255]));
        let key = edge_colour(&img, 28.0).unwrap();
        let share = clear_background(&mut img, key, 28).share;
        assert!(share > 0.7, "{share}");
        assert_eq!(img.get_pixel(0, 0).0[3], 0);
        assert_eq!(img.get_pixel(15, 15).0[3], 255);
        assert_eq!(img.get_pixel(20, 20).0[3], 255);
        assert_eq!(ink_box(&img), Some((10, 10, 20, 20)));
    }

    /// A dark logo drawn smooth on white: its edge pixels are part white.
    fn smooth_dark_disc() -> image::RgbaImage {
        let mut img = image::RgbaImage::from_pixel(60, 60, image::Rgba([255, 255, 255, 255]));
        let ink = [30.0f32, 40.0, 90.0];
        for y in 0..60 {
            for x in 0..60 {
                let d = ((x as f32 - 30.0).powi(2) + (y as f32 - 30.0).powi(2)).sqrt();
                let cover = (18.0 - d + 0.5).clamp(0.0, 1.0);
                let c = |k: usize| (ink[k] * cover + 255.0 * (1.0 - cover)).round() as u8;
                img.put_pixel(x, y, image::Rgba([c(0), c(1), c(2), 255]));
            }
        }
        img
    }

    #[test]
    fn a_smooth_edge_is_not_left_light() {
        let mut img = smooth_dark_disc();
        let key = edge_colour(&img, 28.0).unwrap();
        let c = clear_background(&mut img, key, 28);
        assert!(c.rim <= 6.0, "{c:?}");
        // No light ring: every pixel kept partly is about the ink's colour.
        for p in img.pixels().filter(|p| p.0[3] > 40 && p.0[3] < 250) {
            assert!(p.0[0] < 110 && p.0[2] < 170, "{:?}", p.0);
        }
    }

    /// 10/11 audit: a black outline thinner than the rim round a white
    /// figure on magenta is no mix of the white inside and the key: it was
    /// cleared (α = 0). It stays, solid and black.
    #[test]
    fn a_thin_black_outline_round_a_white_figure_stays() {
        let mut img = image::RgbaImage::from_pixel(400, 400, image::Rgba([255, 0, 255, 255]));
        for y in 100..300u32 {
            for x in 100..300u32 {
                let edge = x < 102 || x >= 298 || y < 102 || y >= 298;
                let c = if edge {
                    [20, 20, 20, 255]
                } else {
                    [250, 250, 250, 255]
                };
                img.put_pixel(x, y, image::Rgba(c));
            }
        }
        clear_background(&mut img, [255, 0, 255], 28);
        for (x, y) in [(100, 200), (101, 200), (200, 100), (299, 200), (200, 298)] {
            let p = img.get_pixel(x, y).0;
            assert!(p[3] >= 230, "({x}, {y}) {p:?}");
            assert!(p[0] < 80 && p[1] < 80 && p[2] < 80, "({x}, {y}) {p:?}");
        }
        assert_eq!(img.get_pixel(200, 200).0[3], 255);
        assert_eq!(img.get_pixel(50, 50).0[3], 0);
    }

    #[test]
    fn a_figure_on_magenta_keeps_its_white_shirt_at_the_edge() {
        let mut img = image::RgbaImage::from_pixel(50, 50, image::Rgba([255, 0, 255, 255]));
        // A white shirt touching the bottom edge, under a face.
        for y in 30..50 {
            for x in 10..40 {
                img.put_pixel(x, y, image::Rgba([250, 250, 250, 255]));
            }
        }
        for y in 10..30 {
            for x in 18..32 {
                img.put_pixel(x, y, image::Rgba([230, 180, 150, 255]));
            }
        }
        let key = edge_colour(&img, 28.0).unwrap();
        assert_eq!(key, [255, 0, 255]);
        clear_background(&mut img, key, 28);
        assert_eq!(img.get_pixel(25, 49).0[3], 255);
        assert_eq!(img.get_pixel(25, 15).0[3], 255);
        assert_eq!(img.get_pixel(2, 2).0[3], 0);
    }

    /// 09/11 (third try): a generated JPG's colours blur wider than its
    /// light, so the figure's rim is tinted with the key well inside the
    /// first pixels; the flower came out ringed in green (ΔE 22) and the
    /// agent threw it away. A wide rim, tinted, is cleared to the figure's
    /// own colour.
    #[test]
    fn a_jpg_rim_tinted_with_the_key_comes_out_clean() {
        let (k, f) = ([0.0f32, 255.0, 0.0], [248.0f32, 188.0, 184.0]);
        // The size of the generated flower (848 px high).
        let mut img = image::RgbaImage::new(900, 900);
        for (x, y, p) in img.enumerate_pixels_mut() {
            let d = ((x as f32 - 450.0).powi(2) + (y as f32 - 450.0).powi(2)).sqrt();
            // Six pixels from the key to the figure, and the colour's own
            // blur: half-way and in, still a tint of green.
            let cover = ((400.0 - d) / 6.0 + 0.5).clamp(0.0, 1.0);
            let tint = if cover > 0.3 && cover < 1.0 {
                28.0 * (1.0 - cover) / 0.7
            } else {
                0.0
            };
            let c = |i: usize| f[i] * cover + k[i] * (1.0 - cover);
            *p = image::Rgba([
                c(0).round() as u8,
                (c(1) + tint).min(255.0).round() as u8,
                c(2).round() as u8,
                255,
            ]);
        }
        let c = clear_background(&mut img, [0, 255, 0], 28);
        assert!(c.rim <= 6.0, "{c:?}");
        for p in img.pixels().filter(|p| p.0[3] >= 128) {
            assert!(f32::from(p.0[1]) - 188.0 <= 12.0, "a green rim: {:?}", p.0);
        }
    }

    /// A cartoon on cyan: orange inside a dark outline. Cleared, its rim is
    /// the outline, not a halo (10/11, the giraffe read 9.8).
    #[test]
    fn a_dark_outline_is_no_halo() {
        let mut img = image::RgbaImage::from_pixel(900, 900, image::Rgba([0, 255, 255, 255]));
        for (x, y, p) in img.enumerate_pixels_mut() {
            let d = ((x as f32 - 450.0).powi(2) + (y as f32 - 450.0).powi(2)).sqrt();
            if d < 380.0 {
                *p = image::Rgba([240, 170, 30, 255]);
            } else if d < 392.0 {
                *p = image::Rgba([70, 40, 25, 255]);
            }
        }
        let c = clear_background(&mut img, [0, 255, 255], 28);
        assert!(c.rim <= 3.0, "{c:?}");
    }

    /// A real generated picture cleared, laid on white and saved:
    /// `IAI_ART_SAMPLE=<jpg> IAI_ART_KEY=#00FF00 IAI_ART_OUT=<png>`.
    #[test]
    #[ignore]
    fn a_generated_picture_is_cleared_cleanly() {
        let (Ok(path), Ok(key), Ok(out)) = (
            std::env::var("IAI_ART_SAMPLE"),
            std::env::var("IAI_ART_KEY"),
            std::env::var("IAI_ART_OUT"),
        ) else {
            return;
        };
        let mut img = iai_formats::decode_rgba_limited(std::path::Path::new(&path)).unwrap();
        let k = iai_engine::cmds::common::parse_color("key", &key).unwrap();
        let c = clear_background(&mut img, [k[0], k[1], k[2]], tolerance());
        println!("{c:?}");
        let mut white = image::RgbaImage::from_pixel(
            img.width(),
            img.height(),
            image::Rgba([255, 255, 255, 255]),
        );
        image::imageops::overlay(&mut white, &img, 0, 0);
        white.save(out).unwrap();
    }

    #[test]
    fn edges_of_many_colours_are_refused() {
        let mut img = image::RgbaImage::new(40, 40);
        for (x, y, p) in img.enumerate_pixels_mut() {
            *p = image::Rgba([(x * 6) as u8, (y * 6) as u8, 128, 255]);
        }
        assert_eq!(edge_colour(&img, 28.0), None);
        assert!(["#FF00FF", "#00FF00", "#00FFFF"].contains(&key_for(&img)));
    }

    /// 09/11 (second try): keeping a part took three commands and the copy
    /// stayed over the picture. One command, on the drawing.
    #[test]
    fn a_part_kept_lands_on_the_drawing_without_its_white() {
        use iai_engine::{
            CommandCall, Engine, HeadlessWorkspace, Policy, Reply, Source, Workspace,
        };
        use serde_json::json;
        let mut e = Engine::new(crate::pro::cmds::registry(), Source::Agent, Policy::agent());
        let mut ws = HeadlessWorkspace::new();
        let mut run = |ws: &mut HeadlessWorkspace, cmd: &str, args: serde_json::Value| match e
            .session(ws)
            .execute(CommandCall::new(cmd, args))
        {
            Ok(Reply::Done { result, .. }) => result,
            other => panic!("{cmd}: {other:?}"),
        };
        run(
            &mut ws,
            "file.new",
            json!({"widthPx": 200, "heightPx": 100}),
        );
        run(
            &mut ws,
            "select.rect",
            json!({"rect": {"x": 40, "y": 20, "w": 60, "h": 60}}),
        );
        run(&mut ws, "edit.fill", json!({"color": "#D02020"}));
        run(&mut ws, "select.none", json!({}));
        let sheet = run(&mut ws, "vector.sheet", json!({}));
        let doc = sheet["doc"].as_u64().unwrap_or(0);
        let (px, py, dx) = (
            sheet["picture"]["x"].as_i64().unwrap_or(0),
            sheet["picture"]["y"].as_i64().unwrap_or(0),
            sheet["vectorX"].as_i64().unwrap_or(0),
        );
        let k = run(
            &mut ws,
            "vector.keep",
            json!({"doc": doc, "box": {"x": px + 30, "y": py + 10, "w": 80, "h": 80},
                "name": "Hộp đỏ"}),
        );
        assert!(k["backgroundRemoved"].as_f64().unwrap_or(0.0) > 0.3, "{k}");
        let d = ws
            .documents()
            .iter()
            .find(|d| u64::from(d.id.0) == doc)
            .unwrap();
        let l = d
            .canvas
            .layer_stack
            .layers
            .iter()
            .find(|l| l.name == "Ảnh giữ · Hộp đỏ")
            .unwrap();
        assert!(super::super::vector_beside::in_drawing(&d.canvas, l.id));
        let (x0, ..) = l.tiles.content_bounds().unwrap();
        assert_eq!(i64::from(l.offset.0) + i64::from(x0), px + 40 + dx);
    }

    /// A large generated picture placed in a small box: the layer shows it
    /// at the page's pixels, the SVG carries all of it (plan M0.5b), and
    /// painted over, the layer is written as it is.
    #[test]
    fn a_placed_picture_is_written_at_its_own_pixels() {
        use iai_engine::{
            CommandCall, Engine, HeadlessWorkspace, Policy, Reply, Source, Workspace,
        };
        use serde_json::json;
        let dir = std::env::temp_dir().join(format!("iai_placed_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let art = dir.join("art.png");
        let mut img = image::RgbaImage::from_pixel(600, 600, image::Rgba([255, 0, 255, 255]));
        for y in 100..500 {
            for x in 100..500 {
                img.put_pixel(x, y, image::Rgba([20, 120, 220, 255]));
            }
        }
        img.save(&art).unwrap();
        let mut e = Engine::new(crate::pro::cmds::registry(), Source::Agent, Policy::agent());
        let mut ws = HeadlessWorkspace::new();
        let mut run = |ws: &mut HeadlessWorkspace, cmd: &str, args: serde_json::Value| match e
            .session(ws)
            .execute(CommandCall::new(cmd, args))
        {
            Ok(Reply::Done { result, .. }) => result,
            other => panic!("{cmd}: {other:?}"),
        };
        run(
            &mut ws,
            "file.new",
            json!({"widthPx": 200, "heightPx": 200}),
        );
        let out = run(
            &mut ws,
            "vector.place_art",
            json!({"path": art.display().to_string(), "box": {"x": 50, "y": 50, "w": 40, "h": 40},
                "name": "Ô xanh", "key": "#FF00FF"}),
        );
        assert!(out["ppi"].as_f64().unwrap_or(0.0) > 500.0, "{out}");
        let d = &ws.documents()[0];
        let l = d
            .canvas
            .layer_stack
            .layers
            .iter()
            .find(|l| l.name.ends_with("Ô xanh"))
            .unwrap();
        let p = l.placed.as_deref().expect("placed");
        assert_eq!((p.width, p.height), (400, 400));
        assert!(p.still_in(l));
        let svg = iai_formats::svg::build_svg(&d.canvas).unwrap();
        // A 400 px PNG is far longer than a 40 px one.
        let longest = svg
            .split("base64,")
            .skip(1)
            .map(|t| t.split('"').next().unwrap_or("").len())
            .max()
            .unwrap_or(0);
        assert!(longest > 2000, "{longest}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Placed on a redraw sheet and saved: the SVG still carries the
    /// picture at its own pixels (09/11, the giraffe came out at the page's
    /// 242 px: the save's cut to the drawing rewrote the layer).
    #[test]
    fn a_picture_placed_on_a_sheet_is_saved_at_its_own_pixels() {
        use iai_engine::{CommandCall, Engine, HeadlessWorkspace, Policy, Reply, Source};
        use serde_json::json;
        let dir = std::env::temp_dir().join(format!("iai_sheet_placed_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let art = dir.join("art.png");
        let mut img = image::RgbaImage::from_pixel(600, 600, image::Rgba([255, 0, 255, 255]));
        for y in 100..500 {
            for x in 100..500 {
                img.put_pixel(
                    x,
                    y,
                    image::Rgba([(x % 256) as u8, (y % 256) as u8, 120, 255]),
                );
            }
        }
        img.save(&art).unwrap();
        let mut e = Engine::new(crate::pro::cmds::registry(), Source::Agent, Policy::agent());
        let mut ws = HeadlessWorkspace::new();
        let mut run = |ws: &mut HeadlessWorkspace, cmd: &str, args: serde_json::Value| match e
            .session(ws)
            .execute(CommandCall::new(cmd, args))
        {
            Ok(Reply::Done { result, .. }) => result,
            other => panic!("{cmd}: {other:?}"),
        };
        run(
            &mut ws,
            "file.new",
            json!({"widthPx": 200, "heightPx": 160}),
        );
        run(
            &mut ws,
            "select.rect",
            json!({"rect": {"x": 50, "y": 40, "w": 60, "h": 60}}),
        );
        run(&mut ws, "edit.fill", json!({"color": "#1E5AC8"}));
        run(&mut ws, "select.none", json!({}));
        let sheet = run(&mut ws, "vector.sheet", json!({}));
        let doc = sheet["doc"].as_u64().unwrap_or(0);
        let (px, py) = (
            sheet["picture"]["x"].as_i64().unwrap_or(0),
            sheet["picture"]["y"].as_i64().unwrap_or(0),
        );
        run(
            &mut ws,
            "vector.place_art",
            json!({"doc": doc, "path": art.display().to_string(),
                "box": {"x": px + 50, "y": py + 40, "w": 60, "h": 60}, "name": "Hình", "key": "#FF00FF"}),
        );
        let svg = dir.join("out.svg");
        run(
            &mut ws,
            "vector.save",
            json!({"doc": doc, "path": svg.display().to_string()}),
        );
        let text = std::fs::read_to_string(&svg).unwrap();
        let longest = text
            .split("base64,")
            .skip(1)
            .map(|t| t.split('"').next().unwrap_or("").len())
            .max()
            .unwrap_or(0);
        assert!(
            longest > 20_000,
            "the picture went at the page's pixels: {longest}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A placed picture made five times larger is drawn from its own
    /// pixels: fine detail the page's pixels had lost shows again, and the
    /// files still carry it (10/11: the giraffe made larger came out soft).
    #[test]
    fn a_placed_picture_scaled_up_stays_sharp() {
        use iai_engine::{
            CommandCall, Engine, HeadlessWorkspace, Policy, Reply, Source, Workspace,
        };
        use serde_json::json;
        let dir = std::env::temp_dir().join(format!("iai_placed_scale_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let art = dir.join("art.png");
        // Stripes 4 px wide: at a tenth of the size, a flat grey.
        let mut img = image::RgbaImage::from_pixel(440, 440, image::Rgba([255, 0, 255, 255]));
        for y in 20..420 {
            for x in 20..420 {
                let c = if (x / 4) % 2 == 0 { 20 } else { 235 };
                img.put_pixel(x, y, image::Rgba([c, c, c, 255]));
            }
        }
        img.save(&art).unwrap();
        let mut e = Engine::new(crate::pro::cmds::registry(), Source::Agent, Policy::agent());
        let mut ws = HeadlessWorkspace::new();
        let mut run = |ws: &mut HeadlessWorkspace, cmd: &str, args: serde_json::Value| match e
            .session(ws)
            .execute(CommandCall::new(cmd, args))
        {
            Ok(Reply::Done { result, .. }) => result,
            other => panic!("{cmd}: {other:?}"),
        };
        run(
            &mut ws,
            "file.new",
            json!({"widthPx": 400, "heightPx": 400}),
        );
        let placed = run(
            &mut ws,
            "vector.place_art",
            json!({"path": art.display().to_string(), "box": {"x": 20, "y": 20, "w": 40, "h": 40},
                "name": "Sọc", "key": "#FF00FF"}),
        );
        let layer = placed["layer"].as_u64().unwrap();
        let b = &placed["bounds"];
        let (x, y, w, h) = (
            b["x"].as_f64().unwrap(),
            b["y"].as_f64().unwrap(),
            b["w"].as_f64().unwrap(),
            b["h"].as_f64().unwrap(),
        );
        run(
            &mut ws,
            "layer.free_transform",
            json!({"layers": [layer], "bounds": [x, y, x + w, y + h], "pivot": [x, y],
                "scaleX": 5.0, "scaleY": 5.0, "angle": 0.0, "dx": 0.0, "dy": 0.0,
                "resample": "bilinear"}),
        );
        let d = &ws.documents()[0];
        let l = d
            .canvas
            .layer_stack
            .layers
            .iter()
            .find(|l| u64::from(l.id) == layer)
            .unwrap();
        let px = l.flatten_tiles();
        let (lw, lh) = (l.width as usize, l.height as usize);
        // The middle row: dark and light stripes, not one grey.
        let row = lh / 2;
        let (mut dark, mut light) = (0, 0);
        for x in 0..lw {
            let v = px[(row * lw + x) * 4];
            if px[(row * lw + x) * 4 + 3] > 200 {
                dark += usize::from(v < 70);
                light += usize::from(v > 185);
            }
        }
        assert!(
            dark > lw / 5 && light > lw / 5,
            "soft: {dark} dark, {light} light of {lw}"
        );
        let p = l.placed.as_deref().expect("still carries its picture");
        assert!(p.still_in(l));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 10/11 audit: a placed picture turned, then scaled, no longer carries
    /// its upright picture (the files would show it unturned).
    #[test]
    fn a_placed_picture_turned_then_scaled_is_not_put_back_upright() {
        use iai_engine::{
            CommandCall, Engine, HeadlessWorkspace, Policy, Reply, Source, Workspace,
        };
        use serde_json::json;
        let dir = std::env::temp_dir().join(format!("iai_placed_turn_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let art = dir.join("art.png");
        let mut img = image::RgbaImage::from_pixel(200, 200, image::Rgba([255, 0, 255, 255]));
        for y in 20..180 {
            for x in 20..180 {
                img.put_pixel(x, y, image::Rgba([40, 90, 200, 255]));
            }
        }
        img.save(&art).unwrap();
        let mut e = Engine::new(crate::pro::cmds::registry(), Source::Agent, Policy::agent());
        let mut ws = HeadlessWorkspace::new();
        let mut run = |ws: &mut HeadlessWorkspace, cmd: &str, args: serde_json::Value| match e
            .session(ws)
            .execute(CommandCall::new(cmd, args))
        {
            Ok(Reply::Done { result, .. }) => result,
            other => panic!("{cmd}: {other:?}"),
        };
        run(
            &mut ws,
            "file.new",
            json!({"widthPx": 400, "heightPx": 400}),
        );
        let placed = run(
            &mut ws,
            "vector.place_art",
            json!({"path": art.display().to_string(), "box": {"x": 100, "y": 100, "w": 100, "h": 100},
                "name": "Ô", "key": "#FF00FF"}),
        );
        let layer = placed["layer"].as_u64().unwrap();
        let bounds = |ws: &HeadlessWorkspace| {
            let l = ws.documents()[0]
                .canvas
                .layer_stack
                .layers
                .iter()
                .find(|l| u64::from(l.id) == layer)
                .unwrap()
                .clone();
            let (x, y) = (f64::from(l.offset.0), f64::from(l.offset.1));
            [x, y, x + f64::from(l.width), y + f64::from(l.height)]
        };
        let b = bounds(&ws);
        run(
            &mut ws,
            "layer.free_transform",
            json!({"layers": [layer], "bounds": b, "pivot": [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0],
                "scaleX": 1.0, "scaleY": 1.0, "angle": 30.0, "dx": 0.0, "dy": 0.0,
                "resample": "bilinear"}),
        );
        let b = bounds(&ws);
        run(
            &mut ws,
            "layer.free_transform",
            json!({"layers": [layer], "bounds": b, "pivot": [b[0], b[1]],
                "scaleX": 1.5, "scaleY": 1.5, "angle": 0.0, "dx": 0.0, "dy": 0.0,
                "resample": "bilinear"}),
        );
        let d = &ws.documents()[0];
        let l = d
            .canvas
            .layer_stack
            .layers
            .iter()
            .find(|l| u64::from(l.id) == layer)
            .unwrap();
        assert!(
            l.placed.as_deref().is_none_or(|p| !p.still_in(l)),
            "a turned picture carries its upright one"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A picture of the same shape as the original part matches it; one of
    /// another shape does not (plan M4.2).
    #[test]
    fn a_placed_picture_is_matched_against_the_part_it_redraws() {
        use iai_engine::{CommandCall, Engine, HeadlessWorkspace, Policy, Reply, Source};
        use serde_json::json;
        let dir = std::env::temp_dir().join(format!("iai_shape_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let picture = |name: &str, x0: u32, x1: u32, y0: u32, y1: u32| {
            let mut img = image::RgbaImage::from_pixel(200, 200, image::Rgba([255, 0, 255, 255]));
            for y in y0..y1 {
                for x in x0..x1 {
                    img.put_pixel(x, y, image::Rgba([30, 90, 200, 255]));
                }
            }
            // A margin of key colour round it all, so the box is the art's.
            img.put_pixel(0, 0, image::Rgba([255, 0, 255, 255]));
            let path = dir.join(name);
            img.save(&path).unwrap();
            path.display().to_string()
        };
        let square = picture("square.png", 20, 180, 20, 180);
        let bar = picture("bar.png", 20, 180, 90, 110);
        let mut e = Engine::new(crate::pro::cmds::registry(), Source::Agent, Policy::agent());
        let mut ws = HeadlessWorkspace::new();
        let mut run = |ws: &mut HeadlessWorkspace, cmd: &str, args: serde_json::Value| match e
            .session(ws)
            .execute(CommandCall::new(cmd, args))
        {
            Ok(Reply::Done { result, .. }) => result,
            other => panic!("{cmd}: {other:?}"),
        };
        run(
            &mut ws,
            "file.new",
            json!({"widthPx": 200, "heightPx": 160}),
        );
        run(
            &mut ws,
            "select.rect",
            json!({"rect": {"x": 50, "y": 40, "w": 60, "h": 60}}),
        );
        run(&mut ws, "edit.fill", json!({"color": "#1E5AC8"}));
        run(&mut ws, "select.none", json!({}));
        let sheet = run(&mut ws, "vector.sheet", json!({}));
        let doc = sheet["doc"].as_u64().unwrap_or(0);
        let (px, py) = (
            sheet["picture"]["x"].as_i64().unwrap_or(0),
            sheet["picture"]["y"].as_i64().unwrap_or(0),
        );
        let place = |ws: &mut HeadlessWorkspace,
                     run: &mut dyn FnMut(
            &mut HeadlessWorkspace,
            &str,
            serde_json::Value,
        ) -> serde_json::Value,
                     path: &str| {
            run(
                ws,
                "vector.place_art",
                json!({"doc": doc, "path": path, "box": {"x": px + 50, "y": py + 40, "w": 60, "h": 60},
                    "name": "Hình", "key": "#FF00FF"}),
            )
        };
        let same = place(&mut ws, &mut run, &square);
        assert!(same["shapeMatch"].as_f64().unwrap_or(0.0) >= 0.8, "{same}");
        let other = place(&mut ws, &mut run, &bar);
        assert!(other["shapeMatch"].as_f64().unwrap_or(1.0) < 0.6, "{other}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A price printed over a photo: taken out (filled from round it), its
    /// line's box given to set it again as text.
    #[test]
    fn words_printed_on_a_photo_are_taken_out() {
        use iai_engine::{
            CommandCall, Engine, HeadlessWorkspace, Policy, Reply, Source, Workspace,
        };
        use serde_json::json;
        let mut e = Engine::new(crate::pro::cmds::registry(), Source::Agent, Policy::agent());
        let mut ws = HeadlessWorkspace::new();
        let mut run = |ws: &mut HeadlessWorkspace, cmd: &str, args: serde_json::Value| match e
            .session(ws)
            .execute(CommandCall::new(cmd, args))
        {
            Ok(Reply::Done { result, .. }) => result,
            other => panic!("{cmd}: {other:?}"),
        };
        run(
            &mut ws,
            "file.new",
            json!({"widthPx": 300, "heightPx": 160}),
        );
        run(
            &mut ws,
            "select.rect",
            json!({"rect": {"x": 20, "y": 20, "w": 260, "h": 120}}),
        );
        run(&mut ws, "edit.fill", json!({"color": "#C08040"}));
        run(&mut ws, "select.none", json!({}));
        run(
            &mut ws,
            "text.add",
            json!({"text": "GIA 50K", "x": 60, "y": 60, "sizePx": 36, "font": "Arial",
                "color": "#F8E020"}),
        );
        run(&mut ws, "layer.flatten", json!({}));
        let sheet = run(&mut ws, "vector.sheet", json!({}));
        let doc = sheet["doc"].as_u64().unwrap_or(0);
        let (px, py) = (
            sheet["picture"]["x"].as_i64().unwrap_or(0),
            sheet["picture"]["y"].as_i64().unwrap_or(0),
        );
        let k = run(
            &mut ws,
            "vector.keep",
            json!({"doc": doc, "box": {"x": px + 20, "y": py + 20, "w": 260, "h": 120},
                "name": "Món", "removeText": true, "keepBackground": true}),
        );
        let words = k["words"].as_array().cloned().unwrap_or_default();
        assert_eq!(words.len(), 1, "{k}");
        // No yellow letters left in the kept part. (White words, of the
        // paper's own colour, are not found as letters: a limit.)
        let d = ws
            .documents()
            .iter()
            .find(|d| u64::from(d.id.0) == doc)
            .unwrap();
        let l = d
            .canvas
            .layer_stack
            .layers
            .iter()
            .find(|l| l.name.ends_with("Món"))
            .unwrap();
        let yellow = l
            .flatten_tiles()
            .chunks_exact(4)
            .filter(|p| p[0] > 220 && p[1] > 200 && p[2] < 90 && p[3] > 0)
            .count();
        // Of some two thousand: a speck or two of a rim may stay.
        assert!(yellow < 60, "{yellow} yellow pixels left");
    }

    /// 09/11 (third try): a box given by eye cut the bee's wing off. The
    /// part hanging on the figure is taken in; a word beside it is not.
    #[test]
    fn a_part_cut_through_is_kept_whole() {
        use iai_engine::{CommandCall, Engine, HeadlessWorkspace, Policy, Reply, Source};
        use serde_json::json;
        let mut e = Engine::new(crate::pro::cmds::registry(), Source::Agent, Policy::agent());
        let mut ws = HeadlessWorkspace::new();
        let mut run = |ws: &mut HeadlessWorkspace, cmd: &str, args: serde_json::Value| match e
            .session(ws)
            .execute(CommandCall::new(cmd, args))
        {
            Ok(Reply::Done { result, .. }) => result,
            other => panic!("{cmd}: {other:?}"),
        };
        run(
            &mut ws,
            "file.new",
            json!({"widthPx": 240, "heightPx": 120}),
        );
        // A body, a wing on it reaching right, and a mark apart beyond.
        for (rect, colour) in [
            (json!({"x": 40, "y": 30, "w": 50, "h": 50}), "#D0A020"),
            (json!({"x": 90, "y": 40, "w": 30, "h": 20}), "#3080D0"),
            (json!({"x": 128, "y": 40, "w": 14, "h": 20}), "#202020"),
        ] {
            run(&mut ws, "select.rect", json!({"rect": rect}));
            run(&mut ws, "edit.fill", json!({"color": colour}));
        }
        run(&mut ws, "select.none", json!({}));
        let sheet = run(&mut ws, "vector.sheet", json!({}));
        let doc = sheet["doc"].as_u64().unwrap_or(0);
        let (px, py) = (
            sheet["picture"]["x"].as_i64().unwrap_or(0),
            sheet["picture"]["y"].as_i64().unwrap_or(0),
        );
        // The box ends half way along the wing.
        let k = run(
            &mut ws,
            "vector.keep",
            json!({"doc": doc, "box": {"x": px + 35, "y": py + 25, "w": 70, "h": 60},
                "name": "Chú ong"}),
        );
        assert_eq!(k["grown"], true, "{k}");
        let b = &k["bounds"];
        let right = b["x"].as_i64().unwrap_or(0) + b["w"].as_i64().unwrap_or(0);
        assert!(right >= px + 120 && right < px + 128, "{k}");
    }

    #[test]
    fn an_illustration_sample_is_cut_enlarged_with_its_prompt() {
        use iai_engine::{CommandCall, Engine, HeadlessWorkspace, Policy, Reply, Source};
        use serde_json::json;
        let mut e = Engine::new(crate::pro::cmds::registry(), Source::Agent, Policy::agent());
        let mut ws = HeadlessWorkspace::new();
        let mut run = |ws: &mut HeadlessWorkspace, cmd: &str, args: serde_json::Value| match e
            .session(ws)
            .execute(CommandCall::new(cmd, args))
        {
            Ok(Reply::Done { result, .. }) => result,
            other => panic!("{cmd}: {other:?}"),
        };
        run(
            &mut ws,
            "file.new",
            json!({"widthPx": 200, "heightPx": 100}),
        );
        run(
            &mut ws,
            "select.rect",
            json!({"rect": {"x": 40, "y": 20, "w": 60, "h": 60}}),
        );
        run(&mut ws, "edit.fill", json!({"color": "#20C020"}));
        run(&mut ws, "select.none", json!({}));
        let sheet = run(&mut ws, "vector.sheet", json!({}));
        let doc = sheet["doc"].as_u64().unwrap_or(0);
        let (px, py) = (
            sheet["picture"]["x"].as_i64().unwrap_or(0),
            sheet["picture"]["y"].as_i64().unwrap_or(0),
        );
        let dir = std::env::temp_dir().join(format!("iai_art_sample_{}", std::process::id()));
        let r = run(
            &mut ws,
            "vector.art_sample",
            json!({"doc": doc, "box": {"x": px + 30, "y": py + 10, "w": 80, "h": 80},
                "name": "Cô giáo", "folder": dir.display().to_string()}),
        );
        let path = r["path"].as_str().unwrap_or_default();
        let img = image::open(path).unwrap();
        assert_eq!(
            (img.width(), img.height()),
            (320, 320),
            "four times, no more"
        );
        // Green in the art: the key is not green.
        assert_ne!(r["key"], "#00FF00", "{r}");
        assert_eq!(r["aspect"], "1:1");
        assert!(
            r["prompt"].as_str().unwrap_or_default().contains(path),
            "{r}"
        );
        assert_eq!(r["then"]["command"], "vector.place_art");
        let _ = std::fs::remove_dir_all(dir);
    }
}
