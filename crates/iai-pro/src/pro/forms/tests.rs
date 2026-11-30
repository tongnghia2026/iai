//! The forms on the four blank templates of the owner
//! (`crates/iai-pro/testdata/mau/`: no customer's data in them).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use super::blanks::SlotKind;
use super::map::Correction;
use super::*;

fn template_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("testdata")
        .join("mau")
        .join(name)
}

fn template(name: &str) -> Template {
    Template::open(&template_path(name)).unwrap()
}

/// A folder of its own under the system's temporary one.
fn temp_dir(name: &str) -> PathBuf {
    // A number of its own per call: tests that fill the same template run
    // side by side and must not clear each other's folder.
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("iai-forms-{name}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const SO_YEU: &str = "so_yeu_ly_lich.docx";
const DON: &str = "don_xin_viec.docx";
const HOP_DONG: &str = "hop_dong_thue_tro_2026.docx";
const CT01: &str = "mau_ct01_2026.docx";
const TEMPLATES: [&str; 4] = [SO_YEU, DON, HOP_DONG, CT01];

fn dump(t: &Template) -> String {
    let mut out = format!("== {} «{}»\n", t.file_name(), t.title);
    for (i, s) in t.slots.iter().enumerate() {
        out.push_str(&format!(
            "{:>3} {:?} field={} role={} label=«{}» ctx=«{}»\n",
            i + 1,
            s.kind,
            s.field,
            s.role,
            s.label,
            s.context
        ));
    }
    out
}

/// How many blanks of `t` ask for `field` of `role`.
fn count(t: &Template, field: &str, role: &str) -> usize {
    t.slots
        .iter()
        .filter(|s| s.field == field && s.role == role)
        .count()
}

fn kinds(t: &Template, kind: SlotKind) -> usize {
    t.slots.iter().filter(|s| s.kind == kind).count()
}

fn sample_on(day: &str) -> fill::Input {
    let mut input = sample();
    input.today = text::parse_date(day);
    input
}

/// The text of every paragraph of a `.docx`, text boxes and their copies
/// for old readers left out, and each table row's cells.
struct Read_ {
    lines: Vec<String>,
    rows: Vec<Vec<String>>,
    document: String,
    bytes: Vec<u8>,
}

fn read_back(bytes: &[u8]) -> Read_ {
    let t = Template::from_bytes(Path::new("ra.docx"), bytes.to_vec()).unwrap();
    let lines = t
        .body
        .paras
        .iter()
        .filter(|p| p.text_box.is_none() && !p.fallback)
        .map(|p| p.text(&t.body))
        .collect();
    let mut rows = Vec::new();
    for table in &t.body.tables {
        for row in &table.rows {
            rows.push(
                row.cells
                    .iter()
                    .map(|c| {
                        c.paras
                            .iter()
                            .map(|&p| t.body.paras[p].text(&t.body))
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .collect(),
            );
        }
    }
    Read_ {
        lines,
        rows,
        document: t.package.document.clone(),
        bytes: bytes.to_vec(),
    }
}

impl Read_ {
    /// The line that starts with `start` (the `nth`, from 0).
    fn line(&self, start: &str, nth: usize) -> &str {
        self.lines
            .iter()
            .filter(|l| l.trim_start().starts_with(start))
            .nth(nth)
            .map(String::as_str)
            .unwrap_or_else(|| panic!("no line «{start}» #{nth}:\n{}", self.lines.join("\n")))
    }

    fn has(&self, text: &str) -> bool {
        self.lines.iter().any(|l| l.contains(text))
    }

    fn part(&self, name: &str) -> Option<Vec<u8>> {
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&self.bytes[..])).ok()?;
        let mut f = zip.by_name(name).ok()?;
        let mut out = Vec::new();
        f.read_to_end(&mut out).ok()?;
        Some(out)
    }
}

#[test]
fn print_what_is_found() {
    for name in TEMPLATES {
        eprintln!("{}", dump(&template(name)));
    }
}

#[test]
fn the_cv_is_learnt() {
    let t = template(SO_YEU);
    let d = dump(&t);
    assert_eq!(t.title, "SƠ YẾU LÝ LỊCH");
    assert_eq!(t.slots.len(), 35, "{d}");
    assert!(t.slots.iter().all(|s| !s.field.is_empty()), "{d}");
    assert_eq!(kinds(&t, SlotKind::Photo), 1, "{d}");
    for field in [
        "gioi_tinh",
        "ngay_sinh",
        "dien_thoai",
        "thuong_tru",
        "tam_tru",
        "so_dinh_danh",
        "noi_cap",
        "ngay_cap",
        "dan_toc",
        "ton_giao",
        "trinh_do",
        "ngoai_ngu",
    ] {
        assert_eq!(count(&t, field, "chinh"), 1, "{field}\n{d}");
    }
    // The applicant's name, and again under the signature.
    assert_eq!(count(&t, "ho_ten", "chinh"), 2, "{d}");
    for role in ["cha", "me", "vo_chong"] {
        for field in ["ho_ten", "nam_sinh", "nghe_nghiep", "cho_o"] {
            assert_eq!(count(&t, field, role), 1, "{field} {role}\n{d}");
        }
    }
    for field in [
        "qua_trinh",
        "cac_con",
        "anh_chi_em",
        "noi_ky",
        "ngay_ky",
        "bo_trong",
    ] {
        assert_eq!(count(&t, field, ""), 1, "{field}\n{d}");
    }
    // The story of one's life: its line and the five under it.
    let story = t.slots.iter().find(|s| s.field == "qua_trinh").unwrap();
    assert_eq!(story.spans.len(), 6);
}

#[test]
fn the_job_application_is_learnt() {
    let t = template(DON);
    let d = dump(&t);
    assert_eq!(t.title, "ĐƠN XIN VIỆC");
    assert_eq!(t.slots.len(), 19, "{d}");
    assert!(t.slots.iter().all(|s| !s.field.is_empty()), "{d}");
    assert_eq!(count(&t, "cong_ty", ""), 1, "{d}");
    for field in [
        "ngay_sinh",
        "noi_sinh",
        "dan_toc",
        "ton_giao",
        "so_dinh_danh",
        "noi_cap",
        "ngay_cap",
        "thuong_tru",
        "tam_tru",
        "dien_thoai",
        "trinh_do",
        "nghe_nghiep",
        "suc_khoe",
    ] {
        assert_eq!(count(&t, field, "chinh"), 1, "{field}\n{d}");
    }
    assert_eq!(count(&t, "ho_ten", "chinh"), 2, "{d}");
    // The address lines go on on the line under them.
    let home = t.slots.iter().find(|s| s.field == "thuong_tru").unwrap();
    assert_eq!(home.spans.len(), 2);
}

#[test]
fn the_rental_contract_is_learnt_its_two_sides_apart() {
    let t = template(HOP_DONG);
    let d = dump(&t);
    assert_eq!(t.title, "HỢP ĐỒNG THUÊ PHÒNG TRỌ");
    assert_eq!(t.slots.len(), 27, "{d}");
    assert!(t.slots.iter().all(|s| !s.field.is_empty()), "{d}");
    for role in ["ben_a", "ben_b"] {
        for field in [
            "ho_ten",
            "ngay_sinh",
            "thuong_tru",
            "cho_o",
            "so_dinh_danh",
            "ngay_cap",
        ] {
            assert_eq!(count(&t, field, role), 1, "{field} {role}\n{d}");
        }
        let of_role = |kind| {
            t.slots
                .iter()
                .filter(|s| s.kind == kind && s.role == role)
                .count()
        };
        assert_eq!(of_role(SlotKind::Salutation), 1, "{role}\n{d}");
        assert_eq!(of_role(SlotKind::Issuer), 1, "{role}\n{d}");
    }
    for field in [
        "ngay_ky",
        "nha_tro",
        "dia_chi",
        "so_phong",
        "gia_thue",
        "thanh_toan",
        "tien_coc",
        "tu_ngay",
        "den_ngay",
        "thoa_thuan",
    ] {
        assert_eq!(count(&t, field, ""), 1, "{field}\n{d}");
    }
    let table = t.slots.iter().find(|s| s.kind == SlotKind::Table).unwrap();
    assert_eq!(table.role, "nguoi_than");
    let table = table.table.as_ref().unwrap();
    assert_eq!(table.rows.len(), 6);
    assert_eq!(
        table.columns,
        vec!["stt", "ho_ten", "ngay_sinh", "so_dinh_danh", "quan_he"]
    );
    // «Hôm nay, ngày tháng năm»: no dots, the date still found.
    let today = t.slots.iter().find(|s| s.field == "ngay_ky").unwrap();
    assert_eq!(today.kind, SlotKind::Date);
    assert!(today.spans.iter().all(|s| s.start == s.end));
}

#[test]
fn the_residence_form_is_learnt() {
    let t = template(CT01);
    let d = dump(&t);
    assert_eq!(t.title, "TỜ KHAI THAY ĐỔI THÔNG TIN CƯ TRÚ");
    assert_eq!(t.slots.len(), 24, "{d}");
    assert!(t.slots.iter().all(|s| !s.field.is_empty()), "{d}");
    for field in [
        "ho_ten",
        "ngay_sinh",
        "gioi_tinh",
        "dien_thoai",
        "email",
        "quan_he",
    ] {
        assert_eq!(count(&t, field, "chinh"), 1, "{field}\n{d}");
    }
    let digits: Vec<_> = t
        .slots
        .iter()
        .filter(|s| s.kind == SlotKind::Digits)
        .collect();
    assert_eq!(digits.len(), 2, "{d}");
    assert!(digits.iter().all(|s| s.cells.len() == 12));
    assert_eq!((digits[0].role, digits[1].role), ("chinh", "chu_ho"));
    assert_eq!(count(&t, "ho_ten", "chu_ho"), 1, "{d}");
    assert_eq!(count(&t, "kinh_gui", ""), 1, "{d}");
    assert_eq!(count(&t, "noi_dung", ""), 1, "{d}");
    assert_eq!(count(&t, "ngay_ky", ""), 4, "{d}");
    assert_eq!(count(&t, "noi_ky", ""), 4, "{d}");
    for role in ["chu_so_huu", "giam_ho"] {
        assert_eq!(count(&t, "ho_ten", role), 1, "{role}\n{d}");
        assert_eq!(count(&t, "so_dinh_danh", role), 1, "{role}\n{d}");
    }
    let table = t.slots.iter().find(|s| s.kind == SlotKind::Table).unwrap();
    assert_eq!(table.role, "thanh_vien");
    let table = table.table.as_ref().unwrap();
    assert_eq!(table.rows.len(), 8);
    assert_eq!(
        table.columns,
        vec![
            "stt",
            "ho_ten",
            "ngay_sinh",
            "gioi_tinh",
            "so_dinh_danh",
            "quan_he"
        ]
    );
}

#[test]
fn the_slips_of_the_contract_are_told() {
    let dir = temp_dir("slips");
    let t = template(HOP_DONG);
    let learnt = learn(&t, &dir, &[]).unwrap();
    let find = |s: &str| learnt.slips.iter().find(|x| x.found == s);
    assert_eq!(
        find("Chổ ở").map(|s| (s.count, s.right.as_str())),
        Some((2, "Chỗ ở"))
    );
    assert_eq!(find("gấy mất").map(|s| s.right.as_str()), Some("gây mất"));
    assert_eq!(
        find("chấp ma túy").map(|s| s.right.as_str()),
        Some("chất ma túy")
    );
    // Told, not put right: the template keeps its words.
    assert!(t.package.document.contains("gấy mất"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// `name` learnt and filled with `input`; the template's bytes before and
/// after.
fn fill_one(name: &str, input: &fill::Input) -> (Read_, fill::Filled) {
    let path = template_path(name);
    let before = std::fs::read(&path).unwrap();
    let dir = temp_dir(&format!("fill-{}", name.trim_end_matches(".docx")));
    let t = Template::open(&path).unwrap();
    let learnt = learn(&t, &dir.join("maps"), &[]).unwrap();
    let (out, filled) = fill_to(&t, &learnt.map, input, Some(&dir)).unwrap();
    let bytes = std::fs::read(&out).unwrap();
    // The template is never written.
    assert_eq!(std::fs::read(&path).unwrap(), before, "{name} changed");
    assert_ne!(out, path);
    let _ = std::fs::remove_dir_all(&dir);
    (read_back(&bytes), filled)
}

#[test]
fn the_cv_is_filled_with_the_sample_person() {
    let (r, filled) = fill_one(SO_YEU, &sample_on("02/11/2026"));
    let name = r.line("Họ và tên:", 0);
    assert!(name.starts_with("Họ và tên: NGUYỄN VĂN MẪU ...."), "{name}");
    assert!(name.contains("Giới tính: Nam"), "{name}");
    assert!(r.line("Ngày, tháng, năm sinh:", 0).contains("01/02/1990"));
    assert!(r.line("Ngày, tháng, năm sinh:", 0).contains("0900 000 001"));
    assert!(r.line("Giấy CCCD số:", 0).contains("079090001234"));
    assert!(r.line("Giấy CCCD số:", 0).contains("Do Bộ Công an"));
    assert!(r.has("Cấp ngày: 15/08/2024"), "{:?}", r.lines);
    assert!(r.line("Họ tên cha:", 0).contains("NGUYỄN VĂN CHA"));
    assert!(r.line("Họ tên cha:", 0).contains("Sinh năm: 1960"));
    assert!(r.line("Họ tên mẹ:", 0).contains("LÊ THỊ MẸ"));
    assert!(r.line("Nghề nghiệp:", 0).contains("Buôn bán"));
    // No husband or wife given: their lines stay dotted.
    assert!(r.line("Họ và tên vợ", 0).contains(": ......"));
    assert!(r.has("2005 - 2008: học THPT tại TP. Hồ Chí Minh."));
    assert!(
        r.has("TP. Hồ Chí Minh, ngày 02 tháng 11 năm 2026"),
        "{:?}",
        r.lines
    );
    assert!(filled.empty.iter().any(|(_, l)| l.contains("vợ")));
    assert!(!filled.photo);
}

#[test]
fn the_job_application_is_filled_with_the_sample_person() {
    let (r, _) = fill_one(DON, &sample_on("02/11/2026"));
    assert!(r.line("KÍNH GỬI:", 0).contains("CÔNG TY TNHH MẪU"));
    assert!(r.line("Tôi tên:", 0).contains("NGUYỄN VĂN MẪU"));
    let born = r.line("Sinh ngày:", 0);
    assert!(
        born.contains("01/02/1990") && born.contains("Nơi sinh: TP. Hồ Chí Minh"),
        "{born}"
    );
    assert!(r.line("Hộ khẩu thường trú:", 0).contains("Số 1 đường Mẫu"));
    assert!(r.line("Sức khỏe:", 0).contains("Tốt"));
    assert!(
        r.has("TP. Hồ Chí Minh, ngày 02 tháng 11 năm 2026"),
        "{:?}",
        r.lines
    );
    // The name under the signature.
    assert!(r.lines.last().is_some_and(|l| l.contains("NGUYỄN VĂN MẪU")));
}

#[test]
fn the_contract_is_filled_each_side_with_its_own_person() {
    let (r, filled) = fill_one(HOP_DONG, &sample_on("02/11/2026"));
    assert!(
        r.has("Hôm nay, ngày 02 tháng 11 năm 2026 tại nhà trọ: Nhà trọ Mẫu"),
        "{:?}",
        r.lines
    );
    let a = r.line("Bà: TRẦN THỊ CHỦ NHÀ", 0);
    assert!(a.contains("Sinh ngày: 05/06/1970"), "{a}");
    let b = r.line("Ông: NGUYỄN VĂN MẪU", 0);
    assert!(b.contains("Sinh ngày: 01/02/1990"), "{b}");
    let cards: Vec<&str> = r
        .lines
        .iter()
        .filter(|l| l.starts_with("CCCD số:"))
        .map(String::as_str)
        .collect();
    assert_eq!(cards.len(), 2);
    // Side A's card is of 2021: the police department printed stays.
    assert!(
        cards[0].contains("079170005678") && cards[0].contains("10/05/2021"),
        "{}",
        cards[0]
    );
    assert!(
        cards[0].contains("tại Cục Cảnh Sát QLHC về TTXH"),
        "{}",
        cards[0]
    );
    // Side B's of 2024: the Ministry.
    assert!(
        cards[1].contains("079090001234") && cards[1].contains("15/08/2024"),
        "{}",
        cards[1]
    );
    assert!(cards[1].contains("tại Bộ Công an"), "{}", cards[1]);
    assert!(r.line("Chổ ở hiện nay:", 1).contains("Số 1 đường Mẫu"));
    assert!(r.line("Bên A đồng ý", 0).contains("phòng số: 3"));
    assert!(r.line("Giá thuê:", 0).contains("2.500.000"));
    let time = r.line("Thời gian thuê", 0);
    assert!(
        time.contains("ngày 01 tháng 12 năm 2026") && time.contains("ngày 30 tháng 11 năm 2027"),
        "{time}"
    );
    // The relatives' table, a row each.
    let row = r
        .rows
        .iter()
        .find(|row| row.first().is_some_and(|c| c == "1"))
        .unwrap();
    assert_eq!(row[1], "NGUYỄN THỊ VỢ");
    assert_eq!(row[2], "03/03/1992");
    assert_eq!(row[3], "079192000004");
    assert_eq!(row[4], "Vợ");
    assert_eq!(filled.grown, 0);
}

#[test]
fn the_residence_form_is_filled_a_digit_a_cell() {
    let (r, _) = fill_one(CT01, &sample_on("02/11/2026"));
    assert!(r.line("Kính gửi", 0).contains("Công an phường Bến Thành"));
    assert!(r.line("1. Họ, chữ đệm", 0).contains("NGUYỄN VĂN MẪU"));
    assert!(
        r.line("2. Ngày, tháng, năm sinh:", 0)
            .contains("01/02/1990")
    );
    assert!(
        r.line("2. Ngày, tháng, năm sinh:", 0)
            .contains("Giới tính: Nam")
    );
    let id_row = |label: &str| {
        r.rows
            .iter()
            .find(|row| row.first().is_some_and(|c| c.contains(label)))
            .unwrap()
            .clone()
    };
    let own = id_row("4. Số định danh");
    assert_eq!(own[1..].concat(), "079090001234");
    assert!(own[1..].iter().all(|c| c.chars().count() == 1));
    assert_eq!(id_row("9. Số định danh")[1..].concat(), "079065000003");
    assert!(r.line("7. Họ, chữ đệm", 0).contains("NGUYỄN VĂN CHỦ HỘ"));
    assert!(
        r.line("7. Họ, chữ đệm", 0)
            .contains("quan hệ với chủ hộ: Chủ hộ")
    );
    let member = r
        .rows
        .iter()
        .find(|row| row.first().is_some_and(|c| c == "2"))
        .unwrap();
    assert_eq!(member[1], "NGUYỄN VĂN CON");
    assert_eq!(member[3], "Nam");
    assert!(
        r.has("TP. Hồ Chí Minh,ngày 02 tháng 11 năm 2026"),
        "{:?}",
        r.rows
    );
}

#[test]
fn rows_are_added_to_a_table_that_has_too_few() {
    let mut input = sample_on("02/11/2026");
    let base = input.lists["nguoi_than"][0].clone();
    let many: Vec<Person> = (1..=8)
        .map(|i| {
            let mut p = base.clone();
            p.insert("ho_ten".into(), format!("NGƯỜI THÂN SỐ {i}"));
            p
        })
        .collect();
    input.lists.insert("nguoi_than".into(), many);
    let (r, filled) = fill_one(HOP_DONG, &input);
    assert_eq!(filled.grown, 2);
    for i in 1..=8 {
        let row = r
            .rows
            .iter()
            .find(|row| row.first().is_some_and(|c| *c == i.to_string()))
            .unwrap_or_else(|| panic!("no row {i}: {:?}", r.rows));
        assert_eq!(row[1], format!("NGƯỜI THÂN SỐ {i}"));
    }
    // Word gives each paragraph an id; a copied row must not repeat one.
    let ids: Vec<&str> = r
        .document
        .match_indices("w14:paraId=\"")
        .map(|(at, _)| &r.document[at..at + 21])
        .collect();
    let mut unique = ids.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(ids.len(), unique.len());
}

#[test]
fn without_dots_a_value_stands_alone() {
    let mut input = sample_on("02/11/2026");
    input.keep_dots = false;
    let (r, _) = fill_one(SO_YEU, &input);
    assert_eq!(
        r.line("Họ và tên:", 0).trim(),
        "Họ và tên: NGUYỄN VĂN MẪU Giới tính: Nam"
    );
    assert_eq!(
        r.line("Dân tộc:", 0).trim(),
        "Dân tộc: Kinh Tôn giáo: Không"
    );
    // A blank nothing was given for keeps its dots.
    assert!(r.line("Ngoại ngữ:", 0).contains("Tiếng Anh"));
    assert!(r.line("Họ và tên vợ", 0).contains("......"));
}

#[test]
fn the_photo_goes_in_its_box() {
    let mut png = Vec::new();
    image::RgbImage::from_pixel(300, 400, image::Rgb([200, 180, 160]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let mut input = sample_on("02/11/2026");
    input.photo = Some((png.clone(), "png".into()));
    let (r, filled) = fill_one(SO_YEU, &input);
    assert!(filled.photo);
    assert_eq!(r.part("word/media/iai_anh_the1.png"), Some(png));
    let rels = String::from_utf8(r.part("word/_rels/document.xml.rels").unwrap()).unwrap();
    assert!(rels.contains("Id=\"rIdIaiPhoto1\"") && rels.contains("media/iai_anh_the1.png"));
    let types = String::from_utf8(r.part("[Content_Types].xml").unwrap()).unwrap();
    assert!(types.contains("Extension=\"png\""));
    assert_eq!(r.document.matches("r:embed=\"rIdIaiPhoto1\"").count(), 2);
    assert!(!r.document.contains(">3 x 4<"));
}

#[test]
fn every_part_of_a_filled_file_is_whole_xml_and_the_rest_is_untouched() {
    for name in TEMPLATES {
        let (r, _) = fill_one(name, &sample_on("02/11/2026"));
        let original = std::fs::read(template_path(name)).unwrap();
        let mut a = zip::ZipArchive::new(std::io::Cursor::new(&original[..])).unwrap();
        let mut b = zip::ZipArchive::new(std::io::Cursor::new(&r.bytes[..])).unwrap();
        assert_eq!(a.len(), b.len(), "{name}");
        for i in 0..a.len() {
            let mut fa = a.by_index(i).unwrap();
            let part = fa.name().to_string();
            let mut da = Vec::new();
            fa.read_to_end(&mut da).unwrap();
            let mut fb = b.by_name(&part).unwrap();
            let mut db = Vec::new();
            fb.read_to_end(&mut db).unwrap();
            if part == docx::DOCUMENT {
                let text = String::from_utf8(db).unwrap();
                docx::scan(&text).unwrap();
            } else {
                assert_eq!(da, db, "{name}: {part}");
            }
        }
    }
}

#[test]
fn the_new_file_never_goes_over_the_template_or_another_file() {
    let dir = temp_dir("names");
    let src = template_path(DON);
    let copy = dir.join("don.docx");
    std::fs::copy(&src, &copy).unwrap();
    let t = Template::open(&copy).unwrap();
    let input = sample();
    let learnt = learn(&t, &dir.join("maps"), &[]).unwrap();
    // Asked to write over the template itself: another name.
    let (first, _) = fill_to(&t, &learnt.map, &input, Some(&copy)).unwrap();
    assert_ne!(first, copy);
    assert_eq!(std::fs::read(&copy).unwrap(), std::fs::read(&src).unwrap());
    let (second, _) = fill_to(&t, &learnt.map, &input, Some(&dir)).unwrap();
    let (third, _) = fill_to(&t, &learnt.map, &input, Some(&dir)).unwrap();
    assert_eq!(
        second.file_name().unwrap().to_string_lossy(),
        "Đơn xin việc - NGUYỄN VĂN MẪU.docx"
    );
    assert_eq!(
        third.file_name().unwrap().to_string_lossy(),
        "Đơn xin việc - NGUYỄN VĂN MẪU (2).docx"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// `name`'s bytes with `from` put as `to` in its text.
fn edited(name: &str, from: &str, to: &str) -> Vec<u8> {
    let bytes = std::fs::read(template_path(name)).unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&bytes[..])).unwrap();
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).unwrap();
        let part = f.name().to_string();
        let mut data = Vec::new();
        f.read_to_end(&mut data).unwrap();
        if part == docx::DOCUMENT {
            let text = String::from_utf8(data).unwrap();
            assert!(text.contains(from));
            data = text.replace(from, to).into_bytes();
        }
        out.start_file(part, zip::write::SimpleFileOptions::default())
            .unwrap();
        out.write_all(&data).unwrap();
    }
    out.finish().unwrap().into_inner()
}

#[test]
fn a_correction_is_kept_and_a_changed_template_keeps_the_old_answers() {
    let dir = temp_dir("map");
    let path = dir.join("Đơn xin việc.docx");
    std::fs::copy(template_path(DON), &path).unwrap();
    let t = Template::open(&path).unwrap();
    let first = learn(&t, &dir, &[]).unwrap();
    assert_eq!(first.status, Status::New);
    let health = first
        .map
        .blanks
        .iter()
        .find(|b| b.field == "suc_khoe")
        .unwrap()
        .n;
    // The person says the health line is to be left blank.
    let corrected = learn(
        &t,
        &dir,
        &[Correction {
            n: health,
            field: "bo_trong".into(),
            role: Some(String::new()),
            columns: None,
        }],
    )
    .unwrap();
    assert!(corrected.map.blank(health).unwrap().checked);
    let again = learn(&t, &dir, &[]).unwrap();
    assert_eq!(again.status, Status::Known);
    assert_eq!(again.map.blank(health).unwrap().field, "bo_trong");
    // The state issues a new version, a label reworded, copied over the
    // old.
    let new = edited(DON, "Trình độ văn hóa:", "Trình độ học vấn:");
    std::fs::write(&path, new).unwrap();
    let t2 = Template::open(&path).unwrap();
    assert_ne!(t2.sha256, t.sha256);
    let relearnt = learn(&t2, &dir, &[]).unwrap();
    assert_eq!(relearnt.status, Status::Changed);
    let kept = relearnt.map.blanks.iter().find(|b| b.label == "Sức khỏe:");
    assert_eq!(
        kept.map(|b| (b.field.as_str(), b.kept)),
        Some(("bo_trong", true))
    );
    assert_eq!(relearnt.new_labels.len(), 1, "{:?}", relearnt.map.blanks);
    let reworded = relearnt.map.blank(relearnt.new_labels[0]).unwrap();
    assert_eq!(
        (reworded.field.as_str(), reworded.kept),
        ("trinh_do", false)
    );
    assert_eq!(relearnt.kept, relearnt.map.blanks.len() - 1);
    assert!(std::fs::metadata(map::path(&dir, &t2.sha256)).is_ok());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_map_saved_with_other_numbers_keeps_its_answers_by_label() {
    let dir = temp_dir("renumbered");
    let t = template(DON);
    let first = learn(&t, &dir, &[]).unwrap();
    let health = first
        .map
        .blanks
        .iter()
        .find(|b| b.field == "suc_khoe")
        .unwrap()
        .n;
    learn(
        &t,
        &dir,
        &[Correction {
            n: health,
            field: "bo_trong".into(),
            role: None,
            columns: None,
        }],
    )
    .unwrap();
    // A map as an older finder would have saved it: one blank fewer, the
    // others numbered one less.
    let mut saved = map::load(&dir, &t.sha256).unwrap();
    saved.blanks.remove(0);
    for b in &mut saved.blanks {
        b.n -= 1;
    }
    map::save(&dir, &saved).unwrap();
    let again = learn(&t, &dir, &[]).unwrap();
    assert_eq!(again.status, Status::Known);
    let b = again.map.blank(health).unwrap();
    assert_eq!((b.field.as_str(), b.checked), ("bo_trong", true));
    assert_eq!(again.new_labels, vec![1]);
    assert_eq!(
        map::load(&dir, &t.sha256).unwrap().blanks.len(),
        t.slots.len()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_old_word_file_or_a_pdf_is_refused_with_what_to_do() {
    let e = Template::from_bytes(Path::new("a.doc"), vec![0xD0, 0xCF, 0x11, 0xE0, 0, 0])
        .err()
        .unwrap();
    assert!(e.vi.contains(".docx"));
    let e = Template::from_bytes(Path::new("a.pdf"), b"%PDF-1.7".to_vec())
        .err()
        .unwrap();
    assert!(e.vi.contains("PDF"));
}

/// The four templates filled with the sample person (and a grey photo),
/// written to the folder `IAI_FORMS_OUT` names, to open in Word:
/// `IAI_FORMS_OUT=D:\thu cargo test -p iai-pro --lib write_the_samples -- --ignored`.
#[test]
#[ignore]
fn write_the_samples_for_a_look() {
    let Some(out) = std::env::var_os("IAI_FORMS_OUT").map(PathBuf::from) else {
        return;
    };
    let mut png = Vec::new();
    image::RgbImage::from_pixel(300, 400, image::Rgb([150, 170, 200]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    for keep_dots in [true, false] {
        let mut input = sample_on("02/11/2026");
        input.photo = Some((png.clone(), "png".into()));
        input.keep_dots = keep_dots;
        let dir = out.join(if keep_dots { "giu_cham" } else { "bo_cham" });
        for name in TEMPLATES {
            let t = template(name);
            let learnt = learn(&t, &out.join("maps"), &[]).unwrap();
            let (path, filled) = fill_to(&t, &learnt.map, &input, Some(&dir)).unwrap();
            eprintln!(
                "{} -> {} ({} filled, {} left)",
                name,
                path.display(),
                filled.filled.len(),
                filled.empty.len()
            );
        }
    }
}

/// A `.docx` of `body` (the inside of `w:body`), the least Word opens.
fn synthetic(body: &str) -> Vec<u8> {
    let document = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:document \
         xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body>{body}\
         </w:body></w:document>"
    );
    let parts = [
        (
            "[Content_Types].xml",
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Types \
             xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default \
             Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
             <Default Extension=\"xml\" ContentType=\"application/xml\"/><Override \
             PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.\
             wordprocessingml.document.main+xml\"/></Types>"
                .to_string(),
        ),
        (
            "_rels/.rels",
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Relationships \
             xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship \
             Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/\
             officeDocument\" Target=\"word/document.xml\"/></Relationships>"
                .to_string(),
        ),
        (docx::DOCUMENT, document),
    ];
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, data) in parts {
        out.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        out.write_all(data.as_bytes()).unwrap();
    }
    out.finish().unwrap().into_inner()
}

fn para(text: &str) -> String {
    format!("<w:p><w:r><w:t xml:space=\"preserve\">{text}</w:t></w:r></w:p>")
}

#[test]
fn lines_drawn_with_underscores_and_cells_beside_labels_are_blanks_too() {
    let body = [
        para("ĐƠN ĐỀ NGHỊ"),
        para("Họ và tên: ________________________________________ Ngày sinh: _____/_____/________"),
        para("Mã hồ sơ &amp; số: ____________________"),
        "<w:tbl><w:tr><w:tc><w:p><w:r><w:t>Điện thoại</w:t></w:r></w:p></w:tc><w:tc><w:p/></w:tc></w:tr>\
         <w:tr><w:tc><w:p><w:r><w:t>Nghề nghiệp</w:t></w:r></w:p></w:tc><w:tc><w:p><w:pPr><w:rPr><w:b/></w:rPr></w:pPr><w:r><w:t/></w:r></w:p></w:tc></w:tr></w:tbl>"
            .to_string(),
    ]
    .concat();
    let t = Template::from_bytes(Path::new("de_nghi.docx"), synthetic(&body)).unwrap();
    let d = dump(&t);
    assert_eq!(t.title, "ĐƠN ĐỀ NGHỊ");
    let find = |field: &str| t.slots.iter().find(|s| s.field == field).map(|s| s.kind);
    assert_eq!(find("ho_ten"), Some(SlotKind::Dots), "{d}");
    assert_eq!(find("ngay_sinh"), Some(SlotKind::Date), "{d}");
    assert_eq!(find("dien_thoai"), Some(SlotKind::Cell), "{d}");
    assert_eq!(find("nghe_nghiep"), Some(SlotKind::Cell), "{d}");
    // «Mã hồ sơ & số»: no word of it is known; filled by its label.
    assert_eq!(t.slots.len(), 5, "{d}");
    assert_eq!(
        t.slots.iter().filter(|s| s.field.is_empty()).count(),
        1,
        "{d}"
    );
    let dir = temp_dir("synthetic");
    let learnt = learn(&t, &dir, &[]).unwrap();
    let mut input = sample_on("02/11/2026");
    input
        .values
        .insert("Mã hồ sơ & số".into(), "HS-0012".into());
    let filled = fill::fill(&t, &learnt.map, &input).unwrap();
    let r = read_back(&filled.bytes);
    let line = r.line("Họ và tên:", 0);
    assert!(line.starts_with("Họ và tên: NGUYỄN VĂN MẪU ____"), "{line}");
    assert!(line.contains("Ngày sinh: 01/02/1990"), "{line}");
    assert!(r.line("Mã hồ sơ & số:", 0).contains("HS-0012"));
    assert_eq!(r.rows[0], vec!["Điện thoại", "0900 000 001"]);
    assert_eq!(r.rows[1], vec!["Nghề nghiệp", "Công nhân"]);
    // The empty cell's paragraph mark was bold: so is what is typed in it.
    assert!(
        r.document
            .contains("<w:r><w:rPr><w:b/></w:rPr><w:t xml:space=\"preserve\">Công nhân")
    );
    let _ = std::fs::remove_dir_all(&dir);
}
