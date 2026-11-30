//! The lines of letters on a picture cut into objects: letter-sized pieces
//! of one colour that sit side by side on a shared band. `vector.text_lines`
//! reports them for text.add, and a redraw sheet keeps them from being
//! traced or drawn as shapes (plan 08/11, gates G2 / G3): a letter is set
//! as real text, never followed pixel by pixel.

use super::objects::{Object, Objects};

/// One line of letters.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// Its letters' objects, left to right.
    pub ids: Vec<u32>,
    /// `(x0, y0, x1, y1)`, pixels, end exclusive.
    pub bounds: (u32, u32, u32, u32),
    pub rgb: [u8; 3],
    /// The tall letters' height (the upper quarter of the heights).
    pub tall: f32,
}

/// Whether an object has a letter's size: not tiny, not a large part of the
/// page, not a long thin rule, not a solid block. A row of coloured cells
/// (a periodic table, 09/11) has a line's height and spacing, but a cell
/// fills its box (even with its words cut out of it), and no letter as
/// wide as half its height does.
fn letter_like(o: &Object, page_h: f32) -> bool {
    let (w, h) = (
        (o.bounds.2 - o.bounds.0) as f32,
        (o.bounds.3 - o.bounds.1) as f32,
    );
    let fill = o.area as f32 / (w * h).max(1.0);
    let block = h >= 10.0 && w >= h * 0.5 && fill >= 0.75;
    // A letter is drawn with a pen: its strokes are thin beside its height
    // (a heavy face's about a fifth of it). A leaf, an eye, a sleeve of a
    // drawing is a blob (the second try, 09/11: eight parts of a worksheet's
    // pictures were taken for letters as tall as 191 px).
    let blob = h >= 14.0 && o.width > h * 0.28;
    h >= 5.0 && h <= page_h * 0.25 && w <= h * 3.0 && w >= 1.0 && !block && !blob
}

fn near(a: [u8; 3], b: [u8; 3]) -> bool {
    (0..3)
        .map(|k| (i32::from(a[k]) - i32::from(b[k])).pow(2))
        .sum::<i32>()
        < 45 * 45
}

/// The lines of two letters or more, top to bottom, left to right.
pub fn lines(objs: &Objects) -> Vec<Line> {
    let page_h = objs.h as f32;
    let mut order: Vec<&Object> = objs
        .objects
        .iter()
        .filter(|o| letter_like(o, page_h))
        .collect();
    // Lines grow from the letters left to right.
    order.sort_by_key(|o| (o.bounds.0, o.bounds.1));
    let mut grown: Vec<Vec<&Object>> = Vec::new();
    for o in order {
        let (oy0, oy1) = (o.bounds.1 as f32, o.bounds.3 as f32);
        let oh = oy1 - oy0;
        let home = grown.iter_mut().find(|line| {
            let Some(last) = line.last() else {
                return false;
            };
            let (ly0, ly1) = (last.bounds.1 as f32, last.bounds.3 as f32);
            let lh = ly1 - ly0;
            let shared = oy1.min(ly1) - oy0.max(ly0);
            let gap = o.bounds.0 as f32 - last.bounds.2 as f32;
            near(o.rgb, last.rgb)
                && shared >= 0.45 * oh.min(lh)
                && gap <= 1.6 * oh.max(lh)
                && oh.max(lh) <= 2.6 * oh.min(lh)
        });
        match home {
            Some(line) => line.push(o),
            None => grown.push(vec![o]),
        }
    }
    // The page's print size: the tall letters of its lines of three or
    // more. Two "letters" far taller than that are two parts of a drawing
    // side by side (a sprout's leaves, a cat's ears), not a word.
    let mut talls: Vec<f32> = grown
        .iter()
        .filter(|l| l.len() >= 3)
        .flat_map(|l| l.iter().map(|o| (o.bounds.3 - o.bounds.1) as f32))
        .collect();
    talls.sort_by(f32::total_cmp);
    let print = talls.get(talls.len() / 2).copied();
    let short_but_huge = |l: &Vec<&Object>| {
        let tall = l
            .iter()
            .map(|o| (o.bounds.3 - o.bounds.1) as f32)
            .fold(0.0f32, f32::max);
        l.len() <= 2 && print.is_some_and(|p| tall > 2.5 * p)
    };
    // A lone figure as tall as the page's print (a table's «STT» column:
    // 1, 2, 9; 10/11 they came out as shapes): upright, a line of its own.
    // It stands apart: no letter-like piece beside it on its row (a piece
    // of a word a poor JPEG broke is not one).
    let all_letters: Vec<&Object> = objs
        .objects
        .iter()
        .filter(|o| letter_like(o, page_h))
        .collect();
    let lone_figure = |l: &Vec<&Object>| {
        let [o] = l.as_slice() else {
            return false;
        };
        let (w, h) = (
            (o.bounds.2 - o.bounds.0) as f32,
            (o.bounds.3 - o.bounds.1) as f32,
        );
        let apart = all_letters.iter().all(|q| {
            if q.id == o.id {
                return true;
            }
            let shared = o.bounds.3.min(q.bounds.3) as f32 - o.bounds.1.max(q.bounds.1) as f32;
            let gap =
                (q.bounds.0 as f32 - o.bounds.2 as f32).max(o.bounds.0 as f32 - q.bounds.2 as f32);
            shared < 0.3 * h || gap > 1.2 * h
        });
        h >= 8.0
            && apart
            && print.is_some_and(|p| (0.75 * p..=1.3 * p).contains(&h))
            && (1.1..=4.5).contains(&(h / w.max(1.0)))
    };
    // Shorter than 6 px: no one reads that (a dotted line's dots, a poor
    // copy's crumbs).
    let readable =
        |l: &Vec<&Object>| l.iter().map(|o| o.bounds.3 - o.bounds.1).max().unwrap_or(0) >= 6;
    let mut out: Vec<Line> = grown
        .into_iter()
        .filter(|l| readable(l) && ((l.len() >= 2 && !short_but_huge(l)) || lone_figure(l)))
        .map(|l| {
            let ids: Vec<u32> = l.iter().map(|o| o.id).collect();
            let bounds = objs.bounds(&ids).unwrap_or((0, 0, 1, 1));
            let mut hs: Vec<f32> = l.iter().map(|o| (o.bounds.3 - o.bounds.1) as f32).collect();
            hs.sort_by(f32::total_cmp);
            let tall = hs[(hs.len() * 3 / 4).min(hs.len() - 1)];
            Line {
                ids,
                bounds,
                rgb: l[0].rgb,
                tall,
            }
        })
        .collect();
    out.sort_by_key(|l| (l.bounds.1, l.bounds.0));
    out
}

/// A line's letters, and the marks over and under them, black on white with
/// a margin: what the OCR model is given to say whether the line reads as
/// words (a row of stars or the folds of a drawn dress read as nothing).
/// RGB, 3 bytes a pixel.
pub fn strip(objs: &Objects, line: &Line) -> (Vec<u8>, usize, usize) {
    let (x0, y0, x1, y1) = line.bounds;
    let pad = (line.tall * 0.25).ceil() as u32 + 2;
    let (bx0, by0) = (x0.saturating_sub(pad), y0.saturating_sub(pad));
    let (bx1, by1) = ((x1 + pad).min(objs.w), (y1 + pad).min(objs.h));
    let (w, h) = ((bx1 - bx0) as usize, (by1 - by0) as usize);
    // The marks of the line: its own letters and small pieces of its
    // colour around them (the accents of Vietnamese).
    let mut ids = line.ids.clone();
    ids.extend(
        objs.objects
            .iter()
            .filter(|o| {
                near(o.rgb, line.rgb)
                    && ((o.bounds.3 - o.bounds.1) as f32) < line.tall * 0.6
                    && o.bounds.0 >= bx0
                    && o.bounds.2 <= bx1
                    && o.bounds.1 >= by0
                    && o.bounds.3 <= by1
            })
            .map(|o| o.id),
    );
    ids.sort_unstable();
    let mut rgb = vec![255u8; w * h * 3];
    for y in 0..h {
        for x in 0..w {
            let at = (by0 as usize + y) * objs.w as usize + bx0 as usize + x;
            if objs
                .of
                .get(at)
                .is_some_and(|o| *o != 0 && ids.binary_search(o).is_ok())
            {
                rgb[(y * w + x) * 3..(y * w + x) * 3 + 3].fill(0);
            }
        }
    }
    (rgb, w, h)
}

/// Whether what the OCR model read off a line's [`strip`] is words: Latin
/// letters or figures, about one for each of its letters (the model also
/// knows Chinese, which a drawing's shapes are often read as), read with
/// some sureness `sure` (its least sure character's). On the worksheet of
/// 09/11 the words read 0.42 to 1, a row of stars, a dress, a flower 0.05
/// to 0.3.
pub fn reads_as_words(objs: &Objects, line: &Line, read: &str, sure: f32) -> bool {
    if sure < 0.35 {
        return false;
    }
    let said = read
        .chars()
        .filter(|c| c.is_alphanumeric() && (*c as u32) < 0x2E80)
        .count();
    let letters = line
        .ids
        .iter()
        .filter_map(|i| objs.get(*i))
        .filter(|o| (o.bounds.3 - o.bounds.1) as f32 >= line.tall * 0.5)
        .count();
    // One letter read surely is one (a «5» in two pieces, an «H» with a
    // mark beside it).
    (said >= 1 && sure >= 0.7) || (said >= 2 && said * 2 >= letters)
}

/// Every object that is a letter of a line.
pub fn letter_ids(lines: &[Line]) -> Vec<u32> {
    let mut ids: Vec<u32> = lines.iter().flat_map(|l| l.ids.iter().copied()).collect();
    ids.sort_unstable();
    ids
}

/// The share of the ink of `ids` (by area) that is letters.
pub fn letter_share(objs: &Objects, ids: &[u32], letters: &[u32]) -> f32 {
    let (mut all, mut text) = (0u64, 0u64);
    for o in ids.iter().filter_map(|i| objs.get(*i)) {
        all += u64::from(o.area);
        if letters.binary_search(&o.id).is_ok() {
            text += u64::from(o.area);
        }
    }
    if all == 0 {
        0.0
    } else {
        text as f32 / all as f32
    }
}

/// The objects whose middle lies in `(x0, y0, x1, y1)`.
pub fn objects_in(objs: &Objects, r: (u32, u32, u32, u32)) -> Vec<u32> {
    objs.objects
        .iter()
        .filter(|o| {
            let cx = (o.bounds.0 + o.bounds.2) / 2;
            let cy = (o.bounds.1 + o.bounds.3) / 2;
            cx >= r.0 && cx < r.2 && cy >= r.1 && cy < r.3
        })
        .map(|o| o.id)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::trace::color::{Palette, Swatch};

    fn object(id: u32, bounds: (u32, u32, u32, u32), area: u32) -> Object {
        Object {
            id,
            rgb: [230, 120, 160],
            area,
            bounds,
            width: 3.0,
            touches: Vec::new(),
        }
    }

    fn page(objects: Vec<Object>) -> Objects {
        Objects {
            w: 1600,
            h: 1200,
            of: vec![0; 1600 * 1200],
            objects,
            palette: Palette {
                background: Swatch {
                    rgb: [255, 255, 255],
                    share: 0.8,
                },
                colours: Vec::new(),
            },
        }
    }

    #[test]
    fn a_row_of_coloured_cells_is_no_line_of_letters() {
        // 108 px cells 4 px apart, their words cut out (fill 0.88): the
        // periodic table's pink row, taken for letters sizePx 150 (09/11).
        let cells: Vec<Object> = (0..6)
            .map(|i| {
                let x = 100 + i * 112;
                object(i + 1, (x, 300, x + 108, 408), 108 * 108 * 88 / 100)
            })
            .collect();
        assert!(lines(&page(cells)).is_empty());
    }

    #[test]
    fn parts_of_a_drawing_are_no_letters() {
        // Two thick leaves side by side, 58 px tall (a sprout, 09/11).
        let mut leaves = vec![
            object(1, (100, 100, 140, 158), 40 * 58 * 6 / 10),
            object(2, (146, 100, 186, 158), 40 * 58 * 6 / 10),
        ];
        for l in &mut leaves {
            l.width = 22.0;
        }
        assert!(lines(&page(leaves)).is_empty());
        // Two thin-stroked pieces far taller than the print beside them.
        let mut page_objects: Vec<Object> = (0..5)
            .map(|i| object(10 + i, (300 + i * 14, 500, 312 + i * 14, 520), 12 * 20 / 3))
            .collect();
        page_objects.push(object(20, (100, 100, 130, 200), 30 * 100 / 4));
        page_objects.push(object(21, (135, 100, 165, 200), 30 * 100 / 4));
        let found = lines(&page(page_objects));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].ids, vec![10, 11, 12, 13, 14]);
    }

    #[test]
    fn letters_and_narrow_strokes_are_still_letters() {
        // «Hill»: a wide letter, then narrow solid strokes.
        let word = vec![
            object(1, (100, 100, 118, 124), 18 * 24 * 45 / 100),
            object(2, (121, 100, 125, 124), 4 * 24),
            object(3, (128, 100, 132, 124), 4 * 24),
            object(4, (135, 100, 139, 124), 4 * 24),
        ];
        let found = lines(&page(word));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].ids, vec![1, 2, 3, 4]);
    }
}
