//! "Thay áo" for an ID photo with a picture an AI drew of it, the face never
//! the AI's. An AI that redraws a photo moves and reshapes it a little, so
//! its picture is not laid over the photo as it comes:
//!
//! - `id_photo.dress_input` writes what the AI is shown: the photo as it
//!   looks, the part the customer's photo did not reach (shoulders cut off
//!   by a tight shot) grey, for it to fill.
//! - `id_photo.dress` lays the AI's picture over the photo as a new layer,
//!   turned, scaled and moved so its face lies on the photo's (least squares
//!   over the face mesh's landmarks). All above the chin — face, hair,
//!   backdrop — stays the photo's own: the layer's mask shows only the
//!   person the AI drew below it (with `keepClothes`, only where the photo
//!   had nothing), for the person to amend.

use std::sync::Arc;

use iai_engine::{
    Apply, CmdError, Command, CommandMeta, Effect, EngineEvent, ErrorCode, Job, JobCtx, Plan,
    Session, Validate,
};
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::ai::face_mesh::{self, FaceMesh};
use crate::core::canvas::Canvas;
use crate::core::command::LayerStructureCommand;
use crate::core::id_photo::ORIGINAL_LAYER;
use crate::core::select_subject::{self, SelectSubjectModel};
use crate::core::tile::TileMap;

const SEGMENT_MODEL: SelectSubjectModel = SelectSubjectModel::BiRefNetTiny;
/// What the AI is shown where the customer's photo did not reach.
const MISSING_GREY: [u8; 3] = [150, 150, 150];
/// The new layer's name.
const LAYER_NAME: &str = "AI: thay áo";
/// How far under the chin the photo stays wholly its own, and over how much
/// more it gives way to the AI's, in eye-to-chin spans.
const CHIN_KEEP: f32 = 0.04;
const CHIN_BLEND: f32 = 0.12;

fn not_enabled(en: impl Into<String>, vi: impl Into<String>) -> CmdError {
    CmdError::new(ErrorCode::NotEnabled, en).vi(vi)
}

/// A 2-D similarity: `p` ↦ `c·p + t`, `c` a complex scale-and-turn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Similarity {
    pub(crate) re: f32,
    pub(crate) im: f32,
    pub(crate) tx: f32,
    pub(crate) ty: f32,
}

impl Similarity {
    pub(crate) fn apply(&self, p: [f32; 2]) -> [f32; 2] {
        [
            self.re * p[0] - self.im * p[1] + self.tx,
            self.im * p[0] + self.re * p[1] + self.ty,
        ]
    }

    pub(crate) fn scale(&self) -> f32 {
        self.re.hypot(self.im)
    }

    pub(crate) fn inverse(&self) -> Option<Self> {
        let n = self.re * self.re + self.im * self.im;
        if n < 1e-12 {
            return None;
        }
        let (re, im) = (self.re / n, -self.im / n);
        // p = c⁻¹·(q − t)
        Some(Self {
            re,
            im,
            tx: -(re * self.tx - im * self.ty),
            ty: -(im * self.tx + re * self.ty),
        })
    }
}

/// The similarity that best takes `from` onto `to` (least squares), and the
/// root mean square of what is left, in `to`'s pixels.
pub(crate) fn similarity(from: &[[f32; 2]], to: &[[f32; 2]]) -> Option<(Similarity, f32)> {
    let n = from.len().min(to.len());
    if n < 2 {
        return None;
    }
    let mean = |ps: &[[f32; 2]]| {
        let s = ps.iter().take(n).fold([0.0f64; 2], |a, p| {
            [a[0] + f64::from(p[0]), a[1] + f64::from(p[1])]
        });
        [s[0] / n as f64, s[1] / n as f64]
    };
    let (mf, mt) = (mean(from), mean(to));
    let (mut re, mut im, mut norm) = (0.0f64, 0.0f64, 0.0f64);
    for (p, q) in from.iter().zip(to).take(n) {
        let (x, y) = (f64::from(p[0]) - mf[0], f64::from(p[1]) - mf[1]);
        let (u, v) = (f64::from(q[0]) - mt[0], f64::from(q[1]) - mt[1]);
        re += x * u + y * v;
        im += x * v - y * u;
        norm += x * x + y * y;
    }
    if norm < 1e-9 {
        return None;
    }
    let (re, im) = (re / norm, im / norm);
    let sim = Similarity {
        re: re as f32,
        im: im as f32,
        tx: (mt[0] - (re * mf[0] - im * mf[1])) as f32,
        ty: (mt[1] - (im * mf[0] + re * mf[1])) as f32,
    };
    let left = from
        .iter()
        .zip(to)
        .take(n)
        .map(|(p, q)| {
            let m = sim.apply(*p);
            f64::from((m[0] - q[0]).powi(2) + (m[1] - q[1]).powi(2))
        })
        .sum::<f64>()
        / n as f64;
    Some((sim, left.sqrt() as f32))
}

/// `src` (`sw` × `sh` RGBA) drawn into a `w` × `h` picture by `to_dst`,
/// bilinear; transparent where it does not reach.
pub(crate) fn warp(src: &[u8], sw: u32, sh: u32, to_dst: &Similarity, w: u32, h: u32) -> Vec<u8> {
    let Some(back) = to_dst.inverse() else {
        return vec![0; w as usize * h as usize * 4];
    };
    let mut out = vec![0u8; w as usize * h as usize * 4];
    out.par_chunks_mut(w as usize * 4)
        .enumerate()
        .for_each(|(y, row)| {
            for x in 0..w as usize {
                let [sx, sy] = back.apply([x as f32 + 0.5, y as f32 + 0.5]);
                let (fx, fy) = (sx - 0.5, sy - 0.5);
                if fx < -0.5 || fy < -0.5 || fx > sw as f32 - 0.5 || fy > sh as f32 - 0.5 {
                    continue;
                }
                let fx = fx.clamp(0.0, (sw - 1) as f32);
                let fy = fy.clamp(0.0, (sh - 1) as f32);
                let (x0, y0) = (fx as usize, fy as usize);
                let (x1, y1) = ((x0 + 1).min(sw as usize - 1), (y0 + 1).min(sh as usize - 1));
                let (ax, ay) = (fx - x0 as f32, fy - y0 as f32);
                let at = |xx: usize, yy: usize, c: usize| {
                    f32::from(src[(yy * sw as usize + xx) * 4 + c])
                };
                for c in 0..4 {
                    let top = at(x0, y0, c) * (1.0 - ax) + at(x1, y0, c) * ax;
                    let bottom = at(x0, y1, c) * (1.0 - ax) + at(x1, y1, c) * ax;
                    row[x * 4 + c] = (top * (1.0 - ay) + bottom * ay).round() as u8;
                }
            }
        });
    out
}

/// A 0..255 map softened by three box passes of `radius`.
pub(crate) fn soften(map: &mut [u8], w: usize, h: usize, radius: usize) {
    if radius == 0 || map.len() != w * h {
        return;
    }
    let mut tmp = vec![0u8; map.len()];
    for _ in 0..3 {
        // Rows into `tmp`, then columns back into `map`.
        tmp.par_chunks_mut(w).enumerate().for_each(|(y, out)| {
            let row = &map[y * w..(y + 1) * w];
            let mut sum: u32 = 0;
            for x in 0..=radius.min(w - 1) {
                sum += u32::from(row[x]);
            }
            let mut count = radius.min(w - 1) + 1;
            for x in 0..w {
                out[x] = (sum / count as u32) as u8;
                if x + radius + 1 < w {
                    sum += u32::from(row[x + radius + 1]);
                    count += 1;
                }
                if x >= radius {
                    sum -= u32::from(row[x - radius]);
                    count -= 1;
                }
            }
        });
        let cols: Vec<Vec<u8>> = (0..w)
            .into_par_iter()
            .map(|x| {
                let mut col = vec![0u8; h];
                let mut sum: u32 = 0;
                for y in 0..=radius.min(h - 1) {
                    sum += u32::from(tmp[y * w + x]);
                }
                let mut count = radius.min(h - 1) + 1;
                for (y, out) in col.iter_mut().enumerate() {
                    *out = (sum / count as u32) as u8;
                    if y + radius + 1 < h {
                        sum += u32::from(tmp[(y + radius + 1) * w + x]);
                        count += 1;
                    }
                    if y >= radius {
                        sum -= u32::from(tmp[(y - radius) * w + x]);
                        count -= 1;
                    }
                }
                col
            })
            .collect();
        for (x, col) in cols.iter().enumerate() {
            for (y, v) in col.iter().enumerate() {
                map[y * w + x] = *v;
            }
        }
    }
}

/// Where the customer's photo reaches in the ID photo: the "Ảnh gốc"
/// layer's coverage, 0..255 a pixel; `None` when the document has none.
fn coverage(canvas: &Canvas) -> Option<Vec<u8>> {
    let layer = canvas
        .layer_stack
        .layers
        .iter()
        .find(|l| l.name == ORIGINAL_LAYER && l.is_raster())?;
    let (w, h) = (canvas.width as i64, canvas.height as i64);
    let (lw, lh) = (i64::from(layer.width), i64::from(layer.height));
    let (ox, oy) = (i64::from(layer.offset.0), i64::from(layer.offset.1));
    let rgba = layer.flatten_tiles();
    if rgba.len() as i64 != lw * lh * 4 {
        return None;
    }
    let mut out = vec![0u8; (w * h) as usize];
    for y in 0..h {
        let ly = y - oy;
        if ly < 0 || ly >= lh {
            continue;
        }
        for x in 0..w {
            let lx = x - ox;
            if lx < 0 || lx >= lw {
                continue;
            }
            out[(y * w + x) as usize] = rgba[((ly * lw + lx) * 4 + 3) as usize];
        }
    }
    Some(out)
}

/// The photo as it looks, flattened (premultiplied over nothing: what the
/// window shows), and its size.
fn shown(canvas: &mut Canvas) -> Result<(Arc<Vec<u8>>, u32, u32), CmdError> {
    if canvas.is_cmyk() {
        return Err(not_enabled(
            "CMYK photos are not supported",
            "chưa hỗ trợ ảnh CMYK",
        ));
    }
    let (w, h) = (canvas.width, canvas.height);
    canvas.ensure_pixels();
    let pixels = canvas.pixels.clone();
    if pixels.len() != w as usize * h as usize * 4 {
        return Err(not_enabled("the photo is too large", "ảnh không hợp lệ"));
    }
    Ok((Arc::new(pixels), w, h))
}

// ---------------------------------------------------------------------------
// id_photo.dress_input

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct DressInputParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// Where to write the picture for the AI (.jpg or .png).
    #[schemars(length(min = 1, max = 4096))]
    pub path: String,
}
impl Validate for DressInputParams {}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DressInput {
    pub path: String,
    pub width_px: u32,
    pub height_px: u32,
    /// Part of the frame the customer's photo did not reach (painted grey).
    pub missing: bool,
}

static DRESS_INPUT: CommandMeta = CommandMeta {
    id: "id_photo.dress_input",
    label_vi: "Chuẩn bị ảnh thẻ cho AI vẽ áo",
    label_en: "ID Photo for the AI to Dress",
    doc: "Write the ID photo as it looks, for an image generator to draw new clothes on: the part \
          of the frame the customer's photo did not reach (shoulders cut off by a tight shot) is \
          painted grey for it to fill. Then `id_photo.dress` lays the drawn picture back.",
    effects: &[Effect::WriteFiles],
    featured: false,
};

pub struct DressInputCmd;

impl Command for DressInputCmd {
    type Params = DressInputParams;
    type Output = DressInput;

    fn meta(&self) -> &'static CommandMeta {
        &DRESS_INPUT
    }

    fn plan(&self, s: &mut Session<'_>, p: DressInputParams) -> Result<Plan<DressInput>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        let canvas = s.canvas_mut(Some(doc))?;
        let (pixels, w, h) = shown(canvas)?;
        let covered = coverage(canvas);
        let mut rgb = Vec::with_capacity(w as usize * h as usize * 3);
        let mut missing = false;
        for (i, px) in pixels.chunks_exact(4).enumerate() {
            let gap = covered.as_ref().is_some_and(|c| c[i] < 128);
            missing |= gap;
            let a = u32::from(px[3]);
            let over =
                |c: u8, under: u8| ((u32::from(c) * a + u32::from(under) * (255 - a)) / 255) as u8;
            if gap {
                rgb.extend_from_slice(&MISSING_GREY);
            } else {
                rgb.extend_from_slice(&[over(px[0], 255), over(px[1], 255), over(px[2], 255)]);
            }
        }
        let image = image::RgbImage::from_raw(w, h, rgb)
            .ok_or_else(|| CmdError::internal("the picture does not add up"))?;
        let path = std::path::PathBuf::from(&p.path);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| {
                CmdError::new(ErrorCode::Io, e.to_string()).vi("Không tạo được thư mục")
            })?;
        }
        image
            .save(&path)
            .map_err(|e| CmdError::new(ErrorCode::Io, e.to_string()).vi("Không lưu được ảnh"))?;
        Ok(Plan::Done(DressInput {
            path: p.path,
            width_px: w,
            height_px: h,
            missing,
        }))
    }
}

// ---------------------------------------------------------------------------
// id_photo.dress

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct DressParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The picture the AI drew from the photo (`id_photo.dress_input`'s).
    #[schemars(length(min = 1, max = 4096))]
    pub path: String,
    /// Keep the clothes worn: the picture fills only where the customer's
    /// photo did not reach.
    #[serde(default)]
    pub keep_clothes: bool,
    #[schemars(length(min = 1, max = 200))]
    pub name: Option<String>,
}
impl Validate for DressParams {}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Dressed {
    pub doc: u32,
    /// The new layer's id.
    pub layer: u32,
    /// How far the AI's face landmarks stay from the photo's once laid on
    /// it, in pixels (root mean square): above a few, its face was drawn
    /// another shape.
    pub face_off_px: f32,
    /// How much the AI's picture was scaled to lie on the photo.
    pub scaled: f32,
    pub message: String,
}

static DRESS: CommandMeta = CommandMeta {
    id: "id_photo.dress",
    label_vi: "Mặc áo từ ảnh AI vẽ",
    label_en: "Dress ID Photo from AI Picture",
    doc: "Lay a picture an image generator drew from the ID photo (new clothes, shoulders filled \
          in) over it as a new layer, its face laid exactly on the photo's by the face landmarks; \
          all above the chin (face, hair, backdrop) stays the photo's own: the layer's mask shows \
          only the person below it (with `keepClothes`, only where the customer's photo did not \
          reach). The person amends the mask. Local AI models; one undo step.",
    effects: &[Effect::Edit, Effect::ReadFiles, Effect::LocalAi],
    featured: false,
};

pub struct DressCmd;

/// What the models found, to lay out the new layer from.
struct Laid {
    /// The AI's picture over the backdrop, in the photo's pixels.
    rgba: Vec<u8>,
    /// Where the layer shows, 0..255.
    mask: Vec<u8>,
    face_off: f32,
    scaled: f32,
}

fn largest(meshes: Vec<FaceMesh>) -> Option<FaceMesh> {
    meshes
        .into_iter()
        .max_by(|a, b| a.frame().1.total_cmp(&b.frame().1))
}

fn points(mesh: &FaceMesh) -> Vec<[f32; 2]> {
    mesh.points.iter().map(|p| [p[0], p[1]]).collect()
}

/// The photo's backdrop: the bottom layer's colour when it is one flat
/// colour, else white.
fn backdrop(canvas: &Canvas) -> [u8; 3] {
    let Some(bottom) = canvas.layer_stack.layers.first().filter(|l| l.visible) else {
        return [255; 3];
    };
    let px = bottom.flatten_tiles();
    match px.get(0..4) {
        Some(first) if first[3] == 255 && px.chunks_exact(4).all(|p| p == first) => {
            [first[0], first[1], first[2]]
        }
        _ => [255; 3],
    }
}

fn lay(
    cx: &JobCtx,
    photo: &[u8],
    w: u32,
    h: u32,
    picture: &[u8],
    pw: u32,
    ph: u32,
    covered: Option<&[u8]>,
    fill: [u8; 3],
    keep_clothes: bool,
) -> Result<Laid, CmdError> {
    let fail = |e: String| not_enabled(e.clone(), e);
    cx.progress(0.1, "Đang tìm khuôn mặt…".to_string());
    let mesh_photo = largest(face_mesh::detect(photo, w, h).map_err(fail)?)
        .ok_or_else(|| fail("không thấy khuôn mặt trong ảnh thẻ".to_string()))?;
    let mesh_ai = largest(face_mesh::detect(picture, pw, ph).map_err(fail)?)
        .ok_or_else(|| fail("không thấy khuôn mặt trong ảnh AI vẽ".to_string()))?;
    let (sim, face_off) = similarity(&points(&mesh_ai), &points(&mesh_photo))
        .ok_or_else(|| fail("không khớp được hai khuôn mặt".to_string()))?;
    cx.check_cancelled()?;
    cx.progress(0.3, "Đang đặt ảnh AI khớp mặt ảnh gốc…".to_string());
    let laid = warp(picture, pw, ph, &sim, w, h);

    cx.progress(0.4, "Đang tách người…".to_string());
    let on_white: Vec<u8> = laid
        .chunks_exact(4)
        .flat_map(|p| {
            let a = u32::from(p[3]);
            let over = |c: u8| ((u32::from(c) * a + 255 * (255 - a)) / 255) as u8;
            [over(p[0]), over(p[1]), over(p[2]), 255]
        })
        .collect();
    let segment = |px: &[u8]| {
        select_subject::segment_kept(SEGMENT_MODEL, px, w, h, &|| {})
            .map(|(mask, _)| mask)
            .map_err(fail)
    };
    let ai_person = segment(&on_white)?;
    cx.check_cancelled()?;
    let photo_person = if keep_clothes {
        None
    } else {
        Some(segment(photo)?)
    };
    cx.check_cancelled()?;

    let n = w as usize * h as usize;
    // Changing clothes: all above the chin stays the photo's — face, hair,
    // backdrop; below it the person is the AI's, hair over the shoulders too
    // (between its strands the photo shows the old clothes).
    let mut head = vec![0u8; n];
    if !keep_clothes {
        let marks = crate::core::id_photo::FaceMarks::from_mesh(&mesh_photo);
        let down = [marks.chin[0] - marks.eyes[0], marks.chin[1] - marks.eyes[1]];
        let span = down[0].hypot(down[1]).max(1.0);
        let unit = [down[0] / span, down[1] / span];
        head.par_chunks_mut(w as usize)
            .enumerate()
            .for_each(|(y, row)| {
                for (x, out) in row.iter_mut().enumerate() {
                    let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                    let d =
                        ((fx - marks.chin[0]) * unit[0] + (fy - marks.chin[1]) * unit[1]) / span;
                    *out = ((1.0 - ((d - CHIN_KEEP) / CHIN_BLEND).clamp(0.0, 1.0)) * 255.0).round()
                        as u8;
                }
            });
    }
    // Filling in: where the customer's photo did not reach, grown a little
    // into it so that the seam blends inside the photo, not over the backdrop.
    let missing = covered.filter(|_| keep_clothes).map(|c| {
        let mut m: Vec<u8> = c.iter().map(|&v| 255 - v).collect();
        soften(&mut m, w as usize, h as usize, (h as usize / 200).max(1));
        for v in m.iter_mut() {
            *v = (u32::from(*v) * 2).min(255) as u8;
        }
        m
    });
    cx.check_cancelled()?;

    let mut mask = vec![0u8; n];
    let mut rgba = vec![0u8; n * 4];
    for i in 0..n {
        let p = &laid[i * 4..i * 4 + 4];
        let person = u32::from(ai_person[i]) * u32::from(p[3]) / 255;
        let over = |c: u8, under: u8| {
            ((u32::from(c) * person + u32::from(under) * (255 - person)) / 255) as u8
        };
        rgba[i * 4..i * 4 + 4].copy_from_slice(&[
            over(p[0], fill[0]),
            over(p[1], fill[1]),
            over(p[2], fill[2]),
            255,
        ]);
        let shows = if keep_clothes {
            person * missing.as_ref().map_or(0, |m| u32::from(m[i])) / 255
        } else {
            let body = person.max(photo_person.as_ref().map_or(0, |m| u32::from(m[i])));
            body * (255 - u32::from(head[i])) / 255
        };
        mask[i] = shows as u8;
    }
    soften(&mut mask, w as usize, h as usize, (h as usize / 500).max(1));
    Ok(Laid {
        rgba,
        mask,
        face_off,
        scaled: sim.scale(),
    })
}

/// Add the layer over everything, its mask showing what was laid; one undo
/// step. Its id.
fn add_layer(canvas: &mut Canvas, name: &str, laid: &Laid) -> u32 {
    let (w, h) = (canvas.width, canvas.height);
    let mut cmd = LayerStructureCommand::capture_before(
        name,
        &canvas.layer_stack,
        canvas.width,
        canvas.height,
    );
    let stack = &mut canvas.layer_stack;
    for layer in &mut stack.layers {
        layer.selected = false;
    }
    stack.active_idx = stack.layers.len().saturating_sub(1);
    let idx = stack.add_layer(w, h);
    let layer = &mut stack.layers[idx];
    layer.name = name.to_string();
    layer.parent_id = None;
    layer.visible = true;
    layer.tiles = TileMap::from_rgba(&laid.rgba, w, h);
    layer.offset = (0, 0);
    layer.add_mask(true);
    if let Some(m) = &mut layer.mask {
        let grey: Vec<u8> = laid.mask.iter().flat_map(|&v| [v, v, v, 255]).collect();
        m.tiles = TileMap::from_rgba(&grey, w, h);
    }
    layer.selected = true;
    let id = layer.id;
    cmd.capture_after(&canvas.layer_stack, canvas.width, canvas.height);
    canvas.record(Box::new(cmd));
    canvas.layer_revision += 1;
    id
}

impl Command for DressCmd {
    type Params = DressParams;
    type Output = Dressed;

    fn meta(&self) -> &'static CommandMeta {
        &DRESS
    }

    fn plan(&self, s: &mut Session<'_>, p: DressParams) -> Result<Plan<Dressed>, CmdError> {
        if !SEGMENT_MODEL.is_installed() {
            return Err(iai_engine::cmds::ai::model_missing(SEGMENT_MODEL));
        }
        let doc = s.doc_id(p.doc)?;
        let canvas = s.canvas_mut(Some(doc))?;
        let (photo, w, h) = shown(canvas)?;
        let covered = coverage(canvas);
        if p.keep_clothes && !covered.as_ref().is_some_and(|c| c.iter().any(|&v| v < 128)) {
            return Err(not_enabled(
                "nothing of this photo is missing to fill in (keepClothes); to change the \
                 clothes, leave keepClothes out",
                "ảnh này không thiếu phần nào để lấp; muốn thay áo thì chọn áo",
            ));
        }
        let fill = backdrop(canvas);
        let picture = iai_formats::decode_srgb(std::path::Path::new(&p.path)).map_err(|e| {
            CmdError::new(ErrorCode::Io, format!("{}: {e}", p.path)).vi("Không mở được ảnh AI vẽ")
        })?;
        let (pw, ph) = picture.dimensions();
        let picture = picture.into_raw();
        let keep = p.keep_clothes;
        let name = p.name.unwrap_or_else(|| LAYER_NAME.to_string());
        Ok(Plan::Job(Job {
            doc: Some(doc),
            label_vi: "Đang mặc áo từ ảnh AI".into(),
            work: Box::new(move |cx: &JobCtx| {
                let laid = lay(
                    cx,
                    &photo,
                    w,
                    h,
                    &picture,
                    pw,
                    ph,
                    covered.as_deref(),
                    fill,
                    keep,
                )?;
                cx.check_cancelled()?;
                Ok(Box::new(move |s: &mut Session<'_>| {
                    let canvas = s.canvas_mut(Some(doc)).map_err(|_| {
                        not_enabled("the photo's tab was closed", "tab ảnh đã đóng")
                    })?;
                    if (canvas.width, canvas.height) != (w, h) {
                        return Err(not_enabled(
                            "the photo changed size meanwhile; run it again",
                            "kích thước ảnh đã đổi trong lúc chạy — chạy lại",
                        ));
                    }
                    let layer = add_layer(canvas, &name, &laid);
                    s.emit(EngineEvent::Structure { doc });
                    let mut message = if keep {
                        format!("Đã thêm lớp «{name}»: lấp phần ảnh gốc bị thiếu")
                    } else {
                        format!("Đã thêm lớp «{name}»: từ cằm trở lên vẫn là ảnh gốc")
                    };
                    if laid.face_off > (h as f32 / 150.0) {
                        message.push_str(" — mặt AI vẽ lệch dáng, xem kỹ chỗ cổ áo");
                    }
                    s.notice(message.clone(), "AI clothes laid on the ID photo");
                    Ok(Dressed {
                        doc,
                        layer,
                        face_off_px: laid.face_off,
                        scaled: laid.scaled,
                        message,
                    })
                }) as Apply<Dressed>)
            }),
        }))
    }
}

#[cfg(test)]
mod tests;
