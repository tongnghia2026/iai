//! The models the portrait retouch shares: the face detector (YuNet), the
//! face restorer (GFPGAN) and the upscaler (Real-ESRGAN), each run through
//! ONNX Runtime from a file the model store found and checked (its hash, or
//! the shape of a model of the same family the user put there). What was
//! the AI Auto Retouch pipeline is gone.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};

use crate::model_store::{self, Slot};

use image::{RgbaImage, imageops};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

const DEFAULT_TILE: u32 = 512;
const DEFAULT_OVERLAP: u32 = 64;
const FACE_ALIGNMENT_SIDE: u32 = 512;
const FACE_ALIGNMENT_TARGET: [[f32; 2]; 5] = [
    [192.98138, 239.94708],
    [318.90277, 240.19360],
    [256.63416, 314.01935],
    [201.26117, 371.41043],
    [313.08905, 371.15118],
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModelId {
    FaceDetector,
    Gfpgan,
    RealesrganGeneral,
    RealesrganRrdbX2,
    RealesrganRrdb,
}

impl ModelId {
    /// Its place in the model store's table.
    pub const fn slot(self) -> Slot {
        match self {
            Self::FaceDetector => Slot::FaceDetector,
            Self::Gfpgan => Slot::Gfpgan,
            Self::RealesrganGeneral => Slot::RealesrganGeneral,
            Self::RealesrganRrdbX2 => Slot::RealesrganRrdbX2,
            Self::RealesrganRrdb => Slot::RealesrganRrdb,
        }
    }

    pub const fn directory(self) -> &'static str {
        self.slot().model().dir
    }

    pub const fn default_file(self) -> &'static str {
        self.slot().model().file
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::FaceDetector => "YuNet Face Detector + 5 Landmarks",
            Self::Gfpgan => "GFPGAN v1.4",
            Self::RealesrganGeneral => "Real-ESRGAN General x4v3",
            Self::RealesrganRrdbX2 => "Real-ESRGAN RRDB x2",
            Self::RealesrganRrdb => "Real-ESRGAN RRDB x4",
        }
    }

    pub const fn expected_sha256(self) -> &'static str {
        self.slot().model().sha256
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ModelMetadata {
    pub id: ModelId,
    pub display_name: String,
    pub model_path: String,
    pub input_size: u32,
    pub provider: String,
    pub supports_cpu: bool,
    pub tile_size: u32,
    pub overlap: u32,
    pub version: String,
    pub source: String,
    pub license: String,
    pub required: bool,
}

impl ModelMetadata {
    pub fn for_id(id: ModelId) -> Self {
        Self {
            id,
            display_name: id.display_name().to_string(),
            model_path: format!("{}/{}", id.directory(), id.default_file()),
            input_size: match id {
                ModelId::FaceDetector => 640,
                ModelId::RealesrganGeneral
                | ModelId::RealesrganRrdbX2
                | ModelId::RealesrganRrdb => 256,
                _ => 512,
            },
            provider: "ONNX Runtime Auto (DirectML GPU -> CPU)".to_string(),
            supports_cpu: true,
            tile_size: DEFAULT_TILE,
            overlap: DEFAULT_OVERLAP,
            version: "Phase2-ColorFix".to_string(),
            source: "See docs/AI_MODELS.md".to_string(),
            license: "See upstream model license".to_string(),
            required: !matches!(id, ModelId::RealesrganRrdbX2 | ModelId::RealesrganRrdb),
        }
    }
}

#[derive(Clone, Debug)]
struct FaceDetection {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    landmarks: [[f32; 2]; 5],
    score: f32,
}

#[derive(Clone, Copy, Debug)]
struct SimilarityTransform {
    a: f32,
    b: f32,
    tx: f32,
    ty: f32,
}

impl SimilarityTransform {
    fn fit(source: &[[f32; 2]; 5], target: &[[f32; 2]; 5]) -> Result<Self, String> {
        let source_mean = source.iter().fold([0.0f32; 2], |mut sum, point| {
            sum[0] += point[0] / 5.0;
            sum[1] += point[1] / 5.0;
            sum
        });
        let target_mean = target.iter().fold([0.0f32; 2], |mut sum, point| {
            sum[0] += point[0] / 5.0;
            sum[1] += point[1] / 5.0;
            sum
        });
        let mut denominator = 0.0f32;
        let mut real = 0.0f32;
        let mut imaginary = 0.0f32;
        for (source, target) in source.iter().zip(target.iter()) {
            let sx = source[0] - source_mean[0];
            let sy = source[1] - source_mean[1];
            let tx = target[0] - target_mean[0];
            let ty = target[1] - target_mean[1];
            denominator += sx * sx + sy * sy;
            real += sx * tx + sy * ty;
            imaginary += sx * ty - sy * tx;
        }
        if denominator <= f32::EPSILON {
            return Err("Face alignment landmarks are degenerate".to_string());
        }
        let a = real / denominator;
        let b = imaginary / denominator;
        if a * a + b * b <= f32::EPSILON {
            return Err("Face alignment transform is singular".to_string());
        }
        Ok(Self {
            a,
            b,
            tx: target_mean[0] - a * source_mean[0] + b * source_mean[1],
            ty: target_mean[1] - b * source_mean[0] - a * source_mean[1],
        })
    }

    fn target_to_source(self, x: f32, y: f32) -> (f32, f32) {
        let determinant = self.a * self.a + self.b * self.b;
        let x = x - self.tx;
        let y = y - self.ty;
        (
            (self.a * x + self.b * y) / determinant,
            (-self.b * x + self.a * y) / determinant,
        )
    }
}

fn bilinear_rgba(rgba: &[u8], width: u32, height: u32, x: f32, y: f32) -> [u8; 4] {
    if x < 0.0 || y < 0.0 || x > width as f32 - 1.0 || y > height as f32 - 1.0 {
        return [0, 0, 0, 255];
    }
    let x0 = x.floor() as u32;
    let y0 = y.floor() as u32;
    let x1 = (x0 + 1).min(width - 1);
    let y1 = (y0 + 1).min(height - 1);
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let mut result = [0u8; 4];
    for channel in 0..4 {
        let sample = |sample_x: u32, sample_y: u32| {
            rgba[(sample_y as usize * width as usize + sample_x as usize) * 4 + channel] as f32
        };
        let top = sample(x0, y0) * (1.0 - fx) + sample(x1, y0) * fx;
        let bottom = sample(x0, y1) * (1.0 - fx) + sample(x1, y1) * fx;
        result[channel] = (top * (1.0 - fy) + bottom * fy).clamp(0.0, 255.0).round() as u8;
    }
    result
}

/// The face restore model (GFPGAN family) on one aligned RGBA crop,
/// [`FACE_ALIGNMENT_SIDE`] square.
fn restore_aligned_crop(
    session: &mut ort::session::Session,
    input_name: &str,
    crop: &[u8],
) -> Result<RgbaImage, String> {
    let aligned_pixels = (FACE_ALIGNMENT_SIDE * FACE_ALIGNMENT_SIDE) as usize;
    let mut chw = vec![0.0f32; aligned_pixels * 3];
    for (index, pixel) in crop.chunks_exact(4).enumerate() {
        chw[index] = pixel[0] as f32 / 127.5 - 1.0;
        chw[aligned_pixels + index] = pixel[1] as f32 / 127.5 - 1.0;
        chw[aligned_pixels * 2 + index] = pixel[2] as f32 / 127.5 - 1.0;
    }
    let tensor = ort::value::Tensor::<f32>::from_array((
        [
            1i64,
            3,
            FACE_ALIGNMENT_SIDE as i64,
            FACE_ALIGNMENT_SIDE as i64,
        ],
        chw,
    ))
    .map_err(|e| format!("GFPGAN input tensor: {e}"))?;
    let outputs = session
        .run(ort::inputs![input_name => tensor])
        .map_err(|e| format!("GFPGAN inference: {e}"))?;
    let (_, data) = outputs[0]
        .try_extract_tensor::<f32>()
        .map_err(|e| format!("GFPGAN output tensor: {e}"))?;
    if data.len() != aligned_pixels * 3 {
        return Err(format!(
            "GFPGAN output contract mismatch: expected {} RGB values, got {}",
            aligned_pixels * 3,
            data.len()
        ));
    }

    // GFPGAN outputs [0,1]; some drop-in aligned-face models such as
    // RestoreFormer++ output [-1,1]. Detect the signed range once and
    // map it back to [0,1] so a custom face model decodes correctly.
    let signed_output = data.iter().copied().fold(f32::INFINITY, f32::min) < -0.1;
    let decode = |value: f32| {
        let value = if signed_output {
            (value + 1.0) * 0.5
        } else {
            value
        };
        (value.clamp(0.0, 1.0) * 255.0).round() as u8
    };
    let mut restored = RgbaImage::new(FACE_ALIGNMENT_SIDE, FACE_ALIGNMENT_SIDE);
    for index in 0..aligned_pixels {
        restored.put_pixel(
            (index % FACE_ALIGNMENT_SIDE as usize) as u32,
            (index / FACE_ALIGNMENT_SIDE as usize) as u32,
            image::Rgba([
                decode(data[index]),
                decode(data[aligned_pixels + index]),
                decode(data[aligned_pixels * 2 + index]),
                255,
            ]),
        );
    }
    Ok(restored)
}

/// A face brought to the restore model's frame (eyes, nose and mouth at
/// fixed places of a square) beside the model's restored version of it.
pub struct RestoredFace {
    /// RGB (0..1) of the photo's square and of what the model made of it,
    /// row by row, [`RestoredFace::SIDE`] pixels each way.
    pub source: Vec<[f32; 3]>,
    pub restored: Vec<[f32; 3]>,
    transform: SimilarityTransform,
}

impl RestoredFace {
    pub const SIDE: usize = FACE_ALIGNMENT_SIDE as usize;

    /// `[a, b, tx, ty]` of the map from the photo to the square: photo pixel
    /// (x, y) lies at (a·x − b·y + tx, b·x + a·y + ty).
    pub fn square_from_photo(&self) -> [f32; 4] {
        let t = self.transform;
        [t.a, t.b, t.tx, t.ty]
    }

    /// Square pixels per photo pixel: above 1 for a face smaller than the
    /// square.
    pub fn scale(&self) -> f32 {
        self.transform.a.hypot(self.transform.b)
    }
}

/// The face restore model on its own, for callers that mix its detail
/// themselves (Chỉnh chân dung). On the CPU: the model is too large for small
/// graphics cards, where a failed DirectML run stalls the app.
pub struct FaceRestorer {
    session: ort::session::Session,
    input_name: String,
}

impl FaceRestorer {
    /// Whether a model file is in place (its checksum is read on `load`).
    pub fn installed() -> bool {
        model_path(ModelId::Gfpgan).is_file()
    }

    pub fn load() -> Result<Self, String> {
        let runner = LocalOnnxRunner::new(ModelId::Gfpgan);
        if !runner.available() {
            return Err("thiếu model phục hồi khuôn mặt (models\\gfpgan)".to_string());
        }
        let session = runner.build_session("GFPGAN")?;
        let input_name = session
            .inputs()
            .first()
            .map(|input| input.name().to_string())
            .unwrap_or_else(|| "input".to_string());
        Ok(Self {
            session,
            input_name,
        })
    }

    /// Restore the face whose eye centres, nose tip and mouth corners (the
    /// image's left one first) are `landmarks`, in pixels of `rgba`, in the
    /// framing the model was trained on.
    pub fn restore(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        landmarks: &[[f32; 2]; 5],
    ) -> Result<RestoredFace, String> {
        let framing = Self::framing(landmarks)?;
        self.restore_framed(rgba, width, height, framing)
    }

    /// The framing the model was trained on for a face with these
    /// `landmarks`, as [`RestoredFace::square_from_photo`] gives it.
    pub fn framing(landmarks: &[[f32; 2]; 5]) -> Result<[f32; 4], String> {
        let t = SimilarityTransform::fit(landmarks, &FACE_ALIGNMENT_TARGET)?;
        Ok([t.a, t.b, t.tx, t.ty])
    }

    /// Restore the square of `rgba` that `square_from_photo` maps the photo
    /// to (see [`RestoredFace::square_from_photo`]): a framing of the
    /// caller's choice, such as a wider one that takes in more hair.
    pub fn restore_framed(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        square_from_photo: [f32; 4],
    ) -> Result<RestoredFace, String> {
        if width == 0 || height == 0 || rgba.len() != width as usize * height as usize * 4 {
            return Err("GFPGAN: invalid image".to_string());
        }
        let [a, b, tx, ty] = square_from_photo;
        if a * a + b * b <= f32::EPSILON {
            return Err("GFPGAN: invalid framing".to_string());
        }
        let transform = SimilarityTransform { a, b, tx, ty };
        let side = FACE_ALIGNMENT_SIDE as usize;
        // A face larger than the square is averaged down, not point sampled;
        // past the photo's edge its last pixels repeat.
        let photo_per_square = 1.0 / transform.a.hypot(transform.b);
        let taps = (photo_per_square.ceil() as usize).clamp(1, 6);
        let norm = 1.0 / (taps * taps) as f32;
        let (max_x, max_y) = (width as f32 - 1.0, height as f32 - 1.0);
        let mut crop = vec![0u8; side * side * 4];
        crop.par_chunks_mut(side * 4)
            .enumerate()
            .for_each(|(row, line)| {
                for col in 0..side {
                    let mut sum = [0.0f32; 3];
                    for ty in 0..taps {
                        for tx in 0..taps {
                            let u = col as f32 + (tx as f32 + 0.5) / taps as f32 - 0.5;
                            let v = row as f32 + (ty as f32 + 0.5) / taps as f32 - 0.5;
                            let (x, y) = transform.target_to_source(u, v);
                            let pixel = bilinear_rgba(
                                rgba,
                                width,
                                height,
                                x.clamp(0.0, max_x),
                                y.clamp(0.0, max_y),
                            );
                            for channel in 0..3 {
                                sum[channel] += pixel[channel] as f32;
                            }
                        }
                    }
                    let pixel = &mut line[col * 4..col * 4 + 4];
                    for channel in 0..3 {
                        pixel[channel] = (sum[channel] * norm).round() as u8;
                    }
                    pixel[3] = 255;
                }
            });
        let restored = restore_aligned_crop(&mut self.session, &self.input_name, &crop)?;
        let unit = |pixels: &[u8]| -> Vec<[f32; 3]> {
            pixels
                .chunks_exact(4)
                .map(|p| [p[0], p[1], p[2]].map(|v| v as f32 / 255.0))
                .collect()
        };
        Ok(RestoredFace {
            source: unit(&crop),
            restored: unit(restored.as_raw()),
            transform,
        })
    }
}

/// A Real-ESRGAN model on its own, for callers that mix its picture in
/// themselves (the clothes of Chỉnh chân dung). On the CPU, as
/// [`FaceRestorer`].
pub struct Upscaler {
    session: ort::session::Session,
    input_name: String,
}

impl Upscaler {
    /// The models it runs, the one preferred first: the x2 RRDB keeps cloth
    /// and stitching natural at a few seconds a garment, the small general
    /// model is faster and flatter, the x4 RRDB the slowest.
    const CHOICES: [ModelId; 3] = [
        ModelId::RealesrganRrdbX2,
        ModelId::RealesrganGeneral,
        ModelId::RealesrganRrdb,
    ];

    /// Whether a model file is in place (its checksum is read on `load`).
    pub fn installed() -> bool {
        Self::CHOICES.iter().any(|&id| model_path(id).is_file())
    }

    pub fn load() -> Result<Self, String> {
        let runner = Self::CHOICES
            .into_iter()
            .map(LocalOnnxRunner::new)
            .find(|runner| runner.available())
            .ok_or_else(|| "thiếu model làm nét (models\\realesrgan)".to_string())?;
        let session = runner.build_session("Real-ESRGAN")?;
        let input_name = session
            .inputs()
            .first()
            .map(|input| input.name().to_string())
            .unwrap_or_else(|| "input".to_string());
        Ok(Self {
            session,
            input_name,
        })
    }

    /// `rgb` (0..1, `width` x `height`, row by row) drawn larger: the
    /// picture, and how many times larger each way the model made it.
    pub fn run(
        &mut self,
        rgb: &[[f32; 3]],
        width: usize,
        height: usize,
    ) -> Result<(Vec<[f32; 3]>, usize), String> {
        if width == 0 || height == 0 || rgb.len() != width * height {
            return Err("Real-ESRGAN: invalid image".to_string());
        }
        // The x2 model folds pixels in pairs: an odd side repeats its last
        // row or column.
        let (padded_w, padded_h) = (width + width % 2, height + height % 2);
        let plane = padded_w * padded_h;
        let mut chw = vec![0.0f32; plane * 3];
        for y in 0..padded_h {
            for x in 0..padded_w {
                let pixel = rgb[y.min(height - 1) * width + x.min(width - 1)];
                for (channel, value) in pixel.into_iter().enumerate() {
                    chw[channel * plane + y * padded_w + x] = value;
                }
            }
        }
        let tensor = ort::value::Tensor::<f32>::from_array((
            [1i64, 3, padded_h as i64, padded_w as i64],
            chw,
        ))
        .map_err(|e| format!("Real-ESRGAN input tensor: {e}"))?;
        let outputs = self
            .session
            .run(ort::inputs![self.input_name.as_str() => tensor])
            .map_err(|e| format!("Real-ESRGAN inference: {e}"))?;
        let (_, data) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("Real-ESRGAN output tensor: {e}"))?;
        let scale = ((data.len() / (plane * 3)) as f64).sqrt().round() as usize;
        if scale == 0 || data.len() != plane * 3 * scale * scale {
            return Err("Real-ESRGAN output contract mismatch".to_string());
        }
        let (out_w, out_plane, stride) = (width * scale, plane * scale * scale, padded_w * scale);
        let mut out = vec![[0.0f32; 3]; out_w * height * scale];
        out.par_chunks_mut(out_w).enumerate().for_each(|(y, line)| {
            for (x, pixel) in line.iter_mut().enumerate() {
                let i = y * stride + x;
                *pixel =
                    std::array::from_fn(|channel| data[channel * out_plane + i].clamp(0.0, 1.0));
            }
        });
        Ok((out, scale))
    }
}

fn face_iou(first: &FaceDetection, second: &FaceDetection) -> f32 {
    let left = first.x.max(second.x);
    let top = first.y.max(second.y);
    let right = (first.x + first.width).min(second.x + second.width);
    let bottom = (first.y + first.height).min(second.y + second.height);
    let intersection = (right - left).max(0.0) * (bottom - top).max(0.0);
    let union = first.width * first.height + second.width * second.height - intersection;
    if union <= f32::EPSILON {
        0.0
    } else {
        intersection / union
    }
}

/// How a model slot's file resolved: none present (or one that cannot be
/// run), one of its known models checked by its hash, or the user's own
/// model of its family ("custom").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelFileStatus {
    Missing,
    Verified,
    Custom,
}

/// Hashes the file the first time it is asked about (remembered by the model
/// store afterwards): hundreds of megabytes for the larger models, so never
/// on the UI thread.
fn model_file_status_at(id: ModelId, path: &Path) -> ModelFileStatus {
    if !path.is_file() {
        return ModelFileStatus::Missing;
    }
    match model_store::check(path, id.slot()) {
        model_store::Check::Verified(_) => ModelFileStatus::Verified,
        model_store::Check::Custom(_) => ModelFileStatus::Custom,
        model_store::Check::Unusable(_) => ModelFileStatus::Missing,
    }
}

/// Lazy local ONNX runner. Each model has an explicit tensor adapter below;
/// incompatible or missing artifacts fall back safely instead of blocking the
/// editor.
pub struct LocalOnnxRunner {
    metadata: ModelMetadata,
    path: PathBuf,
    prefer_gpu: bool,
    provider: AtomicU8,
}

impl LocalOnnxRunner {
    /// The runner of `id`'s model, about to be loaded: a model dropped
    /// anywhere in a model folder is waited for (see
    /// [`model_store::locate_or_wait`]), so never on the UI thread.
    pub fn new(id: ModelId) -> Self {
        let path = model_store::locate_or_wait(id.slot())
            .unwrap_or_else(|| model_store::install_path(id.slot()));
        Self {
            metadata: ModelMetadata::for_id(id),
            path,
            prefer_gpu: false,
            provider: AtomicU8::new(0),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn build_session(&self, label: &str) -> Result<ort::session::Session, String> {
        let cpu_session = || {
            ort::session::Session::builder()
                .map_err(|error| format!("{label} ORT CPU builder: {error}"))?
                .commit_from_file(&self.path)
                .map_err(|error| format!("{label} load model CPU: {error}"))
        };
        if !self.prefer_gpu || !super::ort_ep::DIRECTML {
            self.provider.store(0, Ordering::Relaxed);
            return cpu_session();
        }

        // ONNX Runtime's DirectML EP requires sequential graph execution and
        // memory patterns disabled. If registration or model compilation is
        // unsupported on this adapter, rebuild a clean CPU session.
        let gpu_attempt = (|| {
            let provider = ort::ep::DirectML::default()
                .with_performance_preference(
                    ort::ep::directml::PerformancePreference::HighPerformance,
                )
                .with_device_filter(ort::ep::directml::DeviceFilter::Gpu)
                .build()
                .error_on_failure();
            ort::session::Session::builder()
                .map_err(|error| format!("{label} ORT DirectML builder: {error}"))?
                .with_parallel_execution(false)
                .map_err(|error| format!("{label} DirectML sequential mode: {error}"))?
                .with_memory_pattern(false)
                .map_err(|error| format!("{label} DirectML memory pattern: {error}"))?
                .with_execution_providers([provider])
                .map_err(|error| format!("{label} register DirectML: {error}"))?
                .commit_from_file(&self.path)
                .map_err(|error| format!("{label} load model DirectML: {error}"))
        })();
        match gpu_attempt {
            Ok(session) => {
                self.provider.store(1, Ordering::Relaxed);
                Ok(session)
            }
            Err(_gpu_error) => {
                self.provider.store(0, Ordering::Relaxed);
                cpu_session()
            }
        }
    }

    fn detect_faces_in(
        &self,
        session: &mut ort::session::Session,
        rgba: &[u8],
        width: u32,
        height: u32,
    ) -> Result<Vec<FaceDetection>, String> {
        const DETECTOR_LONG_EDGE: f32 = 640.0;
        const SCORE_THRESHOLD: f32 = 0.65;
        const NMS_THRESHOLD: f32 = 0.30;
        const STRIDES: [u32; 3] = [8, 16, 32];
        let pixels = width as usize * height as usize;
        if self.metadata.id != ModelId::FaceDetector || pixels == 0 || rgba.len() != pixels * 4 {
            return Err("YuNet: invalid detector or RGBA input".to_string());
        }

        let scale = DETECTOR_LONG_EDGE / width.max(height) as f32;
        let scaled_width = ((width as f32 * scale).round() as u32).max(1);
        let scaled_height = ((height as f32 * scale).round() as u32).max(1);
        let padded_width = scaled_width.div_ceil(32) * 32;
        let padded_height = scaled_height.div_ceil(32) * 32;
        let source = RgbaImage::from_raw(width, height, rgba.to_vec())
            .ok_or_else(|| "YuNet: invalid RGBA buffer".to_string())?;
        let resized = imageops::resize(
            &source,
            scaled_width,
            scaled_height,
            imageops::FilterType::Triangle,
        );
        let padded_pixels = padded_width as usize * padded_height as usize;
        let mut bgr = vec![0.0f32; padded_pixels * 3];
        for y in 0..scaled_height {
            for x in 0..scaled_width {
                let pixel = resized.get_pixel(x, y);
                let index = y as usize * padded_width as usize + x as usize;
                bgr[index] = pixel[2] as f32;
                bgr[padded_pixels + index] = pixel[1] as f32;
                bgr[padded_pixels * 2 + index] = pixel[0] as f32;
            }
        }
        let tensor = ort::value::Tensor::<f32>::from_array((
            [1i64, 3, padded_height as i64, padded_width as i64],
            bgr,
        ))
        .map_err(|e| format!("YuNet input tensor: {e}"))?;
        let input_name = session
            .inputs()
            .first()
            .map(|input| input.name().to_string())
            .unwrap_or_else(|| "input".to_string());
        let outputs = session
            .run(ort::inputs![input_name.as_str() => tensor])
            .map_err(|e| format!("YuNet inference: {e}"))?;
        let mut candidates = Vec::new();
        for (level, stride) in STRIDES.into_iter().enumerate() {
            let cols = padded_width / stride;
            let rows = padded_height / stride;
            let anchors = (cols * rows) as usize;
            let cls_name = format!("cls_{stride}");
            let obj_name = format!("obj_{stride}");
            let bbox_name = format!("bbox_{stride}");
            let kps_name = format!("kps_{stride}");
            let (_, cls) = outputs[cls_name.as_str()]
                .try_extract_tensor::<f32>()
                .map_err(|e| format!("YuNet cls output {level}: {e}"))?;
            let (_, obj) = outputs[obj_name.as_str()]
                .try_extract_tensor::<f32>()
                .map_err(|e| format!("YuNet obj output {level}: {e}"))?;
            let (_, bbox) = outputs[bbox_name.as_str()]
                .try_extract_tensor::<f32>()
                .map_err(|e| format!("YuNet bbox output {level}: {e}"))?;
            let (_, kps) = outputs[kps_name.as_str()]
                .try_extract_tensor::<f32>()
                .map_err(|e| format!("YuNet kps output {level}: {e}"))?;
            if cls.len() < anchors
                || obj.len() < anchors
                || bbox.len() < anchors * 4
                || kps.len() < anchors * 10
            {
                return Err(format!("YuNet output contract mismatch at stride {stride}"));
            }
            for row in 0..rows {
                for col in 0..cols {
                    let index = (row * cols + col) as usize;
                    let score = (cls[index].clamp(0.0, 1.0) * obj[index].clamp(0.0, 1.0)).sqrt();
                    if score < SCORE_THRESHOLD {
                        continue;
                    }
                    let center_x = (col as f32 + bbox[index * 4]) * stride as f32;
                    let center_y = (row as f32 + bbox[index * 4 + 1]) * stride as f32;
                    let box_width = bbox[index * 4 + 2].exp() * stride as f32;
                    let box_height = bbox[index * 4 + 3].exp() * stride as f32;
                    let raw_x0 = center_x - box_width * 0.5;
                    let raw_y0 = center_y - box_height * 0.5;
                    let raw_x1 = center_x + box_width * 0.5;
                    let raw_y1 = center_y + box_height * 0.5;
                    let clipped_x0 = raw_x0.clamp(0.0, scaled_width as f32 - 1.0);
                    let clipped_y0 = raw_y0.clamp(0.0, scaled_height as f32 - 1.0);
                    let clipped_x1 = raw_x1.clamp(0.0, scaled_width as f32);
                    let clipped_y1 = raw_y1.clamp(0.0, scaled_height as f32);
                    if clipped_x1 - clipped_x0 < 4.0 || clipped_y1 - clipped_y0 < 4.0 {
                        continue;
                    }
                    let mut landmarks = [[0.0f32; 2]; 5];
                    for landmark in 0..5 {
                        landmarks[landmark][0] =
                            ((kps[index * 10 + landmark * 2] + col as f32) * stride as f32 / scale)
                                .clamp(0.0, width as f32 - 1.0);
                        landmarks[landmark][1] =
                            ((kps[index * 10 + landmark * 2 + 1] + row as f32) * stride as f32
                                / scale)
                                .clamp(0.0, height as f32 - 1.0);
                    }
                    candidates.push(FaceDetection {
                        x: clipped_x0 / scale,
                        y: clipped_y0 / scale,
                        width: (clipped_x1 - clipped_x0) / scale,
                        height: (clipped_y1 - clipped_y0) / scale,
                        landmarks,
                        score,
                    });
                }
            }
        }
        candidates.sort_by(|first, second| second.score.total_cmp(&first.score));
        let mut kept = Vec::new();
        for candidate in candidates {
            if kept
                .iter()
                .all(|existing| face_iou(&candidate, existing) < NMS_THRESHOLD)
            {
                kept.push(candidate);
                if kept.len() >= 32 {
                    break;
                }
            }
        }
        Ok(kept)
    }
}

impl LocalOnnxRunner {
    pub fn available(&self) -> bool {
        // One of the slot's known models, or the user's own of its family.
        !matches!(
            model_file_status_at(self.metadata.id, &self.path),
            ModelFileStatus::Missing
        )
    }
}

/// Where `id`'s model is on this machine, or would be put: cheap, for
/// asking whether it is there.
fn model_path(id: ModelId) -> PathBuf {
    model_store::locate(id.slot()).unwrap_or_else(|| model_store::install_path(id.slot()))
}

/// A YuNet face box (x, y, width, height) with its five keypoints: image-left
/// eye, image-right eye, nose tip, image-left and image-right mouth corners.
#[derive(Clone, Debug)]
pub struct FaceSeed {
    pub rect: [f32; 4],
    pub keypoints: [[f32; 2]; 5],
    pub score: f32,
}

/// YuNet kept loaded for many detections, such as the tiles of a large group
/// photo.
pub struct FaceSeedDetector {
    runner: LocalOnnxRunner,
    session: ort::session::Session,
}

impl FaceSeedDetector {
    pub fn new() -> Result<Self, String> {
        let runner = LocalOnnxRunner::new(ModelId::FaceDetector);
        if !runner.available() {
            return Err(format!(
                "thiếu model tìm mặt YuNet ({})",
                runner.path().display()
            ));
        }
        let session = runner.build_session("YuNet")?;
        Ok(Self { runner, session })
    }

    pub fn detect(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
    ) -> Result<Vec<FaceSeed>, String> {
        Ok(self
            .runner
            .detect_faces_in(&mut self.session, rgba, width, height)?
            .into_iter()
            .map(|face| FaceSeed {
                rect: [face.x, face.y, face.width, face.height],
                keypoints: face.landmarks,
                score: face.score,
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_model_is_the_one_the_store_names_for_its_slot() {
        for id in [
            ModelId::FaceDetector,
            ModelId::Gfpgan,
            ModelId::RealesrganGeneral,
            ModelId::RealesrganRrdbX2,
            ModelId::RealesrganRrdb,
        ] {
            let model = id.slot().model();
            assert_eq!(id.directory(), model.dir);
            assert_eq!(id.default_file(), model.file);
            assert_eq!(id.expected_sha256(), model.sha256);
        }
        // The folders machines in use have.
        assert_eq!(ModelId::FaceDetector.directory(), "face-detector");
        assert_eq!(ModelId::Gfpgan.directory(), "gfpgan");
        assert_eq!(ModelId::RealesrganRrdbX2.directory(), "realesrgan");
    }
}
