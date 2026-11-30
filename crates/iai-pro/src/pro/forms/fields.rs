//! What a blank asks for and whose it is: the fields a form names, by the
//! words Vietnamese forms use for them, and the roles (Bên A, cha, chủ hộ…)
//! a heading or a label gives the person they belong to.

use super::text::fold;

/// Whom a field is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A fact of a person, read off their card or typed for them.
    Person,
    /// A fact of the paper itself (the rent, the room, the company…).
    Job,
    /// A paragraph the person types (the story of one's life, other terms).
    Free,
    /// Left blank on purpose: an office's stamp, a signature.
    Skip,
}

/// A field a form asks for.
pub struct Field {
    /// Stable key, kept in saved maps.
    pub key: &'static str,
    /// What the person sees.
    pub vi: &'static str,
    pub kind: Kind,
    /// The words forms label it with, folded (see `text::fold`).
    pub words: &'static [&'static str],
}

/// The fields, those with the more particular words first where two share
/// some.
pub const FIELDS: &[Field] = &[
    Field {
        key: "ho_ten",
        vi: "Họ và tên",
        kind: Kind::Person,
        words: &[
            "ho va ten",
            "ho ten",
            "ho, chu dem va ten khai sinh",
            "ho, chu dem va ten",
            "ho chu dem va ten",
            "toi ten",
            "toi la",
            "ong/ba",
            "ong / ba",
            "ong (ba)",
            "ten",
            "ghi ro ho ten",
            "ghi ro ho va ten",
            "ghi ro ho, chu dem va ten",
        ],
    },
    Field {
        key: "ngay_sinh",
        vi: "Ngày sinh",
        kind: Kind::Person,
        words: &[
            "ngay, thang, nam sinh",
            "ngay thang nam sinh",
            "ngay sinh",
            "sinh ngay",
        ],
    },
    Field {
        key: "nam_sinh",
        vi: "Năm sinh",
        kind: Kind::Person,
        words: &["sinh nam", "nam sinh"],
    },
    Field {
        key: "noi_sinh",
        vi: "Nơi sinh",
        kind: Kind::Person,
        words: &["noi sinh", "que quan", "nguyen quan"],
    },
    Field {
        key: "gioi_tinh",
        vi: "Giới tính",
        kind: Kind::Person,
        words: &["gioi tinh", "nam/nu", "nam, nu"],
    },
    Field {
        key: "so_dinh_danh",
        vi: "Số căn cước",
        kind: Kind::Person,
        words: &[
            "so dinh danh ca nhan",
            "so dinh danh",
            "giay cccd so",
            "cccd so",
            "so cccd",
            "can cuoc cong dan so",
            "can cuoc so",
            "so can cuoc",
            "cmnd so",
            "so cmnd",
            "cmnd/cccd so",
            "cccd/cmnd so",
            "cccd",
        ],
    },
    Field {
        key: "ngay_cap",
        vi: "Ngày cấp",
        kind: Kind::Person,
        words: &["cap ngay", "ngay cap"],
    },
    Field {
        key: "noi_cap",
        vi: "Nơi cấp",
        kind: Kind::Person,
        words: &["noi cap", "co quan cap", "do"],
    },
    Field {
        key: "dan_toc",
        vi: "Dân tộc",
        kind: Kind::Person,
        words: &["dan toc"],
    },
    Field {
        key: "ton_giao",
        vi: "Tôn giáo",
        kind: Kind::Person,
        words: &["ton giao"],
    },
    Field {
        key: "quoc_tich",
        vi: "Quốc tịch",
        kind: Kind::Person,
        words: &["quoc tich"],
    },
    Field {
        key: "thuong_tru",
        vi: "Nơi thường trú",
        kind: Kind::Person,
        words: &[
            "ho khau thuong tru",
            "noi dang ky thuong tru",
            "noi dang ki thuong tru",
            "noi thuong tru",
            "dia chi thuong tru",
            "thuong tru",
            "hktt",
        ],
    },
    Field {
        key: "tam_tru",
        vi: "Nơi tạm trú",
        kind: Kind::Person,
        words: &["noi tam tru", "dia chi tam tru", "tam tru"],
    },
    Field {
        key: "cho_o",
        vi: "Chỗ ở hiện nay",
        kind: Kind::Person,
        words: &[
            "cho o hien nay",
            "cho o hien tai",
            "noi o hien nay",
            "noi o hien tai",
            "dia chi hien nay",
            "dia chi hien tai",
            "noi o",
            "cho o",
        ],
    },
    Field {
        key: "dien_thoai",
        vi: "Điện thoại",
        kind: Kind::Person,
        words: &[
            "so dien thoai lien he",
            "dien thoai lien he",
            "so dien thoai",
            "dien thoai",
            "sdt",
            "dt",
        ],
    },
    Field {
        key: "email",
        vi: "Email",
        kind: Kind::Person,
        words: &["email", "e-mail", "thu dien tu"],
    },
    Field {
        key: "trinh_do",
        vi: "Trình độ văn hóa",
        kind: Kind::Person,
        words: &[
            "trinh do van hoa",
            "trinh do hoc van",
            "trinh do chuyen mon",
            "trinh do",
        ],
    },
    Field {
        key: "ngoai_ngu",
        vi: "Ngoại ngữ",
        kind: Kind::Person,
        words: &["ngoai ngu", "trinh do ngoai ngu"],
    },
    Field {
        key: "nghe_nghiep",
        vi: "Nghề nghiệp",
        kind: Kind::Person,
        words: &[
            "nghe nghiep chuyen mon",
            "nghe nghiep",
            "nghe",
            "cong viec hien nay",
        ],
    },
    Field {
        key: "suc_khoe",
        vi: "Sức khỏe",
        kind: Kind::Person,
        words: &["suc khoe", "tinh trang suc khoe"],
    },
    Field {
        key: "quan_he",
        vi: "Quan hệ",
        kind: Kind::Person,
        words: &[
            "moi quan he voi chu ho",
            "quan he voi chu ho",
            "moi quan he",
            "quan he",
        ],
    },
    Field {
        key: "ngay_vao_doan",
        vi: "Ngày vào Đoàn",
        kind: Kind::Person,
        words: &["ngay vao doan", "ngay ket nap doan"],
    },
    Field {
        key: "noi_vao_doan",
        vi: "Nơi vào Đoàn",
        kind: Kind::Person,
        words: &[],
    },
    Field {
        key: "ngay_vao_dang",
        vi: "Ngày vào Đảng",
        kind: Kind::Person,
        words: &["ngay vao dang", "ngay ket nap dang"],
    },
    Field {
        key: "stt",
        vi: "Số thứ tự",
        kind: Kind::Job,
        words: &["stt", "tt", "so tt", "so thu tu"],
    },
    Field {
        key: "kinh_gui",
        vi: "Kính gửi",
        kind: Kind::Job,
        words: &["kinh gui"],
    },
    Field {
        key: "cong_ty",
        vi: "Công ty",
        kind: Kind::Job,
        words: &["cong ty", "co quan", "don vi"],
    },
    Field {
        key: "vi_tri",
        vi: "Vị trí xin việc",
        kind: Kind::Job,
        words: &["vi tri ung tuyen", "vi tri", "chuc vu"],
    },
    Field {
        key: "noi_ky",
        vi: "Nơi làm giấy",
        kind: Kind::Job,
        words: &[],
    },
    Field {
        key: "ngay_ky",
        vi: "Ngày làm giấy",
        kind: Kind::Job,
        words: &["hom nay"],
    },
    Field {
        key: "nha_tro",
        vi: "Nhà trọ",
        kind: Kind::Job,
        words: &["tai nha tro", "nha tro"],
    },
    Field {
        key: "dia_chi",
        vi: "Địa chỉ",
        kind: Kind::Job,
        words: &["dia chi"],
    },
    Field {
        key: "so_phong",
        vi: "Số phòng",
        kind: Kind::Job,
        words: &["phong so", "so phong"],
    },
    Field {
        key: "gia_thue",
        vi: "Giá thuê",
        kind: Kind::Job,
        words: &["gia thue", "gia phong", "tien thue"],
    },
    Field {
        key: "thanh_toan",
        vi: "Hình thức thanh toán",
        kind: Kind::Job,
        words: &["hinh thuc thanh toan", "phuong thuc thanh toan"],
    },
    Field {
        key: "tien_coc",
        vi: "Tiền đặt cọc",
        kind: Kind::Job,
        words: &["tien dat coc", "dat coc", "tien coc"],
    },
    Field {
        key: "tu_ngay",
        vi: "Từ ngày",
        kind: Kind::Job,
        words: &["ke tu ngay", "tu ngay"],
    },
    Field {
        key: "den_ngay",
        vi: "Đến ngày",
        kind: Kind::Job,
        words: &["den ngay"],
    },
    Field {
        key: "noi_dung",
        vi: "Nội dung đề nghị",
        kind: Kind::Free,
        words: &["noi dung de nghi", "noi dung"],
    },
    Field {
        key: "thoa_thuan",
        vi: "Thỏa thuận khác",
        kind: Kind::Free,
        words: &["thoa thuan khac"],
    },
    Field {
        key: "qua_trinh",
        vi: "Quá trình bản thân",
        kind: Kind::Free,
        words: &[
            "qua trinh ban than",
            "qua trinh cong tac",
            "qua trinh hoc tap",
        ],
    },
    Field {
        key: "cac_con",
        vi: "Các con",
        kind: Kind::Free,
        words: &["ho ten cac con", "cac con"],
    },
    Field {
        key: "anh_chi_em",
        vi: "Anh, chị, em ruột",
        kind: Kind::Free,
        words: &[
            "ho ten anh, chi, em ruot",
            "anh, chi, em ruot",
            "anh chi em ruot",
        ],
    },
    Field {
        key: "bo_trong",
        vi: "Để trống (chỗ ký, chỗ cơ quan ghi)",
        kind: Kind::Skip,
        words: &["xac nhan cua", "y kien cua", "ky ten"],
    },
];

/// The field `key` names.
pub fn field(key: &str) -> Option<&'static Field> {
    FIELDS.iter().find(|f| f.key == key)
}

/// A role a form gives a person.
pub struct Role {
    pub key: &'static str,
    pub vi: &'static str,
    /// The words that give it, folded, the more particular first.
    pub words: &'static [&'static str],
}

/// The person a form is about when nothing says another.
pub const MAIN: &str = "chinh";

/// The roles, in the order they are looked for (the first found in a
/// heading wins: «cha hoặc mẹ hoặc người giám hộ» is the guardian).
pub const ROLES: &[Role] = &[
    Role {
        key: MAIN,
        vi: "Người khai / người làm đơn",
        words: &["nguoi ke khai", "nguoi lam don", "nguoi khai", "kinh don"],
    },
    Role {
        key: "ben_a",
        vi: "Bên A",
        words: &["ben a", "ben cho thue", "ben ban", "ben giao"],
    },
    Role {
        key: "ben_b",
        vi: "Bên B",
        words: &["ben b", "ben thue", "ben mua", "ben nhan"],
    },
    Role {
        key: "chu_so_huu",
        vi: "Chủ sở hữu chỗ ở",
        words: &["chu so huu"],
    },
    Role {
        key: "giam_ho",
        vi: "Cha, mẹ hoặc người giám hộ",
        words: &["nguoi giam ho", "giam ho"],
    },
    Role {
        key: "chu_ho",
        vi: "Chủ hộ",
        words: &["chu ho"],
    },
    Role {
        key: "vo_chong",
        vi: "Vợ / chồng",
        words: &[
            "vo (hoac chong)",
            "vo hoac chong",
            "vo/chong",
            "vo",
            "chong",
        ],
    },
    Role {
        key: "cha",
        vi: "Cha",
        words: &["cha"],
    },
    Role {
        key: "me",
        vi: "Mẹ",
        words: &["me"],
    },
    Role {
        key: "nguoi_than",
        vi: "Người thân kèm theo",
        words: &["nguoi than"],
    },
    Role {
        key: "thanh_vien",
        vi: "Thành viên hộ gia đình",
        words: &["thanh vien"],
    },
    Role {
        key: "co_quan",
        vi: "Cơ quan xác nhận",
        words: &["xac nhan cua", "ubnd"],
    },
];

/// The role `key` names.
pub fn role(key: &str) -> Option<&'static Role> {
    ROLES.iter().find(|r| r.key == key)
}

/// Whether `folded` has `word` at `at`, whole: not inside a longer word.
fn whole_at(folded: &str, word: &str, at: usize) -> bool {
    let before = folded[..at].chars().next_back();
    let after = folded[at + word.len()..].chars().next();
    let joins = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    !joins(before) && !joins(after)
}

/// Every place `word` is whole in `folded`, as byte offsets.
fn find_whole(folded: &str, word: &str) -> Vec<usize> {
    if word.is_empty() {
        return Vec::new();
    }
    folded
        .match_indices(word)
        .map(|(at, _)| at)
        .filter(|&at| whole_at(folded, word, at))
        .collect()
}

/// The first role, in `ROLES` order, whose words `text` has.
pub fn role_in(text: &str) -> Option<&'static str> {
    let folded = fold(text);
    ROLES
        .iter()
        .find(|r| r.words.iter().any(|w| !find_whole(&folded, w).is_empty()))
        .map(|r| r.key)
}

/// What a label says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Guess {
    /// The field's key, or empty when no word of the label is known.
    pub field: &'static str,
    /// A role the label names itself («Họ tên cha»).
    pub role: Option<&'static str>,
    /// The label starts with an item's number («8. Mối quan hệ…»).
    pub numbered: bool,
}

/// `label` without the notes forms add: «(1)», «(*)», a leading «3.» or
/// «II.» and the trailing colon.
pub fn clean(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut chars = label.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '(' {
            // A note mark: a number or a star in brackets.
            let rest: String = chars.clone().take(5).collect();
            if let Some(close) = rest.find(')') {
                let inner = &rest[..close];
                if !inner.is_empty() && inner.chars().all(|c| c.is_ascii_digit() || c == '*') {
                    for _ in 0..=inner.chars().count() {
                        chars.next();
                    }
                    continue;
                }
            }
        }
        out.push(c);
    }
    let trimmed = out.trim_matches(|c: char| {
        c.is_whitespace() || matches!(c, ':' | '-' | '–' | '*' | ',' | ';')
    });
    item_number(trimmed)
        .map_or(trimmed, |(_, rest)| rest)
        .to_string()
}

/// An item's number at the start of `text`: «3.», «II.», «a)».
pub fn item_number(text: &str) -> Option<(&str, &str)> {
    let end = text
        .char_indices()
        .find(|&(_, c)| !(c.is_ascii_digit() || matches!(c, 'I' | 'V' | 'X')))
        .map_or(text.len(), |(i, _)| i);
    if end == 0 || end > 5 {
        return None;
    }
    let rest = &text[end..];
    let rest = rest.strip_prefix('.').or_else(|| rest.strip_prefix(')'))?;
    Some((&text[..end], rest.trim_start()))
}

/// The field and role `label` (the words printed before a blank) names.
pub fn guess(label: &str) -> Guess {
    let numbered = item_number(label.trim()).is_some();
    let folded = fold(&clean(label));
    // The known word that ends last, the longest of those: «Kính gửi: Ban
    // giám đốc công ty» asks for the company, «Họ tên cha» for a name.
    let mut best: Option<(usize, usize, &'static Field)> = None;
    for f in FIELDS {
        for w in f.words {
            for at in find_whole(&folded, w) {
                let end = at + w.len();
                let better = match best {
                    None => true,
                    Some((e, len, _)) => end > e || (end == e && w.len() > len),
                };
                if better {
                    best = Some((end, w.len(), f));
                }
            }
        }
    }
    let Some((end, _, f)) = best else {
        return Guess {
            field: "",
            role: None,
            numbered,
        };
    };
    // «Do» alone names who issued a card; inside a longer label it is a
    // word like any other.
    if f.key == "noi_cap" && folded != "do" && !folded.ends_with("noi cap") {
        let rest = guess_without(&folded, "do");
        return Guess { numbered, ..rest };
    }
    // A role named after the field's words: «Họ tên cha», «Số định danh
    // cá nhân của chủ hộ».
    let role = role_in(&folded[end..]);
    Guess {
        field: f.key,
        role,
        numbered,
    }
}

/// `guess` of `folded` with `word` taken as unknown.
fn guess_without(folded: &str, word: &str) -> Guess {
    let mut best: Option<(usize, usize, &'static Field)> = None;
    for f in FIELDS {
        for w in f.words.iter().filter(|w| **w != word) {
            for at in find_whole(folded, w) {
                let end = at + w.len();
                if best.is_none_or(|(e, len, _)| end > e || (end == e && w.len() > len)) {
                    best = Some((end, w.len(), f));
                }
            }
        }
    }
    match best {
        Some((end, _, f)) => Guess {
            field: f.key,
            role: role_in(&folded[end..]),
            numbered: false,
        },
        None => Guess {
            field: "",
            role: None,
            numbered: false,
        },
    }
}

/// Whether the label is the salutation «Ông/bà», chosen by sex.
pub fn salutation(label: &str) -> bool {
    let f = fold(label);
    ["ong/ba", "ong / ba", "ong (ba)", "ong/ ba", "ong /ba"]
        .iter()
        .any(|w| f.contains(w))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field_of(label: &str) -> &'static str {
        guess(label).field
    }

    #[test]
    fn labels_name_their_fields_by_the_words_forms_use() {
        assert_eq!(field_of("Họ và tên:"), "ho_ten");
        assert_eq!(field_of("1. Họ, chữ đệm và tên khai sinh:"), "ho_ten");
        assert_eq!(field_of("Tôi tên:"), "ho_ten");
        assert_eq!(field_of("Ông/bà:"), "ho_ten");
        assert_eq!(field_of("Ngày, tháng, năm sinh:"), "ngay_sinh");
        assert_eq!(field_of("Hộ khẩu thường trú:"), "thuong_tru");
        assert_eq!(field_of("Nơi đăng ký thường trú:"), "thuong_tru");
        assert_eq!(field_of("Chổ ở hiện nay:"), "cho_o");
        assert_eq!(field_of("Giấy CCCD số:"), "so_dinh_danh");
        assert_eq!(field_of("4. Số định danh cá nhân:"), "so_dinh_danh");
        assert_eq!(field_of("Do"), "noi_cap");
        assert_eq!(field_of("KÍNH GỬI: BAN GIÁM ĐỐC CÔNG TY"), "cong_ty");
        assert_eq!(field_of("Kính gửi (1):"), "kinh_gui");
        assert_eq!(field_of("8. Mối quan hệ với chủ hộ:"), "quan_he");
        assert_eq!(field_of("Sinh năm:"), "nam_sinh");
        assert_eq!(field_of("Điện thoại"), "dien_thoai");
        assert_eq!(field_of("(ký tên và ghi rõ họ tên)"), "ho_ten");
        assert_eq!(field_of("Hằng số vũ trụ"), "");
    }

    #[test]
    fn a_label_may_name_whose_field_it_is() {
        assert_eq!(guess("Họ tên cha:").role, Some("cha"));
        assert_eq!(guess("Họ tên mẹ:").role, Some("me"));
        assert_eq!(guess("Họ và tên vợ (hoặc chồng):").role, Some("vo_chong"));
        let head = guess("7. Họ, chữ đệm và tên chủ hộ (2):");
        assert_eq!((head.field, head.role), ("ho_ten", Some("chu_ho")));
        assert!(head.numbered);
        let number = guess("9. Số định danh cá nhân của chủ hộ:");
        assert_eq!(
            (number.field, number.role),
            ("so_dinh_danh", Some("chu_ho"))
        );
        // The relation to the head of the household is the declarant's own.
        assert_eq!(guess("8. Mối quan hệ với chủ hộ:").role, None);
    }

    #[test]
    fn headings_give_roles() {
        assert_eq!(
            role_in("1. Đại diện bên cho thuê phòng trọ (Bên A):"),
            Some("ben_a")
        );
        assert_eq!(role_in("2. Bên thuê phòng trọ (Bên B):"), Some("ben_b"));
        assert_eq!(
            role_in("Ý KIẾN CỦA CHA HOẶC MẸ HOẶC NGƯỜI GIÁM HỘ"),
            Some("giam_ho")
        );
        assert_eq!(
            role_in("Ý KIẾN CỦA CHỦ SỞ HỮU CHỖ Ở HỢP PHÁP"),
            Some("chu_so_huu")
        );
        assert_eq!(role_in("III. TRÁCH NHIỆM CỦA CÁC BÊN"), None);
        assert_eq!(role_in("Bộ Công an"), None);
    }

    #[test]
    fn notes_and_numbers_are_taken_off_a_label() {
        assert_eq!(clean("10. Nội dung đề nghị (3):"), "Nội dung đề nghị");
        assert_eq!(clean("(8) Họ và tên:"), "Họ và tên");
        assert_eq!(clean("II. NGƯỜI THÂN KÈM THEO:"), "NGƯỜI THÂN KÈM THEO");
        assert_eq!(clean("Giá thuê:"), "Giá thuê");
    }
}
