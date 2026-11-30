//! Small helpers on Vietnamese text: folding away the marks to match a
//! label however it was typed, guessing how wide a line of print is, XML
//! escaping, and the dates a form asks for.

/// `text` in lower case without its marks («Chổ ở» and «chỗ ở» both give
/// «cho o»), every run of white space one space, trimmed. Marks typed as
/// separate combining characters are dropped too.
pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        if ('\u{300}'..='\u{36f}').contains(&c) {
            continue;
        }
        if c.is_whitespace() || c == '\u{a0}' {
            space = !out.is_empty();
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        for lower in c.to_lowercase() {
            out.push(base(lower));
        }
    }
    out
}

/// One character as `fold` gives it, white space kept as it is: a
/// paragraph folded this way has its characters where the paragraph has.
pub fn fold_char(c: char) -> char {
    if ('\u{300}'..='\u{36f}').contains(&c) {
        return '\u{300}';
    }
    base(c.to_lowercase().next().unwrap_or(c))
}

/// The letter under the marks of a lower-case Vietnamese letter.
fn base(c: char) -> char {
    const GROUPS: [(&str, char); 7] = [
        ("àáảãạăằắẳẵặâầấẩẫậ", 'a'),
        ("èéẻẽẹêềếểễệ", 'e'),
        ("ìíỉĩị", 'i'),
        ("òóỏõọôồốổỗộơờớởỡợ", 'o'),
        ("ùúủũụưừứửữự", 'u'),
        ("ỳýỷỹỵ", 'y'),
        ("đ", 'd'),
    ];
    if c.is_ascii() {
        return c;
    }
    GROUPS
        .iter()
        .find(|(marked, _)| marked.contains(c))
        .map_or(c, |&(_, plain)| plain)
}

/// Whether `c` is part of a run of dots a blank is drawn with.
pub fn is_dot(c: char) -> bool {
    matches!(c, '.' | '…' | '·')
}

/// Whether `c` is part of a line a blank is drawn with.
pub fn is_line(c: char) -> bool {
    matches!(c, '_')
}

/// How wide `c` prints, in ems of Times New Roman, the face of nearly every
/// Vietnamese form (the widths of the standard Times-Roman metrics; a
/// letter with marks is as wide as the letter under them): to know how
/// many of a line's dots a value leaves room for.
pub fn em(c: char) -> f32 {
    const UPPER: [u16; 26] = [
        722, 667, 667, 722, 611, 556, 722, 722, 333, 389, 722, 611, 889, 722, 722, 556, 722, 667,
        556, 611, 722, 722, 944, 722, 722, 611,
    ];
    const LOWER: [u16; 26] = [
        444, 500, 444, 500, 444, 333, 500, 500, 278, 278, 500, 278, 778, 500, 500, 500, 500, 333,
        389, 278, 500, 500, 722, 500, 500, 444,
    ];
    let thousandths = match c {
        ' ' | '\u{a0}' | '.' | ',' | '·' => 250,
        ':' | ';' | '/' => 278,
        '…' => 1000,
        '_' | '\t' | '0'..='9' => 500,
        '-' | '(' | ')' => 333,
        '\'' => 180,
        '"' => 408,
        '@' => 921,
        '&' => 778,
        '%' => 833,
        _ => {
            let b = fold_char(c);
            if b.is_ascii_lowercase() {
                let i = (b as u8 - b'a') as usize;
                if c.is_uppercase() { UPPER[i] } else { LOWER[i] }
            } else if c.is_uppercase() {
                722
            } else {
                500
            }
        }
    };
    f32::from(thousandths) / 1000.0
}

/// How wide `text` prints, in ems (see `em`).
pub fn width(text: &str) -> f32 {
    text.chars().map(em).sum()
}

/// `text` as the content of an XML element.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// A date as a form asks for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

impl Date {
    /// `dd/mm/yyyy`.
    pub fn text(&self) -> String {
        format!("{:02}/{:02}/{:04}", self.day, self.month, self.year)
    }
}

/// A date as a person types it or a card prints it: `dd/mm/yyyy` (or with
/// `-` or `.`, day and month of one digit allowed), `yyyy-mm-dd`, or the
/// eight digits `ddmmyyyy` of a card's chip.
pub fn parse_date(text: &str) -> Option<Date> {
    let text = text.trim();
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    let parts: Vec<&str> = text
        .split(|c: char| !c.is_ascii_digit())
        .filter(|p| !p.is_empty())
        .collect();
    let (day, month, year) = match parts.as_slice() {
        [y, m, d] if y.len() == 4 => (d.parse().ok()?, m.parse().ok()?, y.parse().ok()?),
        [d, m, y] if y.len() == 4 => (d.parse().ok()?, m.parse().ok()?, y.parse().ok()?),
        [_] if digits.len() == 8 => (
            digits[0..2].parse().ok()?,
            digits[2..4].parse().ok()?,
            digits[4..8].parse().ok()?,
        ),
        _ => return None,
    };
    let valid = (1..=12).contains(&month)
        && (1..=days_in(year, month)).contains(&day)
        && (1800..=2200).contains(&year);
    valid.then_some(Date { year, month, day })
}

fn days_in(year: i32, month: u32) -> u32 {
    match month {
        4 | 6 | 9 | 11 => 30,
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        _ => 31,
    }
}

/// The date `days` days after 1 January 1970.
pub fn from_days(days: i64) -> Date {
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = (yoe + era * 400 + i64::from(month <= 2)) as i32;
    Date { year, month, day }
}

/// Today in Vietnam (UTC+7), where the shop is.
pub fn today() -> Date {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    from_days((secs + 7 * 3600).div_euclid(86_400))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folding_matches_a_label_however_its_marks_were_typed() {
        assert_eq!(fold("  Chổ ở   hiện nay: "), "cho o hien nay:");
        assert_eq!(fold("Chỗ ở hiện nay"), "cho o hien nay");
        assert_eq!(fold("HỌ VÀ TÊN"), "ho va ten");
        assert_eq!(fold("Đại diện"), "dai dien");
        // «ộ» typed as o + circumflex + dot below.
        assert_eq!(fold("ho\u{302}\u{323}"), "ho");
    }

    #[test]
    fn dates_are_read_as_people_and_cards_write_them() {
        let d = Date {
            year: 1990,
            month: 3,
            day: 7,
        };
        assert_eq!(parse_date("07/03/1990"), Some(d));
        assert_eq!(parse_date("7-3-1990"), Some(d));
        assert_eq!(parse_date("1990-03-07"), Some(d));
        assert_eq!(parse_date("07031990"), Some(d));
        assert_eq!(parse_date("31/02/1990"), None);
        assert_eq!(parse_date("hôm qua"), None);
        assert_eq!(d.text(), "07/03/1990");
    }

    #[test]
    fn days_since_1970_give_the_calendar_date() {
        assert_eq!(from_days(0).text(), "01/01/1970");
        assert_eq!(from_days(20_759).text(), "02/11/2026");
        assert_eq!(from_days(11_016).text(), "29/02/2000");
    }
}
