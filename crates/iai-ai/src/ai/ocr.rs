//! Reading a line of print: PaddleOCR's PP-OCRv4 recogniser (Apache-2.0),
//! in the ONNX form RapidOCR publishes, run on a strip of a picture that
//! holds one line of text. Its characters come in the model itself.

use std::path::PathBuf;

use crate::model_store::{self, Slot};

/// The height the model reads at; the width follows the strip's shape.
const HEIGHT: usize = 48;
const MAX_WIDTH: usize = 1600;

/// Where the model is, when it is on this machine.
pub fn model_path() -> Option<PathBuf> {
    model_store::locate(Slot::Ocr)
}

/// The folder, in any model folder, where the person puts PaddleOCR's
/// Vietnamese (latin) recogniser: its `.onnx` and its characters, one a
/// line, in a `.txt` beside it (plan M3.2, M0.3: the words of a
/// Vietnamese page read with their marks).
pub const VIETNAMESE_DIR: &str = "ocr-vi";

/// The Vietnamese recogniser and its characters, when on this machine.
pub fn vietnamese_model() -> Option<(PathBuf, Option<PathBuf>)> {
    vietnamese_in(&model_store::roots())
}

/// [`vietnamese_model`] in `roots`.
pub fn vietnamese_in(roots: &[PathBuf]) -> Option<(PathBuf, Option<PathBuf>)> {
    roots.iter().find_map(|root| {
        let dir = root.join(VIETNAMESE_DIR);
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .ok()?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .collect();
        files.sort();
        let with = |ext: &str| {
            files
                .iter()
                .find(|f| {
                    f.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
                })
                .cloned()
        };
        Some((with("onnx")?, with("txt")))
    })
}

/// The best line reader on this machine: the Vietnamese one when the
/// person put it there, else the one iAi fetches.
pub fn load_best() -> Result<LineReader, String> {
    if let Some((model, chars)) = vietnamese_model()
        && let Ok(reader) = LineReader::load_with(&model, chars.as_deref())
    {
        return Ok(reader);
    }
    let path = model_path().ok_or_else(|| "the OCR model is not on this machine".to_string())?;
    LineReader::load(&path)
}

/// Whether any line reader is on this machine.
pub fn any_model() -> bool {
    vietnamese_model().is_some() || model_path().is_some()
}

/// The model, fetched once (some 11 MB) into the main model folder when it
/// is not on this machine, from the first of its sources in the author's
/// list that gives the right file; `progress` hears how far, 0 to 1.
pub fn ensure_model(progress: &dyn Fn(f32)) -> Result<PathBuf, String> {
    if let Some(path) = model_store::locate_or_wait(Slot::Ocr) {
        return Ok(path);
    }
    let report = |done: u64, total: u64| {
        if total > 0 {
            progress(done as f32 / total as f32);
        }
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    model_store::fetch::download(Slot::Ocr, &report, &cancel).map_err(|e| e.text())
}

/// The recogniser, loaded once for many lines.
pub struct LineReader {
    session: ort::session::Session,
    /// Index 0 is CTC's blank; then the model's characters, then a space.
    chars: Vec<String>,
}

impl LineReader {
    /// The model at `path`, as [`ensure_model`] gives it: just fetched, the
    /// models' finder may still say it is not there for a few seconds.
    pub fn load(path: &std::path::Path) -> Result<Self, String> {
        Self::load_with(path, None)
    }

    /// A recogniser whose characters are in the model or, when not, in
    /// `chars` (a `.txt`, one a line, as PaddleOCR's dictionaries are; the
    /// `.txt` beside the model when none is given).
    pub fn load_with(
        path: &std::path::Path,
        chars: Option<&std::path::Path>,
    ) -> Result<Self, String> {
        let (session, _) = super::ort_ep::build_session(path, false)?;
        let inside = session.metadata().ok().and_then(|m| m.custom("character"));
        let listed = match inside {
            Some(l) => l,
            None => {
                let file = chars
                    .map(std::path::Path::to_path_buf)
                    .unwrap_or_else(|| path.with_extension("txt"));
                std::fs::read_to_string(&file)
                    .map_err(|_| "OCR model without its characters".to_string())?
            }
        };
        Ok(Self {
            session,
            chars: characters(&listed),
        })
    }

    /// The text of the one line in `rgb` (`width` × `height`, 3 bytes a
    /// pixel), and how sure of its least sure character, 0 to 1.
    pub fn read(
        &mut self,
        rgb: &[u8],
        width: usize,
        height: usize,
    ) -> Result<(String, f32), String> {
        if width == 0 || height == 0 || rgb.len() < width * height * 3 {
            return Err("empty strip".to_string());
        }
        let w = ((HEIGHT * width) as f32 / height as f32).round() as usize;
        let w = w.clamp(16, MAX_WIDTH);
        // Blue, green, red planes as the model learnt them, -1 to 1.
        let mut input = vec![0.0f32; 3 * HEIGHT * w];
        let (fx, fy) = (width as f32 / w as f32, height as f32 / HEIGHT as f32);
        for y in 0..HEIGHT {
            let sy = ((y as f32 + 0.5) * fy - 0.5).clamp(0.0, (height - 1) as f32);
            let (y0, ty) = (sy.floor() as usize, sy.fract());
            let y1 = (y0 + 1).min(height - 1);
            for x in 0..w {
                let sx = ((x as f32 + 0.5) * fx - 0.5).clamp(0.0, (width - 1) as f32);
                let (x0, tx) = (sx.floor() as usize, sx.fract());
                let x1 = (x0 + 1).min(width - 1);
                for c in 0..3 {
                    let p = |xx: usize, yy: usize| rgb[(yy * width + xx) * 3 + c] as f32;
                    let top = p(x0, y0) + (p(x1, y0) - p(x0, y0)) * tx;
                    let bottom = p(x0, y1) + (p(x1, y1) - p(x0, y1)) * tx;
                    let v = top + (bottom - top) * ty;
                    input[(2 - c) * HEIGHT * w + y * w + x] = v / 127.5 - 1.0;
                }
            }
        }
        let tensor =
            ort::value::Tensor::<f32>::from_array(([1i64, 3, HEIGHT as i64, w as i64], input))
                .map_err(|e| format!("OCR input tensor: {e}"))?;
        let input_name = self
            .session
            .inputs()
            .first()
            .map(|i| i.name().to_string())
            .unwrap_or_else(|| "x".to_string());
        let output_name = self
            .session
            .outputs()
            .first()
            .map(|o| o.name().to_string())
            .unwrap_or_default();
        let outputs = self
            .session
            .run(ort::inputs![input_name.as_str() => tensor])
            .map_err(|e| format!("OCR inference: {e}"))?;
        let (shape, scores) = outputs[output_name.as_str()]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("OCR output: {e}"))?;
        let classes = shape.last().copied().unwrap_or(0).max(1) as usize;
        Ok(decode(scores, classes, &self.chars))
    }
}

/// The classes of a recogniser from its listed characters: 0 is CTC's
/// blank, then the list (a trailing line end dropped), then a space.
fn characters(listed: &str) -> Vec<String> {
    let listed = listed.strip_suffix('\n').unwrap_or(listed);
    let listed = listed.strip_suffix('\r').unwrap_or(listed);
    std::iter::once(String::new())
        .chain(
            listed
                .split('\n')
                .map(|c| c.strip_suffix('\r').unwrap_or(c).to_string()),
        )
        .chain(std::iter::once(" ".to_string()))
        .collect()
}

/// Greedy CTC: the likeliest class at each step, repeats and blanks dropped.
fn decode(scores: &[f32], classes: usize, chars: &[String]) -> (String, f32) {
    let (mut text, mut least, mut last) = (String::new(), 1.0f32, 0usize);
    for step in scores.chunks_exact(classes) {
        let (best, p) = step
            .iter()
            .copied()
            .enumerate()
            .fold((0, f32::MIN), |b, (i, p)| if p > b.1 { (i, p) } else { b });
        if best != 0 && best != last {
            text.push_str(chars.get(best).map_or("", String::as_str));
            least = least.min(p);
        }
        last = best;
    }
    let sure = if text.is_empty() { 0.0 } else { least };
    (text, sure)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeats_and_blanks_are_dropped() {
        let chars: Vec<String> = ["", "1", "2", "<"].iter().map(|s| s.to_string()).collect();
        // 1 1 _ 1 2 2 < : "112<".
        let steps = [1, 1, 0, 1, 2, 2, 3];
        let scores: Vec<f32> = steps
            .iter()
            .flat_map(|&s| (0..4).map(move |i| if i == s { 0.9 } else { 0.03 }))
            .collect();
        assert_eq!(decode(&scores, 4, &chars), ("112<".to_string(), 0.9));
    }
}

#[cfg(test)]
mod vietnamese_tests {
    use super::*;

    /// A dictionary's lines are the classes after the blank; a space last;
    /// Windows line ends and a trailing end make no class.
    #[test]
    fn a_dictionarys_characters_are_the_classes() {
        let c = characters("a\r\nă\r\nâ\r\n");
        assert_eq!(c, ["", "a", "ă", "â", " "]);
        assert_eq!(characters("0\n1"), ["", "0", "1", " "]);
    }

    /// The Vietnamese recogniser is found in `ocr-vi` of a model folder,
    /// its characters beside it.
    #[test]
    fn the_vietnamese_reader_is_found_in_its_folder() {
        let root = std::env::temp_dir().join(format!("iai-ocr-vi-{}", std::process::id()));
        let dir = root.join(VIETNAMESE_DIR);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(vietnamese_in(std::slice::from_ref(&root)).is_none());
        std::fs::write(dir.join("latin_rec.onnx"), b"x").unwrap();
        std::fs::write(dir.join("latin_dict.txt"), "a\nb\n").unwrap();
        let (model, chars) = vietnamese_in(std::slice::from_ref(&root)).unwrap();
        assert!(model.ends_with("latin_rec.onnx"));
        assert!(chars.unwrap().ends_with("latin_dict.txt"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
