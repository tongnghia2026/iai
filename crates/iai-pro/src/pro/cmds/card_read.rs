//! «Quét căn cước» of «Điền giấy tờ theo mẫu» (`forms.read_card`): a
//! person read off the photos of their ID card. The QR code of a chip card
//! (on the front of the cards of 2021, the back of those of 2024) holds the
//! ID number, the name, birthday, sex, place of residence and the day the
//! card was issued, as the card prints them, accents and all: it is cut from
//! the photo by the card's corners, closer than the card laid flat would
//! give it, and read. A card whose code does not read gives its number to
//! the OCR, when its model is on this machine. Nothing leaves the machine.

use std::collections::BTreeMap;
use std::sync::Mutex;

use iai_ai::ai::ocr::{self, LineReader};
use iai_engine::{
    Apply, CmdError, Command, CommandMeta, Effect, ErrorCode, Job, Plan, Session, Validate,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::card_sheet::{CARD_MM, From, Ready, Wanted, another_by_print, file_name, make, read};
use crate::pro::forms::{Person, text};

/// At most this many photos at a time: the two sides, and two more.
const MOST_PHOTOS: usize = 4;
/// At most this many cards in one photo (both sides shot together).
const MOST_IN_A_PHOTO: usize = 2;
/// A photo larger than this, in pixels a side, is looked at whole only
/// scaled down to it.
const WHOLE_SIDE: usize = 4000;

/// Where the QR code is on each kind of card, in millimetres from its
/// top-left upright, with room about it for the card not cut quite at its
/// edges.
fn qr_box(kind: &str) -> Option<(f32, f32, f32, f32)> {
    match kind {
        "front-2021" => Some((56.0, 0.0, CARD_MM.0, 24.0)),
        "back-2024" => Some((52.0, 0.0, CARD_MM.0, 28.0)),
        _ => None,
    }
}

/// The point of the photo at (`u`, `v`) across and down the card (0 to 1),
/// its corners `q` (top-left, top-right, bottom-right, bottom-left): the
/// square-to-quadrilateral homography (Heckbert).
fn on_photo(q: &[(f32, f32); 4], u: f32, v: f32) -> (f32, f32) {
    let [(x0, y0), (x1, y1), (x2, y2), (x3, y3)] = *q;
    let (dx1, dx2, sx) = (x1 - x2, x3 - x2, x0 - x1 + x2 - x3);
    let (dy1, dy2, sy) = (y1 - y2, y3 - y2, y0 - y1 + y2 - y3);
    let den = dx1 * dy2 - dx2 * dy1;
    let (g, h) = if den.abs() < 1e-9 {
        (0.0, 0.0)
    } else {
        ((sx * dy2 - dx2 * sy) / den, (dx1 * sy - sx * dy1) / den)
    };
    let (a, b, c) = (x1 - x0 + g * x1, x3 - x0 + h * x3, x0);
    let (d, e, f) = (y1 - y0 + g * y1, y3 - y0 + h * y3, y0);
    let w = g * u + h * v + 1.0;
    ((a * u + b * v + c) / w, (d * u + e * v + f) / w)
}

/// A grey picture, a byte a pixel.
struct Grey {
    px: Vec<u8>,
    w: usize,
    h: usize,
}

impl Grey {
    fn of_rgba(rgba: &[u8], w: usize, h: usize) -> Self {
        let px = rgba
            .chunks_exact(4)
            .map(|p| ((p[0] as u32 * 77 + p[1] as u32 * 150 + p[2] as u32 * 29) >> 8) as u8)
            .collect();
        Self { px, w, h }
    }

    /// The value at (`x`, `y`), between pixels blended; white off the edge.
    fn at(&self, x: f32, y: f32) -> u8 {
        if self.w == 0 || self.h == 0 || !(x.is_finite() && y.is_finite()) {
            return 255;
        }
        if x < -1.0 || y < -1.0 || x > self.w as f32 || y > self.h as f32 {
            return 255;
        }
        let (x, y) = (
            x.clamp(0.0, (self.w - 1) as f32),
            y.clamp(0.0, (self.h - 1) as f32),
        );
        let (x0, y0) = (x.floor() as usize, y.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (tx, ty) = (x - x0 as f32, y - y0 as f32);
        let p = |xx: usize, yy: usize| self.px[yy * self.w + xx] as f32;
        let top = p(x0, y0) + (p(x1, y0) - p(x0, y0)) * tx;
        let bottom = p(x0, y1) + (p(x1, y1) - p(x0, y1)) * tx;
        (top + (bottom - top) * ty).round().clamp(0.0, 255.0) as u8
    }

    /// The part of the card with corners `q` in this photo inside `b`
    /// (millimetres), upright, `per_mm` pixels a millimetre.
    fn patch(&self, q: &[(f32, f32); 4], b: (f32, f32, f32, f32), per_mm: f32) -> Grey {
        let (w, h) = (
            ((b.2 - b.0) * per_mm).round().max(1.0) as usize,
            ((b.3 - b.1) * per_mm).round().max(1.0) as usize,
        );
        let mut px = Vec::with_capacity(w * h);
        for j in 0..h {
            for i in 0..w {
                let (mx, my) = (
                    b.0 + (i as f32 + 0.5) / per_mm,
                    b.1 + (j as f32 + 0.5) / per_mm,
                );
                let (x, y) = on_photo(q, mx / CARD_MM.0, my / CARD_MM.1);
                px.push(self.at(x - 0.5, y - 0.5));
            }
        }
        Grey { px, w, h }
    }

    /// The photo no larger than `side` pixels a side.
    fn at_most(self, side: usize) -> Grey {
        let long = self.w.max(self.h);
        if long <= side {
            return self;
        }
        let scale = long as f32 / side as f32;
        let (w, h) = (
            ((self.w as f32 / scale) as usize).max(1),
            ((self.h as f32 / scale) as usize).max(1),
        );
        let mut px = Vec::with_capacity(w * h);
        for j in 0..h {
            for i in 0..w {
                px.push(self.at(
                    (i as f32 + 0.5) * scale - 0.5,
                    (j as f32 + 0.5) * scale - 0.5,
                ));
            }
        }
        Grey { px, w, h }
    }

    /// The texts of the QR codes in it.
    fn qr_texts(&self) -> Vec<String> {
        if self.w < 21 || self.h < 21 {
            return Vec::new();
        }
        let mut prepared = rqrr::PreparedImage::prepare_from_greyscale(self.w, self.h, |x, y| {
            self.px[y * self.w + x]
        });
        prepared
            .detect_grids()
            .into_iter()
            .filter_map(|grid| {
                let mut bytes = Vec::new();
                grid.decode_to(&mut bytes).ok()?;
                Some(String::from_utf8_lossy(&bytes).into_owned())
            })
            .collect()
    }
}

/// `g` with its edges made crisper (unsharp mask over a box of `2r + 1`):
/// a code blurred by the lens stands out from the card's pattern.
fn sharpened(g: &Grey, r: usize) -> Grey {
    let blur = box_blur(&g.px, g.w, g.h, r);
    let px =
        g.px.iter()
            .zip(&blur)
            .map(|(&p, &b)| (p as f32 + 1.5 * (p as f32 - b as f32)).clamp(0.0, 255.0) as u8)
            .collect();
    Grey { px, w: g.w, h: g.h }
}

/// The mean of each pixel's square of `2r + 1` (a summed table).
fn box_blur(px: &[u8], w: usize, h: usize, r: usize) -> Vec<u8> {
    let mut sum = vec![0u64; (w + 1) * (h + 1)];
    for y in 0..h {
        let mut row = 0u64;
        for x in 0..w {
            row += px[y * w + x] as u64;
            sum[(y + 1) * (w + 1) + x + 1] = sum[y * (w + 1) + x + 1] + row;
        }
    }
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        let (y0, y1) = (y.saturating_sub(r), (y + r + 1).min(h));
        for x in 0..w {
            let (x0, x1) = (x.saturating_sub(r), (x + r + 1).min(w));
            let total = sum[y1 * (w + 1) + x1] + sum[y0 * (w + 1) + x0]
                - sum[y0 * (w + 1) + x1]
                - sum[y1 * (w + 1) + x0];
            out.push((total / ((y1 - y0) * (x1 - x0)) as u64) as u8);
        }
    }
    out
}

/// The texts of the QR codes in `g` told black from white by each pixel's
/// neighbourhood (an eighth of the patch), not by one threshold: the card's
/// pattern is lighter in some places than others.
fn qr_texts_local(g: &Grey) -> Vec<String> {
    if g.w < 21 || g.h < 21 {
        return Vec::new();
    }
    let r = (g.w.min(g.h) / 16).max(4);
    let mean = box_blur(&g.px, g.w, g.h, r);
    let mut prepared = rqrr::PreparedImage::prepare_from_bitmap(g.w, g.h, |x, y| {
        let i = y * g.w + x;
        (g.px[i] as i32) < mean[i] as i32 - 6
    });
    prepared
        .detect_grids()
        .into_iter()
        .filter_map(|grid| {
            let mut bytes = Vec::new();
            grid.decode_to(&mut bytes).ok()?;
            Some(String::from_utf8_lossy(&bytes).into_owned())
        })
        .collect()
}

/// The person a chip card's QR code holds: «number|old number|name|
/// birthday|sex|place of residence|day issued», the days as ddmmyyyy. Read
/// by what each part looks like, so a part more or less still reads.
pub fn parse_qr(text: &str) -> Option<Person> {
    let parts: Vec<&str> = text.trim().split('|').map(str::trim).collect();
    let number = parts.first()?;
    if number.len() != 12 || !number.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let mut person = Person::new();
    person.insert("so_dinh_danh".into(), number.to_string());
    let (mut days, mut words) = (Vec::new(), Vec::new());
    for part in parts.iter().skip(1).filter(|p| !p.is_empty()) {
        if part.chars().all(|c| c.is_ascii_digit()) {
            if part.len() == 8
                && let Some(day) = text::parse_date(part)
            {
                days.push(day.text());
            }
            // Else the old nine-digit ID.
            continue;
        }
        match text::fold(part).as_str() {
            "nam" => {
                person.insert("gioi_tinh".into(), "Nam".into());
            }
            "nu" => {
                person.insert("gioi_tinh".into(), "Nữ".into());
            }
            _ => words.push(*part),
        }
    }
    let name = words.first()?;
    person.insert("ho_ten".into(), name.to_uppercase());
    if let Some(home) = words.get(1) {
        person.insert("thuong_tru".into(), home.to_string());
    }
    if let Some(born) = days.first() {
        person.insert("ngay_sinh".into(), born.clone());
    }
    if days.len() >= 2
        && let Some(issued) = days.last()
    {
        person.insert("ngay_cap".into(), issued.clone());
    }
    person.insert("quoc_tich".into(), "Việt Nam".into());
    Some(person)
}

/// One card found in a photo, and what read on it.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CardSeen {
    /// The photo's file name.
    pub photo: String,
    /// `front-2021`, `back-2021`, `front-2024`, `back-2024`, or "" when its
    /// print was not recognised.
    pub kind: String,
    /// Its QR code read.
    pub qr: bool,
    /// What the OCR read on it when its code did not read: the ID number,
    /// and off a back's machine-readable lines the birthday and sex.
    pub read: BTreeMap<String, String>,
}

/// The cards of one photo: each laid flat, the second when both sides were
/// shot together.
fn cards_of(path: &str) -> Vec<Ready> {
    let Ok(first) = make(Wanted {
        from: From::File(path.to_string()),
        corners: None,
        turn: 0,
        screen: false,
    }) else {
        return Vec::new();
    };
    let mut cards = vec![first];
    while cards.len() < MOST_IN_A_PHOTO {
        let covered: Vec<[(f32, f32); 4]> = cards
            .iter()
            .filter_map(|c| c.cut.as_ref().map(|cut| cut.corners))
            .collect();
        match another_by_print(path, &covered) {
            Some(card) => cards.push(card),
            None => break,
        }
    }
    cards
}

/// The person the QR code of a card holds, the code at `b` (millimetres)
/// of the card with corners `q`: looked at finer and finer, plain, sharpened
/// as much as it was enlarged and told black from white about each pixel,
/// and told about each pixel alone (measured 03/11 on 19 cards of customers'
/// photos: these four ways at these four sizes read every card any of 24
/// did; the others were too small in the photo to read at all).
fn qr_on_card(grey: &Grey, q: &[(f32, f32); 4], b: (f32, f32, f32, f32)) -> Option<Person> {
    let top = ((q[1].0 - q[0].0).powi(2) + (q[1].1 - q[0].1).powi(2)).sqrt();
    let native = (top / CARD_MM.0).max(1.0);
    [16.0f32, 24.0, 32.0, 40.0].into_iter().find_map(|per_mm| {
        let patch = grey.patch(q, b, per_mm);
        let r = ((per_mm / native).round() as usize).max(1);
        let sharp = sharpened(&patch, r);
        [
            patch.qr_texts(),
            qr_texts_local(&sharp),
            qr_texts_local(&patch),
            sharp.qr_texts(),
        ]
        .iter()
        .flatten()
        .find_map(|t| parse_qr(t))
    })
}

/// The birthday and sex of a card's back, read off its machine-readable
/// lines: «YYMMDD c S …» (ICAO 9303), the birthday's check digit right.
pub fn birth_in_machine_lines(lines: &[String]) -> Option<(String, &'static str)> {
    let this_year = text::today().year;
    lines.iter().find_map(|line| {
        let chars: Vec<char> = line
            .chars()
            .filter(|c| !c.is_whitespace())
            .flat_map(char::to_uppercase)
            .collect();
        chars.windows(8).find_map(|w| {
            if !w[..7].iter().all(char::is_ascii_digit) {
                return None;
            }
            let sex = match w[7] {
                'M' => "Nam",
                'F' => "Nữ",
                _ => return None,
            };
            let digit = |c: &char| c.to_digit(10).unwrap_or(0);
            let sum: u32 = w[..6]
                .iter()
                .zip([7, 3, 1].iter().cycle())
                .map(|(c, weight)| digit(c) * weight)
                .sum();
            if sum % 10 != digit(&w[6]) {
                return None;
            }
            let two = |at: usize| digit(&w[at]) * 10 + digit(&w[at + 1]);
            let yy = two(0) as i32;
            let year = if 2000 + yy <= this_year {
                2000 + yy
            } else {
                1900 + yy
            };
            let day = text::parse_date(&format!("{:02}/{:02}/{year}", two(4), two(2)))?;
            Some((day.text(), sex))
        })
    })
}

/// The lines of print of a card's back where its machine-readable lines
/// are, read by the OCR.
fn machine_lines_read(card: &image::RgbaImage, reader: &Mutex<LineReader>) -> Vec<String> {
    let per_mm = card.width() as f32 / CARD_MM.0;
    let (x0, y0, x1, y1) = (1.0f32, 33.0f32, 85.0f32, 54.0f32);
    let (bx, by) = ((x0 * per_mm) as u32, (y0 * per_mm) as u32);
    let (bw, bh) = (
        ((x1 - x0) * per_mm) as u32,
        ((y1 - y0) * per_mm).min(card.height() as f32 - by as f32) as u32,
    );
    let band = image::imageops::crop_imm(card, bx, by, bw, bh).to_image();
    let pitch = super::card_folder::LINE_PITCH_MM * per_mm;
    [None, Some(pitch)]
        .into_iter()
        .flat_map(|finer| super::card_folder::text_lines(&band, finer))
        .filter_map(|strip| {
            let rgb = image::DynamicImage::ImageRgba8(strip).to_rgb8();
            let (w, h) = rgb.dimensions();
            let mut reader = reader.lock().ok()?;
            reader
                .read(rgb.as_raw(), w as usize, h as usize)
                .ok()
                .map(|(text, _)| text)
        })
        .collect()
}

/// What one photo gives: its cards, each with what the OCR read on it when
/// its code did not read, and the person its QR code holds.
fn read_photo(path: &str, reader: Option<&Mutex<LineReader>>) -> (Vec<CardSeen>, Option<Person>) {
    let Ok(canvas) = read(path) else {
        return (Vec::new(), None);
    };
    let (w, h) = (canvas.width as usize, canvas.height as usize);
    let grey = Grey::of_rgba(&canvas.flatten_for_export(), w, h);
    let mut seen = Vec::new();
    let mut person = None;
    for card in cards_of(path) {
        let (kind, corners) = card
            .cut
            .as_ref()
            .map(|c| (c.kind.clone(), Some(c.corners)))
            .unwrap_or_default();
        let found = match (qr_box(&kind), corners) {
            (Some(b), Some(q)) => qr_on_card(&grey, &q, b),
            _ => None,
        };
        let mut read = Person::new();
        if let (None, Some(reader)) = (&found, reader)
            && !kind.is_empty()
        {
            if let Some(number) = super::card_folder::read_card(&card.image, &kind, reader) {
                read.insert("so_dinh_danh".into(), number);
            }
            if kind.starts_with("back")
                && let Some((born, sex)) =
                    birth_in_machine_lines(&machine_lines_read(&card.image, reader))
            {
                read.insert("ngay_sinh".into(), born);
                read.insert("gioi_tinh".into(), sex.into());
            }
        }
        seen.push(CardSeen {
            photo: file_name(path),
            kind,
            qr: found.is_some(),
            read,
        });
        if person.is_none() {
            person = found;
        }
    }
    // The code not found on a card: looked for in the whole photo (a card
    // whose print was not recognised, or its corners a little off).
    if person.is_none() {
        person = grey
            .at_most(WHOLE_SIDE)
            .qr_texts()
            .iter()
            .find_map(|t| parse_qr(t));
        if let (Some(_), Some(card)) = (&person, seen.first_mut()) {
            card.qr = true;
        }
    }
    (seen, person)
}

/// Which year's card it is, from its kind.
fn card_year(kind: &str) -> Option<&'static str> {
    if kind.ends_with("2021") {
        Some("2021")
    } else if kind.ends_with("2024") {
        Some("2024")
    } else {
        None
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ReadCardParams {
    /// The photos of the card: its front, its back, or both in one photo.
    #[schemars(length(min = 1, max = 4))]
    pub paths: Vec<String>,
}

impl Validate for ReadCardParams {}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CardRead {
    /// What was read, by field, as `forms.fill` takes a person.
    pub person: BTreeMap<String, String>,
    /// Each card found, and what read on it.
    pub cards: Vec<CardSeen>,
    pub message: String,
}

/// What the person sees of a reading: what came of it and what to do.
fn message(person: &Person, cards: &[CardSeen]) -> String {
    if cards.iter().any(|c| c.qr) {
        let got: Vec<&str> = [
            ("ho_ten", "họ tên"),
            ("ngay_sinh", "ngày sinh"),
            ("gioi_tinh", "giới tính"),
            ("so_dinh_danh", "số căn cước"),
            ("thuong_tru", "nơi thường trú"),
            ("ngay_cap", "ngày cấp"),
        ]
        .iter()
        .filter(|(k, _)| person.contains_key(*k))
        .map(|(_, vi)| *vi)
        .collect();
        return format!(
            "Đã đọc mã QR trên căn cước: {}. Soát lại trước khi điền.",
            got.join(", ")
        );
    }
    let has_code = cards
        .iter()
        .any(|c| qr_box(&c.kind).is_some() || c.kind.is_empty());
    let hint = if has_code {
        "ảnh chụp mã QR chưa rõ, chụp lại gần hơn, đủ sáng, không lóa"
    } else {
        "mã QR nằm ở mặt trước thẻ 2021 hoặc mặt sau thẻ 2024, hãy chọn thêm ảnh mặt đó"
    };
    let got: Vec<&str> = [
        ("so_dinh_danh", "số căn cước"),
        ("ngay_sinh", "ngày sinh"),
        ("gioi_tinh", "giới tính"),
    ]
    .iter()
    .filter(|(k, _)| person.contains_key(*k))
    .map(|(_, vi)| *vi)
    .collect();
    if got.is_empty() {
        format!("Không đọc được mã QR ({hint}).")
    } else {
        format!(
            "Không đọc được mã QR ({hint}). Chỉ đọc được {}; gõ thêm họ tên, nơi thường trú, \
             ngày cấp.",
            got.join(", ")
        )
    }
}

/// The person of `paths`: the first QR code read, what the OCR read
/// filling what it lacks; the card's year from its print.
fn read_paths(paths: &[String], reader: Option<&Mutex<LineReader>>) -> CardRead {
    let mut cards = Vec::new();
    let mut person = None;
    for path in paths {
        let (seen, read) = read_photo(path, reader);
        cards.extend(seen);
        if person.is_none() {
            person = read;
        }
    }
    let mut person = person.unwrap_or_default();
    for card in &cards {
        for (field, value) in &card.read {
            person.entry(field.clone()).or_insert_with(|| value.clone());
        }
    }
    if let Some(year) = cards.iter().find_map(|c| card_year(&c.kind)) {
        person.insert("loai_the".into(), year.into());
    }
    let message = message(&person, &cards);
    CardRead {
        person,
        cards,
        message,
    }
}

static READ_CARD: CommandMeta = CommandMeta {
    id: "forms.read_card",
    label_vi: "Quét căn cước",
    label_en: "Read An ID Card",
    doc: "Read a person off the photos of their Vietnamese ID card (1-4 photos: the front, the \
          back, or both sides in one photo) for `forms.fill`: the chip card's QR code (front of \
          the 2021 cards, back of the 2024 ones) gives the ID number, the full name with its \
          accents, birthday, sex, place of residence and the day issued; a card whose code does \
          not read gives its ID number, and a back its birthday and sex off its machine-readable \
          lines (OCR, when its model is on this machine). Answers \
          `person` (field → value, the keys `forms.fill` takes), the cards found and a line for \
          the person. Nothing leaves the machine.",
    effects: &[Effect::ReadFiles, Effect::LocalAi],
    featured: false,
};

pub struct ReadCard;

impl Command for ReadCard {
    type Params = ReadCardParams;
    type Output = CardRead;

    fn meta(&self) -> &'static CommandMeta {
        &READ_CARD
    }

    /// The photos' names may be the customer's.
    fn private_params(&self) -> &'static [&'static str] {
        &["paths"]
    }

    fn plan(&self, _s: &mut Session<'_>, p: ReadCardParams) -> Result<Plan<CardRead>, CmdError> {
        if p.paths.len() > MOST_PHOTOS {
            return Err(CmdError::new(
                ErrorCode::TooLarge,
                format!("{} photos; at most {MOST_PHOTOS}", p.paths.len()),
            )
            .vi(format!(
                "Chọn tối đa {MOST_PHOTOS} ảnh căn cước của một người"
            )));
        }
        if let Some(missing) = p.paths.iter().find(|p| !std::path::Path::new(p).is_file()) {
            return Err(
                CmdError::new(ErrorCode::NotFound, format!("{missing}: no such file"))
                    .vi(format!("Không thấy ảnh {}", file_name(missing))),
            );
        }
        // Made here, not first from a pool thread (see `CardSheet::plan`).
        super::card_sheet::known();
        Ok(Plan::Job(Job {
            doc: None,
            label_vi: "Đang đọc căn cước".into(),
            work: Box::new(move |cx| {
                cx.progress(0.1, "Đang tìm thẻ trong ảnh…");
                // The OCR only where its model already is: no fetch here.
                let reader = ocr::model_path()
                    .and_then(|model| LineReader::load(&model).ok())
                    .map(Mutex::new);
                let read = read_paths(&p.paths, reader.as_ref());
                if read.cards.is_empty() && read.person.is_empty() {
                    return Err(
                        CmdError::new(ErrorCode::NotFound, "no ID card in the photos")
                            .vi("Không tìm thấy căn cước trong ảnh đã chọn"),
                    );
                }
                Ok(Box::new(move |_s: &mut Session<'_>| Ok(read)) as Apply<CardRead>)
            }),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Opt-in: the patch where the QR code is looked for on each card of the
    /// photos of IAI_CARDS, written into IAI_CARDS_DUMP (outside the repo).
    #[test]
    #[ignore]
    fn dump_qr_patches() {
        let (Ok(dir), Ok(out)) = (std::env::var("IAI_CARDS"), std::env::var("IAI_CARDS_DUMP"))
        else {
            return;
        };
        let _ = std::fs::create_dir_all(&out);
        let mut photos: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .collect();
        photos.sort();
        for (i, photo) in photos.iter().enumerate() {
            let path = photo.display().to_string();
            let Ok(canvas) = read(&path) else { continue };
            let (w, h) = (canvas.width as usize, canvas.height as usize);
            let grey = Grey::of_rgba(&canvas.flatten_for_export(), w, h);
            for (k, card) in cards_of(&path).iter().enumerate() {
                let Some(cut) = card.cut.as_ref() else {
                    continue;
                };
                let Some(b) = qr_box(&cut.kind) else { continue };
                let patch = grey.patch(&cut.corners, b, 16.0);
                let image =
                    image::GrayImage::from_raw(patch.w as u32, patch.h as u32, patch.px).unwrap();
                image.save(format!("{out}/{i:02}_{k}.png")).unwrap();
            }
        }
    }

    /// Opt-in: on each card with a code in the photos of IAI_CARDS, which
    /// ways of looking read it (no word of what it holds is printed).
    #[test]
    #[ignore]
    fn try_qr_ways() {
        let Ok(dir) = std::env::var("IAI_CARDS") else {
            return;
        };
        let mut photos: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect();
        photos.sort();
        let ways: Vec<(&str, Box<dyn Fn(&Grey, usize) -> bool>)> = vec![
            ("plain", Box::new(|g: &Grey, _| !g.qr_texts().is_empty())),
            (
                "sharp2",
                Box::new(|g: &Grey, _| !sharpened(g, 2).qr_texts().is_empty()),
            ),
            (
                "sharpR",
                Box::new(|g: &Grey, r| !sharpened(g, r).qr_texts().is_empty()),
            ),
            (
                "local",
                Box::new(|g: &Grey, _| !qr_texts_local(g).is_empty()),
            ),
            (
                "sharp2+local",
                Box::new(|g: &Grey, _| !qr_texts_local(&sharpened(g, 2)).is_empty()),
            ),
            (
                "sharpR+local",
                Box::new(|g: &Grey, r| !qr_texts_local(&sharpened(g, r)).is_empty()),
            ),
        ];
        let mut wins = std::collections::BTreeMap::<String, usize>::new();
        let mut cards_with_code = 0;
        let mut any = 0;
        for (i, photo) in photos.iter().enumerate() {
            let path = photo.display().to_string();
            let Ok(canvas) = read(&path) else { continue };
            let (w, h) = (canvas.width as usize, canvas.height as usize);
            let grey = Grey::of_rgba(&canvas.flatten_for_export(), w, h);
            for card in cards_of(&path) {
                let Some(cut) = card.cut.as_ref() else {
                    continue;
                };
                let Some(b) = qr_box(&cut.kind) else { continue };
                cards_with_code += 1;
                let q = cut.corners;
                let top = ((q[1].0 - q[0].0).powi(2) + (q[1].1 - q[0].1).powi(2)).sqrt();
                let native = top / CARD_MM.0;
                let mut ok = Vec::new();
                for per_mm in [16.0, 24.0, 32.0, 40.0] {
                    let patch = grey.patch(&q, b, per_mm);
                    let r = ((per_mm / native).round() as usize).max(1);
                    for (name, way) in &ways {
                        if way(&patch, r) {
                            ok.push(format!("{name}@{per_mm}"));
                        }
                    }
                }
                any += usize::from(!ok.is_empty());
                for k in &ok {
                    *wins.entry(k.clone()).or_default() += 1;
                }
                eprintln!("#{i:02} {} native {native:.1}/mm: {ok:?}", cut.kind);
            }
        }
        eprintln!("{cards_with_code} cards with a code, {any} read some way; {wins:?}");
    }

    #[test]
    fn the_corners_of_the_card_map_to_the_corners_of_the_photo() {
        let q = [(100.0, 50.0), (900.0, 80.0), (880.0, 600.0), (120.0, 560.0)];
        for ((u, v), want) in [
            ((0.0, 0.0), q[0]),
            ((1.0, 0.0), q[1]),
            ((1.0, 1.0), q[2]),
            ((0.0, 1.0), q[3]),
        ] {
            let (x, y) = on_photo(&q, u, v);
            assert!(
                (x - want.0).abs() < 0.01 && (y - want.1).abs() < 0.01,
                "{u},{v}: {x},{y}"
            );
        }
        // A card lying square: its middle in the middle.
        let flat = [(0.0, 0.0), (856.0, 0.0), (856.0, 540.0), (0.0, 540.0)];
        let (x, y) = on_photo(&flat, 0.5, 0.5);
        assert!((x - 428.0).abs() < 0.01 && (y - 270.0).abs() < 0.01);
    }

    #[test]
    fn the_qr_code_of_a_chip_card_gives_the_person() {
        let person = parse_qr(
            "079190001234|271234567|Trần Thị Bình|05091990|Nữ|Thôn 3, Xã Bình Sơn, Huyện Long Thành, Đồng Nai|12082021",
        )
        .unwrap();
        assert_eq!(person["so_dinh_danh"], "079190001234");
        assert_eq!(person["ho_ten"], "TRẦN THỊ BÌNH");
        assert_eq!(person["ngay_sinh"], "05/09/1990");
        assert_eq!(person["gioi_tinh"], "Nữ");
        assert_eq!(
            person["thuong_tru"],
            "Thôn 3, Xã Bình Sơn, Huyện Long Thành, Đồng Nai"
        );
        assert_eq!(person["ngay_cap"], "12/08/2021");
        // No old ID, and a part more at the end.
        let person = parse_qr(
            "079090009876||Lê Văn An|01011985|Nam|Phường 1, Quận 3, TP Hồ Chí Minh|15072024|",
        )
        .unwrap();
        assert_eq!(person["ho_ten"], "LÊ VĂN AN");
        assert_eq!(person["gioi_tinh"], "Nam");
        assert_eq!(person["ngay_cap"], "15/07/2024");
        // Not a card's code.
        assert!(parse_qr("https://example.com").is_none());
        assert!(parse_qr("12345|x").is_none());
    }

    #[test]
    fn a_backs_machine_lines_give_the_birthday_and_sex() {
        let lines = |second: &str| {
            vec![
                "IDVNM0901234567079190001234<<6".to_string(),
                second.to_string(),
                "TRAN<<THI<BINH<<<<<<<<<<<<<<<<".to_string(),
            ]
        };
        assert_eq!(
            birth_in_machine_lines(&lines("9009051F3009059VNM<<<<<<<<<<<8")),
            Some(("05/09/1990".to_string(), "Nữ"))
        );
        // Spaces the OCR put in, lower case, a man born this century.
        assert_eq!(
            birth_in_machine_lines(&lines("030 1154 m3301158vnm<<<<<<<<<<<2")),
            Some(("15/01/2003".to_string(), "Nam"))
        );
        // A check digit that does not agree: a digit misread.
        assert_eq!(
            birth_in_machine_lines(&lines("9009061F3009059VNM<<<<<<<<<<<8")),
            None
        );
    }

    #[test]
    fn a_qr_code_drawn_on_a_card_is_read_through_the_cards_corners() {
        // A code made here, put on a blank card where a 2021 front has it,
        // the card then seen at a slant.
        let text = "079190001234|271234567|Trần Thị Bình|05091990|Nữ|Thôn 3, Xã Bình Sơn, Đồng Nai|12082021";
        let code = qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Medium).unwrap();
        let per_mm = 12.0;
        let (cw, ch) = ((CARD_MM.0 * per_mm) as usize, (CARD_MM.1 * per_mm) as usize);
        let mut card = vec![235u8; cw * ch];
        let (x0, y0, side) = (66.0 * per_mm, 3.0 * per_mm, 15.0 * per_mm);
        let module = side / code.size() as f32;
        for y in 0..ch {
            for x in 0..cw {
                let (mx, my) = ((x as f32 - x0) / module, (y as f32 - y0) / module);
                if mx >= 0.0 && my >= 0.0 && code.get_module(mx as i32, my as i32) {
                    card[y * cw + x] = 30;
                }
            }
        }
        let card = Grey {
            px: card,
            w: cw,
            h: ch,
        };
        // The photo: the card at a slant on grey.
        let (pw, ph) = (1400usize, 1000usize);
        let q = [
            (150.0, 120.0),
            (1250.0, 180.0),
            (1210.0, 860.0),
            (170.0, 820.0),
        ];
        let mut photo = Vec::with_capacity(pw * ph);
        for y in 0..ph {
            for x in 0..pw {
                // Which point of the card is here: found by walking back.
                photo.push(card_at(&card, &q, x as f32 + 0.5, y as f32 + 0.5));
            }
        }
        let photo = Grey {
            px: photo,
            w: pw,
            h: ph,
        };
        let b = qr_box("front-2021").unwrap();
        let read = photo.patch(&q, b, 16.0).qr_texts();
        assert_eq!(read.first().map(String::as_str), Some(text));
        assert_eq!(parse_qr(&read[0]).unwrap()["ho_ten"], "TRẦN THỊ BÌNH");
    }

    /// The card's grey at the photo's point (`x`, `y`), or the grey of the
    /// table: found by searching the card for the point that maps there.
    fn card_at(card: &Grey, q: &[(f32, f32); 4], x: f32, y: f32) -> u8 {
        // Newton's steps on (u, v) from the middle.
        let (mut u, mut v) = (0.5f32, 0.5f32);
        for _ in 0..12 {
            let (px, py) = on_photo(q, u, v);
            let e = 1e-3;
            let (ux, uy) = on_photo(q, u + e, v);
            let (vx, vy) = on_photo(q, u, v + e);
            let (a, b, c, d) = ((ux - px) / e, (vx - px) / e, (uy - py) / e, (vy - py) / e);
            let det = a * d - b * c;
            if det.abs() < 1e-9 {
                break;
            }
            let (rx, ry) = (x - px, y - py);
            u += (d * rx - b * ry) / det;
            v += (-c * rx + a * ry) / det;
        }
        if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
            return 128;
        }
        card.at(u * card.w as f32 - 0.5, v * card.h as f32 - 0.5)
    }

    /// Opt-in: IAI_CARDS is a folder of ID card photos; how many read, by
    /// what, printed without a word of what they hold:
    /// `cargo test -p iai-pro --lib measure_card_reading -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn measure_card_reading() {
        let Ok(dir) = std::env::var("IAI_CARDS") else {
            return;
        };
        let reader = ocr::model_path()
            .and_then(|model| LineReader::load(&model).ok())
            .map(Mutex::new);
        let mut photos: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| ["jpg", "jpeg", "png"].contains(&e.to_lowercase().as_str()))
            })
            .collect();
        photos.sort();
        let (mut with_code, mut read_code, mut by_ocr) = (0, 0, 0);
        for (i, photo) in photos.iter().enumerate() {
            let started = std::time::Instant::now();
            let (cards, person) = read_photo(&photo.display().to_string(), reader.as_ref());
            let kinds: Vec<&str> = cards.iter().map(|c| c.kind.as_str()).collect();
            let coded = cards.iter().any(|c| qr_box(&c.kind).is_some());
            with_code += usize::from(coded);
            read_code += usize::from(person.is_some());
            by_ocr += usize::from(cards.iter().any(|c| !c.read.is_empty()));
            let fields: Vec<&String> = person.iter().flat_map(|p| p.keys()).collect();
            let ocr: Vec<&String> = cards.iter().flat_map(|c| c.read.keys()).collect();
            eprintln!(
                "#{i:02} {kinds:?} qr={} fields={fields:?} ocr={ocr:?} {:.1}s",
                person.is_some(),
                started.elapsed().as_secs_f32()
            );
        }
        eprintln!(
            "{} photos; {with_code} with a side that has a code; code read on {read_code}; OCR read on {by_ocr}",
            photos.len()
        );
    }
}
