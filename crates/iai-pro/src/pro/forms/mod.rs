//! Filling the paper forms a shop already has as Word files (CV, job
//! application, room rental contract, residence form CT01) from what is
//! known of a customer: plan B3 and B4 of 30/10/2026.
//!
//! A template is learnt (`learn`): its blanks found (`blanks`), each given
//! the field and the role its label and the headings above it name
//! (`fields`), the guesses kept as a map the person may put right (`map`),
//! its spelling slips told (`slips`). It is then filled (`fill`) into a new
//! `.docx` beside it, the template itself never written. The `.docx` is
//! read and written by `docx`, without Word.

pub mod blanks;
pub mod docx;
pub mod fields;
pub mod fill;
pub mod map;
pub mod slips;
pub mod text;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use blanks::Slot;
use docx::{Body, Package};
use map::{Correction, FormMap};

/// What a person is known by: field key (`fields::FIELDS`) → value. Also
/// `loai_the` («2021», «2024»): the card's kind, which says who issued it.
pub type Person = BTreeMap<String, String>;

/// Why a form could not be learnt or filled, in English and in Vietnamese.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormError {
    pub en: String,
    pub vi: String,
}

impl FormError {
    pub fn new(en: impl Into<String>, vi: impl Into<String>) -> FormError {
        FormError {
            en: en.into(),
            vi: vi.into(),
        }
    }

    pub fn internal(en: impl Into<String>) -> FormError {
        FormError::new(en, "Lỗi khi điền mẫu")
    }
}

impl std::fmt::Display for FormError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.en)
    }
}

/// `bytes`' SHA-256, in hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hmac_sha256::Hash::hash(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A template read and its blanks found.
pub struct Template {
    pub path: PathBuf,
    pub sha256: String,
    pub package: Package,
    pub body: Body,
    pub slots: Vec<Slot>,
    pub title: String,
}

impl Template {
    pub fn open(path: &Path) -> Result<Template, FormError> {
        let bytes = std::fs::read(path).map_err(|e| {
            FormError::new(
                format!("{}: {e}", path.display()),
                format!("Không mở được file mẫu {}", path.display()),
            )
        })?;
        Template::from_bytes(path, bytes)
    }

    pub fn from_bytes(path: &Path, bytes: Vec<u8>) -> Result<Template, FormError> {
        let sha256 = sha256_hex(&bytes);
        let package = Package::read(bytes)?;
        let body = docx::scan(&package.document)?;
        let slots = blanks::find(&body);
        let title = title(&body);
        Ok(Template {
            path: path.to_path_buf(),
            sha256,
            package,
            body,
            slots,
            title,
        })
    }

    pub fn file_name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

/// The form's title: its first line in capitals that is not the national
/// motto.
fn title(body: &Body) -> String {
    for p in body
        .paras
        .iter()
        .filter(|p| p.text_box.is_none() && !p.fallback)
    {
        let t = p.text(body);
        let t = t.trim();
        let letters: Vec<char> = t.chars().filter(|c| c.is_alphabetic()).collect();
        let f = text::fold(t);
        if letters.len() >= 6
            && letters.iter().all(|c| c.is_uppercase())
            && !f.starts_with("cong hoa")
            && !f.starts_with("doc lap")
            && !t.chars().any(text::is_dot)
        {
            return t.split_whitespace().collect::<Vec<_>>().join(" ");
        }
    }
    String::new()
}

/// How a template was met.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Learnt for the first time.
    New,
    /// The same file as a map already saved.
    Known,
    /// Another version of a template learnt before: learnt again, the old
    /// answers kept where the labels are the same.
    Changed,
}

/// A template learnt.
pub struct Learnt {
    pub map: FormMap,
    pub status: Status,
    /// Blanks whose answer came from the earlier version.
    pub kept: usize,
    /// Blanks the earlier version did not have.
    pub new_labels: Vec<usize>,
    pub slips: Vec<slips::Slip>,
    pub map_path: PathBuf,
}

/// `template` learnt: its map loaded, or guessed (keeping the answers of an
/// earlier version of it), `corrections` made, and saved in `dir`.
pub fn learn(
    template: &Template,
    dir: &Path,
    corrections: &[Correction],
) -> Result<Learnt, FormError> {
    let guessed = FormMap::guessed(
        &template.slots,
        &template.sha256,
        &template.file_name(),
        &template.title,
    );
    let mut renumbered = false;
    let (mut map, status, kept, new_labels) = match map::load(dir, &template.sha256) {
        Some(saved) if same_blanks(&saved, &guessed) => (saved, Status::Known, 0, Vec::new()),
        // The same file, its blanks found otherwise since (the app learnt
        // more): the answers kept by label, as for a changed template.
        Some(saved) => {
            let mut map = guessed;
            let (kept, new) = map.keep_from(&saved);
            renumbered = true;
            (map, Status::Known, kept, new)
        }
        None => match map::earlier(
            dir,
            &template.sha256,
            &template.file_name(),
            &template.title,
        ) {
            Some(old) => {
                let mut map = guessed;
                let (kept, new) = map.keep_from(&old);
                (map, Status::Changed, kept, new)
            }
            None => (guessed, Status::New, 0, Vec::new()),
        },
    };
    map.correct(corrections)?;
    let slips = slips::find(&blanks::flow_texts(&template.body));
    let changed = status != Status::Known || renumbered || !corrections.is_empty();
    let map_path = if changed {
        map::save(dir, &map)?
    } else {
        map::path(dir, &template.sha256)
    };
    Ok(Learnt {
        map,
        status,
        kept,
        new_labels,
        slips,
        map_path,
    })
}

/// Whether a saved map still numbers the blanks as they are found (the
/// finding may have learnt more since it was saved).
fn same_blanks(saved: &FormMap, guessed: &FormMap) -> bool {
    saved.blanks.len() == guessed.blanks.len()
        && saved
            .blanks
            .iter()
            .zip(&guessed.blanks)
            .all(|(a, b)| a.key == b.key && a.kind == b.kind)
}

/// Where a filled-in copy of `template` goes: `out` (a `.docx` file or a
/// folder), by default a folder «Đã điền» beside the template; named after
/// the form and the person, never over the template, never over another
/// file.
pub fn out_path(template: &Template, out: Option<&Path>, name: &str) -> Result<PathBuf, FormError> {
    let beside = template
        .path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let (dir, file) = match out {
        Some(p)
            if p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("docx")) =>
        {
            (
                p.parent().map(Path::to_path_buf).unwrap_or_default(),
                p.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| name.to_string()),
            )
        }
        Some(p) => (p.to_path_buf(), name.to_string()),
        None => (beside.join("Đã điền"), name.to_string()),
    };
    let stem = file.trim_end_matches(".docx").to_string();
    let mut candidate = dir.join(format!("{stem}.docx"));
    let mut k = 2;
    let same = |a: &Path, b: &Path| match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    };
    while candidate.exists() || same(&candidate, &template.path) {
        candidate = dir.join(format!("{stem} ({k}).docx"));
        k += 1;
        if k > 999 {
            return Err(FormError::new(
                "too many files of that name",
                "Thư mục đã có quá nhiều file cùng tên",
            ));
        }
    }
    Ok(candidate)
}

/// A file name: the form's short name, the room when there is one, the
/// person's name («HĐ thuê trọ - P3 - NGUYỄN VĂN MẪU.docx»).
pub fn file_name(template: &Template, input: &fill::Input, map: &FormMap) -> String {
    let t = text::fold(&template.title);
    let form = if t.contains("hop dong thue") {
        "HĐ thuê trọ".to_string()
    } else if t.contains("so yeu ly lich") {
        "Sơ yếu lý lịch".to_string()
    } else if t.contains("don xin viec") {
        "Đơn xin việc".to_string()
    } else if t.contains("thay doi thong tin cu tru") {
        "CT01".to_string()
    } else {
        template
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Giấy tờ".into())
    };
    let mut parts = vec![form];
    let has_room = map.blanks.iter().any(|b| b.field == "so_phong");
    if let Some(room) = input
        .values
        .get("so_phong")
        .filter(|r| has_room && !r.trim().is_empty())
    {
        parts.push(format!("P{}", room.trim()));
    }
    // The person the paper is about: the tenant of a contract, else the
    // declarant, else whoever is named first.
    let roles: Vec<&str> = map.blanks.iter().map(|b| b.role.as_str()).collect();
    let main = ["ben_b", fields::MAIN]
        .into_iter()
        .filter(|r| roles.contains(r))
        .chain(input.people.keys().map(String::as_str))
        .find_map(|r| {
            input
                .people
                .get(r)?
                .get("ho_ten")
                .filter(|n| !n.trim().is_empty())
        });
    if let Some(name) = main {
        parts.push(name.trim().to_string());
    }
    parts
        .join(" - ")
        .chars()
        .map(|c| if "\\/:*?\"<>|".contains(c) { '-' } else { c })
        .collect()
}

/// A template filled into a new file: where it went, and what was filled.
pub fn fill_to(
    template: &Template,
    map: &FormMap,
    input: &fill::Input,
    out: Option<&Path>,
) -> Result<(PathBuf, fill::Filled), FormError> {
    let filled = fill::fill(template, map, input)?;
    let path = out_path(template, out, &file_name(template, input, map))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| {
            FormError::new(
                format!("{}: {e}", dir.display()),
                format!("Không tạo được thư mục {}", dir.display()),
            )
        })?;
    }
    std::fs::write(&path, &filled.bytes).map_err(|e| {
        FormError::new(
            format!("{}: {e}", path.display()),
            format!("Không ghi được file {}", path.display()),
        )
    })?;
    Ok((path, filled))
}

/// The sample person «NGUYỄN VĂN MẪU» and the others a form may name, to
/// see where the words fall before a real customer's are put in.
pub fn sample() -> fill::Input {
    let person = |pairs: &[(&str, &str)]| -> Person {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    };
    let address = "Số 1 đường Mẫu, phường Bến Thành, TP. Hồ Chí Minh";
    let main = person(&[
        ("ho_ten", "NGUYỄN VĂN MẪU"),
        ("ngay_sinh", "01/02/1990"),
        ("gioi_tinh", "Nam"),
        ("so_dinh_danh", "079090001234"),
        ("ngay_cap", "15/08/2024"),
        ("noi_sinh", "TP. Hồ Chí Minh"),
        ("dan_toc", "Kinh"),
        ("ton_giao", "Không"),
        ("quoc_tich", "Việt Nam"),
        ("thuong_tru", address),
        ("cho_o", address),
        ("tam_tru", address),
        ("dien_thoai", "0900 000 001"),
        ("email", "mau@example.com"),
        ("trinh_do", "12/12"),
        ("ngoai_ngu", "Tiếng Anh"),
        ("nghe_nghiep", "Công nhân"),
        ("suc_khoe", "Tốt"),
        ("quan_he", "Chủ hộ"),
    ]);
    let other = |name: &str, sex: &str, born: &str, card: &str, issued: &str, relation: &str| {
        person(&[
            ("ho_ten", name),
            ("gioi_tinh", sex),
            ("ngay_sinh", born),
            ("so_dinh_danh", card),
            ("ngay_cap", issued),
            (
                "thuong_tru",
                "Số 2 đường Mẫu, phường Tân Định, TP. Hồ Chí Minh",
            ),
            ("cho_o", "Số 2 đường Mẫu, phường Tân Định, TP. Hồ Chí Minh"),
            ("nghe_nghiep", "Buôn bán"),
            ("dien_thoai", "0900 000 002"),
            ("quan_he", relation),
        ])
    };
    let mut people = BTreeMap::new();
    people.insert(fields::MAIN.to_string(), main.clone());
    people.insert("ben_b".to_string(), main);
    people.insert(
        "ben_a".to_string(),
        other(
            "TRẦN THỊ CHỦ NHÀ",
            "Nữ",
            "05/06/1970",
            "079170005678",
            "10/05/2021",
            "",
        ),
    );
    people.insert(
        "cha".to_string(),
        other(
            "NGUYỄN VĂN CHA",
            "Nam",
            "01/01/1960",
            "079060000001",
            "01/03/2022",
            "Cha",
        ),
    );
    people.insert(
        "me".to_string(),
        other(
            "LÊ THỊ MẸ",
            "Nữ",
            "01/01/1962",
            "079162000002",
            "01/03/2022",
            "Mẹ",
        ),
    );
    people.insert(
        "chu_ho".to_string(),
        other(
            "NGUYỄN VĂN CHỦ HỘ",
            "Nam",
            "01/01/1965",
            "079065000003",
            "02/02/2023",
            "",
        ),
    );
    let relatives = vec![
        other(
            "NGUYỄN THỊ VỢ",
            "Nữ",
            "03/03/1992",
            "079192000004",
            "01/09/2024",
            "Vợ",
        ),
        other(
            "NGUYỄN VĂN CON",
            "Nam",
            "04/04/2015",
            "079215000005",
            "01/09/2024",
            "Con",
        ),
    ];
    let mut lists = BTreeMap::new();
    lists.insert("nguoi_than".to_string(), relatives.clone());
    lists.insert("thanh_vien".to_string(), relatives);
    let values: BTreeMap<String, String> = [
        ("kinh_gui", "Công an phường Bến Thành"),
        ("cong_ty", "TNHH MẪU"),
        ("noi_ky", "TP. Hồ Chí Minh"),
        ("nha_tro", "Nhà trọ Mẫu"),
        (
            "dia_chi",
            "Số 3 đường Mẫu, phường Bến Thành, TP. Hồ Chí Minh",
        ),
        ("so_phong", "3"),
        ("gia_thue", "2.500.000"),
        ("thanh_toan", "Tiền mặt, đầu mỗi tháng"),
        ("tien_coc", "2.500.000 đồng"),
        ("tu_ngay", "01/12/2026"),
        ("den_ngay", "30/11/2027"),
        (
            "noi_dung",
            "Đăng ký tạm trú tại Số 3 đường Mẫu, phường Bến Thành, TP. Hồ Chí Minh",
        ),
        ("thoa_thuan", "Điện, nước tính theo đồng hồ riêng."),
        (
            "qua_trinh",
            "2005 - 2008: học THPT tại TP. Hồ Chí Minh.\n2008 - nay: công nhân.",
        ),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    fill::Input {
        people,
        lists,
        values,
        keep_dots: true,
        photo: None,
        today: None,
    }
}
