//! The redraw sheet's notebook (plan 08/11, §1.3): what the app knows of a
//! redraw, kept with the page (`CanvasMetadata.notes["redraw"]`, JSON), so
//! the next step is worked out from the document, not from a conversation
//! an agent app may have cut short. Not part of the undo history.
//!
//! It holds the printed size, the customer's flags, the regions the
//! picture was cut into (`vector.regions`), the review rounds and the last
//! file saved.

use iai_engine::CmdError;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::canvas::Canvas;

/// The notebook's key in the page's notes.
pub const KEY: &str = "redraw";

/// A paper size, upright.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Paper {
    A5,
    A4,
    A3,
    A2,
}

impl Paper {
    /// Width and height, millimetres, upright.
    pub fn mm(self) -> (f32, f32) {
        match self {
            Paper::A5 => (148.0, 210.0),
            Paper::A4 => (210.0, 297.0),
            Paper::A3 => (297.0, 420.0),
            Paper::A2 => (420.0, 594.0),
        }
    }
}

/// How large the drawing is printed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Print {
    /// The paper it was fitted to, when it was.
    pub paper: Option<Paper>,
    pub width_mm: f32,
    pub height_mm: f32,
}

/// What the customer asked for, beyond the picture.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Flags {
    /// The customer cuts decals, engraves or mills: everything is vector.
    #[serde(default)]
    pub decal: bool,
    /// The picture may be enlarged by the app (the person said so).
    #[serde(default)]
    pub upscale_allowed: bool,
}

/// A region of the picture to draw (`vector.regions`): by the page's
/// pixels over the picture.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Region {
    pub id: u32,
    /// "background", "graphic", "frame", "grid", "rule", "illustration",
    /// "photo" or "text".
    pub kind: String,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    /// A line's words, once read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// What it shows ("Chú ong"), once said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Left out on purpose, and why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip: Option<String>,
    /// The call that draws it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<serde_json::Value>,
}

/// One fault a reviewer found.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Fault {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<u32>,
    pub what: String,
    /// A fault a customer would see at once.
    #[serde(default)]
    pub severe: bool,
}

/// A review round.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Round {
    pub n: u32,
    pub faults: Vec<Fault>,
    /// The reviewer found it good.
    pub ok: bool,
}

/// The last files saved, and the drawing they hold.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Saved {
    pub paths: Vec<String>,
    /// The drawing then ([`super::vector_next::fingerprint`]).
    pub drawing: u64,
    /// It passed the checks then.
    pub ready: bool,
}

/// The notebook.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedrawNote {
    pub version: u32,
    /// The picture redrawn (a hash of its pixels).
    pub picture_hash: u64,
    pub print: Print,
    #[serde(default)]
    pub flags: Flags,
    /// Where the customer's results go (art samples, the files).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub regions: Vec<Region>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rounds: Vec<Round>,
    /// A review round under way: drawing waits for its verdict.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewing: Option<u32>,
    /// The regions the app itself measured short when the round under way
    /// was opened (`vector.review_pack`): an «ok» naming none of them is
    /// not taken (11/11: a periodic table missing most of its symbols was
    /// reviewed «0 faults» in ten seconds).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub measured_short: Vec<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved: Option<Saved>,
    /// An agent asked the app for its lead (`vector.next`): from then on
    /// it draws only once the picture is cut into regions (gate G11).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub led: bool,
    /// The person found the drawing good («Đạt» on the window): no more
    /// review rounds are asked for.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub owner_ok: bool,
    /// The person asked for another review round («Soát thêm» on the
    /// window) when this many rounds were held: one more passed is needed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_more: Option<u32>,
    /// The picture came from the customer's own vector file (.pdf, .svg):
    /// its vectors are taken as they are (`vector.import`) before anything
    /// is drawn (plan §8, point 11).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_file: Option<String>,
    /// The tab `vector.import` opened from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imported: Option<u32>,
}

impl RedrawNote {
    pub fn new(picture_hash: u64, print: Print) -> Self {
        Self {
            version: 1,
            picture_hash,
            print,
            flags: Flags::default(),
            folder: None,
            regions: Vec::new(),
            rounds: Vec::new(),
            reviewing: None,
            measured_short: Vec::new(),
            saved: None,
            led: false,
            owner_ok: false,
            owner_more: None,
            source_file: None,
            imported: None,
        }
    }
}

/// The printed size of a `w` × `h` drawing: as wide as `width_mm`, as tall
/// as `height_mm`, or fitted to `paper` turned the way the picture is (A4
/// when nothing is said). Returns it, and the pixels per inch that make it.
pub fn print_size(
    w: u32,
    h: u32,
    paper: Option<Paper>,
    width_mm: Option<f32>,
    height_mm: Option<f32>,
) -> Result<(Print, f32), CmdError> {
    let (w, h) = (w.max(1) as f32, h.max(1) as f32);
    let ok = |v: f32, name: &str| {
        if v.is_finite() && (5.0..=5000.0).contains(&v) {
            Ok(v)
        } else {
            Err(CmdError::bad_param(name, "5 to 5000 millimetres"))
        }
    };
    // Millimetres per pixel.
    let (per, paper) = match (width_mm, height_mm) {
        (Some(mm), _) => (ok(mm, "widthMm")? / w, None),
        (None, Some(mm)) => (ok(mm, "heightMm")? / h, None),
        (None, None) => {
            let paper = paper.unwrap_or(Paper::A4);
            let (pw, ph) = paper.mm();
            let (pw, ph) = if w > h { (ph, pw) } else { (pw, ph) };
            ((pw / w).min(ph / h), Some(paper))
        }
    };
    let round = |v: f32| (v * 10.0).round() / 10.0;
    Ok((
        Print {
            paper,
            width_mm: round(w * per),
            height_mm: round(h * per),
        },
        25.4 / per,
    ))
}

/// A hash of a picture's pixels.
pub fn picture_hash(rgba: &[u8], w: u32, h: u32) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (w, h).hash(&mut hasher);
    rgba.hash(&mut hasher);
    hasher.finish()
}

/// The page's notebook, when it has one.
pub fn read(canvas: &Canvas) -> Option<RedrawNote> {
    canvas
        .metadata
        .notes
        .get(KEY)
        .and_then(|t| serde_json::from_str(t).ok())
}

/// Keep `note` with the page.
pub fn write(canvas: &mut Canvas, note: &RedrawNote) {
    if let Ok(text) = serde_json::to_string(note) {
        canvas.metadata.notes.insert(KEY.to_string(), text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_fitted_to_its_paper_turned_its_way() {
        // A tall poster on A4: as tall as the paper.
        let (p, ppi) = print_size(1024, 1536, None, None, None).unwrap();
        assert_eq!(p.paper, Some(Paper::A4));
        assert!(
            (p.height_mm - 297.0).abs() < 0.2 && p.width_mm <= 210.0,
            "{p:?}"
        );
        assert!((1536.0 / ppi * 25.4 - 297.0).abs() < 0.2);
        // A wide one on A3: turned.
        let (p, _) = print_size(2000, 1000, Some(Paper::A3), None, None).unwrap();
        assert!((p.width_mm - 420.0).abs() < 0.2 && (p.height_mm - 210.0).abs() < 0.2);
        // A width said in millimetres.
        let (p, ppi) = print_size(1000, 500, None, Some(100.0), None).unwrap();
        assert_eq!((p.width_mm, p.height_mm, p.paper), (100.0, 50.0, None));
        assert!((ppi - 254.0).abs() < 0.01);
        assert!(print_size(10, 10, None, Some(0.0), None).is_err());
    }

    #[test]
    fn the_note_round_trips_on_the_page() {
        let mut canvas = Canvas::new_blank(4, 4);
        let mut note = RedrawNote::new(7, print_size(4, 4, None, None, None).unwrap().0);
        note.regions.push(Region {
            id: 1,
            kind: "text".into(),
            x: 1,
            y: 2,
            w: 3,
            h: 4,
            text: Some("Bài 1".into()),
            name: None,
            skip: None,
            build: None,
        });
        write(&mut canvas, &note);
        assert_eq!(read(&canvas), Some(note));
    }
}
