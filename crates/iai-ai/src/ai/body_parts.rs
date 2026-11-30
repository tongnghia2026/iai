//! Sapiens2 body-part segmentation (trial).
//!
//! Each face found by the face mesh gets a head-and-shoulders crop, levelled by
//! the eye line and shaped 3:4 like the person crops Sapiens2 was trained on,
//! run at 512x384. The mesh also cross-checks the result: when the pixels under
//! its landmarks are not labelled as face, lips, teeth, glasses or hair, the
//! segmentation of that face is not trusted. A large face gets a second, closer
//! look at the face alone, whose finer odds take over inside it.

use std::path::PathBuf;

use rayon::prelude::*;

use super::face_mesh::FaceMesh;

pub const CLASS_COUNT: usize = 29;
const INPUT_H: usize = 512;
const INPUT_W: usize = 384;
/// Crop width in face extents (forehead to chin); height follows at 4:3.
const CROP_WIDTH_FACES: f32 = 3.0;
/// The face centre sits this far down the crop, leaving room for neck and shoulders.
const FACE_CENTRE_DOWN: f32 = 0.4;
/// The wider look taken when skin runs off the head crop: this many face
/// extents across, from this far above the face centre to this far below.
const WIDE_FACES: f32 = 6.0;
const WIDE_ABOVE_FACES: f32 = 1.0;
const WIDE_BELOW_FACES: f32 = 6.0;
/// Head-crop pixels over which its odds fade into the wider look's.
const WIDE_BLEND: f32 = 24.0;
/// The closer look at the face alone, taken when the head crop sees it
/// coarser than `CLOSE_MIN_SCALE` photo pixels per model pixel: this many
/// face extents across (the height follows at 4:3), the face centre this far
/// down. The model then draws lips, teeth, the hairline and the jaw at a
/// finer scale than the head-and-shoulders crop can.
const CLOSE_FACES: f32 = 1.8;
const CLOSE_CENTRE_DOWN: f32 = 0.45;
const CLOSE_MIN_SCALE: f32 = 1.5;
/// Below this share of the mesh landing on face-like classes the head crop
/// is not trusted, and a closer look is not taken.
const CLOSE_MIN_AGREEMENT: f32 = 0.5;
/// Close-look pixels over which its odds fade into the head crop's.
const CLOSE_BLEND: f32 = 40.0;
/// How far a colour's chromaticity (its red and green shares) may sit from
/// the face's own and still pass for this person's skin.
const SKIN_HUE_TOLERANCE: f32 = 0.09;
const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const STD: [f32; 3] = [0.229, 0.224, 0.225];

pub const CLASS_NAMES: [&str; CLASS_COUNT] = [
    "Nền",
    "Phụ kiện",
    "Kính",
    "Mặt + cổ",
    "Tóc",
    "Bàn chân trái",
    "Bàn tay trái",
    "Cẳng tay trái",
    "Cẳng chân trái",
    "Giày trái",
    "Tất trái",
    "Bắp tay trái",
    "Đùi trái",
    "Quần/váy",
    "Bàn chân phải",
    "Bàn tay phải",
    "Cẳng tay phải",
    "Cẳng chân phải",
    "Giày phải",
    "Tất phải",
    "Bắp tay phải",
    "Đùi phải",
    "Thân",
    "Áo",
    "Môi dưới",
    "Môi trên",
    "Răng dưới",
    "Răng trên",
    "Lưỡi",
];
const GLASSES: u8 = 2;
const FACE_NECK: u8 = 3;
const HAIR: u8 = 4;
const LOWER_LIP: u8 = 24;
const TONGUE: u8 = 28;

/// Soft groups of classes the portrait masks read, in [`PartLabels::groups_at`] order.
pub const PART_GROUPS: usize = 8;
pub const GROUP_FACE_SKIN: usize = 0;
pub const GROUP_BODY_SKIN: usize = 1;
pub const GROUP_HAIR: usize = 2;
pub const GROUP_LIPS: usize = 3;
pub const GROUP_TEETH: usize = 4;
pub const GROUP_TONGUE: usize = 5;
pub const GROUP_GLASSES: usize = 6;
pub const GROUP_BACKDROP: usize = 7;

fn group_of(class: usize) -> Option<usize> {
    match class {
        3 => Some(GROUP_FACE_SKIN),
        5..=8 | 11 | 12 | 14..=17 | 20..=22 => Some(GROUP_BODY_SKIN),
        4 => Some(GROUP_HAIR),
        24 | 25 => Some(GROUP_LIPS),
        26 | 27 => Some(GROUP_TEETH),
        28 => Some(GROUP_TONGUE),
        2 => Some(GROUP_GLASSES),
        0 => Some(GROUP_BACKDROP),
        _ => None,
    }
}

/// Where the model is, when it is on this machine with its weights beside
/// it (cheap: asked every frame).
pub fn model_path() -> Option<PathBuf> {
    crate::model_store::locate(crate::model_store::Slot::BodyParts)
}

/// A 3:4 rectangle around one person's head, rotated by `angle`.
#[derive(Clone, Copy, Debug)]
struct PartCrop {
    cx: f32,
    cy: f32,
    width: f32,
    angle: f32,
}

impl PartCrop {
    fn around(mesh: &FaceMesh) -> Self {
        let ([fx, fy], extent, angle) = mesh.frame();
        let width = extent * CROP_WIDTH_FACES;
        let down = width * INPUT_H as f32 / INPUT_W as f32 * (0.5 - FACE_CENTRE_DOWN);
        let (sin, cos) = angle.sin_cos();
        Self {
            cx: fx - sin * down,
            cy: fy + cos * down,
            width,
            angle,
        }
    }

    /// The closest upright 3:4 crop holding `frame` ([x0, y0, x1, y1], a
    /// selection drawn around the person) with a small margin, when it is
    /// closer than this crop — the model then sees the head at a finer scale.
    fn closer(self, frame: [f32; 4]) -> Self {
        let [x0, y0, x1, y1] = frame;
        let width = (x1 - x0).max((y1 - y0) * INPUT_W as f32 / INPUT_H as f32) * 1.08;
        if !(width > 1.0 && width < self.width) {
            return self;
        }
        Self {
            cx: (x0 + x1) * 0.5,
            cy: (y0 + y1) * 0.5,
            width,
            angle: 0.0,
        }
    }

    fn scale(&self) -> f32 {
        self.width / INPUT_W as f32
    }

    /// Continuous crop coordinates (0..INPUT_W, 0..INPUT_H) to image coordinates.
    fn to_image(self, u: f32, v: f32) -> [f32; 2] {
        let (sin, cos) = self.angle.sin_cos();
        let du = (u - INPUT_W as f32 * 0.5) * self.scale();
        let dv = (v - INPUT_H as f32 * 0.5) * self.scale();
        [self.cx + cos * du - sin * dv, self.cy + sin * du + cos * dv]
    }

    fn to_crop(self, x: f32, y: f32) -> [f32; 2] {
        let (sin, cos) = self.angle.sin_cos();
        let (dx, dy) = (x - self.cx, y - self.cy);
        [
            (cos * dx + sin * dy) / self.scale() + INPUT_W as f32 * 0.5,
            (-sin * dx + cos * dy) / self.scale() + INPUT_H as f32 * 0.5,
        ]
    }
}

/// Per-pixel class labels for one head crop.
#[derive(Clone, Debug)]
pub struct PartLabels {
    crop: PartCrop,
    labels: Vec<u8>,
    /// Softmax probability of each part group per crop pixel, 0..255.
    groups: Vec<[u8; PART_GROUPS]>,
    /// Face centre and forehead-to-chin extent from the mesh.
    face: ([f32; 2], f32),
    /// Share of the face mesh's landmarks that land on face-like classes.
    pub agreement: f32,
    /// A coarser look around the body, when skin ran off the head crop.
    wide: Option<Look>,
    /// A finer look at the face, when the head crop sees it coarsely.
    close: Option<Look>,
    /// Chromaticity of the face's skin, when the model saw enough of it.
    skin_tone: Option<[f32; 2]>,
}

/// One more crop the model looked at, besides the head crop.
#[derive(Clone, Debug)]
struct Look {
    crop: PartCrop,
    groups: Vec<[u8; PART_GROUPS]>,
}

/// How far (u, v) lies inside a crop, in model pixels from its nearest side.
fn rim(u: f32, v: f32) -> f32 {
    u.min(v).min(INPUT_W as f32 - u).min(INPUT_H as f32 - v)
}

/// Group probabilities (0..1) of one crop at image coordinates, bilinear;
/// None outside it.
fn odds_at(
    crop: &PartCrop,
    groups: &[[u8; PART_GROUPS]],
    x: f32,
    y: f32,
) -> Option<[f32; PART_GROUPS]> {
    let [u, v] = crop.to_crop(x, y);
    let (px, py) = (u - 0.5, v - 0.5);
    if px < -0.5 || py < -0.5 || px > INPUT_W as f32 - 0.5 || py > INPUT_H as f32 - 0.5 {
        return None;
    }
    let px = px.clamp(0.0, (INPUT_W - 1) as f32);
    let py = py.clamp(0.0, (INPUT_H - 1) as f32);
    let (x0, y0) = (px as usize, py as usize);
    let (x1, y1) = ((x0 + 1).min(INPUT_W - 1), (y0 + 1).min(INPUT_H - 1));
    let (fx, fy) = (px - x0 as f32, py - y0 as f32);
    let at = |xx: usize, yy: usize| &groups[yy * INPUT_W + xx];
    let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
    let mut out = [0.0; PART_GROUPS];
    for (g, value) in out.iter_mut().enumerate() {
        let top = a[g] as f32 * (1.0 - fx) + b[g] as f32 * fx;
        let bottom = c[g] as f32 * (1.0 - fx) + d[g] as f32 * fx;
        *value = (top * (1.0 - fy) + bottom * fy) / 255.0;
    }
    Some(out)
}

/// Red and green shares of a colour (0..255); None when too dark to tell.
fn chromaticity(rgb: [f32; 3]) -> Option<[f32; 2]> {
    let sum = rgb[0] + rgb[1] + rgb[2];
    (sum > 120.0).then(|| [rgb[0] / sum, rgb[1] / sum])
}

/// Mean colour (0..255) over about `size` image pixels around (x, y).
pub fn colour_near(rgba: &[u8], width: u32, height: u32, x: f32, y: f32, size: f32) -> [f32; 3] {
    let mut sum = [0.0f32; 3];
    for dy in [-1.0f32, 0.0, 1.0] {
        for dx in [-1.0f32, 0.0, 1.0] {
            let c = super::face_mesh::sample_rgb(
                rgba,
                width,
                height,
                x + dx * size / 3.0,
                y + dy * size / 3.0,
            );
            for k in 0..3 {
                sum[k] += c[k] / 9.0;
            }
        }
    }
    sum
}

/// Axis-aligned image bounds of a crop: [x0, y0, x1, y1].
fn crop_bounds(crop: &PartCrop) -> [f32; 4] {
    let corners = [
        crop.to_image(0.0, 0.0),
        crop.to_image(INPUT_W as f32, 0.0),
        crop.to_image(0.0, INPUT_H as f32),
        crop.to_image(INPUT_W as f32, INPUT_H as f32),
    ];
    let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for [x, y] in corners {
        b[0] = b[0].min(x);
        b[1] = b[1].min(y);
        b[2] = b[2].max(x);
        b[3] = b[3].max(y);
    }
    b
}

impl PartLabels {
    fn label_at(&self, x: f32, y: f32) -> Option<u8> {
        let [u, v] = self.crop.to_crop(x, y);
        if u < 0.0 || v < 0.0 || u >= INPUT_W as f32 || v >= INPUT_H as f32 {
            return None;
        }
        Some(self.labels[v as usize * INPUT_W + u as usize])
    }

    /// Group probabilities (0..1) at image coordinates, bilinear; zero
    /// outside everything the model looked at. Around the head crop's rim
    /// its odds fade into the wider look's, and around the close look's rim
    /// the close look's into the head crop's, so no seam shows.
    pub fn groups_at(&self, x: f32, y: f32) -> [f32; PART_GROUPS] {
        let head = odds_at(&self.crop, &self.groups, x, y);
        let wide = self
            .wide
            .as_ref()
            .and_then(|w| odds_at(&w.crop, &w.groups, x, y));
        let around = match (head, wide) {
            (Some(head), Some(wide)) => {
                let [u, v] = self.crop.to_crop(x, y);
                let t = (rim(u, v) / WIDE_BLEND).clamp(0.0, 1.0);
                std::array::from_fn(|g| wide[g] + (head[g] - wide[g]) * t)
            }
            (head, wide) => head.or(wide).unwrap_or([0.0; PART_GROUPS]),
        };
        let Some(close) = self.close.as_ref() else {
            return around;
        };
        match odds_at(&close.crop, &close.groups, x, y) {
            Some(near) => {
                let [u, v] = close.crop.to_crop(x, y);
                let t = (rim(u, v) / CLOSE_BLEND).clamp(0.0, 1.0);
                std::array::from_fn(|g| around[g] + (near[g] - around[g]) * t)
            }
            None => around,
        }
    }

    /// Axis-aligned image bounds of everything the model looked at:
    /// [x0, y0, x1, y1].
    pub fn bounds(&self) -> [f32; 4] {
        let head = crop_bounds(&self.crop);
        match &self.wide {
            Some(w) => {
                let wide = crop_bounds(&w.crop);
                [
                    head[0].min(wide[0]),
                    head[1].min(wide[1]),
                    head[2].max(wide[2]),
                    head[3].max(wide[3]),
                ]
            }
            None => head,
        }
    }

    /// Image bounds of the head crop alone.
    pub fn head_bounds(&self) -> [f32; 4] {
        crop_bounds(&self.crop)
    }

    /// Whether image point (x, y) lies inside anything the model looked at.
    pub fn covers(&self, x: f32, y: f32) -> bool {
        let inside = |crop: &PartCrop| {
            let [u, v] = crop.to_crop(x, y);
            u >= 0.0 && v >= 0.0 && u < INPUT_W as f32 && v < INPUT_H as f32
        };
        inside(&self.crop) || self.wide.as_ref().is_some_and(|w| inside(&w.crop))
    }

    /// Whether a colour (0..255) could be this person's skin: its hue sits
    /// near the face's own, unlike white gloves or a pink top. Colours too
    /// dark to tell pass.
    pub fn skin_coloured(&self, rgb: [f32; 3]) -> bool {
        match (self.skin_tone, chromaticity(rgb)) {
            (Some(tone), Some(c)) => (c[0] - tone[0]).hypot(c[1] - tone[1]) < SKIN_HUE_TOLERANCE,
            _ => true,
        }
    }

    /// The face's skin chromaticity, over the crop pixels the model is sure
    /// are face skin.
    fn face_tone(&self, rgba: &[u8], width: u32, height: u32) -> Option<[f32; 2]> {
        let size = self.crop.scale();
        let (mut sum, mut count) = ([0.0f32; 2], 0usize);
        for v in (0..INPUT_H).step_by(3) {
            for u in (0..INPUT_W).step_by(3) {
                let g = &self.groups[v * INPUT_W + u];
                if g[GROUP_FACE_SKIN] < 230 {
                    continue;
                }
                let [x, y] = self.crop.to_image(u as f32 + 0.5, v as f32 + 0.5);
                if let Some(c) = chromaticity(colour_near(rgba, width, height, x, y, size)) {
                    sum[0] += c[0];
                    sum[1] += c[1];
                    count += 1;
                }
            }
        }
        (count >= 20).then(|| sum.map(|s| s / count as f32))
    }

    /// Whether skin runs off the head crop's sides or bottom where the image
    /// goes on (arms below a half-length crop), so a wider look finds more.
    fn skin_cut_off(&self, rgba: &[u8], width: u32, height: u32) -> bool {
        let margin = 2.0 * self.crop.scale();
        let rim = (0..INPUT_H)
            .step_by(2)
            .flat_map(|v| [(1, v), (INPUT_W - 2, v)])
            .chain((0..INPUT_W).step_by(2).map(|u| (u, INPUT_H - 2)));
        let cut = rim
            .filter(|&(u, v)| {
                let [x, y] = self.crop.to_image(u as f32 + 0.5, v as f32 + 0.5);
                let inside = x > margin
                    && y > margin
                    && x < width as f32 - margin
                    && y < height as f32 - margin;
                let g = &self.groups[v * INPUT_W + u];
                inside
                    && g[GROUP_FACE_SKIN] as u32 + g[GROUP_BODY_SKIN] as u32 > 128
                    && self.skin_coloured(colour_near(rgba, width, height, x, y, self.crop.scale()))
            })
            .count();
        cut >= 6
    }

    /// How far image point (x, y) is something worn (clothes, shoes, what is
    /// carried): what is none of the groups, where the model looked.
    pub fn worn_at(&self, x: f32, y: f32) -> f32 {
        if !self.covers(x, y) {
            return 0.0;
        }
        (1.0 - self.groups_at(x, y).iter().sum::<f32>()).clamp(0.0, 1.0)
    }

    /// Whether what is worn runs off the sides or bottom of everything the
    /// model looked at where the image goes on, so a look at the whole body
    /// finds more of it.
    pub fn worn_cut_off(&self, width: u32, height: u32) -> bool {
        let (crop, groups) = match &self.wide {
            Some(wide) => (&wide.crop, &wide.groups),
            None => (&self.crop, &self.groups),
        };
        let margin = 2.0 * crop.scale();
        let rim = (0..INPUT_H)
            .step_by(2)
            .flat_map(|v| [(1, v), (INPUT_W - 2, v)])
            .chain((0..INPUT_W).step_by(2).map(|u| (u, INPUT_H - 2)));
        let cut = rim
            .filter(|&(u, v)| {
                let [x, y] = crop.to_image(u as f32 + 0.5, v as f32 + 0.5);
                let inside = x > margin
                    && y > margin
                    && x < width as f32 - margin
                    && y < height as f32 - margin;
                let known: u32 = groups[v * INPUT_W + u].iter().map(|&g| g as u32).sum();
                inside && known < 128
            })
            .count();
        cut >= 6
    }

    /// An upright crop around the body, wider than the head crop, within
    /// the image and `frame`; None when it would not see clearly more.
    /// The crop around the face alone, levelled like the head crop, when the
    /// head crop sees the face too coarsely; never on a face the model does
    /// not agree with the mesh about.
    fn closer_look(&self) -> Option<PartCrop> {
        if self.crop.scale() < CLOSE_MIN_SCALE || self.agreement < CLOSE_MIN_AGREEMENT {
            return None;
        }
        let (([fx, fy], extent), angle) = (self.face, self.crop.angle);
        let width = extent * CLOSE_FACES;
        let down = width * INPUT_H as f32 / INPUT_W as f32 * (0.5 - CLOSE_CENTRE_DOWN);
        let (sin, cos) = angle.sin_cos();
        (width < self.crop.width * 0.8).then_some(PartCrop {
            cx: fx - sin * down,
            cy: fy + cos * down,
            width,
            angle,
        })
    }

    fn wider(&self, width: u32, height: u32, frame: Option<[f32; 4]>) -> Option<PartCrop> {
        let ([fx, fy], e) = self.face;
        let limit = frame.unwrap_or([0.0, 0.0, width as f32, height as f32]);
        let x0 = (fx - 0.5 * WIDE_FACES * e).max(limit[0]).max(0.0);
        let y0 = (fy - WIDE_ABOVE_FACES * e).max(limit[1]).max(0.0);
        let x1 = (fx + 0.5 * WIDE_FACES * e).min(limit[2]).min(width as f32);
        let y1 = (fy + WIDE_BELOW_FACES * e).min(limit[3]).min(height as f32);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let crop_width = (x1 - x0).max((y1 - y0) * INPUT_W as f32 / INPUT_H as f32);
        (crop_width > self.crop.width * 1.2).then_some(PartCrop {
            cx: (x0 + x1) * 0.5,
            cy: (y0 + y1) * 0.5,
            width: crop_width,
            angle: 0.0,
        })
    }
}

/// Class labels over one upright crop around a whole person.
#[derive(Clone, Debug)]
pub struct BodyLabels {
    crop: PartCrop,
    labels: Vec<u8>,
}

impl BodyLabels {
    /// Label grid size: (columns, rows).
    pub const SIZE: (usize, usize) = (INPUT_W, INPUT_H);

    /// The label at grid cell (u, v).
    pub fn label(&self, u: usize, v: usize) -> u8 {
        self.labels[v * INPUT_W + u]
    }

    /// Image pixels per grid cell.
    pub fn scale(&self) -> f32 {
        self.crop.scale()
    }

    /// Continuous grid coordinates to image coordinates.
    pub fn to_image(&self, u: f32, v: f32) -> [f32; 2] {
        self.crop.to_image(u, v)
    }

    /// Image coordinates to continuous grid coordinates.
    pub fn to_grid(&self, x: f32, y: f32) -> [f32; 2] {
        self.crop.to_crop(x, y)
    }

    /// The label at image point (x, y), if the crop holds it.
    pub fn label_at(&self, x: f32, y: f32) -> Option<u8> {
        let [u, v] = self.crop.to_crop(x, y);
        (u >= 0.0 && v >= 0.0 && u < INPUT_W as f32 && v < INPUT_H as f32)
            .then(|| self.labels[v as usize * INPUT_W + u as usize])
    }
}

/// How far a whole person reaches from the face, in face extents: across
/// each way, above and below the face centre.
const BODY_ACROSS_FACES: f32 = 3.5;
const BODY_ABOVE_FACES: f32 = 2.2;
const BODY_BELOW_FACES: f32 = 10.0;

/// Upright 3:4 crops covering the person around `mesh`, within the image and
/// `frame`: one for the whole box, or `pieces` stacked ones overlapping by a
/// fifth, so a tall person is seen at a finer scale. Each crop is shifted to
/// stay inside the image where it can.
fn body_crops(
    mesh: &FaceMesh,
    width: u32,
    height: u32,
    frame: Option<[f32; 4]>,
    pieces: usize,
) -> Vec<PartCrop> {
    let ([fx, fy], e, _) = mesh.frame();
    let limit = frame.unwrap_or([0.0, 0.0, width as f32, height as f32]);
    let x0 = (fx - BODY_ACROSS_FACES * e).max(limit[0]).max(0.0);
    let x1 = (fx + BODY_ACROSS_FACES * e).min(limit[2]).min(width as f32);
    let y0 = (fy - BODY_ABOVE_FACES * e).max(limit[1]).max(0.0);
    let y1 = (fy + BODY_BELOW_FACES * e).min(limit[3]).min(height as f32);
    if x1 <= x0 || y1 <= y0 {
        return Vec::new();
    }
    let pieces = pieces.max(1);
    let step = (y1 - y0) / (pieces as f32 - (pieces as f32 - 1.0) * 0.2);
    let aspect = INPUT_W as f32 / INPUT_H as f32;
    (0..pieces)
        .map(|k| {
            let top = y0 + k as f32 * step * 0.8;
            let (bottom, h) = (top + step, step);
            let w = (x1 - x0).max(h * aspect);
            let h = w / aspect;
            // Centred on the box, then kept inside the image if it fits.
            let fit = |centre: f32, size: f32, extent: f32| {
                if size >= extent {
                    extent * 0.5
                } else {
                    centre.clamp(size * 0.5, extent - size * 0.5)
                }
            };
            PartCrop {
                cx: fit((x0 + x1) * 0.5, w, width as f32),
                cy: fit((top + bottom) * 0.5, h, height as f32),
                width: w,
                angle: 0.0,
            }
        })
        .collect()
}

pub struct Segmenter {
    session: ort::session::Session,
    pub on_gpu: bool,
}

impl Segmenter {
    pub fn load(prefer_gpu: bool) -> Result<Self, String> {
        let path = crate::model_store::locate_or_wait(crate::model_store::Slot::BodyParts)
            .ok_or_else(|| {
                format!(
                    "thiếu model tách vùng (models\\{})",
                    crate::model_store::Slot::BodyParts
                        .model()
                        .relative_path()
                        .replace('/', "\\")
                )
            })?;
        let (session, on_gpu) = super::ort_ep::build_session(&path, prefer_gpu)?;
        Ok(Self { session, on_gpu })
    }

    fn run(&mut self, input: Vec<f32>) -> Result<(Vec<u8>, Vec<[u8; PART_GROUPS]>), String> {
        let tensor = ort::value::Tensor::<f32>::from_array((
            [1i64, 3, INPUT_H as i64, INPUT_W as i64],
            input,
        ))
        .map_err(|e| format!("Sapiens2 input tensor: {e}"))?;
        let outputs = self
            .session
            .run(ort::inputs!["pixel_values" => tensor])
            .map_err(|e| format!("Sapiens2 inference: {e}"))?;
        let (_, logits) = outputs["logits"]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("Sapiens2 logits: {e}"))?;
        let plane = INPUT_H * INPUT_W;
        if logits.len() < plane * CLASS_COUNT {
            return Err("Sapiens2 output contract mismatch".to_string());
        }
        Ok((0..plane)
            .into_par_iter()
            .map(|i| {
                let mut best = 0;
                for class in 1..CLASS_COUNT {
                    if logits[class * plane + i] > logits[best * plane + i] {
                        best = class;
                    }
                }
                let peak = logits[best * plane + i];
                let mut total = 0.0f32;
                let mut sums = [0.0f32; PART_GROUPS];
                for class in 0..CLASS_COUNT {
                    let e = (logits[class * plane + i] - peak).exp();
                    total += e;
                    if let Some(group) = group_of(class) {
                        sums[group] += e;
                    }
                }
                let groups = sums.map(|s| (s / total * 255.0).round() as u8);
                (best as u8, groups)
            })
            .unzip())
    }

    /// Segment the head-and-shoulders region around one face.
    pub fn segment_face(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        mesh: &FaceMesh,
    ) -> Result<PartLabels, String> {
        self.segment_face_within(rgba, width, height, mesh, None)
    }

    /// [`segment_face`](Self::segment_face), looking only at `frame`
    /// ([x0, y0, x1, y1]) when that is closer than the crop around the face.
    pub fn segment_face_within(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        mesh: &FaceMesh,
        frame: Option<[f32; 4]>,
    ) -> Result<PartLabels, String> {
        let crop = match frame {
            Some(f) => PartCrop::around(mesh).closer(f),
            None => PartCrop::around(mesh),
        };
        let (labels, groups) = self.run_crop(rgba, width, height, &crop)?;
        let (centre, extent, _) = mesh.frame();
        let mut result = PartLabels {
            crop,
            labels,
            groups: soften(&groups),
            face: (centre, extent),
            agreement: 0.0,
            wide: None,
            close: None,
            skin_tone: None,
        };
        result.agreement = agreement(&result, mesh);
        result.skin_tone = result.face_tone(rgba, width, height);
        if result.skin_cut_off(rgba, width, height)
            && let Some(crop) = result.wider(width, height, frame)
        {
            // Without it the skin just stops at the head crop.
            if let Ok((_, groups)) = self.run_crop(rgba, width, height, &crop) {
                result.wide = Some(Look {
                    crop,
                    groups: soften(&groups),
                });
            }
        }
        if let Some(crop) = result.closer_look() {
            // Without it the head crop's coarser odds stand.
            if let Ok((_, groups)) = self.run_crop(rgba, width, height, &crop) {
                result.close = Some(Look {
                    crop,
                    groups: soften(&groups),
                });
            }
        }
        Ok(result)
    }

    /// Labels over the whole person around `mesh`, in `pieces` stacked crops
    /// (see [`body_crops`]), within `frame` when given.
    pub fn segment_body(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        mesh: &FaceMesh,
        frame: Option<[f32; 4]>,
        pieces: usize,
    ) -> Result<Vec<BodyLabels>, String> {
        body_crops(mesh, width, height, frame, pieces)
            .into_iter()
            .map(|crop| {
                let (labels, _) = self.run_crop(rgba, width, height, &crop)?;
                Ok(BodyLabels { crop, labels })
            })
            .collect()
    }

    #[allow(clippy::type_complexity)]
    fn run_crop(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        crop: &PartCrop,
    ) -> Result<(Vec<u8>, Vec<[u8; PART_GROUPS]>), String> {
        let input = sample_crop(rgba, width, height, crop);
        match self.run(input.clone()) {
            Ok(result) => Ok(result),
            // DirectML can accept the graph yet fail to allocate at run time.
            Err(_) if self.on_gpu => {
                *self = Self::load(false)?;
                self.run(input)
            }
            Err(error) => Err(error),
        }
    }
}

/// Soften the part odds by about one model pixel (two [1 2 1] passes each
/// way), so outlines scaled up to the photo follow smooth curves instead of
/// the model grid's stair steps.
fn soften(groups: &[[u8; PART_GROUPS]]) -> Vec<[u8; PART_GROUPS]> {
    let mut data: Vec<[f32; PART_GROUPS]> =
        groups.iter().map(|g| g.map(|v| v as f32 / 255.0)).collect();
    let pass = |data: &[[f32; PART_GROUPS]], horizontal: bool| -> Vec<[f32; PART_GROUPS]> {
        (0..data.len())
            .into_par_iter()
            .map(|i| {
                let (x, y) = (i % INPUT_W, i / INPUT_W);
                let (a, b) = if horizontal {
                    (
                        y * INPUT_W + x.saturating_sub(1),
                        y * INPUT_W + (x + 1).min(INPUT_W - 1),
                    )
                } else {
                    (
                        y.saturating_sub(1) * INPUT_W + x,
                        (y + 1).min(INPUT_H - 1) * INPUT_W + x,
                    )
                };
                let mut out = [0.0f32; PART_GROUPS];
                for (g, value) in out.iter_mut().enumerate() {
                    *value = (data[a][g] + 2.0 * data[i][g] + data[b][g]) * 0.25;
                }
                out
            })
            .collect()
    };
    for _ in 0..2 {
        data = pass(&data, true);
        data = pass(&data, false);
    }
    data.into_iter()
        .map(|g| g.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8))
        .collect()
}

fn agreement(parts: &PartLabels, mesh: &FaceMesh) -> f32 {
    let (mut seen, mut agreed) = (0usize, 0usize);
    // The first 468 points cover the face surface; the rest are irises.
    for p in mesh.points.iter().take(468) {
        if let Some(label) = parts.label_at(p[0], p[1]) {
            seen += 1;
            if matches!(label, GLASSES | FACE_NECK | HAIR) || (LOWER_LIP..=TONGUE).contains(&label)
            {
                agreed += 1;
            }
        }
    }
    if seen == 0 {
        0.0
    } else {
        agreed as f32 / seen as f32
    }
}

/// NCHW input, ImageNet-normalised; supersampled when the crop is larger.
fn sample_crop(rgba: &[u8], width: u32, height: u32, crop: &PartCrop) -> Vec<f32> {
    let taps = (crop.scale().ceil() as usize).clamp(1, 6);
    let plane = INPUT_H * INPUT_W;
    let mut rows: Vec<[f32; 3]> = vec![[0.0; 3]; plane];
    rows.par_chunks_mut(INPUT_W)
        .enumerate()
        .for_each(|(row, line)| {
            for (col, out) in line.iter_mut().enumerate() {
                let mut sum = [0.0f32; 3];
                for sy in 0..taps {
                    for sx in 0..taps {
                        let u = col as f32 + (sx as f32 + 0.5) / taps as f32;
                        let v = row as f32 + (sy as f32 + 0.5) / taps as f32;
                        let [x, y] = crop.to_image(u, v);
                        let rgb = super::face_mesh::sample_rgb(rgba, width, height, x, y);
                        for c in 0..3 {
                            sum[c] += rgb[c];
                        }
                    }
                }
                let norm = 1.0 / (255.0 * (taps * taps) as f32);
                for c in 0..3 {
                    out[c] = (sum[c] * norm - MEAN[c]) / STD[c];
                }
            }
        });
    let mut input = vec![0.0f32; plane * 3];
    for (i, rgb) in rows.iter().enumerate() {
        for c in 0..3 {
            input[c * plane + i] = rgb[c];
        }
    }
    input
}

fn class_color(class: u8) -> [u8; 4] {
    match class {
        1 => [150, 110, 255, 150],
        2 => [0, 255, 255, 170],
        3 => [255, 150, 90, 120],
        4 => [140, 90, 20, 170],
        6 | 15 => [255, 230, 0, 150],
        13 | 23 => [60, 90, 220, 120],
        22 => [255, 200, 160, 120],
        24 | 25 => [255, 0, 130, 190],
        26 | 27 => [0, 255, 120, 200],
        28 => [255, 0, 0, 200],
        0 => [0, 0, 0, 0],
        _ => [255, 190, 140, 120],
    }
}

/// Transparent canvas-size layer colouring each class inside every trusted
/// crop; a face the mesh disagrees with is hatched red instead.
pub fn render_overlay(width: u32, height: u32, parts: &[PartLabels], trusted: f32) -> Vec<u8> {
    let mut buffer = vec![0u8; width as usize * height as usize * 4];
    let mut ordered: Vec<&PartLabels> = parts.iter().collect();
    ordered.sort_by_key(|part| part.agreement >= trusted);
    for part in ordered {
        let corners = [
            part.crop.to_image(0.0, 0.0),
            part.crop.to_image(INPUT_W as f32, 0.0),
            part.crop.to_image(0.0, INPUT_H as f32),
            part.crop.to_image(INPUT_W as f32, INPUT_H as f32),
        ];
        let x0 = corners
            .iter()
            .map(|c| c[0])
            .fold(f32::MAX, f32::min)
            .max(0.0) as usize;
        let y0 = corners
            .iter()
            .map(|c| c[1])
            .fold(f32::MAX, f32::min)
            .max(0.0) as usize;
        let x1 = (corners.iter().map(|c| c[0]).fold(f32::MIN, f32::max).ceil() as usize)
            .min(width as usize);
        let y1 = (corners.iter().map(|c| c[1]).fold(f32::MIN, f32::max).ceil() as usize)
            .min(height as usize);
        let doubtful = part.agreement < trusted;
        let ([fx, fy], extent) = part.face;
        buffer
            .par_chunks_mut(width as usize * 4)
            .enumerate()
            .skip(y0)
            .take(y1.saturating_sub(y0))
            .for_each(|(y, line)| {
                for x in x0..x1 {
                    let Some(label) = part.label_at(x as f32 + 0.5, y as f32 + 0.5) else {
                        continue;
                    };
                    let color = if doubtful {
                        let near_face = (x as f32 - fx).hypot(y as f32 - fy) < extent * 0.7;
                        if near_face && (x + y) / 6 % 2 == 0 {
                            [255, 0, 0, 150]
                        } else {
                            continue;
                        }
                    } else if label == 0 {
                        continue;
                    } else {
                        class_color(label)
                    };
                    let pixel = &mut line[x * 4..x * 4 + 4];
                    pixel.fill(0);
                    super::face_mesh::blend_over(pixel, color, 1.0);
                }
            });
    }
    buffer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soften_turns_grid_steps_into_ramps() {
        let mut groups = vec![[0u8; PART_GROUPS]; INPUT_W * INPUT_H];
        for (i, g) in groups.iter_mut().enumerate() {
            if i % INPUT_W >= INPUT_W / 2 {
                g[GROUP_HAIR] = 255;
            }
        }
        let soft = soften(&groups);
        let row = 100 * INPUT_W;
        let edge = INPUT_W / 2;
        assert_eq!(soft[row + 10][GROUP_HAIR], 0);
        assert_eq!(soft[row + INPUT_W - 10][GROUP_HAIR], 255);
        let ramp: Vec<u8> = (edge - 2..edge + 2)
            .map(|x| soft[row + x][GROUP_HAIR])
            .collect();
        assert!(ramp.windows(2).all(|p| p[0] < p[1]), "{ramp:?}");
        assert!(ramp[0] > 0 && ramp[3] < 255, "{ramp:?}");
    }

    /// Labels over an upright crop 384 wide whose top left is the image's:
    /// backdrop above row 300, something worn from there down.
    fn dressed_labels() -> PartLabels {
        let mut groups = vec![[0u8; PART_GROUPS]; INPUT_W * INPUT_H];
        for g in &mut groups[..300 * INPUT_W] {
            g[GROUP_BACKDROP] = 255;
        }
        PartLabels {
            crop: PartCrop {
                cx: INPUT_W as f32 * 0.5,
                cy: INPUT_H as f32 * 0.5,
                width: INPUT_W as f32,
                angle: 0.0,
            },
            labels: vec![0; INPUT_W * INPUT_H],
            groups,
            face: ([192.0, 150.0], 120.0),
            agreement: 1.0,
            wide: None,
            close: None,
            skin_tone: None,
        }
    }

    #[test]
    fn what_is_none_of_the_groups_is_worn_where_the_model_looked() {
        let labels = dressed_labels();
        assert_eq!(labels.worn_at(100.0, 100.0), 0.0, "backdrop");
        assert_eq!(labels.worn_at(100.0, 400.0), 1.0, "clothes");
        assert_eq!(labels.worn_at(100.0, 600.0), 0.0, "past the crop");
        // The clothes reach the crop's bottom: cut off where the image goes
        // on below it, not where the crop ends with the image.
        assert!(labels.worn_cut_off(INPUT_W as u32, 900));
        assert!(!labels.worn_cut_off(INPUT_W as u32, INPUT_H as u32));
    }

    #[test]
    fn part_crop_round_trips_between_image_and_crop_space() {
        let crop = PartCrop {
            cx: 300.0,
            cy: 200.0,
            width: 600.0,
            angle: -0.4,
        };
        for (u, v) in [(0.0, 0.0), (100.0, 400.0), (383.0, 511.0)] {
            let [x, y] = crop.to_image(u, v);
            let [u2, v2] = crop.to_crop(x, y);
            assert!((u - u2).abs() < 1e-3 && (v - v2).abs() < 1e-3);
        }
    }

    #[test]
    fn a_close_selection_gives_a_finer_upright_crop() {
        let around = PartCrop {
            cx: 500.0,
            cy: 600.0,
            width: 900.0,
            angle: 0.2,
        };
        // A head-sized selection, taller than 3:4: the crop holds its height.
        let close = around.closer([400.0, 300.0, 700.0, 800.0]);
        assert_eq!((close.cx, close.cy, close.angle), (550.0, 550.0, 0.0));
        assert!((close.width - 500.0 * 0.75 * 1.08).abs() < 1e-3);
        let [x0, y0] = close.to_image(0.0, 0.0);
        let [x1, y1] = close.to_image(INPUT_W as f32, INPUT_H as f32);
        assert!(x0 <= 400.0 && y0 <= 300.0 && x1 >= 700.0 && y1 >= 800.0);
        // A selection wider than the face's own crop changes nothing.
        let wide = around.closer([0.0, 0.0, 2000.0, 2000.0]);
        assert_eq!((wide.cx, wide.width, wide.angle), (500.0, 900.0, 0.2));
    }

    /// A head crop of hair everywhere and a close look of lips everywhere:
    /// which one a point reads.
    #[test]
    fn the_close_look_takes_over_inside_and_fades_out_at_its_rim() {
        let mut labels = dressed_labels();
        labels.crop = PartCrop {
            cx: 600.0,
            cy: 800.0,
            width: 1200.0,
            angle: 0.1,
        };
        labels.face = ([600.0, 700.0], 400.0);
        let only = |group: usize| {
            let mut g = [0u8; PART_GROUPS];
            g[group] = 255;
            vec![g; INPUT_W * INPUT_H]
        };
        labels.groups = only(GROUP_HAIR);
        let crop = labels
            .closer_look()
            .expect("a coarse head crop looks closer");
        assert!((crop.width - 400.0 * CLOSE_FACES).abs() < 1e-3);
        assert_eq!(crop.angle, 0.1);
        let [cx, cy] = crop.to_image(INPUT_W as f32 * 0.5, INPUT_H as f32 * 0.5);
        assert!(
            (cx - 600.0).abs() < 60.0 && (cy - 700.0).abs() < 60.0,
            "{cx} {cy}"
        );
        labels.close = Some(Look {
            crop,
            groups: only(GROUP_LIPS),
        });
        let at = |u: f32, v: f32| {
            let [x, y] = crop.to_image(u, v);
            labels.groups_at(x, y)
        };
        let middle = at(INPUT_W as f32 * 0.5, INPUT_H as f32 * 0.5);
        assert!(middle[GROUP_LIPS] > 0.99 && middle[GROUP_HAIR] < 0.01);
        let rim = at(1.0, INPUT_H as f32 * 0.5);
        assert!(rim[GROUP_HAIR] > 0.9, "{rim:?}");
        let [x, y] = crop.to_image(-30.0, INPUT_H as f32 * 0.5);
        assert!(labels.groups_at(x, y)[GROUP_HAIR] > 0.99);

        // Fine enough already, or a face the model does not agree on: none.
        labels.crop.width = INPUT_W as f32;
        assert!(labels.closer_look().is_none());
        labels.crop.width = 1200.0;
        labels.agreement = 0.3;
        assert!(labels.closer_look().is_none());
    }

    /// Opt-in: IAI_CLOSE_LOOK_PROBE is a folder of photos; writes
    /// `close_<name>.png` there, the part groups around each face without
    /// (left) and with (right) the close look, and prints the timings.
    #[test]
    #[ignore]
    fn probe_close_look() {
        let Ok(dir) = std::env::var("IAI_CLOSE_LOOK_PROBE") else {
            return;
        };
        let dir = PathBuf::from(dir);
        let mut segmenter = Segmenter::load(true).unwrap();
        let colours: [[u8; 3]; PART_GROUPS] = [
            [230, 60, 60],
            [240, 150, 60],
            [150, 60, 220],
            [250, 90, 170],
            [40, 220, 220],
            [200, 200, 40],
            [60, 220, 60],
            [40, 40, 40],
        ];
        let mut names: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                matches!(
                    p.extension().and_then(|e| e.to_str()),
                    Some("jpg" | "png" | "jpeg")
                ) && !p
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("close_"))
            })
            .collect();
        names.sort();
        for path in names {
            let image = image::open(&path).unwrap().to_rgba8();
            let (width, height) = image.dimensions();
            let rgba = image.as_raw();
            let meshes = super::super::face_mesh::detect(rgba, width, height).unwrap();
            let Some(mesh) = meshes.first() else {
                println!("{}: no face", path.display());
                continue;
            };
            let started = std::time::Instant::now();
            let with = segmenter.segment_face(rgba, width, height, mesh).unwrap();
            let took = started.elapsed().as_millis();
            let mut without = with.clone();
            without.close = None;
            let close_ms = with.close.as_ref().map(|c| {
                let started = std::time::Instant::now();
                let _ = segmenter.run_crop(rgba, width, height, &c.crop);
                started.elapsed().as_millis()
            });
            println!(
                "{}: {took} ms in all, the close look {close_ms:?} ms, head scale {:.2}, gpu {}",
                path.file_name().unwrap().to_string_lossy(),
                with.crop.scale(),
                segmenter.on_gpu,
            );
            let [x0, y0, x1, y1] = with.head_bounds();
            let x0 = x0.max(0.0) as u32;
            let y0 = y0.max(0.0) as u32;
            let x1 = (x1 as u32).min(width);
            let y1 = (y1 as u32).min(height);
            let (cw, ch) = (x1 - x0, y1 - y0);
            let mut out = image::RgbaImage::new(cw * 2, ch);
            for (k, parts) in [&without, &with].into_iter().enumerate() {
                for y in 0..ch {
                    for x in 0..cw {
                        let (ix, iy) = (x0 + x, y0 + y);
                        let g = parts.groups_at(ix as f32 + 0.5, iy as f32 + 0.5);
                        let src = image.get_pixel(ix, iy).0;
                        let (best, odds) = g
                            .iter()
                            .enumerate()
                            .fold((0, 0.0f32), |b, (i, &v)| if v > b.1 { (i, v) } else { b });
                        let a = if best == GROUP_BACKDROP {
                            0.0
                        } else {
                            0.55 * odds
                        };
                        let px: [u8; 4] = std::array::from_fn(|c| {
                            if c == 3 {
                                255
                            } else {
                                (src[c] as f32 * (1.0 - a) + colours[best][c] as f32 * a) as u8
                            }
                        });
                        out.put_pixel(x + k as u32 * cw, y, image::Rgba(px));
                    }
                }
            }
            let scale = (1600.0 / out.width() as f32).min(1.0);
            let out = image::imageops::resize(
                &out,
                (out.width() as f32 * scale) as u32,
                (out.height() as f32 * scale) as u32,
                image::imageops::FilterType::Triangle,
            );
            let name = path.file_stem().unwrap().to_string_lossy();
            out.save(dir.join(format!("close_{name}.png"))).unwrap();
        }
    }

    /// Opt-in: set IAI_BODY_PARTS_PROBE to a folder of images; writes
    /// `parts_<name>.png` overlays and prints timing and mesh agreement.
    #[test]
    #[ignore]
    fn probe_body_parts() {
        let Ok(dir) = std::env::var("IAI_BODY_PARTS_PROBE") else {
            return;
        };
        let dir = PathBuf::from(dir);
        for gpu in [true, false] {
            let started = std::time::Instant::now();
            let mut segmenter = match Segmenter::load(gpu) {
                Ok(segmenter) => segmenter,
                Err(error) => {
                    println!("load gpu={gpu}: {error}");
                    continue;
                }
            };
            println!(
                "load gpu={gpu} -> on_gpu={} in {} ms",
                segmenter.on_gpu,
                started.elapsed().as_millis()
            );
            let names = ["t_blake.png", "t_group00.jpg", "t_old10045.png"];
            for name in names {
                let image = image::open(dir.join(name)).unwrap().to_rgba8();
                let (width, height) = image.dimensions();
                let meshes =
                    super::super::face_mesh::detect(image.as_raw(), width, height).unwrap();
                let mut parts = Vec::new();
                let mut line = format!("  {name}:");
                for mesh in &meshes {
                    let started = std::time::Instant::now();
                    match segmenter.segment_face(image.as_raw(), width, height, mesh) {
                        Ok(part) => {
                            line.push_str(&format!(
                                " [{} ms, agree {:.0}%, gpu={}]",
                                started.elapsed().as_millis(),
                                part.agreement * 100.0,
                                segmenter.on_gpu
                            ));
                            parts.push(part);
                        }
                        Err(error) => line.push_str(&format!(" [error {error}]")),
                    }
                }
                println!("{line}");
                if !gpu || segmenter.on_gpu {
                    let mut composed = image.clone().into_raw();
                    let overlay = render_overlay(width, height, &parts, 0.8);
                    for (pixel, over) in composed.chunks_exact_mut(4).zip(overlay.chunks_exact(4)) {
                        super::super::face_mesh::blend_over(
                            pixel,
                            [over[0], over[1], over[2], 255],
                            over[3] as f32 / 255.0,
                        );
                    }
                    image::RgbaImage::from_raw(width, height, composed)
                        .unwrap()
                        .save(dir.join(format!("parts_{gpu}_{name}.png")))
                        .unwrap();
                }
            }
        }
    }
}
