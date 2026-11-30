//! `vector.check_text`: the machine reads back the picture where each text
//! layer of the drawing sits and says where what was typed differs, digits
//! first (a wrong price on a redrawn price list is the worst mistake). Uses
//! the OCR model when it is on this machine; nothing leaves it.

use std::sync::Mutex;

use iai_ai::ai::ocr;
use iai_doc::layer::LayerType;
use iai_engine::{
    Apply, CmdError, Command, CommandMeta, Effect, ErrorCode, Job, Plan, Session, Validate,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::vector_trace::{page_pixels, source_index};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CheckTextParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The picture layer; as for vector.objects when omitted.
    pub source: Option<u32>,
    /// Only these text layers; every visible one when omitted.
    pub layers: Option<Vec<u32>>,
}
impl Validate for CheckTextParams {}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LineCheck {
    pub layer: u32,
    pub name: String,
    /// The line as typed.
    pub typed: String,
    /// What the machine read on the picture there.
    pub read: String,
    /// How sure the reading is, 0 to 1.
    pub sure: f32,
    /// The digits of the two differ: check this line first.
    pub digits_differ: bool,
    /// How alike the two are, 0 to 1 (letters, accents and case ignored).
    pub alike: f32,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TextChecked {
    /// Lines read back.
    pub checked: usize,
    /// Lines the machine read surely and found the same.
    pub same: usize,
    /// Lines the machine read surely and found different: in `worst`.
    pub suspicious: usize,
    /// Lines the machine could not read surely (small or styled letters):
    /// look at those yourself, the machine says nothing of them.
    pub unchecked: usize,
    /// The suspicious lines, the least alike first, 20 at most.
    pub worst: Vec<LineCheck>,
    /// A few of the unchecked lines' layer ids, to look at.
    pub unchecked_layers: Vec<u32>,
}

/// Under this the reading says nothing (09/11: 126 of 518 small labels of
/// a periodic table read wrong, and the agent rightly ignored them all).
const SURE: f32 = 0.6;
/// The most suspicious lines given back.
const WORST: usize = 20;

/// Whether the machine's reading can judge the line: sure, and not cut
/// short (a reading of a third of the line says nothing of the rest).
fn readable(l: &LineCheck) -> bool {
    let (typed, read) = (plain(&l.typed).len(), plain(&l.read).len());
    l.sure >= SURE && read >= 1 && read * 10 >= typed * 6
}

fn suspicious(l: &LineCheck) -> bool {
    l.digits_differ || l.alike < 0.7
}

/// The lines summed up: counts, the worst suspicious ones.
fn summed(lines: Vec<LineCheck>) -> TextChecked {
    let checked = lines.len();
    let (sure, unsure): (Vec<LineCheck>, Vec<LineCheck>) = lines.into_iter().partition(readable);
    let (mut worst, same): (Vec<LineCheck>, Vec<LineCheck>) =
        sure.into_iter().partition(suspicious);
    // Digits first, then the least alike.
    worst.sort_by(|a, b| {
        b.digits_differ
            .cmp(&a.digits_differ)
            .then(a.alike.total_cmp(&b.alike))
    });
    let suspicious = worst.len();
    worst.truncate(WORST);
    let mut unchecked_layers: Vec<u32> = unsure.iter().map(|l| l.layer).collect();
    unchecked_layers.dedup();
    unchecked_layers.truncate(10);
    TextChecked {
        checked,
        same: same.len(),
        suspicious,
        unchecked: unsure.len(),
        worst,
        unchecked_layers,
    }
}

static CHECK_TEXT: CommandMeta = CommandMeta {
    id: "vector.check_text",
    label_vi: "Soát chữ và số",
    label_en: "Check Text",
    doc: "Read back, by machine (OCR), the picture where each text layer of the drawing is and \
          compare it with what was typed, line by line: `digitsDiffer` marks a number typed \
          differently (a price, a phone number), `alike` how close the words are. On a redraw \
          sheet the drawing's text is read against the picture beside it. Only lines the \
          machine reads surely are judged: the 20 worst come back in `worst`, the rest are \
          counted (`same`; `unchecked`: small or styled letters it could not read, look at \
          those by eye). Look at every suspicious line yourself before fixing: the machine \
          can be wrong too.",
    effects: &[Effect::Query, Effect::LocalAi],
    featured: false,
};

pub struct CheckTextCmd;

/// A line to read: the layer, the text typed, the picture's pixels there.
struct Strip {
    layer: u32,
    name: String,
    typed: String,
    rgb: Vec<u8>,
    w: usize,
    h: usize,
}

fn digits(s: &str) -> String {
    s.chars().filter(char::is_ascii_digit).collect()
}

/// Letters and digits only, without accents, lower case.
fn plain(s: &str) -> Vec<char> {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à' | 'á' | 'ả' | 'ã' | 'ạ' | 'ă' | 'ằ' | 'ắ' | 'ẳ' | 'ẵ' | 'ặ' | 'â' | 'ầ' | 'ấ'
            | 'ẩ' | 'ẫ' | 'ậ' => 'a',
            'è' | 'é' | 'ẻ' | 'ẽ' | 'ẹ' | 'ê' | 'ề' | 'ế' | 'ể' | 'ễ' | 'ệ' => {
                'e'
            }
            'ì' | 'í' | 'ỉ' | 'ĩ' | 'ị' => 'i',
            'ò' | 'ó' | 'ỏ' | 'õ' | 'ọ' | 'ô' | 'ồ' | 'ố' | 'ổ' | 'ỗ' | 'ộ' | 'ơ' | 'ờ' | 'ớ'
            | 'ở' | 'ỡ' | 'ợ' => 'o',
            'ù' | 'ú' | 'ủ' | 'ũ' | 'ụ' | 'ư' | 'ừ' | 'ứ' | 'ử' | 'ữ' | 'ự' => {
                'u'
            }
            'ỳ' | 'ý' | 'ỷ' | 'ỹ' | 'ỵ' => 'y',
            'đ' => 'd',
            c => c,
        })
        .filter(|c| c.is_alphanumeric())
        .collect()
}

/// 1 less the edit distance over the longer length.
pub fn alike(a: &str, b: &str) -> f32 {
    let (a, b) = (plain(a), plain(b));
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut row = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            row[j + 1] = (prev[j] + cost).min(prev[j + 1] + 1).min(row[j] + 1);
        }
        prev = row;
    }
    let d = prev[b.len()] as f32;
    1.0 - d / a.len().max(b.len()) as f32
}

impl Command for CheckTextCmd {
    type Params = CheckTextParams;
    type Output = TextChecked;
    fn meta(&self) -> &'static CommandMeta {
        &CHECK_TEXT
    }
    fn plan(&self, s: &mut Session<'_>, p: CheckTextParams) -> Result<Plan<TextChecked>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        let canvas = s.canvas(Some(doc))?;
        let idx = source_index(canvas, p.source)?;
        let page = page_pixels(canvas, idx);
        let (pw, ph) = (canvas.width as i32, canvas.height as i32);
        let dx = super::vector_beside::layout(canvas).map_or(0, |at| at.dx);
        let stack = &canvas.layer_stack;
        let mut strips = Vec::new();
        for (i, l) in stack.layers.iter().enumerate() {
            let LayerType::Text(td) = &l.layer_type else {
                continue;
            };
            if !stack.is_effectively_visible(i)
                || p.layers.as_ref().is_some_and(|ids| !ids.contains(&l.id))
            {
                continue;
            }
            let Some((x0, y0, x1, y1)) = l.tiles.content_bounds() else {
                continue;
            };
            let lines: Vec<&str> = td
                .content
                .lines()
                .filter(|t| !t.trim().is_empty())
                .collect();
            if lines.is_empty() {
                continue;
            }
            // The text's box on the picture, a little larger.
            let pad = ((y1 - y0) / (lines.len() as i32 * 6)).max(2);
            let bx0 = (l.offset.0 + x0 - dx - pad).clamp(0, pw);
            let bx1 = (l.offset.0 + x1 - dx + pad).clamp(0, pw);
            let by0 = (l.offset.1 + y0 - pad).clamp(0, ph);
            let by1 = (l.offset.1 + y1 + pad).clamp(0, ph);
            if bx1 - bx0 < 4 || by1 - by0 < 4 {
                continue;
            }
            let step = (by1 - by0) as f32 / lines.len() as f32;
            for (k, line) in lines.iter().enumerate() {
                let sy0 = by0 + (k as f32 * step) as i32;
                let sy1 = (by0 + ((k + 1) as f32 * step) as i32).min(by1);
                let (w, h) = ((bx1 - bx0) as usize, (sy1 - sy0).max(1) as usize);
                let mut rgb = Vec::with_capacity(w * h * 3);
                for y in sy0..sy0 + h as i32 {
                    for x in bx0..bx1 {
                        let o = ((y * pw + x) * 4) as usize;
                        let q = page.get(o..o + 4).unwrap_or(&[255, 255, 255, 0]);
                        let a = u32::from(q[3]);
                        for c in &q[..3] {
                            rgb.push(((u32::from(*c) * a + 255 * (255 - a)) / 255) as u8);
                        }
                    }
                }
                strips.push(Strip {
                    layer: l.id,
                    name: l.name.clone(),
                    typed: (*line).to_string(),
                    rgb,
                    w,
                    h,
                });
            }
        }
        if strips.is_empty() {
            return Err(CmdError::new(ErrorCode::NotFound, "no text layer to check")
                .vi("Không có lớp chữ nào để soát"));
        }
        if !ocr::any_model() {
            return Err(
                CmdError::new(ErrorCode::NotFound, "the OCR model is not on this machine")
                    .vi("Máy này chưa có model đọc chữ (OCR)"),
            );
        }
        Ok(Plan::Job(Job {
            doc: None,
            label_vi: "Đang soát chữ và số".into(),
            work: Box::new(move |cx| {
                // The Vietnamese reader when the person put it there.
                let reader = ocr::load_best().map_err(|e| CmdError::new(ErrorCode::Internal, e))?;
                let reader = Mutex::new(reader);
                let n = strips.len();
                let mut lines = Vec::with_capacity(n);
                for (i, st) in strips.into_iter().enumerate() {
                    cx.progress(i as f32 / n as f32, "Đang đọc chữ…");
                    let (read, sure) = reader
                        .lock()
                        .map_err(|_| CmdError::internal("ocr lock"))?
                        .read(&st.rgb, st.w, st.h)
                        .unwrap_or_default();
                    lines.push(LineCheck {
                        layer: st.layer,
                        name: st.name,
                        digits_differ: digits(&st.typed) != digits(&read),
                        alike: (alike(&st.typed, &read) * 100.0).round() / 100.0,
                        typed: st.typed,
                        read,
                        sure: (sure * 100.0).round() / 100.0,
                    });
                }
                Ok(Box::new(move |_s: &mut Session<'_>| Ok(summed(lines))) as Apply<TextChecked>)
            }),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alike_ignores_accents_and_case_and_digits_are_compared() {
        assert!((alike("Phở bò 45.000đ", "PHO BO 45.000D") - 1.0).abs() < 1e-6);
        assert!(alike("Cà phê sữa", "Ca phe sua") > 0.99);
        assert!(alike("Trà đá", "Bánh mì") < 0.5);
        assert_ne!(digits("45.000"), digits("46.000"));
        assert_eq!(digits("0912 345 678"), digits("0912.345.678"));
    }

    fn line(typed: &str, read: &str, sure: f32) -> LineCheck {
        LineCheck {
            layer: 1,
            name: String::new(),
            typed: typed.into(),
            read: read.into(),
            sure,
            digits_differ: digits(typed) != digits(read),
            alike: alike(typed, read),
        }
    }

    #[test]
    fn only_sure_whole_readings_are_judged_and_the_answer_stays_short() {
        let mut lines = vec![
            line("Giá 45.000đ", "Gia 46.000d", 0.9),
            line("Carbon", "Carbon", 0.9),
            // Unsure, or cut short: no word on them.
            line("Hydrogen", "Hy", 0.95),
            line("1.008", "7", 0.3),
        ];
        for _ in 0..40 {
            lines.push(line("Bánh mì", "Trà đá", 0.8));
        }
        let out = summed(lines);
        assert_eq!(out.checked, 44);
        assert_eq!(out.same, 1);
        assert_eq!(out.unchecked, 2);
        assert_eq!(out.suspicious, 41);
        assert_eq!(out.worst.len(), WORST);
        assert!(out.worst[0].digits_differ, "the price comes first");
    }
}
