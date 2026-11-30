//! Spelling slips of a template, told to the person when it is learnt and
//! never put right in the file: the template is theirs.

use schemars::JsonSchema;
use serde::Serialize;

/// Slips seen in the forms shops pass around, as typed and as meant. The
/// longer first: «chổ ở» is told once, not again as «chổ».
const SLIPS: &[(&str, &str)] = &[
    ("chổ ở", "chỗ ở"),
    ("gấy mất", "gây mất"),
    ("chấp ma túy", "chất ma túy"),
    ("chấp ma tuý", "chất ma tuý"),
    ("sữa chữa", "sửa chữa"),
    ("giử gìn", "giữ gìn"),
    ("củng như", "cũng như"),
    ("xử dụng", "sử dụng"),
    ("bổ xung", "bổ sung"),
    ("sát nhập", "sáp nhập"),
    ("chuẩn đoán", "chẩn đoán"),
    ("nghành", "ngành"),
    ("chổ", "chỗ"),
    ("giấy pháp", "giấy phép"),
    ("trách nghiệm", "trách nhiệm"),
    ("thẩm quyển", "thẩm quyền"),
    ("đăng kí thường chú", "đăng ký thường trú"),
    ("tạm chú", "tạm trú"),
];

/// One slip found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Slip {
    /// As printed in the template (its own case).
    pub found: String,
    /// As it is spelt.
    pub right: String,
    pub count: usize,
    /// The line of the first.
    pub context: String,
}

/// Whether `chars[at..at + len]` is not inside a longer word.
fn whole(chars: &[char], at: usize, len: usize) -> bool {
    let joins = |c: Option<&char>| c.is_some_and(|c| c.is_alphanumeric());
    !joins(at.checked_sub(1).and_then(|i| chars.get(i))) && !joins(chars.get(at + len))
}

/// The slips of `lines` (a template's paragraphs).
pub fn find(lines: &[String]) -> Vec<Slip> {
    let mut out: Vec<Slip> = Vec::new();
    for line in lines {
        let chars: Vec<char> = line.chars().collect();
        let lower: Vec<char> = line
            .chars()
            .map(|c| c.to_lowercase().next().unwrap_or(c))
            .collect();
        let mut taken = vec![false; chars.len()];
        for &(wrong, right) in SLIPS {
            let w: Vec<char> = wrong.chars().collect();
            if w.len() > lower.len() {
                continue;
            }
            for at in 0..=lower.len() - w.len() {
                if lower[at..at + w.len()] != w[..]
                    || taken[at..at + w.len()].iter().any(|&t| t)
                    || !whole(&lower, at, w.len())
                {
                    continue;
                }
                taken[at..at + w.len()].iter_mut().for_each(|t| *t = true);
                let found: String = chars[at..at + w.len()].iter().collect();
                // The suggestion in the case it was printed in.
                let right = if found.chars().next().is_some_and(char::is_uppercase) {
                    let mut r = right.chars();
                    r.next()
                        .map(|c| c.to_uppercase().chain(r).collect())
                        .unwrap_or_default()
                } else {
                    right.to_string()
                };
                match out.iter_mut().find(|s| s.found == found) {
                    Some(s) => s.count += 1,
                    None => {
                        let from = at.saturating_sub(30);
                        let to = (at + w.len() + 30).min(chars.len());
                        out.push(Slip {
                            found,
                            right,
                            count: 1,
                            context: chars[from..to]
                                .iter()
                                .collect::<String>()
                                .trim()
                                .to_string(),
                        });
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slips_are_told_with_how_often_and_where() {
        let lines = vec![
            "Chổ ở hiện nay: ……".to_string(),
            "Chổ ở hiện nay: ……".to_string(),
            "Không sử dụng loa kẹo kéo hát karaoke gấy mất ANTT".to_string(),
            "Chỗ ở đúng chính tả".to_string(),
        ];
        let slips = find(&lines);
        assert_eq!(slips.len(), 2);
        assert_eq!(slips[0].found, "Chổ ở");
        assert_eq!(slips[0].right, "Chỗ ở");
        assert_eq!(slips[0].count, 2);
        assert_eq!(slips[1].right, "gây mất");
    }
}
