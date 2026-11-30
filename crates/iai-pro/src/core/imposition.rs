// "Xếp ảnh in" — grid imposition of ID photos onto a print sheet.
//
// Pure layout math. Paper/photo presets are fixed pixel sizes at SHEET_DPI so
// the printed result is exact; the grid tries both orientations and keeps the
// one that fits more copies (ID shops lay 3×4 prints sideways: 10 per 10×15,
// 18 per 13×18). A mixed sheet holds two sizes; a folder of photos fills as
// many sheets as it takes, a few copies of each. The app layer
// (app/actions/impose.rs) turns a sheet into a new document with one layer
// per copy so the user can rearrange by hand.

use serde::{Deserialize, Serialize};

/// Print sheets are generated at this resolution.
pub const SHEET_DPI: f32 = 600.0;

/// Width of the cutting marks drawn at the corners of a photo on white, whose
/// edge white paper would otherwise hide, until the options say another.
pub const BORDER_PX: u32 = 1;
/// The widest they can be asked for.
pub const MAX_BORDER_PX: u32 = 6;
/// How far a mark runs along each side from its corner: 2 mm. The rest of
/// the edge is left clean, so that nothing of the marks shows on a cut photo
/// but at its very corners.
pub const CORNER_PX: u32 = 48;
/// Their colour.
pub const BORDER_RGB: [u8; 3] = [224, 40, 40];
/// A backdrop no darker than this in any channel, and no more tinted than
/// [`PAPER_TINT`], is white to the eye on white paper: a phone's or a
/// studio's white, and JPEG's, are rarely 255.
const PAPER_WHITE: u8 = 225;
const PAPER_TINT: u8 = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paper {
    /// 10×15 cm photo paper.
    P10x15,
    /// 13×18 cm photo paper.
    P13x18,
}

impl Paper {
    pub const ALL: [Paper; 2] = [Paper::P10x15, Paper::P13x18];

    /// Sheet size in pixels at `SHEET_DPI`, portrait.
    pub fn size_px(self) -> (u32, u32) {
        match self {
            Paper::P10x15 => (2362, 3543),
            Paper::P13x18 => (3071, 4252),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Paper::P10x15 => "10×15",
            Paper::P13x18 => "13×18",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PhotoKind {
    /// 2×3 cm.
    Id2x3,
    /// "3×4" ID photo as shops actually cut it: 2.8×3.8 cm.
    Id3x4,
    /// 3.3×4.8 cm (visas that ask for 33×48 mm).
    Id33x48,
    /// 3.5×4.5 cm (passports and most visas).
    Id35x45,
    /// Full-size 4×6 cm photo.
    Id4x6,
    /// 5×5 cm (the 2×2 inch visa photo, as shops cut it).
    Id5x5,
}

impl PhotoKind {
    pub const ALL: [PhotoKind; 6] = [
        PhotoKind::Id2x3,
        PhotoKind::Id3x4,
        PhotoKind::Id33x48,
        PhotoKind::Id35x45,
        PhotoKind::Id4x6,
        PhotoKind::Id5x5,
    ];

    /// Photo cell in pixels at `SHEET_DPI`, portrait (before any rotation).
    pub fn cell_px(self) -> (u32, u32) {
        match self {
            PhotoKind::Id2x3 => (472, 709),    // 2 × 3 cm
            PhotoKind::Id3x4 => (661, 898),    // 2.8 × 3.8 cm
            PhotoKind::Id33x48 => (780, 1134), // 3.3 × 4.8 cm
            PhotoKind::Id35x45 => (827, 1063), // 3.5 × 4.5 cm
            PhotoKind::Id4x6 => (945, 1417),   // 4 × 6 cm
            PhotoKind::Id5x5 => (1181, 1181),  // 5 × 5 cm
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PhotoKind::Id2x3 => "2×3",
            PhotoKind::Id3x4 => "3×4",
            PhotoKind::Id33x48 => "3,3×4,8",
            PhotoKind::Id35x45 => "3,5×4,5",
            PhotoKind::Id4x6 => "4×6",
            PhotoKind::Id5x5 => "5×5",
        }
    }

    /// Physical cell size in centimetres.
    pub fn cell_cm(self) -> (f32, f32) {
        match self {
            PhotoKind::Id2x3 => (2.0, 3.0),
            PhotoKind::Id3x4 => (2.8, 3.8),
            PhotoKind::Id33x48 => (3.3, 4.8),
            PhotoKind::Id35x45 => (3.5, 4.5),
            PhotoKind::Id4x6 => (4.0, 6.0),
            PhotoKind::Id5x5 => (5.0, 5.0),
        }
    }

    /// Detect which preset a document matches from its pixel size + DPI by
    /// comparing physical sizes (so 300dpi and 600dpi crops both match).
    pub fn detect(w: u32, h: u32, dpi: f32) -> Option<PhotoKind> {
        if w == 0 || h == 0 || !(1.0..=10000.0).contains(&dpi) {
            return None;
        }
        let (w_cm, h_cm) = (w as f32 / dpi * 2.54, h as f32 / dpi * 2.54);
        const TOL_CM: f32 = 0.12;
        for kind in PhotoKind::ALL {
            let (cw, ch) = kind.cell_cm();
            if (w_cm - cw).abs() <= TOL_CM && (h_cm - ch).abs() <= TOL_CM {
                return Some(kind);
            }
        }
        None
    }
}

/// The plain colour a cut-out person is laid on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Backdrop {
    White,
    Blue,
}

impl Backdrop {
    pub fn rgb(self) -> [u8; 3] {
        match self {
            Backdrop::White => [255, 255, 255],
            Backdrop::Blue => [0, 144, 255],
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Backdrop::White => "Trắng",
            Backdrop::Blue => "Xanh",
        }
    }
}

/// What "Xếp ảnh in" remembers: the cutting gap between copies and the
/// cutting marks' width (px at [`SHEET_DPI`]), for the mixed sheet each size's
/// backdrop, and for a folder of photos their size and how many prints of
/// each. A sheet of one size prints the photo on the background it has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SheetOptions {
    pub gap: u32,
    pub line: u32,
    pub backdrop_3x4: Backdrop,
    pub backdrop_4x6: Backdrop,
    pub folder_kind: PhotoKind,
    pub folder_copies: u32,
}

impl Default for SheetOptions {
    fn default() -> Self {
        Self {
            gap: 10,
            line: BORDER_PX,
            backdrop_3x4: Backdrop::Blue,
            backdrop_4x6: Backdrop::White,
            folder_kind: PhotoKind::Id3x4,
            folder_copies: 2,
        }
    }
}

impl SheetOptions {
    /// The cutting marks' width, within what can be drawn.
    pub fn line_px(&self) -> u32 {
        self.line.clamp(1, MAX_BORDER_PX)
    }

    /// The mixed sheet's backdrop for `kind`.
    pub fn backdrop(&self, kind: PhotoKind) -> Backdrop {
        match kind {
            PhotoKind::Id4x6 => self.backdrop_4x6,
            PhotoKind::Id2x3
            | PhotoKind::Id3x4
            | PhotoKind::Id33x48
            | PhotoKind::Id35x45
            | PhotoKind::Id5x5 => self.backdrop_3x4,
        }
    }
}

/// What goes on a sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sheet {
    /// As many copies of one size as fit.
    Grid(Paper, PhotoKind),
    /// 13×18 with six 3×4 over two 4×6, from the top; the rest stays blank.
    Mixed,
}

/// The copies of one size on a sheet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub kind: PhotoKind,
    pub layout: Layout,
}

impl Sheet {
    pub const ALL: [Sheet; 13] = [
        Sheet::Grid(Paper::P10x15, PhotoKind::Id2x3),
        Sheet::Grid(Paper::P13x18, PhotoKind::Id2x3),
        Sheet::Grid(Paper::P10x15, PhotoKind::Id3x4),
        Sheet::Grid(Paper::P13x18, PhotoKind::Id3x4),
        Sheet::Grid(Paper::P10x15, PhotoKind::Id33x48),
        Sheet::Grid(Paper::P13x18, PhotoKind::Id33x48),
        Sheet::Grid(Paper::P10x15, PhotoKind::Id35x45),
        Sheet::Grid(Paper::P13x18, PhotoKind::Id35x45),
        Sheet::Grid(Paper::P10x15, PhotoKind::Id4x6),
        Sheet::Grid(Paper::P13x18, PhotoKind::Id4x6),
        Sheet::Grid(Paper::P10x15, PhotoKind::Id5x5),
        Sheet::Grid(Paper::P13x18, PhotoKind::Id5x5),
        Sheet::Mixed,
    ];

    pub fn paper(self) -> Paper {
        match self {
            Sheet::Grid(paper, _) => paper,
            Sheet::Mixed => Paper::P13x18,
        }
    }

    /// Where every copy goes, one block per size; blocks without a copy are
    /// left out.
    pub fn blocks(self, gap: u32) -> Vec<Block> {
        let blocks = match self {
            Sheet::Grid(paper, kind) => vec![Block {
                kind,
                layout: layout(paper, kind, gap),
            }],
            Sheet::Mixed => mixed(self.paper(), gap),
        };
        blocks
            .into_iter()
            .filter(|b| !b.layout.placements.is_empty())
            .collect()
    }

    /// "6 tấm 3×4 + 2 tấm 4×6"; `None` when nothing fits.
    pub fn copies(self, gap: u32) -> Option<String> {
        let parts: Vec<String> = self
            .blocks(gap)
            .iter()
            .map(|b| format!("{} tấm {}", b.layout.placements.len(), b.kind.label()))
            .collect();
        (!parts.is_empty()).then(|| parts.join(" + "))
    }

    /// "13×18 — 6 tấm 3×4 + 2 tấm 4×6"; `None` when nothing fits.
    pub fn label(self, gap: u32) -> Option<String> {
        self.copies(gap)
            .map(|copies| format!("{} — {copies}", self.paper().label()))
    }

    /// How many copies the sheet holds.
    pub fn count(self, gap: u32) -> usize {
        self.blocks(gap)
            .iter()
            .map(|b| b.layout.placements.len())
            .sum()
    }
}

/// The most prints of each photo a folder can ask for.
pub const MAX_FOLDER_COPIES: u32 = 20;

/// A folder of photos, one person each, on as many sheets of one paper as it
/// takes: `copies` prints of every photo, all of one size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FolderSheets {
    pub paper: Paper,
    pub kind: PhotoKind,
    pub copies: u32,
}

impl FolderSheets {
    /// Prints one sheet holds.
    pub fn per_sheet(self, gap: u32) -> usize {
        layout(self.paper, self.kind, gap).placements.len()
    }

    /// Sheets that `photos` photos take; 0 when a sheet holds none.
    pub fn sheets(self, photos: usize, gap: u32) -> usize {
        match self.per_sheet(gap) {
            0 => 0,
            per_sheet => (photos * self.copies as usize).div_ceil(per_sheet),
        }
    }
}

/// The order in which a sheet's cells are filled when every photo comes in
/// `copies`: along the rows, or down the columns when only a column holds
/// whole sets, so that one person's prints lie side by side and the end of a
/// line does not part them.
pub fn fill_order(layout: &Layout, copies: usize) -> Vec<usize> {
    let cells = layout.placements.len();
    let Some(&(_, top)) = layout.placements.first() else {
        return Vec::new();
    };
    let cols = layout
        .placements
        .iter()
        .take_while(|&&(_, y)| y == top)
        .count();
    let rows = cells / cols;
    let whole = |line: usize| copies > 0 && line.is_multiple_of(copies);
    if !whole(cols) && whole(rows) {
        (0..cols)
            .flat_map(|c| (0..rows).map(move |r| r * cols + c))
            .collect()
    } else {
        (0..cells).collect()
    }
}

/// The mixed sheet: both sizes sideways, two rows of three 3×4 over a row of
/// two 4×6, with one margin at the left and the top (the wider row centred).
/// One print placed by [`rows`]: which of the prints, its top-left corner,
/// and whether it lies sideways.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placed {
    pub print: usize,
    pub at: (u32, u32),
    pub rotated: bool,
}

/// Prints of several sizes, in the order given, on as many sheets of `paper`
/// as they take, row after row: a row holds one size only, as many across
/// and turned as that size's own grid lays them; a size's row is closed when
/// full, so that a person's prints of every size stay close together (three
/// 3×4 and one 4×6 a person: a row of 3×4 each, then a row of two 4×6). A
/// sheet takes rows until the next does not fit; its rows are centred.
/// `None` when a size does not fit on the paper.
pub fn rows(paper: Paper, gap: u32, prints: &[PhotoKind]) -> Option<Vec<Vec<Placed>>> {
    struct Row {
        kind: PhotoKind,
        prints: Vec<usize>,
    }
    let grid = |kind: PhotoKind| -> Option<(Layout, u32)> {
        let l = layout(paper, kind, gap);
        let &(_, top) = l.placements.first()?;
        let cols = l.placements.iter().take_while(|&&(_, y)| y == top).count() as u32;
        Some((l, cols))
    };
    let mut grids: Vec<(PhotoKind, Layout, u32)> = Vec::new();
    let mut done: Vec<Row> = Vec::new();
    let mut open: Vec<Row> = Vec::new();
    for (i, &kind) in prints.iter().enumerate() {
        if !grids.iter().any(|g| g.0 == kind) {
            let (l, cols) = grid(kind)?;
            grids.push((kind, l, cols));
        }
        let cols = grids.iter().find(|g| g.0 == kind).map_or(1, |g| g.2) as usize;
        let at = match open.iter().position(|r| r.kind == kind) {
            Some(at) => at,
            None => {
                open.push(Row {
                    kind,
                    prints: Vec::new(),
                });
                open.len() - 1
            }
        };
        open[at].prints.push(i);
        if open[at].prints.len() >= cols {
            done.push(open.remove(at));
        }
    }
    done.extend(open);
    let (paper_w, paper_h) = paper.size_px();
    let mut sheets: Vec<Vec<&Row>> = Vec::new();
    let mut height = 0u32;
    for row in &done {
        let Some((_, l, _)) = grids.iter().find(|g| g.0 == row.kind) else {
            continue;
        };
        let need = match sheets.last() {
            Some(rows) if !rows.is_empty() => height + gap + l.cell_h,
            _ => l.cell_h,
        };
        match sheets.last_mut() {
            Some(rows) if need <= paper_h => {
                rows.push(row);
                height = need;
            }
            _ => {
                sheets.push(vec![row]);
                height = l.cell_h;
            }
        }
    }
    let placed = sheets
        .into_iter()
        .map(|rows| {
            let geometry = |row: &Row| grids.iter().find(|g| g.0 == row.kind);
            let total: u32 = rows
                .iter()
                .filter_map(|r| geometry(r))
                .map(|(_, l, _)| l.cell_h)
                .sum::<u32>()
                + gap * (rows.len() as u32).saturating_sub(1);
            let mut y = paper_h.saturating_sub(total) / 2;
            let mut out = Vec::new();
            for row in rows {
                let Some((_, l, cols)) = geometry(row) else {
                    continue;
                };
                let width = cols * l.cell_w + cols.saturating_sub(1) * gap;
                let x0 = paper_w.saturating_sub(width) / 2;
                for (c, &print) in row.prints.iter().enumerate() {
                    out.push(Placed {
                        print,
                        at: (x0 + c as u32 * (l.cell_w + gap), y),
                        rotated: l.rotated,
                    });
                }
                y += l.cell_h + gap;
            }
            out
        })
        .collect();
    Some(placed)
}

fn mixed(paper: Paper, gap: u32) -> Vec<Block> {
    let (paper_w, paper_h) = paper.size_px();
    let (small_h, small_w) = PhotoKind::Id3x4.cell_px();
    let (large_h, large_w) = PhotoKind::Id4x6.cell_px();
    let width = (2 * large_w + gap).max(3 * small_w + 2 * gap);
    let height = 2 * (small_h + gap) + large_h;
    if width > paper_w || height > paper_h {
        return Vec::new();
    }
    let margin = ((paper_w - width) / 2).min(paper_h - height);
    let row = |count: u32, cell_w: u32, y: u32| -> Vec<(u32, u32)> {
        (0..count)
            .map(|c| (margin + c * (cell_w + gap), y))
            .collect()
    };
    let mut small = row(3, small_w, margin);
    small.extend(row(3, small_w, margin + small_h + gap));
    let large = row(2, large_w, margin + 2 * (small_h + gap));
    vec![
        Block {
            kind: PhotoKind::Id3x4,
            layout: Layout {
                placements: small,
                cell_w: small_w,
                cell_h: small_h,
                rotated: true,
            },
        },
        Block {
            kind: PhotoKind::Id4x6,
            layout: Layout {
                placements: large,
                cell_w: large_w,
                cell_h: large_h,
                rotated: true,
            },
        },
    ]
}

/// Straight-alpha RGBA laid over a plain colour: opaque RGBA.
pub fn over_backdrop(rgba: &[u8], colour: [u8; 3]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len());
    for px in rgba.chunks_exact(4) {
        let a = px[3] as u32;
        for k in 0..3 {
            out.push(((px[k] as u32 * a + colour[k] as u32 * (255 - a) + 127) / 255) as u8);
        }
        out.push(255);
    }
    out
}

/// Whether a photo stands on white: its edge would vanish on white paper.
/// Read where the backdrop shows, the top edge and the upper half of both
/// sides (the shoulders fill the bottom and the lower sides, hair may touch
/// the top), each pixel light and grey enough for paper to swallow it.
pub fn rim_is_white(rgba: &[u8], width: u32, height: u32) -> bool {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || rgba.len() != w * h * 4 {
        return false;
    }
    let white = |(x, y): (usize, usize)| {
        let o = (y * w + x) * 4;
        let px = &rgba[o..o + 3];
        let (lo, hi) = (px.iter().min(), px.iter().max());
        lo.zip(hi)
            .is_some_and(|(&lo, &hi)| lo >= PAPER_WHITE && hi - lo <= PAPER_TINT)
    };
    let rim = (0..w)
        .map(|x| (x, 0))
        .chain((1..h.div_ceil(2)).flat_map(|y| [(0, y), (w - 1, y)]));
    let (mut total, mut whites) = (0usize, 0usize);
    for at in rim {
        total += 1;
        whites += white(at) as usize;
    }
    whites * 2 >= total
}

/// Whether a cutting mark is inked `along` px into a side of `len` px: only
/// within [`CORNER_PX`] of either end.
fn by_a_corner(along: usize, len: usize) -> bool {
    along.min(len - 1 - along) < CORNER_PX as usize
}

/// A photo with cutting marks `border` px wide around its corners, `border`
/// px larger on every side and clear wherever no mark is.
pub fn framed(rgba: &[u8], width: u32, height: u32, border: u32) -> (Vec<u8>, u32, u32) {
    let (w, h, b) = (width as usize, height as usize, border as usize);
    let (fw, fh) = (w + 2 * b, h + 2 * b);
    let mut out = vec![0u8; fw * fh * 4];
    for y in 0..h {
        let to = ((y + b) * fw + b) * 4;
        out[to..to + w * 4].copy_from_slice(&rgba[y * w * 4..(y + 1) * w * 4]);
    }
    outlined(&mut out, fw as u32, fh as u32, border);
    (out, fw as u32, fh as u32)
}

/// A photo with the cutting marks drawn over its own outermost `border` px,
/// an L at each corner: for a sheet with no gap to draw them in.
pub fn outlined(rgba: &mut [u8], width: u32, height: u32, border: u32) {
    let (w, h, b) = (width as usize, height as usize, border as usize);
    let [r, g, bl] = BORDER_RGB;
    for y in 0..h {
        let across = y < b || y + b >= h;
        for x in 0..w {
            let down = x < b || x + b >= w;
            if (across && by_a_corner(x, w)) || (down && by_a_corner(y, h)) {
                let o = (y * w + x) * 4;
                rgba[o..o + 4].copy_from_slice(&[r, g, bl, 255]);
            }
        }
    }
}

/// A computed sheet layout: where each copy goes and at what final size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    /// Top-left corner of each placed copy, row-major.
    pub placements: Vec<(u32, u32)>,
    /// Final placed size of one copy on the sheet (after optional rotation).
    pub cell_w: u32,
    pub cell_h: u32,
    /// True when copies are rotated 90° (landscape) on the sheet.
    pub rotated: bool,
}

/// Grid of photo copies centred on the sheet, using whichever orientation
/// (upright or rotated 90°) fits more copies. Empty when nothing fits.
pub fn layout(paper: Paper, kind: PhotoKind, gap: u32) -> Layout {
    let (paper_w, paper_h) = paper.size_px();
    let (cw, ch) = kind.cell_px();
    let upright = grid(paper_w, paper_h, cw, ch, gap);
    let sideways = grid(paper_w, paper_h, ch, cw, gap);
    if sideways.0 * sideways.1 > upright.0 * upright.1 {
        build(paper_w, paper_h, ch, cw, gap, sideways, true)
    } else {
        build(paper_w, paper_h, cw, ch, gap, upright, false)
    }
}

/// How many (cols, rows) of a `cw`×`ch` cell fit on the sheet with `gap`
/// pixels between cells.
fn grid(paper_w: u32, paper_h: u32, cw: u32, ch: u32, gap: u32) -> (u32, u32) {
    let fit = |paper: u32, cell: u32| -> u32 {
        if cell == 0 || cell > paper {
            return 0;
        }
        (paper + gap) / (cell + gap)
    };
    (fit(paper_w, cw), fit(paper_h, ch))
}

fn build(
    paper_w: u32,
    paper_h: u32,
    cell_w: u32,
    cell_h: u32,
    gap: u32,
    (cols, rows): (u32, u32),
    rotated: bool,
) -> Layout {
    let mut placements = Vec::new();
    if cols > 0 && rows > 0 {
        let block_w = cols * cell_w + (cols - 1) * gap;
        let block_h = rows * cell_h + (rows - 1) * gap;
        let x0 = (paper_w - block_w) / 2;
        let y0 = (paper_h - block_h) / 2;
        for r in 0..rows {
            for c in 0..cols {
                placements.push((x0 + c * (cell_w + gap), y0 + r * (cell_h + gap)));
            }
        }
    }
    Layout {
        placements,
        cell_w,
        cell_h,
        rotated,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ten_3x4_on_10x15() {
        let l = layout(Paper::P10x15, PhotoKind::Id3x4, 10);
        assert_eq!(l.placements.len(), 10); // 5 rows × 2 sideways
        assert!(l.rotated);
        assert_eq!((l.cell_w, l.cell_h), (898, 661));
    }

    #[test]
    fn eighteen_3x4_on_13x18() {
        let l = layout(Paper::P13x18, PhotoKind::Id3x4, 10);
        assert_eq!(l.placements.len(), 18); // 6 rows × 3 sideways
        assert!(l.rotated);
    }

    #[test]
    fn eight_4x6_on_13x18() {
        let l = layout(Paper::P13x18, PhotoKind::Id4x6, 10);
        assert_eq!(l.placements.len(), 8); // 4 rows × 2 sideways
        assert!(l.rotated);
        assert_eq!((l.cell_w, l.cell_h), (1417, 945));
    }

    #[test]
    fn every_size_has_a_sheet_on_both_papers() {
        // What fits with the usual gap; most lie sideways.
        let counts: Vec<(usize, bool)> = Sheet::ALL
            .iter()
            .filter_map(|sheet| match *sheet {
                Sheet::Grid(paper, kind) => {
                    let l = layout(paper, kind, 10);
                    Some((l.placements.len(), l.rotated))
                }
                Sheet::Mixed => None,
            })
            .collect();
        assert_eq!(
            counts,
            vec![
                (21, true),
                (32, true),
                (10, true),
                (18, true),
                (9, false),
                (10, true),
                (8, true),
                (10, true),
                (4, false),
                (8, true),
                // A 10 cm sheet holds two 5 cm prints side by side only
                // with no gap between them.
                (2, false),
                (6, false),
            ]
        );
        assert_eq!(
            layout(Paper::P10x15, PhotoKind::Id5x5, 0).placements.len(),
            6
        );
        assert_eq!(Sheet::Grid(Paper::P10x15, PhotoKind::Id2x3).count(10), 21);
        assert_eq!(Sheet::Mixed.count(10), 8);
        assert_eq!(
            Sheet::Grid(Paper::P10x15, PhotoKind::Id4x6)
                .label(10)
                .as_deref(),
            Some("10×15 — 4 tấm 4×6")
        );
        assert_eq!(
            Sheet::Mixed.copies(10).as_deref(),
            Some("6 tấm 3×4 + 2 tấm 4×6")
        );
    }

    #[test]
    fn placements_stay_inside_the_sheet() {
        for paper in Paper::ALL {
            for kind in PhotoKind::ALL {
                for gap in [0u32, 10, 100] {
                    let (pw, ph) = paper.size_px();
                    let l = layout(paper, kind, gap);
                    for &(x, y) in &l.placements {
                        assert!(x + l.cell_w <= pw, "{paper:?} {kind:?} gap {gap}");
                        assert!(y + l.cell_h <= ph, "{paper:?} {kind:?} gap {gap}");
                    }
                }
            }
        }
    }

    #[test]
    fn copies_never_overlap() {
        let l = layout(Paper::P10x15, PhotoKind::Id3x4, 10);
        for (i, &(ax, ay)) in l.placements.iter().enumerate() {
            for &(bx, by) in l.placements.iter().skip(i + 1) {
                let disjoint_x = ax + l.cell_w + 10 <= bx || bx + l.cell_w + 10 <= ax;
                let disjoint_y = ay + l.cell_h + 10 <= by || by + l.cell_h + 10 <= ay;
                assert!(disjoint_x || disjoint_y);
            }
        }
    }

    #[test]
    fn the_mixed_sheet_is_six_3x4_over_two_4x6() {
        let blocks = Sheet::Mixed.blocks(10);
        let (pw, ph) = Sheet::Mixed.paper().size_px();
        assert_eq!(blocks.len(), 2);
        let (small, large) = (&blocks[0].layout, &blocks[1].layout);
        assert_eq!(
            (blocks[0].kind, small.placements.len()),
            (PhotoKind::Id3x4, 6)
        );
        assert_eq!(
            (blocks[1].kind, large.placements.len()),
            (PhotoKind::Id4x6, 2)
        );
        assert!(small.rotated && large.rotated);
        assert_eq!((large.cell_w, large.cell_h), (1417, 945));
        // One margin at the left and the top, about half a centimetre.
        let margin = small.placements[0].0;
        assert_eq!(small.placements[0], (margin, margin));
        assert_eq!(large.placements[0].0, margin);
        assert!((100..=130).contains(&margin), "{margin}");
        // The 4×6 row is centred and sits a gap below the 3×4 rows.
        let right = large.placements[1].0 + large.cell_w;
        assert!((pw - right).abs_diff(margin) <= 1);
        let below = small.placements[5].1 + small.cell_h + 10;
        assert_eq!(large.placements[0].1, below);
        // Nothing overlaps or leaves the sheet.
        let cells: Vec<(u32, u32, u32, u32)> = blocks
            .iter()
            .flat_map(|b| {
                let l = &b.layout;
                l.placements
                    .iter()
                    .map(|&(x, y)| (x, y, l.cell_w, l.cell_h))
            })
            .collect();
        for (i, a) in cells.iter().enumerate() {
            assert!(a.0 + a.2 <= pw && a.1 + a.3 <= ph);
            for b in cells.iter().skip(i + 1) {
                let apart_x = a.0 + a.2 + 10 <= b.0 || b.0 + b.2 + 10 <= a.0;
                let apart_y = a.1 + a.3 + 10 <= b.1 || b.1 + b.3 + 10 <= a.1;
                assert!(apart_x || apart_y, "{a:?} {b:?}");
            }
        }
        assert_eq!(
            Sheet::Mixed.label(10).as_deref(),
            Some("13×18 — 6 tấm 3×4 + 2 tấm 4×6")
        );
        assert_eq!(
            Sheet::Grid(Paper::P10x15, PhotoKind::Id3x4)
                .label(10)
                .as_deref(),
            Some("10×15 — 10 tấm 3×4")
        );
    }

    #[test]
    fn a_cut_out_takes_its_backdrop_and_white_ones_a_cutting_line() {
        // Opaque red, half-clear red, clear.
        let cut_out = [200u8, 0, 0, 255, 200, 0, 0, 128, 9, 9, 9, 0];
        let blue = over_backdrop(&cut_out, Backdrop::Blue.rgb());
        assert_eq!(&blue[0..4], &[200, 0, 0, 255]);
        // The owner's blue, #0090FF.
        assert_eq!(&blue[8..12], &[0, 144, 255, 255]);
        assert!(blue[4] > 95 && blue[4] < 110 && blue[6] > 115, "{blue:?}");

        let white = over_backdrop(&[0u8; 4 * 6], Backdrop::White.rgb());
        assert!(rim_is_white(&white, 3, 2));
        let on_blue = over_backdrop(&[0u8; 4 * 6], Backdrop::Blue.rgb());
        assert!(!rim_is_white(&on_blue, 3, 2));
        let (out, w, h) = framed(&white, 3, 2, 2);
        assert_eq!((w, h), (7, 6));
        let at = |x: usize, y: usize| &out[(y * 7 + x) * 4..(y * 7 + x) * 4 + 3];
        assert_eq!(at(0, 0), &BORDER_RGB);
        assert_eq!(at(1, 3), &BORDER_RGB);
        assert_eq!(at(2, 2), &[255, 255, 255]);
        assert_eq!(at(4, 3), &[255, 255, 255]);
        assert_eq!(at(5, 3), &BORDER_RGB);

        let mut photo = over_backdrop(&[0u8; 4 * 25], Backdrop::White.rgb());
        outlined(&mut photo, 5, 5, 1);
        assert_eq!(&photo[0..3], &BORDER_RGB);
        let centre = (2 * 5 + 2) * 4;
        assert_eq!(&photo[centre..centre + 3], &[255, 255, 255]);
    }

    /// The owner's prints on white came out unmarked when the shoulders and
    /// the hair took more of the rim than the backdrop, or the white was a
    /// JPEG's off-white.
    #[test]
    fn a_portrait_on_white_is_seen_on_white_whatever_reaches_its_edges() {
        let (w, h) = PhotoKind::Id3x4.cell_px();
        let portrait = |backdrop: [u8; 3]| {
            let mut rgba = Vec::with_capacity((w * h * 4) as usize);
            for y in 0..h {
                for x in 0..w {
                    // Shoulders over the lower 45 %, side to side; hair
                    // touching the top over its middle 40 %.
                    let shoulders = y * 100 >= h * 55;
                    let hair = y < h / 5 && (x * 10).abs_diff(w * 5) < w * 2;
                    let px = if shoulders || hair {
                        [40, 30, 30]
                    } else {
                        backdrop
                    };
                    rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
                }
            }
            rgba
        };
        assert!(rim_is_white(&portrait([255, 255, 255]), w, h));
        assert!(rim_is_white(&portrait([238, 240, 233]), w, h));
        assert!(!rim_is_white(&portrait(Backdrop::Blue.rgb()), w, h));
        assert!(!rim_is_white(&portrait([200, 225, 245]), w, h));
        assert!(!rim_is_white(&portrait([150, 150, 150]), w, h));
    }

    #[test]
    fn the_cutting_marks_are_a_small_l_at_each_corner_and_nothing_between() {
        let [r, g, b] = BORDER_RGB;
        let ink = [r, g, b, 255];
        for kind in PhotoKind::ALL {
            let (w, h) = kind.cell_px();
            let white = [255u8; 4].repeat((w * h) as usize);
            let (out, fw, fh) = framed(&white, w, h, 1);
            assert_eq!((fw, fh), (w + 2, h + 2));
            let px = |x: u32, y: u32| {
                let o = ((y * fw + x) * 4) as usize;
                &out[o..o + 4]
            };
            // Along every side: two millimetres of ink from each corner,
            // one pixel wide, and clear all the way between.
            let sides = [
                (0..fw).map(|x| px(x, 0)).collect::<Vec<_>>(),
                (0..fw).map(|x| px(x, fh - 1)).collect(),
                (0..fh).map(|y| px(0, y)).collect(),
                (0..fh).map(|y| px(fw - 1, y)).collect(),
            ];
            for side in &sides {
                let runs: Vec<(&[u8], usize)> = side
                    .chunk_by(|a, b| a == b)
                    .map(|run| (run[0], run.len()))
                    .collect();
                let arm = CORNER_PX as usize;
                assert_eq!(
                    runs,
                    [
                        (&ink[..], arm),
                        (&[0u8; 4][..], side.len() - 2 * arm),
                        (&ink[..], arm)
                    ],
                    "{kind:?}"
                );
            }
            // The photo is whole, to its very corners.
            assert_eq!(px(1, 1), [255; 4]);
            assert_eq!(px(fw - 2, fh - 2), [255; 4]);
            let inked = out.chunks_exact(4).filter(|p| *p == ink).count();
            assert_eq!(inked, 4 * (2 * CORNER_PX as usize - 1), "{kind:?}");
        }

        // Wider marks reach as far; over the photo's own edge the photo
        // shows wherever no mark is.
        let (w, h) = (300u32, 200u32);
        let mut photo = [9u8, 9, 9, 255].repeat((w * h) as usize);
        outlined(&mut photo, w, h, 3);
        let px = |x: u32, y: u32| {
            let o = ((y * w + x) * 4) as usize;
            &photo[o..o + 4]
        };
        let far = CORNER_PX - 1;
        for (x, y) in [
            (0, 0),
            (2, 2),
            (far, 2),
            (2, far),
            (w - 3, 2),
            (w - 1 - far, 0),
            (2, h - 3),
            (w - 1, h - 1),
            (w - 1, h - 1 - far),
        ] {
            assert_eq!(px(x, y), ink, "({x}, {y})");
        }
        for (x, y) in [
            (3, 3),
            (far + 1, 0),
            (0, far + 1),
            (w / 2, 0),
            (w - 1, h / 2),
            (w / 2, h - 1),
        ] {
            assert_eq!(px(x, y), [9, 9, 9, 255], "({x}, {y})");
        }
        // A picture smaller than two marks is marked all the way round.
        let mut small = [9u8, 9, 9, 255].repeat(40 * 30);
        outlined(&mut small, 40, 30, 1);
        assert_eq!(
            small.chunks_exact(4).filter(|p| *p == ink).count(),
            2 * 40 + 2 * 30 - 4
        );
    }

    #[test]
    fn a_folder_takes_as_many_sheets_as_its_prints_need() {
        let on = |paper| FolderSheets {
            paper,
            kind: PhotoKind::Id3x4,
            copies: 2,
        };
        // Eighteen people, two prints each.
        assert_eq!(on(Paper::P13x18).per_sheet(10), 18);
        assert_eq!(on(Paper::P13x18).sheets(18, 10), 2);
        assert_eq!(on(Paper::P10x15).sheets(18, 10), 4);
        assert_eq!(on(Paper::P10x15).sheets(5, 10), 1);
        assert_eq!(on(Paper::P10x15).sheets(0, 10), 0);
        // A gap that leaves room for one print: a sheet each.
        let apart = FolderSheets {
            kind: PhotoKind::Id4x6,
            ..on(Paper::P10x15)
        };
        assert_eq!(apart.per_sheet(3000), 1);
        assert_eq!(apart.sheets(3, 3000), 6);
    }

    #[test]
    fn a_persons_prints_lie_together_on_the_sheet() {
        // Two across: each row is one person's pair.
        let narrow = layout(Paper::P10x15, PhotoKind::Id3x4, 10);
        assert_eq!(fill_order(&narrow, 2), (0..10).collect::<Vec<_>>());
        // Three across, six down: pairs run down the columns.
        let wide = layout(Paper::P13x18, PhotoKind::Id3x4, 10);
        let order = fill_order(&wide, 2);
        assert_eq!(&order[..7], &[0, 3, 6, 9, 12, 15, 1]);
        for pair in order.chunks(2) {
            let (a, b) = (wide.placements[pair[0]], wide.placements[pair[1]]);
            assert_eq!(a.0, b.0, "one column");
            assert_eq!(b.1 - a.1, wide.cell_h + 10, "one under the other");
        }
        // Three of each fill a row; four fit neither way: along the rows.
        assert_eq!(fill_order(&wide, 3), (0..18).collect::<Vec<_>>());
        assert_eq!(fill_order(&wide, 4), (0..18).collect::<Vec<_>>());
        // Every cell once, whatever the count.
        for copies in 0..8 {
            let mut cells = fill_order(&wide, copies);
            cells.sort_unstable();
            assert_eq!(cells, (0..18).collect::<Vec<_>>());
        }
        let none = Layout {
            placements: Vec::new(),
            cell_w: 1,
            cell_h: 1,
            rotated: false,
        };
        assert!(fill_order(&none, 2).is_empty());
    }

    #[test]
    fn sheet_options_read_back_and_default_to_blue_3x4_white_4x6() {
        let d = SheetOptions::default();
        assert_eq!(d.backdrop(PhotoKind::Id3x4), Backdrop::Blue);
        assert_eq!(d.backdrop(PhotoKind::Id4x6), Backdrop::White);
        assert_eq!((d.folder_kind, d.folder_copies), (PhotoKind::Id3x4, 2));
        // What was saved before the line had a width takes the thin one.
        let partial: SheetOptions = serde_json::from_str("{\"gap\": 20}").unwrap();
        assert_eq!(partial, SheetOptions { gap: 20, ..d });
        assert_eq!((d.line, d.line_px()), (1, 1));
        assert_eq!(SheetOptions { line: 0, ..d }.line_px(), 1);
        assert_eq!(SheetOptions { line: 900, ..d }.line_px(), MAX_BORDER_PX);
        let json = serde_json::to_string(&d).unwrap();
        assert_eq!(serde_json::from_str::<SheetOptions>(&json).unwrap(), d);
    }

    #[test]
    fn detect_matches_600dpi_and_300dpi_crops() {
        assert_eq!(PhotoKind::detect(661, 898, 600.0), Some(PhotoKind::Id3x4));
        assert_eq!(PhotoKind::detect(331, 449, 300.0), Some(PhotoKind::Id3x4));
        assert_eq!(PhotoKind::detect(945, 1417, 600.0), Some(PhotoKind::Id4x6));
        assert_eq!(PhotoKind::detect(472, 709, 600.0), Some(PhotoKind::Id2x3));
        assert_eq!(
            PhotoKind::detect(780, 1134, 600.0),
            Some(PhotoKind::Id33x48)
        );
        assert_eq!(PhotoKind::detect(413, 531, 300.0), Some(PhotoKind::Id35x45));
        assert_eq!(PhotoKind::detect(1181, 1181, 600.0), Some(PhotoKind::Id5x5));
        assert_eq!(PhotoKind::detect(600, 600, 300.0), Some(PhotoKind::Id5x5));
        assert_eq!(PhotoKind::detect(4000, 6000, 72.0), None);
        assert_eq!(PhotoKind::detect(661, 898, 0.0), None);
    }

    /// Three 3×4 and one 4×6 each, 17 people on 13×18: a row of 3×4 a
    /// person, a row of two people's 4×6, every print once, nothing off the
    /// paper or over another; no more sheets than each size laid out on its
    /// own (3 + 3), far fewer than an 8-print mixed sheet per two people.
    #[test]
    fn rows_of_two_sizes_share_sheets() {
        let (small, large) = (PhotoKind::Id3x4, PhotoKind::Id4x6);
        let prints: Vec<PhotoKind> = (0..17).flat_map(|_| [small, small, small, large]).collect();
        let sheets = rows(Paper::P13x18, 10, &prints).unwrap();
        assert_eq!(sheets.len(), 6);
        let mut seen: Vec<usize> = sheets.iter().flatten().map(|p| p.print).collect();
        seen.sort_unstable();
        assert_eq!(seen, (0..prints.len()).collect::<Vec<_>>());
        let (pw, ph) = Paper::P13x18.size_px();
        for sheet in &sheets {
            let boxes: Vec<(u32, u32, u32, u32)> = sheet
                .iter()
                .map(|p| {
                    let l = layout(Paper::P13x18, prints[p.print], 10);
                    (p.at.0, p.at.1, p.at.0 + l.cell_w, p.at.1 + l.cell_h)
                })
                .collect();
            for (i, a) in boxes.iter().enumerate() {
                assert!(a.2 <= pw && a.3 <= ph, "{a:?}");
                for b in &boxes[i + 1..] {
                    let apart = a.2 <= b.0 || b.2 <= a.0 || a.3 <= b.1 || b.3 <= a.1;
                    assert!(apart, "{a:?} {b:?}");
                }
            }
        }
        // The first person's three 3×4 side by side, their 4×6 beside the
        // second person's, below both their rows.
        let first = &sheets[0];
        let y = |print: usize| first.iter().find(|p| p.print == print).unwrap().at.1;
        assert_eq!((y(0), y(1)), (y(0), y(2)));
        assert!(y(4) > y(0));
        assert_eq!(y(3), y(7));
        assert!(y(3) > y(4));
    }

    #[test]
    fn rows_say_when_a_size_does_not_fit() {
        assert!(rows(Paper::P10x15, 10, &[PhotoKind::Id3x4]).is_some());
        assert_eq!(rows(Paper::P10x15, 10, &[]), Some(Vec::new()));
    }
}
