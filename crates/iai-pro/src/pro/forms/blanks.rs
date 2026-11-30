//! Finding the blanks of a form and guessing what each asks for: runs of
//! dots or of a line, tabs drawn with dots, dates cut in three, empty table
//! cells beside a label, rows of one-digit cells, tables of people one a
//! row, «Ông/bà», the issuing office printed in the template, and the box
//! the ID photo is stuck in.

use std::collections::{HashMap, HashSet};

use super::docx::{Body, CellAt, PieceKind};
use super::fields::{self, Kind, MAIN};
use super::text::{fold, fold_char, is_dot, is_line};

/// What a blank is.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SlotKind {
    /// A run of dots or of a line (a tab drawn with dots counts as one).
    Dots,
    /// A date in three parts: «…/…/…», «ngày … tháng … năm …».
    Date,
    /// An empty table cell beside its label.
    Cell,
    /// A row of cells, one digit each (the twelve of an ID number).
    Digits,
    /// A table of people, one a row.
    Table,
    /// «Ông/bà»: one of the two kept, by sex.
    Salutation,
    /// The office that issued the card, printed in the template.
    Issuer,
    /// The box the ID photo goes in.
    Photo,
}

impl SlotKind {
    /// What the person sees.
    pub fn vi(self) -> &'static str {
        match self {
            SlotKind::Dots => "dòng chấm",
            SlotKind::Date => "ngày tháng năm",
            SlotKind::Cell => "ô bảng",
            SlotKind::Digits => "hàng ô chữ số",
            SlotKind::Table => "bảng nhiều người",
            SlotKind::Salutation => "Ông/Bà",
            SlotKind::Issuer => "nơi cấp in sẵn",
            SlotKind::Photo => "chỗ dán ảnh",
        }
    }
}

/// Characters `start..end` of paragraph `para`'s text (see `Flat`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub para: usize,
    pub start: usize,
    pub end: usize,
}

/// A table of people.
#[derive(Debug, Clone)]
pub struct TableSlot {
    pub table: usize,
    /// The empty rows, the first after the header first.
    pub rows: Vec<usize>,
    /// The header's cells as printed.
    pub headers: Vec<String>,
    /// The field each column was guessed to hold ("" when not known).
    pub columns: Vec<&'static str>,
}

/// One blank.
#[derive(Debug, Clone)]
pub struct Slot {
    pub kind: SlotKind,
    /// The words printed before it.
    pub label: String,
    /// What a saved map knows it by: the label folded and how many blanks
    /// before it have the same.
    pub key: String,
    /// Its line, every blank of it numbered, for the person to see where it is.
    pub context: String,
    /// `Dots`: the blank and the lines that carry it on; `Date`: day, month
    /// and year (empty spans where the form prints no dots: the value goes
    /// there); `Salutation`, `Issuer`: the printed words.
    pub spans: Vec<Span>,
    /// `Cell`: the cell; `Digits`: the cells, in order.
    pub cells: Vec<CellAt>,
    pub table: Option<TableSlot>,
    /// `Photo`: the text boxes (the drawing and its copy for old readers).
    pub boxes: Vec<usize>,
    /// The field guessed ("" when not known).
    pub field: &'static str,
    /// Whose it is ("" for a field of the paper itself).
    pub role: &'static str,
    /// Filled without keeping its dots (a place before a date).
    pub plain: bool,
    /// The paragraph its label is on when that is not its own (a heading
    /// over lines of dots): what its value is written like.
    pub label_para: Option<usize>,
    /// Where it is in the XML, for the order.
    pub pos: usize,
}

impl Slot {
    fn new(kind: SlotKind, label: String, pos: usize) -> Slot {
        Slot {
            kind,
            label,
            key: String::new(),
            context: String::new(),
            spans: Vec::new(),
            cells: Vec::new(),
            table: None,
            boxes: Vec::new(),
            field: "",
            role: "",
            plain: false,
            label_para: None,
            pos,
        }
    }
}

/// A paragraph's text as characters, each knowing its piece.
#[derive(Debug, Clone, Default)]
pub struct Flat {
    pub chars: Vec<char>,
    /// The same, folded one for one (see `text::fold_char`).
    pub folded: Vec<char>,
    /// The piece (index into `Body::pieces`) and the character within it.
    pub at: Vec<(usize, usize)>,
    /// Whether the character is a tab drawn with dots.
    pub leader: Vec<bool>,
}

impl Flat {
    pub fn of(body: &Body, para: usize) -> Flat {
        let mut flat = Flat::default();
        let Some(p) = body.paras.get(para) else {
            return flat;
        };
        let mut stops: Vec<_> = p.tab_stops.iter().filter(|s| !s.clear).collect();
        stops.sort_by_key(|s| s.pos);
        let mut tabs = 0;
        for &i in &p.pieces {
            let piece = &body.pieces[i];
            for (k, c) in piece.text.chars().enumerate() {
                flat.chars.push(c);
                flat.folded.push(fold_char(c));
                flat.at.push((i, k));
                let leader =
                    piece.kind == PieceKind::Tab && stops.get(tabs).is_some_and(|s| s.leader);
                if piece.kind == PieceKind::Tab {
                    tabs += 1;
                }
                flat.leader.push(leader);
            }
        }
        flat
    }

    pub fn text(&self, start: usize, end: usize) -> String {
        self.chars[start.min(self.chars.len())..end.min(self.chars.len())]
            .iter()
            .collect()
    }

    /// Whether character `i` is part of a blank: a dot, a line, a dotted tab.
    pub fn blank_char(&self, i: usize) -> bool {
        is_dot(self.chars[i]) || is_line(self.chars[i]) || self.leader[i]
    }

    /// Whether the folded text has `word`, whole, at `at`.
    fn word_at(&self, word: &str, at: usize) -> bool {
        let w: Vec<char> = word.chars().collect();
        at + w.len() <= self.folded.len()
            && self.folded[at..at + w.len()] == w[..]
            && (at == 0 || !self.folded[at - 1].is_alphanumeric())
            && self
                .folded
                .get(at + w.len())
                .is_none_or(|c| !c.is_alphanumeric())
    }

    /// Where the folded text has `word` whole, from `from` up to `to`.
    fn find(&self, word: &str, from: usize, to: usize) -> Option<usize> {
        (from..to.min(self.folded.len())).find(|&at| self.word_at(word, at))
    }
}

/// A run of blank characters.
#[derive(Debug, Clone, Copy)]
struct Token {
    start: usize,
    end: usize,
}

/// The runs of dots, lines and dotted tabs of a paragraph worth a blank.
fn tokens(flat: &Flat) -> Vec<Token> {
    let mut out = Vec::new();
    let mut i = 0;
    let n = flat.chars.len();
    while i < n {
        if !flat.blank_char(i) {
            i += 1;
            continue;
        }
        let start = i;
        let mut weight = 0;
        while i < n && flat.blank_char(i) {
            weight += match flat.chars[i] {
                '…' => 3,
                _ if flat.leader[i] => 4,
                _ => 1,
            };
            i += 1;
        }
        if weight >= 2 {
            out.push(Token { start, end: i });
        }
    }
    out
}

fn is_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{a0}'
}

/// A date found on a paragraph.
struct DateFound {
    start: usize,
    end: usize,
    parts: [(usize, usize); 3],
    /// «ngày … tháng … năm …» written out (else «…/…/…»).
    words: bool,
}

/// The dates of a paragraph, written out or with slashes.
fn dates(flat: &Flat, tokens: &[Token]) -> Vec<DateFound> {
    let mut out: Vec<DateFound> = Vec::new();
    let n = flat.chars.len();
    let gap_ok = |a: usize, b: usize| {
        (a..b).all(|i| is_space(flat.chars[i]) || flat.blank_char(i) || flat.chars[i] == '.')
    };
    let has_token = |a: usize, b: usize| tokens.iter().any(|t| t.start >= a && t.end <= b);
    let spaces = |a: usize, b: usize| (a..b).all(|i| is_space(flat.chars[i]));
    // Written out.
    let mut at = 0;
    while let Some(d) = flat.find("ngay", at, n) {
        at = d + 4;
        let Some(t) = flat.find("thang", d + 4, (d + 4 + 80).min(n)) else {
            continue;
        };
        let Some(y) = flat.find("nam", t + 5, (t + 5 + 80).min(n)) else {
            continue;
        };
        let (day, month) = ((d + 4, t), (t + 5, y));
        let after = y + 3;
        let dotted = gap_ok(day.0, day.1)
            && gap_ok(month.0, month.1)
            && has_token(day.0, day.1)
            && has_token(month.0, month.1);
        if dotted {
            // The year: spaces, digits printed («202»), dots.
            let mut e = after;
            while e < n && (is_space(flat.chars[e]) || flat.chars[e].is_ascii_digit()) {
                e += 1;
            }
            let year_token = tokens.iter().find(|tk| tk.start == e);
            let end = year_token.map_or(after, |tk| tk.end);
            if year_token.is_none() {
                continue;
            }
            out.push(DateFound {
                start: d,
                end,
                parts: [day, month, (after, end)],
                words: true,
            });
            at = end;
            continue;
        }
        let bare = spaces(day.0, day.1) && spaces(month.0, month.1);
        if bare {
            // «Hôm nay, ngày tháng năm»: not «ngày tháng năm sinh».
            let mut e = after;
            while e < n && is_space(flat.chars[e]) {
                e += 1;
            }
            let next_blank = e < n && (flat.blank_char(e) || flat.chars[e].is_ascii_digit());
            if flat.word_at("sinh", e) || next_blank {
                continue;
            }
            out.push(DateFound {
                start: d,
                end: after,
                parts: [(day.0, day.0), (month.0, month.0), (after, after)],
                words: true,
            });
            at = after;
        }
    }
    // With slashes: token / token / [digits] token.
    let slash_between = |a: usize, b: usize, digits: bool| -> Option<usize> {
        // The '/' between, and where the year's digits start.
        let mut slash = None;
        let mut digit_at = None;
        for i in a..b {
            let c = flat.chars[i];
            if c == '/' && slash.is_none() && digit_at.is_none() {
                slash = Some(i);
            } else if digits && c.is_ascii_digit() && slash.is_some() {
                digit_at.get_or_insert(i);
                if digit_at.is_some_and(|d| (d..i).any(|k| !flat.chars[k].is_ascii_digit())) {
                    return None;
                }
            } else if !is_space(c) {
                return None;
            }
        }
        slash.map(|s| digit_at.unwrap_or(s + 1))
    };
    for w in tokens.windows(3) {
        let [a, b, c] = [w[0], w[1], w[2]];
        if out.iter().any(|d| a.start < d.end && d.start < c.end) {
            continue;
        }
        let first = slash_between(a.end, b.start, false);
        let second = slash_between(b.end, c.start, true);
        if let (Some(_), Some(year_from)) = (first, second) {
            // The year's part starts after the slash and its spaces.
            let mut y = year_from;
            while y < c.start && is_space(flat.chars[y]) {
                y += 1;
            }
            out.push(DateFound {
                start: a.start,
                end: c.end,
                parts: [(a.start, a.end), (b.start, b.end), (y, c.end)],
                words: false,
            });
        }
    }
    out.sort_by_key(|d| d.start);
    out
}

/// The field a date's label asks for.
fn date_field(label: &str, after_place: bool) -> &'static str {
    let f = fold(&fields::clean(label));
    let g = fields::guess(label);
    if after_place || f.contains("hom nay") {
        return "ngay_ky";
    }
    if f.ends_with("tu") || f.ends_with("ke tu") {
        return "tu_ngay";
    }
    if f.ends_with("den") {
        return "den_ngay";
    }
    match g.field {
        "ngay_sinh" | "ngay_cap" | "ngay_vao_doan" | "ngay_vao_dang" | "tu_ngay" | "den_ngay"
        | "ngay_ky" => g.field,
        _ if f.contains("sinh") => "ngay_sinh",
        _ if f.contains("cap") => "ngay_cap",
        _ if f.is_empty() => "ngay_ky",
        _ => "",
    }
}

/// The blanks of one paragraph, in order, with their labels; roles are
/// given later.
fn paragraph_slots(body: &Body, para: usize, flat: &Flat) -> Vec<Slot> {
    let pos = body.paras[para].span.start;
    let toks = tokens(flat);
    let found = dates(flat, &toks);
    let mut slots: Vec<(usize, usize, Slot)> = Vec::new();
    let in_date = |t: &Token| found.iter().any(|d| t.start < d.end && d.start < t.end);
    // A place before a written-out date: «…………, ngày … tháng … năm …».
    let mut places: HashSet<usize> = HashSet::new();
    for d in found.iter().filter(|d| d.words) {
        let mut i = d.start;
        while i > 0 && (is_space(flat.chars[i - 1]) || flat.chars[i - 1] == ',') {
            i -= 1;
        }
        if let Some(t) = toks.iter().find(|t| t.end == i && !in_date(t)) {
            places.insert(t.start);
        }
    }
    for d in &found {
        let mut slot = Slot::new(SlotKind::Date, String::new(), pos);
        slot.spans = d
            .parts
            .iter()
            .map(|&(start, end)| Span { para, start, end })
            .collect();
        slot.plain = true;
        slots.push((d.start, d.end, slot));
    }
    for t in toks.iter().filter(|t| !in_date(t)) {
        let mut slot = Slot::new(SlotKind::Dots, String::new(), pos);
        slot.spans = vec![Span {
            para,
            start: t.start,
            end: t.end,
        }];
        if places.contains(&t.start) {
            slot.field = "noi_ky";
            slot.plain = true;
        }
        slots.push((t.start, t.end, slot));
    }
    slots.sort_by_key(|(s, _, _)| *s);
    // Labels: the words since the blank before.
    let mut from = 0;
    let mut out: Vec<Slot> = Vec::new();
    for (start, end, mut slot) in slots {
        slot.label = flat.text(from, start).trim().to_string();
        if slot.kind == SlotKind::Date {
            let after_place = out.last().is_some_and(|s| {
                s.field == "noi_ky" && slot.label.trim_matches(',').trim().is_empty()
            });
            slot.field = date_field(&slot.label, after_place);
        }
        out.push(slot);
        from = end;
    }
    out
}

/// The words after the last blank of a paragraph: a blank that ends it
/// goes on on the next line when that starts with dots.
fn ends_with_blank(flat: &Flat, slots: &[Slot]) -> bool {
    slots.last().is_some_and(|s| {
        s.kind == SlotKind::Dots
            && s.spans.last().is_some_and(|sp| {
                (sp.end..flat.chars.len())
                    .all(|i| is_space(flat.chars[i]) || matches!(flat.chars[i], '.' | ',' | ';'))
            })
    })
}

/// Whether a paragraph without blanks reads as a heading.
fn heading(text: &str) -> bool {
    let t = text.trim();
    let n = t.chars().count();
    n > 0 && n <= 100 && (t.ends_with(':') || n <= 60)
}

/// Whether a heading starts a new part of the form (and ends the roles of
/// the part before).
fn section(text: &str) -> bool {
    let t = text.trim();
    let upper = t.chars().any(char::is_alphabetic)
        && t.chars()
            .filter(|c| c.is_alphabetic())
            .all(char::is_uppercase);
    t.ends_with(':') || upper || fields::item_number(t).is_some()
}

/// The roles in force while the paragraphs are walked.
#[derive(Default)]
struct Roles {
    section: Option<&'static str>,
    sticky: Option<&'static str>,
    cell: Option<&'static str>,
    at_cell: Option<CellAt>,
}

/// Where a paragraph's text sits: in the body, or in one table cell.
type Container = Option<CellAt>;

/// The text of a cell, paragraphs joined by spaces.
fn cell_text(body: &Body, cell: &super::docx::Cell) -> String {
    cell.paras
        .iter()
        .map(|&p| body.paras[p].text(body))
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_string()
}

/// The blanks of the form.
pub fn find(body: &Body) -> Vec<Slot> {
    let mut slots: Vec<Slot> = Vec::new();
    let mut roles = Roles::default();
    // The last paragraph with text of each container: its blanks (indices
    // into `slots`), its text, whether a blank ends it, and its index.
    let mut last: HashMap<Container, (Vec<usize>, String, bool, usize)> = HashMap::new();
    let mut tables_seen: HashSet<usize> = HashSet::new();
    let mut claimed: HashSet<CellAt> = HashSet::new();
    let mut last_heading = String::new();
    for (pi, para) in body.paras.iter().enumerate() {
        if para.text_box.is_some() || para.fallback {
            continue;
        }
        if para.cell != roles.at_cell {
            roles.at_cell = para.cell;
            roles.cell = None;
            roles.sticky = None;
        }
        // A table is looked at as a whole when its first paragraph comes.
        if let Some((t, _, _)) = para.cell
            && tables_seen.insert(t)
        {
            let start = slots.len();
            table_slots(body, t, &roles, &last_heading, &mut slots, &mut claimed);
            for s in &mut slots[start..] {
                s.pos = body.tables[t].span.start;
            }
        }
        if para.cell.is_some_and(|c| claimed.contains(&c)) {
            continue;
        }
        let flat = Flat::of(body, pi);
        let text: String = flat.chars.iter().collect();
        let mut found = paragraph_slots(body, pi, &flat);
        let container = para.cell;
        if found.is_empty() {
            let t = text.trim();
            if t.is_empty() {
                continue;
            }
            roles.sticky = None;
            if heading(t) {
                let role = fields::role_in(t);
                if para.cell.is_some() {
                    if role.is_some() {
                        roles.cell = role;
                    }
                } else if role.is_some() || section(t) {
                    roles.section = role;
                    last_heading = t.to_string();
                }
            }
            last.insert(container, (Vec::new(), t.to_string(), false, pi));
            continue;
        }
        // The column's heading, for a cell under a header row.
        let column_role = para.cell.and_then(|(t, r, c)| {
            (r > 0)
                .then(|| body.tables[t].rows.first()?.cells.get(c))
                .flatten()
                .and_then(|cell| fields::role_in(&cell_text(body, cell)))
        });
        let own_role = para.cell.and_then(|_| fields::role_in(&text));
        let ends = ends_with_blank(&flat, &found);
        let mut indices = Vec::new();
        let mut previous_field: &'static str = "";
        for (k, mut slot) in found.drain(..).enumerate() {
            // A blank at the start of a line carries on the one that ended
            // the line before.
            if k == 0
                && slot.kind == SlotKind::Dots
                && slot.label.is_empty()
                && slot.field.is_empty()
                && let Some((prev, prev_text, prev_ends, prev_para)) = last.get(&container)
            {
                if *prev_ends && let Some(&j) = prev.last() {
                    slots[j].spans.extend(slot.spans.iter().copied());
                    indices.push(j);
                    previous_field = slots[j].field;
                    continue;
                }
                // A line alone under a heading that asks nothing (the rule
                // under the national motto) is a drawing, not a blank.
                let sp = slot.spans[0];
                let rule = (sp.start..sp.end).all(|i| is_line(flat.chars[i]))
                    && flat.text(sp.end, flat.chars.len()).trim().is_empty();
                if rule && prev.is_empty() && !prev_text.ends_with(':') {
                    continue;
                }
                if prev.is_empty() {
                    slot.label = prev_text.clone();
                    slot.label_para = Some(*prev_para);
                }
            }
            let g = fields::guess(&slot.label);
            if g.numbered {
                roles.sticky = None;
            }
            if slot.field.is_empty() {
                slot.field = g.field;
                let folded = fold(&fields::clean(&slot.label));
                if folded == "tai" {
                    slot.field = match previous_field {
                        "ngay_cap" => "noi_cap",
                        "ngay_vao_doan" => "noi_vao_doan",
                        _ => "",
                    };
                }
            }
            let context_role = roles
                .sticky
                .or(roles.cell)
                .or(column_role)
                .or(roles.section);
            if slot.field == "dia_chi" && context_role.is_some() {
                slot.field = "cho_o";
            }
            let kind = fields::field(slot.field).map(|f| f.kind);
            slot.role = match kind {
                Some(Kind::Person) | None => g
                    .role
                    .or(roles.sticky)
                    .or(own_role)
                    .or(roles.cell)
                    .or(column_role)
                    .or(roles.section)
                    .unwrap_or(MAIN),
                _ => "",
            };
            if slot.field == "ho_ten" && g.role.is_some() {
                roles.sticky = g.role;
            }
            // The name under a signature stands alone, without dots.
            let folded = fold(&slot.label);
            if slot.field == "ho_ten" && folded.contains("ky") && folded.contains("ho") {
                slot.plain = true;
            }
            // «Ông/bà»: the word printed is chosen by sex.
            if slot.field == "ho_ten" && fields::salutation(&slot.label) {
                let first = slot.spans[0];
                let start = (0..first.start).find(|&i| {
                    flat.word_at("ong", i)
                        && flat.find("ba", i + 3, (i + 7).min(first.start)).is_some()
                });
                if let Some(start) = start
                    && let Some(b) = flat.find("ba", start + 3, first.start)
                {
                    let mut sal =
                        Slot::new(SlotKind::Salutation, flat.text(start, b + 2), slot.pos);
                    sal.spans = vec![Span {
                        para: pi,
                        start,
                        end: b + 2,
                    }];
                    sal.field = "gioi_tinh";
                    sal.role = slot.role;
                    slots.push(sal);
                }
            }
            previous_field = slot.field;
            indices.push(slots.len());
            slots.push(slot);
        }
        // The office printed after a card's number.
        if let Some(start) = flat.find("cuc canh sat", 0, flat.chars.len()) {
            let stop = (start + 90).min(flat.chars.len());
            let end = ["ttxh", "trat tu xa hoi", "dan cu"]
                .iter()
                .filter_map(|w| flat.find(w, start, stop).map(|at| at + w.chars().count()))
                .min();
            if let Some(end) = end {
                let mut slot = Slot::new(
                    SlotKind::Issuer,
                    flat.text(start, end),
                    body.paras[pi].span.start,
                );
                slot.spans = vec![Span {
                    para: pi,
                    start,
                    end,
                }];
                slot.field = "noi_cap";
                slot.role = roles
                    .sticky
                    .or(roles.cell)
                    .or(roles.section)
                    .unwrap_or(MAIN);
                slots.push(slot);
            }
        }
        last.insert(container, (indices, text.trim().to_string(), ends, pi));
    }
    photo_slots(body, &mut slots);
    slots.sort_by_key(|s| {
        (
            s.pos,
            s.spans.first().map_or(0, |sp| sp.para),
            first_char(s),
        )
    });
    keys_and_contexts(body, &mut slots);
    slots
}

fn first_char(s: &Slot) -> usize {
    s.spans.first().map_or(0, |sp| sp.start)
}

/// Whether a cell holds no text.
fn empty_cell(body: &Body, cell: &super::docx::Cell) -> bool {
    cell_text(body, cell).is_empty()
}

/// The blanks a table is made of: a table of people, rows of one-digit
/// cells, empty cells beside their labels.
fn table_slots(
    body: &Body,
    t: usize,
    roles: &Roles,
    heading: &str,
    slots: &mut Vec<Slot>,
    claimed: &mut HashSet<CellAt>,
) {
    let table = &body.tables[t];
    let pos = table.span.start;
    // A table of people: a header, then empty rows.
    if let Some(header) = table.rows.first() {
        let headers: Vec<String> = header.cells.iter().map(|c| cell_text(body, c)).collect();
        let empty_rows: Vec<usize> = table
            .rows
            .iter()
            .enumerate()
            .skip(1)
            .take_while(|(_, r)| r.cells.iter().all(|c| empty_cell(body, c)))
            .map(|(i, _)| i)
            .collect();
        if headers.len() >= 2 && headers.iter().all(|h| !h.is_empty()) && !empty_rows.is_empty() {
            let columns: Vec<&'static str> =
                headers.iter().map(|h| fields::guess(h).field).collect();
            if columns.iter().filter(|c| !c.is_empty()).count() >= 2 {
                let label = if heading.is_empty() {
                    headers.join(" | ")
                } else {
                    heading.to_string()
                };
                let mut slot = Slot::new(SlotKind::Table, label, pos);
                slot.field = "danh_sach";
                slot.role = roles.section.unwrap_or("nguoi_than");
                for &r in &empty_rows {
                    for c in 0..table.rows[r].cells.len() {
                        claimed.insert((t, r, c));
                    }
                }
                slot.table = Some(TableSlot {
                    table: t,
                    rows: empty_rows,
                    headers,
                    columns,
                });
                slots.push(slot);
                return;
            }
        }
    }
    for (r, row) in table.rows.iter().enumerate() {
        let texts: Vec<String> = row.cells.iter().map(|c| cell_text(body, c)).collect();
        // A label, then a row of empty cells, one digit each.
        if let Some(first) = texts.first()
            && texts.len() >= 9
            && texts[1..].iter().all(String::is_empty)
        {
            let g = fields::guess(first);
            if !g.field.is_empty() {
                let mut slot = Slot::new(SlotKind::Digits, first.clone(), pos);
                slot.field = g.field;
                slot.role = g.role.or(roles.sticky).or(roles.section).unwrap_or(MAIN);
                slot.cells = (1..texts.len()).map(|c| (t, r, c)).collect();
                for &c in &slot.cells {
                    claimed.insert(c);
                }
                // The label's own cell is read as a line like any other,
                // but holds no blank.
                slots.push(slot);
                continue;
            }
        }
        // An empty cell beside a label.
        for c in 0..texts.len().saturating_sub(1) {
            let (label, next) = (&texts[c], &texts[c + 1]);
            let blankless = !label.chars().any(|ch| is_dot(ch) || is_line(ch));
            if label.is_empty() || !next.is_empty() || !blankless || label.chars().count() > 60 {
                continue;
            }
            let g = fields::guess(label);
            if g.field.is_empty() || g.field == "bo_trong" {
                continue;
            }
            let mut slot = Slot::new(SlotKind::Cell, label.clone(), pos);
            slot.field = g.field;
            slot.role = match fields::field(g.field).map(|f| f.kind) {
                Some(Kind::Person) => g.role.or(roles.sticky).or(roles.section).unwrap_or(MAIN),
                _ => "",
            };
            slot.cells = vec![(t, r, c + 1)];
            claimed.insert((t, r, c + 1));
            slots.push(slot);
        }
    }
}

/// The boxes «Vị trí dán hình 3 x 4»: where the ID photo goes.
fn photo_slots(body: &Body, slots: &mut Vec<Slot>) {
    let mut current: Option<Slot> = None;
    for (b, tb) in body.boxes.iter().enumerate() {
        let text: String = tb
            .paras
            .iter()
            .map(|&p| body.paras[p].text(body))
            .collect::<Vec<_>>()
            .join(" ");
        let f = fold(&text);
        let photo = ["dan hinh", "dan anh", "anh 3", "hinh 3", "anh 4", "hinh 4"]
            .iter()
            .any(|w| f.contains(w));
        if !photo {
            continue;
        }
        if tb.fallback {
            if let Some(slot) = current.as_mut() {
                slot.boxes.push(b);
            }
            continue;
        }
        if let Some(done) = current.take() {
            slots.push(done);
        }
        let pos = tb.paras.first().map_or(0, |&p| body.paras[p].span.start);
        let mut slot = Slot::new(SlotKind::Photo, text.trim().to_string(), pos);
        slot.boxes.push(b);
        slot.field = "anh";
        slot.role = MAIN;
        current = Some(slot);
    }
    if let Some(done) = current {
        slots.push(done);
    }
}

/// Each slot's key and the line it is on, its blanks numbered.
fn keys_and_contexts(body: &Body, slots: &mut [Slot]) {
    let mut seen: HashMap<String, usize> = HashMap::new();
    for slot in slots.iter_mut() {
        let base = match slot.kind {
            SlotKind::Table => format!(
                "bang:{}",
                slot.table
                    .as_ref()
                    .map(|t| t
                        .headers
                        .iter()
                        .map(|h| fold(h))
                        .collect::<Vec<_>>()
                        .join("|"))
                    .unwrap_or_default()
            ),
            SlotKind::Photo => "anh".to_string(),
            SlotKind::Salutation => "ong/ba".to_string(),
            SlotKind::Issuer => "noi cap in san".to_string(),
            SlotKind::Digits => format!("o so:{}", fold(&fields::clean(&slot.label))),
            _ => fold(&fields::clean(&slot.label)),
        };
        let k = seen.entry(base.clone()).or_insert(0);
        *k += 1;
        slot.key = format!("{base}#{k}");
    }
    // The paragraphs' text, each blank shown by its number.
    let mut by_para: HashMap<usize, Vec<(usize, usize, usize)>> = HashMap::new();
    for (n, slot) in slots.iter().enumerate() {
        match slot.kind {
            SlotKind::Dots => {
                for sp in &slot.spans {
                    by_para
                        .entry(sp.para)
                        .or_default()
                        .push((sp.start, sp.end, n + 1));
                }
            }
            // A date is shown as one blank, its three parts and what is
            // printed between them.
            SlotKind::Date => {
                if let (Some(first), Some(last)) = (slot.spans.first(), slot.spans.last()) {
                    by_para
                        .entry(first.para)
                        .or_default()
                        .push((first.start, last.end, n + 1));
                }
            }
            _ => {}
        }
    }
    let mut lines: HashMap<usize, String> = HashMap::new();
    for (&para, marks) in by_para.iter_mut() {
        marks.sort();
        let flat = Flat::of(body, para);
        let mut line = String::new();
        let mut at = 0;
        let mut shown: Vec<usize> = Vec::new();
        for &(start, end, n) in marks.iter() {
            if start < at {
                continue;
            }
            line.push_str(&flat.text(at, start));
            if !shown.contains(&n) {
                line.push_str(&format!(" [{n}] "));
                shown.push(n);
            }
            at = end;
        }
        line.push_str(&flat.text(at, flat.chars.len()));
        lines.insert(para, line.split_whitespace().collect::<Vec<_>>().join(" "));
    }
    for slot in slots.iter_mut() {
        slot.context = match slot.kind {
            SlotKind::Dots | SlotKind::Date => slot
                .spans
                .first()
                .and_then(|sp| lines.get(&sp.para))
                .cloned()
                .unwrap_or_default(),
            SlotKind::Table => slot
                .table
                .as_ref()
                .map(|t| {
                    t.headers
                        .iter()
                        .map(|h| h.split_whitespace().collect::<Vec<_>>().join(" "))
                        .collect::<Vec<_>>()
                        .join(" | ")
                })
                .unwrap_or_default(),
            _ => slot.label.clone(),
        };
        if slot.context.chars().count() > 160 {
            slot.context = slot.context.chars().take(157).collect::<String>() + "…";
        }
    }
}

/// Every flow paragraph's text, for the spelling check.
pub fn flow_texts(body: &Body) -> Vec<String> {
    body.paras
        .iter()
        .filter(|p| !p.fallback)
        .map(|p| p.text(body))
        .collect()
}
