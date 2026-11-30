//! A `.docx` read as it is: its zip parts kept whole, and the text of
//! `word/document.xml` laid out as paragraphs of pieces, each piece knowing
//! where in the XML it sits, so that a filled-in copy changes only the bytes
//! it must and keeps every bit of the template's formatting.

use std::io::{Cursor, Read, Write};
use std::ops::Range;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use super::FormError;

/// The part that holds the text.
pub const DOCUMENT: &str = "word/document.xml";
/// The most a template may weigh: forms are a few hundred kilobytes.
const MAX_BYTES: usize = 64 << 20;

/// A `.docx` file as read.
pub struct Package {
    bytes: Vec<u8>,
    /// `word/document.xml`.
    pub document: String,
}

fn zip_error(e: impl std::fmt::Display) -> FormError {
    FormError::new(
        format!("not a Word file (.docx): {e}"),
        "File này không phải file Word (.docx) đọc được. File .doc đời cũ: mở bằng Word rồi \
         lưu lại thành .docx",
    )
}

impl Package {
    /// The file's bytes read as a Word document.
    pub fn read(bytes: Vec<u8>) -> Result<Package, FormError> {
        if bytes.len() > MAX_BYTES {
            return Err(FormError::new(
                format!("{} bytes; a form is at most {MAX_BYTES}", bytes.len()),
                "File mẫu quá lớn",
            ));
        }
        if bytes.starts_with(b"%PDF") {
            return Err(FormError::new(
                "a PDF: only Word templates (.docx) are filled",
                "Mẫu PDF chưa được hỗ trợ: cần mẫu Word (.docx)",
            ));
        }
        if bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0]) {
            return Err(FormError::new(
                "an old Word file (.doc): open it in Word and save it as .docx",
                "Đây là file Word đời cũ (.doc): mở bằng Word, chọn Lưu thành .docx rồi dùng lại",
            ));
        }
        let document = {
            let mut zip = zip::ZipArchive::new(Cursor::new(&bytes[..])).map_err(zip_error)?;
            let mut part = zip.by_name(DOCUMENT).map_err(zip_error)?;
            let mut text = String::new();
            part.read_to_string(&mut text).map_err(zip_error)?;
            text
        };
        Ok(Package { bytes, document })
    }

    /// The part `name`, when the file has it.
    pub fn part(&self, name: &str) -> Option<Vec<u8>> {
        let mut zip = zip::ZipArchive::new(Cursor::new(&self.bytes[..])).ok()?;
        let mut part = zip.by_name(name).ok()?;
        let mut out = Vec::new();
        part.read_to_end(&mut out).ok()?;
        Some(out)
    }

    /// A new file: every part copied as it is, byte for byte, except those
    /// `parts` names, which are written instead (and added when new).
    pub fn write(&self, parts: &[(String, Vec<u8>)]) -> Result<Vec<u8>, FormError> {
        let io = |e: zip::result::ZipError| {
            FormError::new(
                format!("writing the .docx: {e}"),
                "Không ghi được file Word",
            )
        };
        let mut zip = zip::ZipArchive::new(Cursor::new(&self.bytes[..])).map_err(zip_error)?;
        let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        let mut written = Vec::new();
        for i in 0..zip.len() {
            let file = zip.by_index_raw(i).map_err(io)?;
            let name = file.name().to_string();
            match parts.iter().find(|(n, _)| *n == name) {
                Some((_, data)) => {
                    drop(file);
                    out.start_file(name.as_str(), options).map_err(io)?;
                    out.write_all(data).map_err(|e| io(e.into()))?;
                    written.push(name);
                }
                None => out.raw_copy_file(file).map_err(io)?,
            }
        }
        for (name, data) in parts {
            if !written.contains(name) {
                out.start_file(name.as_str(), options).map_err(io)?;
                out.write_all(data).map_err(|e| io(e.into()))?;
            }
        }
        Ok(out.finish().map_err(io)?.into_inner())
    }
}

/// What a piece of a paragraph is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PieceKind {
    /// The text of a `w:t`.
    Text,
    /// A `w:tab` in a run.
    Tab,
    /// A `w:br` or `w:cr`.
    Break,
}

/// One piece of a paragraph's text, and where it is in the XML.
#[derive(Debug, Clone)]
pub struct Piece {
    pub kind: PieceKind,
    /// The text, unescaped; `\t` for a tab, `\n` for a break.
    pub text: String,
    /// A text's content, from the end of `<w:t …>` to the start of
    /// `</w:t>`; for a tab or a break, the element. For `<w:t/>`, the
    /// element.
    pub span: Range<usize>,
    /// A text's `<w:t …>` tag (the element itself for `<w:t/>`).
    pub open: Range<usize>,
    /// Whether the text is the empty element `<w:t/>`.
    pub empty: bool,
    /// Index of its run in `Body::runs`.
    pub run: usize,
}

/// A run: one stretch of text of one formatting.
#[derive(Debug, Clone)]
pub struct Run {
    pub span: Range<usize>,
    /// Its `w:rPr`.
    pub props: Option<Range<usize>>,
}

/// A tab stop of a paragraph.
#[derive(Debug, Clone, Copy)]
pub struct TabStop {
    pub pos: i64,
    /// Drawn with dots (or a line) up to it.
    pub leader: bool,
    /// Clears a stop of the paragraph's style.
    pub clear: bool,
}

/// Which table, row and cell.
pub type CellAt = (usize, usize, usize);

/// A paragraph.
#[derive(Debug, Clone, Default)]
pub struct Para {
    pub span: Range<usize>,
    /// Where a new run goes: just before `</w:p>` (for `<w:p/>`, the element).
    pub end_inner: usize,
    /// Whether it is the empty element `<w:p/>`.
    pub empty: bool,
    /// The properties of its mark (`w:pPr/w:rPr`): what a character typed
    /// into it takes.
    pub mark_props: Option<Range<usize>>,
    /// Indices into `Body::pieces`, in order.
    pub pieces: Vec<usize>,
    pub tab_stops: Vec<TabStop>,
    pub centered: bool,
    pub cell: Option<CellAt>,
    /// The text box it is in.
    pub text_box: Option<usize>,
    /// In the copy of a drawing kept for old readers (`mc:Fallback`).
    pub fallback: bool,
}

impl Para {
    /// Its text, pieces joined.
    pub fn text(&self, body: &Body) -> String {
        self.pieces
            .iter()
            .map(|&i| body.pieces[i].text.as_str())
            .collect()
    }
}

#[derive(Debug, Clone, Default)]
pub struct Cell {
    pub span: Range<usize>,
    pub paras: Vec<usize>,
}

#[derive(Debug, Clone, Default)]
pub struct Row {
    pub span: Range<usize>,
    pub cells: Vec<Cell>,
}

#[derive(Debug, Clone, Default)]
pub struct Table {
    pub span: Range<usize>,
    pub rows: Vec<Row>,
}

/// A text box (`w:txbxContent`).
#[derive(Debug, Clone, Default)]
pub struct TextBox {
    /// Its content, between `<w:txbxContent>` and `</w:txbxContent>`.
    pub inner: Range<usize>,
    pub paras: Vec<usize>,
    pub fallback: bool,
    /// The drawing's size, in EMU, when known.
    pub extent: Option<(i64, i64)>,
}

/// The text of `word/document.xml`.
#[derive(Debug, Clone, Default)]
pub struct Body {
    pub paras: Vec<Para>,
    pub pieces: Vec<Piece>,
    pub runs: Vec<Run>,
    pub tables: Vec<Table>,
    pub boxes: Vec<TextBox>,
}

fn attr(e: &BytesStart<'_>, name: &str) -> Option<String> {
    // Unescaped by hand: `Attribute::unescape_value` is gone when another
    // crate of the build turns quick-xml's `encoding` on (the Windows app).
    let a = e.try_get_attribute(name).ok().flatten()?;
    let raw = std::str::from_utf8(&a.value).ok()?;
    quick_xml::escape::unescape(raw)
        .ok()
        .map(|v| v.into_owned())
}

fn bad_xml(e: impl std::fmt::Display) -> FormError {
    FormError::new(
        format!("word/document.xml does not read: {e}"),
        "Nội dung file Word bị hỏng, không đọc được",
    )
}

/// What is open while the XML is walked.
#[derive(Default)]
struct Open {
    paras: Vec<usize>,
    run: Option<usize>,
    /// The `<w:t>` open: its tag.
    text: Option<Range<usize>>,
    /// The tables open, innermost last: each with its row and cell open.
    tables: Vec<(usize, Option<usize>, Option<usize>)>,
    boxes: Vec<usize>,
    fallback: usize,
    extent: Option<(i64, i64)>,
}

/// `xml` laid out.
pub fn scan(xml: &str) -> Result<Body, FormError> {
    let mut reader = Reader::from_str(xml);
    let mut body = Body::default();
    let mut open = Open::default();
    // Qualified names of the elements open, outermost first.
    let mut stack: Vec<String> = Vec::new();
    loop {
        let before = reader.buffer_position();
        let event = reader.read_event().map_err(bad_xml)?;
        let after = reader.buffer_position();
        match event {
            Event::Start(e) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                start(
                    &mut body,
                    &mut open,
                    &stack,
                    &name,
                    &e,
                    before..after,
                    false,
                );
                stack.push(name);
            }
            Event::Empty(e) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                start(&mut body, &mut open, &stack, &name, &e, before..after, true);
                end(
                    &mut body,
                    &mut open,
                    &stack,
                    &name,
                    xml,
                    before..after,
                    true,
                );
            }
            Event::End(e) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                stack.pop();
                end(
                    &mut body,
                    &mut open,
                    &stack,
                    &name,
                    xml,
                    before..after,
                    false,
                );
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(body)
}

fn parent(stack: &[String]) -> &str {
    stack.last().map_or("", String::as_str)
}

fn start(
    body: &mut Body,
    open: &mut Open,
    stack: &[String],
    name: &str,
    e: &BytesStart<'_>,
    at: Range<usize>,
    empty: bool,
) {
    match name {
        "w:p" => {
            let cell = match open.tables.last() {
                Some(&(t, Some(r), Some(c))) => Some((t, r, c)),
                _ => None,
            };
            body.paras.push(Para {
                span: at.start..at.end,
                end_inner: at.start,
                empty,
                cell,
                text_box: open.boxes.last().copied(),
                fallback: open.fallback > 0,
                ..Para::default()
            });
            let p = body.paras.len() - 1;
            if let Some(&(t, r, c)) = cell.as_ref()
                && let Some(cell) = body
                    .tables
                    .get_mut(t)
                    .and_then(|t| t.rows.get_mut(r))
                    .and_then(|r| r.cells.get_mut(c))
            {
                cell.paras.push(p);
            }
            if let Some(b) = open.boxes.last().and_then(|&b| body.boxes.get_mut(b)) {
                b.paras.push(p);
            }
            if !empty {
                open.paras.push(p);
            }
        }
        "w:r" if !open.paras.is_empty() && !empty => {
            body.runs.push(Run {
                span: at.start..at.end,
                props: None,
            });
            open.run = Some(body.runs.len() - 1);
        }
        "w:rPr" if parent(stack) == "w:r" => {
            if let Some(r) = open.run.and_then(|r| body.runs.get_mut(r)) {
                r.props = Some(at.start..at.end);
            }
        }
        "w:rPr" if parent(stack) == "w:pPr" => {
            if let Some(p) = open.paras.last().and_then(|&p| body.paras.get_mut(p)) {
                p.mark_props = Some(at.start..at.end);
            }
        }
        "w:jc" if parent(stack) == "w:pPr" => {
            if let Some(p) = open.paras.last().and_then(|&p| body.paras.get_mut(p)) {
                p.centered = attr(e, "w:val").is_some_and(|v| v == "center");
            }
        }
        "w:tab" if parent(stack) == "w:tabs" => {
            if let Some(p) = open.paras.last().and_then(|&p| body.paras.get_mut(p)) {
                let leader = attr(e, "w:leader")
                    .is_some_and(|l| matches!(l.as_str(), "dot" | "underscore" | "middleDot"));
                p.tab_stops.push(TabStop {
                    pos: attr(e, "w:pos").and_then(|v| v.parse().ok()).unwrap_or(0),
                    leader,
                    clear: attr(e, "w:val").is_some_and(|v| v == "clear"),
                });
            }
        }
        "w:t" if parent(stack) == "w:r" => {
            if empty {
                piece(
                    body,
                    open,
                    PieceKind::Text,
                    String::new(),
                    at.clone(),
                    at,
                    true,
                );
            } else {
                open.text = Some(at);
            }
        }
        "w:tab" if parent(stack) == "w:r" => {
            piece(
                body,
                open,
                PieceKind::Tab,
                "\t".into(),
                at.clone(),
                at,
                false,
            );
        }
        "w:br" | "w:cr" if parent(stack) == "w:r" => {
            piece(
                body,
                open,
                PieceKind::Break,
                "\n".into(),
                at.clone(),
                at,
                false,
            );
        }
        "w:tbl" if !empty => {
            body.tables.push(Table {
                span: at.start..at.end,
                rows: Vec::new(),
            });
            open.tables.push((body.tables.len() - 1, None, None));
        }
        "w:tr" if !empty => {
            if let Some((t, row, cell)) = open.tables.last_mut()
                && let Some(table) = body.tables.get_mut(*t)
            {
                table.rows.push(Row {
                    span: at.start..at.end,
                    cells: Vec::new(),
                });
                *row = Some(table.rows.len() - 1);
                *cell = None;
            }
        }
        "w:tc" if !empty => {
            if let Some(&mut (t, Some(r), ref mut cell)) = open.tables.last_mut()
                && let Some(row) = body.tables.get_mut(t).and_then(|t| t.rows.get_mut(r))
            {
                row.cells.push(Cell {
                    span: at.start..at.end,
                    paras: Vec::new(),
                });
                *cell = Some(row.cells.len() - 1);
            }
        }
        "w:txbxContent" if !empty => {
            body.boxes.push(TextBox {
                inner: at.end..at.end,
                paras: Vec::new(),
                fallback: open.fallback > 0,
                extent: open.extent,
            });
            open.boxes.push(body.boxes.len() - 1);
        }
        "wp:extent" => {
            let cx = attr(e, "cx").and_then(|v| v.parse().ok());
            let cy = attr(e, "cy").and_then(|v| v.parse().ok());
            if let (Some(cx), Some(cy)) = (cx, cy) {
                open.extent = Some((cx, cy));
            }
        }
        "mc:Fallback" if !empty => open.fallback += 1,
        _ => {}
    }
}

fn piece(
    body: &mut Body,
    open: &mut Open,
    kind: PieceKind,
    text: String,
    span: Range<usize>,
    tag: Range<usize>,
    empty: bool,
) {
    let (Some(&p), Some(run)) = (open.paras.last(), open.run) else {
        return;
    };
    body.pieces.push(Piece {
        kind,
        text,
        span,
        open: tag,
        empty,
        run,
    });
    let i = body.pieces.len() - 1;
    if let Some(p) = body.paras.get_mut(p) {
        p.pieces.push(i);
    }
}

fn end(
    body: &mut Body,
    open: &mut Open,
    stack: &[String],
    name: &str,
    xml: &str,
    at: Range<usize>,
    empty: bool,
) {
    match name {
        "w:p" => {
            if empty {
                if let Some(p) = body.paras.last_mut() {
                    p.end_inner = at.start;
                }
            } else if let Some(p) = open.paras.pop().and_then(|p| body.paras.get_mut(p)) {
                p.span.end = at.end;
                p.end_inner = at.start;
            }
        }
        "w:r" if !empty => {
            if let Some(r) = open.run.take().and_then(|r| body.runs.get_mut(r)) {
                r.span.end = at.end;
            }
        }
        "w:rPr" if !empty => {
            let props = match parent(stack) {
                "w:r" => open
                    .run
                    .and_then(|r| body.runs.get_mut(r))
                    .and_then(|r| r.props.as_mut()),
                "w:pPr" => open
                    .paras
                    .last()
                    .and_then(|&p| body.paras.get_mut(p))
                    .and_then(|p| p.mark_props.as_mut()),
                _ => None,
            };
            if let Some(props) = props {
                props.end = at.end;
            }
        }
        "w:t" if !empty => {
            if let Some(tag) = open.text.take() {
                let content = tag.end..at.start;
                let raw = xml.get(content.clone()).unwrap_or("");
                let text = quick_xml::escape::unescape(raw)
                    .map(|t| t.into_owned())
                    .unwrap_or_else(|_| raw.to_string());
                piece(body, open, PieceKind::Text, text, content, tag, false);
            }
        }
        "w:tbl" if !empty => {
            if let Some(t) = open
                .tables
                .pop()
                .and_then(|(t, _, _)| body.tables.get_mut(t))
            {
                t.span.end = at.end;
            }
        }
        "w:tr" if !empty => {
            if let Some((t, row, _)) = open.tables.last_mut()
                && let Some(r) = row.take().and_then(|r| body.tables[*t].rows.get_mut(r))
            {
                r.span.end = at.end;
            }
        }
        "w:tc" if !empty => {
            if let Some(&mut (t, Some(r), ref mut cell)) = open.tables.last_mut()
                && let Some(c) = cell
                    .take()
                    .and_then(|c| body.tables[t].rows.get_mut(r)?.cells.get_mut(c))
            {
                c.span.end = at.end;
            }
        }
        "w:txbxContent" if !empty => {
            if let Some(b) = open.boxes.pop().and_then(|b| body.boxes.get_mut(b)) {
                b.inner.end = at.start;
            }
        }
        "mc:Fallback" if !empty => open.fallback = open.fallback.saturating_sub(1),
        _ => {}
    }
}
