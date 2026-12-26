//! A customer's number on an ID photo print (21/12/2026): the shop gives a
//! walk-in customer a number, `yymmdd-nnn` (the day, then the customer of
//! the day), prints it small in a corner of ONE of their prints, and keeps
//! the photo under it, so the customer who comes back for more is found by
//! the number on the print they kept. The prints the customer hands in stay
//! clean: only one carries it.
//!
//! The digits are drawn from a 5×7 pixel font of their own, so the number
//! needs no font on the machine and reads the same on every one.

/// What a print's layer name carries after its own name when the number is
/// printed on it ("Ảnh 6 · mã 261221-007"): how the app finds, once the sheet
/// has gone to the printer, whose photo to keep.
pub const LAYER_MARK: &str = " · mã ";

/// `yymmdd-nnn`: six digits of the day, a dash, three of the customer.
pub fn is_code(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[6] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 6 || c.is_ascii_digit())
}

/// The number a print's layer name carries, if any.
pub fn code_in_layer_name(name: &str) -> Option<&str> {
    let (_, code) = name.rsplit_once(LAYER_MARK)?;
    is_code(code).then_some(code)
}

/// A print's layer name with the number on it.
pub fn layer_name(name: &str, code: &str) -> String {
    format!("{name}{LAYER_MARK}{code}")
}

/// Rows of each glyph, top first, the five low bits a pixel each (bit 4 the
/// left one).
fn glyph(c: char) -> Option<[u8; 7]> {
    Some(match c {
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        _ => return None,
    })
}

/// How tall the digits are, in millimetres, and how far from the photo's
/// right and bottom edges.
const HEIGHT_MM: f32 = 1.3;
const INSET_MM: f32 = 0.8;

/// Draw `code` into the bottom-right corner of the `w`×`h` RGBA photo at
/// `dpi`: dark grey over a light corner, light grey over a dark one.
/// Nothing is drawn when the photo is too small to hold it.
pub fn draw(rgba: &mut [u8], w: u32, h: u32, dpi: f32, code: &str) {
    let px = |mm: f32| mm / 25.4 * dpi;
    let scale = (px(HEIGHT_MM) / 7.0).round().max(1.0) as u32;
    let inset = px(INSET_MM).round() as u32;
    let glyphs: Vec<[u8; 7]> = code.chars().filter_map(glyph).collect();
    if glyphs.is_empty() || rgba.len() < (w as usize) * (h as usize) * 4 {
        return;
    }
    let text_w = (glyphs.len() as u32 * 6 - 1) * scale;
    let text_h = 7 * scale;
    if text_w + 2 * inset > w || text_h + 2 * inset > h {
        return;
    }
    let (x0, y0) = (w - inset - text_w, h - inset - text_h);
    let at = |x: u32, y: u32| ((y * w + x) * 4) as usize;
    // How light the corner is under the text.
    let mut sum = 0u64;
    for y in y0..y0 + text_h {
        for x in x0..x0 + text_w {
            let i = at(x, y);
            sum += (u64::from(rgba[i]) * 299
                + u64::from(rgba[i + 1]) * 587
                + u64::from(rgba[i + 2]) * 114)
                / 1000;
        }
    }
    let mean = sum / u64::from(text_w * text_h);
    let ink: u8 = if mean > 128 { 70 } else { 225 };
    for (k, rows) in glyphs.iter().enumerate() {
        let gx = x0 + k as u32 * 6 * scale;
        for (row, bits) in rows.iter().enumerate() {
            for col in 0..5u32 {
                if bits & (0x10 >> col) == 0 {
                    continue;
                }
                for dy in 0..scale {
                    for dx in 0..scale {
                        let i = at(gx + col * scale + dx, y0 + row as u32 * scale + dy);
                        rgba[i] = ink;
                        rgba[i + 1] = ink;
                        rgba[i + 2] = ink;
                        rgba[i + 3] = 255;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_six_digits_a_dash_and_three() {
        assert!(is_code("261221-007"));
        assert!(!is_code("261221007"));
        assert!(!is_code("26122-0071"));
        assert!(!is_code("2612a1-007"));
        assert!(!is_code("261221-07"));
    }

    #[test]
    fn the_layer_name_carries_the_code_and_gives_it_back() {
        let name = layer_name("Ảnh 6", "261221-007");
        assert_eq!(name, "Ảnh 6 · mã 261221-007");
        assert_eq!(code_in_layer_name(&name), Some("261221-007"));
        assert_eq!(code_in_layer_name("Ảnh 6"), None);
        assert_eq!(code_in_layer_name("Ảnh 6 · mã nope"), None);
    }

    #[test]
    fn the_code_goes_in_the_bottom_right_corner_in_a_colour_that_shows() {
        // A 3×4 cell at 600 dpi, white: dark digits, right and low.
        let (w, h) = (661u32, 898u32);
        let mut white = vec![255u8; (w * h * 4) as usize];
        draw(&mut white, w, h, 600.0, "261221-007");
        let inked: Vec<(u32, u32)> = (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .filter(|&(x, y)| white[((y * w + x) * 4) as usize] == 70)
            .collect();
        assert!(!inked.is_empty());
        assert!(
            inked.iter().all(|&(x, y)| x > w / 2 && y > h - 60),
            "{:?}",
            inked.first()
        );
        // About 1.3 mm tall: 7 rows of 4 px at 600 dpi.
        let top = inked.iter().map(|p| p.1).min().unwrap_or(0);
        let bottom = inked.iter().map(|p| p.1).max().unwrap_or(0);
        assert_eq!(bottom - top + 1, 28);
        // On blue, light digits.
        let mut blue: Vec<u8> = (0..w * h).flat_map(|_| [40u8, 90, 200, 255]).collect();
        draw(&mut blue, w, h, 600.0, "261221-007");
        assert!(blue.chunks_exact(4).any(|p| p[0] == 225));
        assert!(!blue.chunks_exact(4).any(|p| p[0] == 70));
    }

    #[test]
    fn a_photo_too_small_for_the_code_is_left_as_it_is() {
        let mut tiny = vec![255u8; 40 * 40 * 4];
        draw(&mut tiny, 40, 40, 600.0, "261221-007");
        assert!(tiny.iter().all(|&v| v == 255));
    }
}
