//! Filling a template in: each blank's value written into the XML where
//! the blank is, the rest of the file left byte for byte as it was. The
//! dots after a value are kept, as many as the line had room for (as a
//! hand fills a form), unless the caller asks for none.

use std::collections::BTreeMap;

use super::blanks::{Flat, Slot, SlotKind, Span};
use super::docx::{Body, PieceKind};
use super::fields::{self, Kind, MAIN};
use super::map::FormMap;
use super::text::{self, Date, escape, parse_date, width};
use super::{FormError, Person, Template};

/// What a template is filled with.
#[derive(Debug, Clone, Default)]
pub struct Input {
    /// The person of each role.
    pub people: BTreeMap<String, Person>,
    /// The people of each table, one a row.
    pub lists: BTreeMap<String, Vec<Person>>,
    /// The paper's own values, by field (or by a blank's label, for one
    /// the app does not know).
    pub values: BTreeMap<String, String>,
    /// Keep the dots after a value.
    pub keep_dots: bool,
    /// The ID photo: its bytes and file extension.
    pub photo: Option<(Vec<u8>, String)>,
    /// The day the paper is made.
    pub today: Option<Date>,
}

/// What was filled.
#[derive(Debug, Clone, Default)]
pub struct Filled {
    pub bytes: Vec<u8>,
    /// The blanks filled, by number.
    pub filled: Vec<usize>,
    /// The blanks left as they were, with their labels.
    pub empty: Vec<(usize, String)>,
    /// Rows added to tables that had too few.
    pub grown: usize,
    pub photo: bool,
}

/// The value of a person's field, worked out from what is known of them.
pub fn person_value(p: &Person, field: &str) -> Option<String> {
    let get = |k: &str| p.get(k).map(|v| v.trim()).filter(|v| !v.is_empty());
    let direct = get(field).map(str::to_string);
    match field {
        "ngay_sinh" | "ngay_cap" | "ngay_vao_doan" | "ngay_vao_dang" => {
            let v = direct?;
            Some(parse_date(&v).map_or(v, |d| d.text()))
        }
        "nam_sinh" => direct.or_else(|| {
            let v = get("ngay_sinh")?;
            Some(parse_date(v).map_or_else(|| v.to_string(), |d| d.year.to_string()))
        }),
        "gioi_tinh" => direct.map(|v| sex(&v).unwrap_or(v)),
        "noi_cap" => direct.or_else(|| issuer(p).map(str::to_string)),
        "so_dinh_danh" => direct.map(|v| v.split_whitespace().collect()),
        _ => direct,
    }
}

/// «Nam» or «Nữ», however typed.
fn sex(v: &str) -> Option<String> {
    match text::fold(v).as_str() {
        "nam" | "m" | "male" | "ong" => Some("Nam".into()),
        "nu" | "f" | "female" | "ba" => Some("Nữ".into()),
        _ => None,
    }
}

/// Who issued a person's card, as its kind or the day it was issued says:
/// the Ministry for cards from 1 July 2024, the police department of
/// administrative order for the chip cards before, the department of
/// residence records for the bar-code cards of 2016 to 2020. None for an
/// old nine-digit ID (the province's police issued it) or an older day.
fn issuer(p: &Person) -> Option<&'static str> {
    const MINISTRY: &str = "Bộ Công an";
    const ORDER: &str = "Cục Cảnh sát QLHC về TTXH";
    const RECORDS: &str = "Cục Cảnh sát ĐKQL cư trú và DLQG về dân cư";
    let digits = p
        .get("so_dinh_danh")
        .map_or(0, |n| n.chars().filter(char::is_ascii_digit).count());
    if digits == 9 {
        return None;
    }
    let kind = p.get("loai_the").map(|k| text::fold(k)).unwrap_or_default();
    if kind.contains("2024") {
        return Some(MINISTRY);
    }
    if kind.contains("2021") {
        return Some(ORDER);
    }
    if kind.contains("2016") {
        return Some(RECORDS);
    }
    let issued = parse_date(p.get("ngay_cap")?)?;
    let from = |year, month| Date {
        year,
        month,
        day: 1,
    };
    if issued >= from(2024, 7) {
        Some(MINISTRY)
    } else if issued >= from(2021, 1) {
        Some(ORDER)
    } else if issued >= from(2016, 1) {
        Some(RECORDS)
    } else {
        None
    }
}

/// The edits made on `word/document.xml`.
struct Edits<'a> {
    body: &'a Body,
    xml: &'a str,
    /// Characters of text pieces replaced: piece → (from, to, new text).
    pieces: BTreeMap<usize, Vec<(usize, usize, String)>>,
    /// Bytes of the XML replaced: (from, to, sequence, new XML).
    raw: Vec<(usize, usize, usize, String)>,
    flats: BTreeMap<usize, Flat>,
}

/// `text` as `w:t` content: lines escaped, breaks between.
fn content(text: &str) -> String {
    text.split('\n')
        .map(escape)
        .collect::<Vec<_>>()
        .join("</w:t><w:br/><w:t xml:space=\"preserve\">")
}

/// A `w:t` holding `text`.
fn text_element(text: &str) -> String {
    format!("<w:t xml:space=\"preserve\">{}</w:t>", content(text))
}

impl<'a> Edits<'a> {
    fn new(body: &'a Body, xml: &'a str) -> Self {
        Edits {
            body,
            xml,
            pieces: BTreeMap::new(),
            raw: Vec::new(),
            flats: BTreeMap::new(),
        }
    }

    fn flat(&mut self, para: usize) -> &Flat {
        let body = self.body;
        self.flats
            .entry(para)
            .or_insert_with(|| Flat::of(body, para))
    }

    fn raw(&mut self, from: usize, to: usize, xml: String) {
        let seq = self.raw.len();
        self.raw.push((from, to, seq, xml));
    }

    fn piece(&mut self, piece: usize, from: usize, to: usize, text: String) {
        self.pieces.entry(piece).or_default().push((from, to, text));
    }

    /// The characters `span` replaced by `text`: the text goes where the
    /// span starts, in its formatting; the rest of the span is emptied (its
    /// tabs kept when `keep_tabs`).
    fn replace(&mut self, span: Span, text: &str, keep_tabs: bool) {
        let flat = self.flat(span.para).clone();
        let n = flat.chars.len();
        if span.start >= span.end {
            self.insert(span.para, &flat, span.start.min(n), text);
            return;
        }
        // The span's characters, piece by piece.
        let mut groups: Vec<(usize, usize, usize)> = Vec::new();
        for i in span.start..span.end.min(n) {
            let (p, k) = flat.at[i];
            match groups.last_mut() {
                Some((gp, _, to)) if *gp == p => *to = k + 1,
                _ => groups.push((p, k, k + 1)),
            }
        }
        for (g, &(p, from, to)) in groups.iter().enumerate() {
            let piece = &self.body.pieces[p];
            match piece.kind {
                PieceKind::Text => {
                    let new = if g == 0 {
                        text.to_string()
                    } else {
                        String::new()
                    };
                    self.piece(p, from, to, new);
                }
                PieceKind::Tab | PieceKind::Break => {
                    let span = piece.span.clone();
                    if g == 0 && !text.is_empty() {
                        self.raw(span.start, span.start, text_element(text));
                    }
                    if piece.kind == PieceKind::Tab && !keep_tabs {
                        self.raw(span.start, span.end, String::new());
                    }
                }
            }
        }
    }

    /// `text` put at character `at` of a paragraph, in the formatting of
    /// the character before.
    fn insert(&mut self, para: usize, flat: &Flat, at: usize, text: &str) {
        if text.is_empty() {
            return;
        }
        let owner = if at > 0 {
            flat.at.get(at - 1).map(|&(p, k)| (p, k + 1))
        } else {
            flat.at.first().map(|&(p, _)| (p, 0))
        };
        match owner {
            Some((p, k)) => {
                let piece = &self.body.pieces[p];
                if piece.kind == PieceKind::Text {
                    self.piece(p, k, k, text.to_string());
                } else {
                    let at = if k == 0 {
                        piece.span.start
                    } else {
                        piece.span.end
                    };
                    self.raw(at, at, text_element(text));
                }
            }
            None => self.new_run(para, text),
        }
    }

    /// A run of `text` added at the end of a paragraph, in the formatting
    /// of its mark (what Word gives a character typed into it).
    fn new_run(&mut self, para: usize, text: &str) {
        let p = &self.body.paras[para];
        let props = p
            .mark_props
            .as_ref()
            .and_then(|r| self.xml.get(r.clone()))
            .map(run_props)
            .unwrap_or_default();
        let run = format!("<w:r>{props}{}</w:r>", text_element(text));
        if p.empty {
            let tag = self.xml.get(p.span.clone()).unwrap_or("<w:p/>");
            let open = tag.trim_end_matches("/>").trim_end();
            self.raw(p.span.start, p.span.end, format!("{open}>{run}</w:p>"));
        } else {
            self.raw(p.end_inner, p.end_inner, run);
        }
    }

    /// The XML with every edit made.
    fn apply(mut self) -> Result<String, FormError> {
        // Text pieces: each rewritten once, with all its edits.
        let pieces = std::mem::take(&mut self.pieces);
        for (p, mut edits) in pieces {
            let piece = &self.body.pieces[p];
            let mut chars: Vec<String> = piece.text.chars().map(String::from).collect();
            edits.sort_by_key(|e| std::cmp::Reverse((e.0, e.1)));
            let mut last_from = usize::MAX;
            for (from, to, new) in edits {
                if to > last_from || to > chars.len() {
                    continue;
                }
                last_from = from;
                chars.splice(from..to, std::iter::once(new));
            }
            let new: String = chars.concat();
            // A line break splits the text in two `w:t`: each keeps its spaces.
            let preserve = new.starts_with(' ')
                || new.ends_with(' ')
                || new.contains("  ")
                || new.contains('\n');
            let tag = self.xml.get(piece.open.clone()).unwrap_or("");
            if piece.empty {
                self.raw(piece.span.start, piece.span.end, text_element(&new));
            } else {
                if preserve && !tag.contains("xml:space") {
                    self.raw(
                        piece.open.start,
                        piece.open.end,
                        "<w:t xml:space=\"preserve\">".into(),
                    );
                }
                self.raw(piece.span.start, piece.span.end, content(&new));
            }
        }
        let mut raw = self.raw;
        raw.sort_by_key(|&(from, to, seq, _)| (from, to, seq));
        let mut end = 0;
        for &(from, to, _, _) in &raw {
            if from < end {
                return Err(FormError::internal("two blanks overlap in the template"));
            }
            end = end.max(to);
        }
        let mut out = String::with_capacity(self.xml.len() + 4096);
        let mut at = 0;
        // Zero-width edits first at a place, in the order made, then the
        // replacement of what is there.
        raw.sort_by_key(|&(from, to, seq, _)| (from, to != from, seq));
        for (from, to, _, xml) in raw {
            out.push_str(self.xml.get(at..from).unwrap_or(""));
            out.push_str(&xml);
            at = at.max(to);
        }
        out.push_str(self.xml.get(at..).unwrap_or(""));
        Ok(out)
    }
}

/// A paragraph mark's properties as a run's: the marks of tracked changes
/// taken out.
fn run_props(mark: &str) -> String {
    let mut out = mark.to_string();
    for tag in ["<w:ins ", "<w:del ", "<w:moveFrom ", "<w:moveTo "] {
        while let Some(at) = out.find(tag) {
            let Some(end) = out[at..].find("/>") else {
                break;
            };
            out.replace_range(at..at + end + 2, "");
        }
    }
    if let Some(at) = out.find("<w:rPrChange")
        && let Some(end) = out[at..].find("</w:rPrChange>")
    {
        out.replace_range(at..at + end + "</w:rPrChange>".len(), "");
    }
    out
}

/// `value` cut to go on lines of the widths given: words kept whole, a
/// line break of the value starting a new line, the last line taking all
/// that is left.
fn lines_for(value: &str, widths: &[f32]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut paragraphs = value.split('\n').peekable();
    let mut current = String::new();
    while let Some(par) = paragraphs.next() {
        for word in par.split_whitespace() {
            let line = out.len();
            let room = widths.get(line).copied().unwrap_or(f32::MAX);
            let last = line + 1 >= widths.len();
            let candidate = if current.is_empty() || current.ends_with('\n') {
                format!("{current}{word}")
            } else {
                format!("{current} {word}")
            };
            if !last && !current.is_empty() && width(&candidate) > room {
                out.push(std::mem::take(&mut current));
                current = word.to_string();
            } else {
                current = candidate;
            }
        }
        if paragraphs.peek().is_some() {
            if out.len() + 1 >= widths.len() {
                current.push('\n');
            } else {
                out.push(std::mem::take(&mut current));
            }
        }
    }
    out.push(current);
    out
}

fn space_before(flat: &Flat, at: usize) -> bool {
    at == 0
        || flat
            .chars
            .get(at - 1)
            .is_some_and(|&c| c.is_whitespace() || c == '(' || c == '\u{a0}')
}

/// The value of a blank of the paper itself.
fn job_value(slot: &Slot, field: &str, input: &Input) -> Option<String> {
    let get = |k: &str| {
        input
            .values
            .get(k)
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    if !field.is_empty()
        && let Some(v) = get(field)
    {
        return Some(v);
    }
    let label = fields::clean(&slot.label);
    if let Some(v) = get(&label).or_else(|| get(&slot.key)) {
        return Some(v);
    }
    match field {
        "ngay_ky" => Some(input.today.unwrap_or_else(text::today).text()),
        _ => None,
    }
}

/// The person of a role: the one given for it, or, for the main person,
/// the only one given.
fn person_of<'a>(input: &'a Input, role: &str) -> Option<&'a Person> {
    input.people.get(role).or_else(|| {
        (role == MAIN && input.people.len() == 1)
            .then(|| input.people.values().next())
            .flatten()
    })
}

/// The value of a blank (field, role) from the input.
fn value(slot: &Slot, field: &str, role: &str, input: &Input) -> Option<String> {
    match fields::field(field).map(|f| f.kind) {
        Some(Kind::Person) => person_of(input, role).and_then(|p| person_value(p, field)),
        Some(Kind::Skip) => None,
        _ => job_value(slot, field, input),
    }
}

/// `template` filled in from `input`, by `map`.
pub fn fill(template: &Template, map: &FormMap, input: &Input) -> Result<Filled, FormError> {
    let xml = template.package.document.as_str();
    let body = &template.body;
    let mut edits = Edits::new(body, xml);
    let mut out = Filled::default();
    let mut photo_parts: Vec<(String, Vec<u8>)> = Vec::new();
    for (i, slot) in template.slots.iter().enumerate() {
        let n = i + 1;
        let (field, role, columns) = match map.blank(n) {
            Some(b) if b.key == slot.key => (b.field.as_str(), b.role.as_str(), b.columns.clone()),
            _ => (
                slot.field,
                slot.role,
                slot.table
                    .as_ref()
                    .map(|t| t.columns.iter().map(|c| c.to_string()).collect())
                    .unwrap_or_default(),
            ),
        };
        let done = match slot.kind {
            SlotKind::Dots => value(slot, field, role, input)
                .map(|v| fill_dots(&mut edits, slot, &v, input.keep_dots))
                .is_some(),
            SlotKind::Date => fill_date(&mut edits, slot, field, role, input),
            SlotKind::Cell => match (value(slot, field, role, input), slot.cells.first()) {
                (Some(v), Some(&cell)) => fill_cell(&mut edits, cell, &v),
                _ => false,
            },
            SlotKind::Digits => match value(slot, field, role, input) {
                Some(v) => {
                    let digits: Vec<char> =
                        v.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
                    for (&cell, d) in slot.cells.iter().zip(&digits) {
                        fill_cell(&mut edits, cell, &d.to_string());
                    }
                    !digits.is_empty()
                }
                None => false,
            },
            SlotKind::Table => {
                let people = input.lists.get(role).map(Vec::as_slice).unwrap_or(&[]);
                let grown = fill_table(&mut edits, slot, &columns, people);
                out.grown += grown;
                !people.is_empty()
            }
            SlotKind::Salutation => {
                let sex = person_of(input, role).and_then(|p| person_value(p, "gioi_tinh"));
                match sex.as_deref() {
                    Some(s @ ("Nam" | "Nữ")) => {
                        let printed = slot.label.chars().next().is_some_and(char::is_uppercase);
                        let word = match (s, printed) {
                            ("Nam", true) => "Ông",
                            ("Nam", false) => "ông",
                            (_, true) => "Bà",
                            _ => "bà",
                        };
                        edits.replace(slot.spans[0], word, true);
                        true
                    }
                    _ => false,
                }
            }
            SlotKind::Issuer => {
                let who = person_of(input, role).and_then(|p| person_value(p, "noi_cap"));
                // Only an office the person's card names is put in; the
                // one printed stays when it is that.
                match who {
                    Some(who) if text::fold(&who) != text::fold(&slot.label) => {
                        edits.replace(slot.spans[0], &who, true);
                        true
                    }
                    Some(_) => true,
                    None => false,
                }
            }
            SlotKind::Photo => match &input.photo {
                Some((bytes, ext)) if field == "anh" => {
                    let done =
                        place_photo(&mut edits, template, slot, bytes, ext, &mut photo_parts)?;
                    out.photo |= done;
                    done
                }
                _ => false,
            },
        };
        if done {
            out.filled.push(n);
        } else if field != "bo_trong" {
            out.empty.push((n, slot.label.clone()));
        }
    }
    let document = edits.apply()?;
    let mut parts = vec![(super::docx::DOCUMENT.to_string(), document.into_bytes())];
    parts.extend(photo_parts);
    out.bytes = template.package.write(&parts)?;
    Ok(out)
}

/// Where the words of a value go on a line of a blank.
struct Place {
    /// The blank, from the first character the value replaces.
    span: Span,
    /// The run of the words before it, when the blank has runs of its own
    /// (the template's dots often smaller than its text): the value is
    /// written in a new run made like that one.
    label: Option<usize>,
    /// The size of the value's characters.
    size: f32,
}

impl Edits<'_> {
    fn run_at(&self, flat: &Flat, i: usize) -> usize {
        self.body.pieces[flat.at[i].0].run
    }

    /// The run of the last word printed before character `at`.
    fn label_run(&self, flat: &Flat, at: usize) -> Option<usize> {
        (0..at.min(flat.chars.len()))
            .rev()
            .find(|&i| !flat.chars[i].is_whitespace() && !flat.blank_char(i))
            .map(|i| self.run_at(flat, i))
    }

    /// Whether every character of `run` on the paragraph is part of a
    /// blank or a space.
    fn blank_only(&self, flat: &Flat, run: usize) -> bool {
        (0..flat.chars.len())
            .filter(|&i| self.run_at(flat, i) == run)
            .all(|i| flat.blank_char(i) || flat.chars[i].is_whitespace())
    }

    fn props(&self, run: usize) -> String {
        self.body.runs[run]
            .props
            .as_ref()
            .and_then(|r| self.xml.get(r.clone()))
            .unwrap_or("")
            .to_string()
    }

    /// A run's font size in half-points (12 pt when it says none).
    fn size(&self, run: usize) -> f32 {
        let props = self.props(run);
        props
            .find("<w:sz w:val=\"")
            .and_then(|at| {
                let rest = &props[at + 13..];
                rest[..rest.find('"')?].parse::<f32>().ok()
            })
            .filter(|s| *s > 0.0)
            .unwrap_or(24.0)
    }

    /// Where a value for the blank `span` goes; `fallback` is the label run
    /// of a line before it (for the lines that carry a blank on).
    fn place(&self, flat: &Flat, span: Span, fallback: Option<usize>) -> Place {
        let blank_run = self.run_at(flat, span.start);
        let label = self
            .label_run(flat, span.start)
            .or(fallback)
            .filter(|&l| l != blank_run && self.blank_only(flat, blank_run));
        // The spaces of the blank's run before its dots go with them.
        let start = match label {
            Some(_) => (0..span.start)
                .rev()
                .take_while(|&i| self.run_at(flat, i) == blank_run)
                .last()
                .unwrap_or(span.start),
            None => span.start,
        };
        Place {
            span: Span { start, ..span },
            label,
            size: self.size(label.unwrap_or(blank_run)),
        }
    }

    /// How wide characters `from..to` print, in ems of a value of `size`.
    fn width_in(&self, flat: &Flat, from: usize, to: usize, size: f32) -> f32 {
        (from..to.min(flat.chars.len()))
            .map(|i| text::em(flat.chars[i]) * self.size(self.run_at(flat, i)) / size)
            .sum()
    }

    /// The dots of `span` kept after a value: as many as `room` ems of a
    /// value of `size` hold, taken from its end.
    fn tail_in(&self, flat: &Flat, span: Span, room: f32, size: f32) -> String {
        let mut kept: Vec<char> = Vec::new();
        let mut w = 0.0;
        for i in (span.start..span.end.min(flat.chars.len())).rev() {
            let cw = text::em(flat.chars[i]) * self.size(self.run_at(flat, i)) / size;
            if w + cw > room || flat.leader[i] || !flat.blank_char(i) {
                break;
            }
            w += cw;
            kept.push(flat.chars[i]);
        }
        // A dot or two left alone looks like a smudge.
        if w < 1.0 {
            return String::new();
        }
        kept.iter().rev().collect()
    }

    /// `words` written where `place` says, the rest of its span replaced
    /// by `rest` (its tabs kept when `keep_tabs`).
    fn put(&mut self, flat: &Flat, place: &Place, words: &str, rest: &str, keep_tabs: bool) {
        match place.label {
            Some(label) => {
                let run = self.run_at(flat, place.span.start);
                let at = self.body.runs[run].span.start;
                let props = self.props(label);
                self.raw(at, at, format!("<w:r>{props}{}</w:r>", text_element(words)));
                self.replace(place.span, rest, keep_tabs);
            }
            None => self.replace(place.span, &format!("{words}{rest}"), keep_tabs),
        }
    }
}

/// What is left of a line for a value: a little kept back, the estimate
/// of widths being one.
fn usable(width: f32) -> f32 {
    width - (width * 0.05).max(1.0)
}

/// A run of dots (and the lines carrying it on) filled with `value`.
fn fill_dots(edits: &mut Edits<'_>, slot: &Slot, value: &str, keep_dots: bool) {
    let keep = keep_dots && !slot.plain;
    let spans = &slot.spans;
    let Some(&first) = spans.first() else {
        return;
    };
    let flat = edits.flat(first.para).clone();
    // A heading over lines of dots: its last words' run.
    let heading = slot.label_para.and_then(|p| {
        let f = edits.flat(p).clone();
        edits.label_run(&f, f.chars.len())
    });
    let main = edits.place(&flat, first, heading);
    let sep = if space_before(&flat, main.span.start) {
        ""
    } else {
        " "
    };
    // A blank drawn by a dotted tab: the value goes before the tab, which
    // still draws its dots after it.
    let tab = (first.start..first.end).find(|&i| flat.leader[i]);
    if let (true, Some(t)) = (keep, tab) {
        let at_tab = Span {
            start: t,
            end: t + 1,
            ..first
        };
        let place = edits.place(&flat, at_tab, None);
        let words = format!("{sep}{value} ");
        match place.label {
            Some(label) => {
                let run = edits.run_at(&flat, t);
                let at = edits.body.runs[run].span.start;
                let props = edits.props(label);
                edits.raw(
                    at,
                    at,
                    format!("<w:r>{props}{}</w:r>", text_element(&words)),
                );
            }
            None => {
                let at = edits.body.pieces[flat.at[t].0].span.start;
                edits.raw(at, at, text_element(&words));
            }
        }
        if t > first.start {
            edits.replace(Span { end: t, ..first }, "", true);
        }
        return;
    }
    // Each line: where the value goes, and how wide it is.
    let mut places = Vec::new();
    let mut widths = Vec::new();
    for (i, &sp) in spans.iter().enumerate() {
        let f = edits.flat(sp.para).clone();
        let place = if i == 0 {
            Place {
                span: main.span,
                label: main.label,
                size: main.size,
            }
        } else {
            let mut p = edits.place(&f, sp, main.label);
            if p.label.is_some() {
                p.size = main.size;
            }
            p
        };
        let w = usable(edits.width_in(&f, place.span.start, place.span.end, place.size));
        widths.push(if i == 0 { w - width(sep) } else { w });
        places.push((place, f));
    }
    let lines = lines_for(value, &widths);
    for (i, (place, f)) in places.iter().enumerate() {
        let line = lines.get(i).map(String::as_str).unwrap_or("");
        let lead = if i == 0 { sep } else { "" };
        if line.is_empty() {
            if !keep && i > 0 {
                edits.replace(place.span, "", false);
            }
            continue;
        }
        // A line the value goes on past is full: no dots after it.
        let full = i + 1 < lines.len();
        let words = format!("{lead}{line}");
        let rest = if keep && !full {
            let room = widths[i] + width(lead) - width(&words) - text::em(' ');
            edits.tail_in(f, place.span, room, place.size)
        } else {
            String::new()
        };
        // Dots the template printed against the next word leave a space.
        let abuts = f
            .chars
            .get(place.span.end)
            .is_some_and(|c| c.is_alphanumeric());
        let words = if rest.is_empty() && !abuts {
            words
        } else {
            format!("{words} ")
        };
        edits.put(f, place, &words, &rest, keep);
    }
}

/// A date in three parts filled.
fn fill_date(edits: &mut Edits<'_>, slot: &Slot, field: &str, role: &str, input: &Input) -> bool {
    let Some(v) = value(slot, field, role, input) else {
        return false;
    };
    let parts: [String; 3] = match parse_date(&v) {
        Some(d) => [
            format!("{:02}", d.day),
            format!("{:02}", d.month),
            d.year.to_string(),
        ],
        None if v.chars().all(|c| c.is_ascii_digit()) && v.len() == 4 => {
            [String::new(), String::new(), v]
        }
        None => [v, String::new(), String::new()],
    };
    if slot.spans.len() != 3 {
        return false;
    }
    for (sp, part) in slot.spans.iter().zip(&parts) {
        if part.is_empty() {
            continue;
        }
        let flat = edits.flat(sp.para).clone();
        if sp.start == sp.end {
            // «ngày tháng năm» with no dots: after the word.
            edits.replace(*sp, &format!(" {part}"), false);
            continue;
        }
        let place = edits.place(&flat, *sp, None);
        let start = place.span.start;
        // «ngày……tháng»: spaced; «…/…/…»: as it is.
        let slash = flat.chars.get(sp.end) == Some(&'/')
            || start > 0 && flat.chars.get(start - 1) == Some(&'/');
        let text = if slash {
            // «cấp ngày:…/…/…»: the day apart from the colon.
            let joined = start > 0
                && flat
                    .chars
                    .get(start - 1)
                    .is_some_and(|&c| !c.is_whitespace() && c != '/');
            if joined {
                format!(" {part}")
            } else {
                part.clone()
            }
        } else {
            let before = space_before(&flat, start)
                && !flat
                    .chars
                    .get(start.saturating_sub(1))
                    .is_some_and(|c| c.is_alphabetic());
            let after = flat.chars.get(sp.end).is_some_and(|c| c.is_alphabetic());
            format!(
                "{}{part}{}",
                if before { "" } else { " " },
                if after { " " } else { "" }
            )
        };
        edits.put(&flat, &place, &text, "", false);
    }
    true
}

/// An empty cell given `value`.
fn fill_cell(edits: &mut Edits<'_>, cell: super::docx::CellAt, value: &str) -> bool {
    let (t, r, c) = cell;
    let Some(&para) = edits
        .body
        .tables
        .get(t)
        .and_then(|t| t.rows.get(r))
        .and_then(|r| r.cells.get(c))
        .and_then(|c| c.paras.first())
    else {
        return false;
    };
    let flat = edits.flat(para).clone();
    let at = flat.chars.len();
    edits.insert(para, &flat, at, value);
    true
}

/// A table of people filled, a row each, rows added like its last empty
/// one when it has too few. How many were added.
fn fill_table(edits: &mut Edits<'_>, slot: &Slot, columns: &[String], people: &[Person]) -> usize {
    let Some(table) = slot.table.as_ref() else {
        return 0;
    };
    let Some(&last) = table.rows.last() else {
        return 0;
    };
    let body = edits.body;
    let cell_value = |i: usize, c: usize, person: &Person| -> Option<String> {
        match columns.get(c).map(String::as_str) {
            Some("stt") => Some((i + 1).to_string()),
            Some(f) if !f.is_empty() => person_value(person, f),
            _ => None,
        }
    };
    for (i, person) in people.iter().enumerate().take(table.rows.len()) {
        let r = table.rows[i];
        for c in 0..body.tables[table.table].rows[r].cells.len() {
            if let Some(v) = cell_value(i, c, person) {
                fill_cell(edits, (table.table, r, c), &v);
            }
        }
    }
    // Rows more: copies of the last empty one, filled, after it.
    let row = &body.tables[table.table].rows[last];
    let mut added = String::new();
    let mut grown = 0;
    for (i, person) in people.iter().enumerate().skip(table.rows.len()) {
        let mut inserts: Vec<(usize, String)> = Vec::new();
        for (c, cell) in row.cells.iter().enumerate() {
            let (Some(v), Some(&para)) = (cell_value(i, c, person), cell.paras.first()) else {
                continue;
            };
            let p = &body.paras[para];
            let props = p
                .mark_props
                .as_ref()
                .and_then(|r| edits.xml.get(r.clone()))
                .map(run_props)
                .unwrap_or_default();
            inserts.push((
                p.end_inner,
                format!("<w:r>{props}{}</w:r>", text_element(&v)),
            ));
        }
        let mut copy = String::new();
        let mut at = row.span.start;
        inserts.sort_by_key(|(pos, _)| *pos);
        for (pos, run) in inserts {
            copy.push_str(edits.xml.get(at..pos).unwrap_or(""));
            copy.push_str(&run);
            at = pos;
        }
        copy.push_str(edits.xml.get(at..row.span.end).unwrap_or(""));
        added.push_str(&without_ids(&copy));
        grown += 1;
    }
    if !added.is_empty() {
        edits.raw(row.span.end, row.span.end, added);
    }
    grown
}

/// `xml` without the ids Word gives each paragraph, which a copy must not
/// repeat.
fn without_ids(xml: &str) -> String {
    let mut out = xml.to_string();
    for attr in [
        " w14:paraId=\"",
        " w14:textId=\"",
        " w:rsidR=\"",
        " w:rsidTr=\"",
    ] {
        while let Some(at) = out.find(attr) {
            let from = at + attr.len();
            let Some(end) = out[from..].find('"') else {
                break;
            };
            out.replace_range(at..from + end + 1, "");
        }
    }
    out
}

/// The ID photo put in its box, scaled to fit inside it.
fn place_photo(
    edits: &mut Edits<'_>,
    template: &Template,
    slot: &Slot,
    bytes: &[u8],
    ext: &str,
    parts: &mut Vec<(String, Vec<u8>)>,
) -> Result<bool, FormError> {
    let bad = |e: String| FormError::new(format!("the photo: {e}"), "Không đọc được ảnh thẻ");
    let decoded = image::load_from_memory(bytes).map_err(|e| bad(e.to_string()))?;
    let (w, h) = (decoded.width().max(1), decoded.height().max(1));
    let ext = ext.to_ascii_lowercase();
    let (ext, data, mime) = match ext.as_str() {
        "jpg" | "jpeg" => ("jpeg", bytes.to_vec(), "image/jpeg"),
        "png" => ("png", bytes.to_vec(), "image/png"),
        _ => {
            let mut png = Vec::new();
            decoded
                .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                .map_err(|e| bad(e.to_string()))?;
            ("png", png, "image/png")
        }
    };
    let Some(&first) = slot.boxes.first() else {
        return Ok(false);
    };
    let (bw, bh) = template.body.boxes[first]
        .extent
        .unwrap_or((1_080_000, 1_440_000));
    // Inside the box's default margins.
    let (iw, ih) = ((bw - 2 * 91_440).max(1), (bh - 2 * 45_720).max(1));
    let scale = (iw as f64 / f64::from(w)).min(ih as f64 / f64::from(h));
    let (cx, cy) = ((f64::from(w) * scale) as i64, (f64::from(h) * scale) as i64);
    let rels_name = "word/_rels/document.xml.rels";
    let mut rels = template
        .package
        .part(rels_name)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_else(|| {
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships \
             xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"></Relationships>"
                .to_string()
        });
    let mut k = 1;
    while rels.contains(&format!("Id=\"rIdIaiPhoto{k}\"")) {
        k += 1;
    }
    let rid = format!("rIdIaiPhoto{k}");
    let media = format!("media/iai_anh_the{k}.{ext}");
    let Some(close) = rels.rfind("</Relationships>") else {
        return Err(bad("the document's relationships do not read".into()));
    };
    rels.insert_str(
        close,
        &format!(
            "<Relationship Id=\"{rid}\" Type=\"http://schemas.openxmlformats.org/officeDocument/\
             2006/relationships/image\" Target=\"{media}\"/>"
        ),
    );
    let types_name = "[Content_Types].xml";
    let mut types = template
        .package
        .part(types_name)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let declared = types
        .to_ascii_lowercase()
        .contains(&format!("extension=\"{ext}\""));
    if !declared && let Some(close) = types.rfind("</Types>") {
        types.insert_str(
            close,
            &format!("<Default Extension=\"{ext}\" ContentType=\"{mime}\"/>"),
        );
    }
    let mut id = 7_310_001;
    while edits.xml.contains(&format!(" id=\"{id}\"")) {
        id += 1;
    }
    for &b in &slot.boxes {
        let inner = template.body.boxes[b].inner.clone();
        let picture = format!(
            "<w:p><w:pPr><w:spacing w:before=\"0\" w:after=\"0\" w:line=\"240\" \
             w:lineRule=\"auto\"/><w:jc w:val=\"center\"/></w:pPr><w:r><w:drawing><wp:inline \
             xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\" \
             distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\"><wp:extent cx=\"{cx}\" \
             cy=\"{cy}\"/><wp:docPr id=\"{id}\" name=\"Ảnh thẻ\"/><wp:cNvGraphicFramePr><a:graphicFrameLocks \
             xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" \
             noChangeAspect=\"1\"/></wp:cNvGraphicFramePr><a:graphic \
             xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"><a:graphicData \
             uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:pic \
             xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:nvPicPr><pic:cNvPr \
             id=\"{id}\" name=\"anh_the.{ext}\"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip \
             xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" \
             r:embed=\"{rid}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off \
             x=\"0\" y=\"0\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm><a:prstGeom \
             prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"
        );
        edits.raw(inner.start, inner.end, picture);
    }
    parts.push((format!("word/{media}"), data));
    parts.push((rels_name.to_string(), rels.into_bytes()));
    if !types.is_empty() {
        parts.push((types_name.to_string(), types.into_bytes()));
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_value_goes_on_to_the_next_lines_words_whole() {
        let lines = lines_for(
            "Số 12 đường Lê Lợi, phường Bến Thành, TP. Hồ Chí Minh",
            &[6.0, 30.0],
        );
        assert_eq!(lines.len(), 2);
        assert!(width(&lines[0]) <= 6.0);
        assert!(lines[1].ends_with("Hồ Chí Minh"));
        assert_eq!(
            lines_for("một\nhai\nba", &[30.0, 30.0]),
            vec!["một", "hai\nba"]
        );
    }

    #[test]
    fn a_card_from_july_2024_was_issued_by_the_ministry() {
        let mut p = Person::new();
        p.insert("ngay_cap".into(), "15/08/2024".into());
        assert_eq!(person_value(&p, "noi_cap").as_deref(), Some("Bộ Công an"));
        p.insert("ngay_cap".into(), "10/05/2021".into());
        assert_eq!(
            person_value(&p, "noi_cap").as_deref(),
            Some("Cục Cảnh sát QLHC về TTXH")
        );
        p.insert("ngay_cap".into(), "20/03/2018".into());
        assert_eq!(
            person_value(&p, "noi_cap").as_deref(),
            Some("Cục Cảnh sát ĐKQL cư trú và DLQG về dân cư")
        );
        p.insert("loai_the".into(), "Thẻ 2024".into());
        assert_eq!(person_value(&p, "noi_cap").as_deref(), Some("Bộ Công an"));
        // An old nine-digit ID: its province's police, which the app does
        // not know.
        let mut old = Person::new();
        old.insert("so_dinh_danh".into(), "025 123 456".into());
        old.insert("ngay_cap".into(), "10/05/2012".into());
        assert_eq!(person_value(&old, "noi_cap"), None);
        p.insert("ngay_sinh".into(), "07031990".into());
        assert_eq!(person_value(&p, "nam_sinh").as_deref(), Some("1990"));
        assert_eq!(person_value(&p, "ngay_sinh").as_deref(), Some("07/03/1990"));
    }
}
