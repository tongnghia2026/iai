//! Walk-in customers' ID photos kept by number (21/12/2026).
//!
//! With "Đánh mã ảnh thẻ khách lẻ" on, "Xếp ảnh in" of a photo gives the
//! customer a number, `yymmdd-nnn`, printed small on one of their prints
//! (`print.impose_sheet`'s `code`, `pro::cmds::photo_code`). The photo, as
//! its document stands, waits in the folder's `_cho-in`; once the sheet has
//! gone to the printer it is kept under the number in a folder of its month,
//! with a picture of the print to know the customer by:
//!
//! ```text
//! ANH-THE\_cho-in\261221-007.iai      laid out, not printed yet
//! ANH-THE\2026-12\261221-007.iai      printed: the photo to lay out again
//! ANH-THE\2026-12\261221-007.jpg      the print, number and all
//! ```
//!
//! "Việc nhanh" finds them again by number, or a day's customers by their
//! faces; the photo opens as a tab, to lay out as any other. Laid out again,
//! a kept photo keeps its number. ID photos of many people at once (a
//! company's staff) get no number: they seldom come back.
//!
//! Also here: the sheets "Ảnh thẻ cho nhiều người" makes are saved in the
//! customer's folder as soon as they are made, and again once printed, so a
//! tab closed by mistake is not the whole job to do again.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::core::document::DocumentId;
use crate::pro::cmds::photo_code;
use crate::ui::{PrintedItem, PrintedView};

use super::state::App;

/// Whether walk-in customers get a number (off unless the person turns it
/// on: the app is everybody's, and a number on a print must be asked for).
const PREF_ON: &str = "id_photo_codes";
/// The folder the photos are kept in, when not the default.
const PREF_DIR: &str = "id_photo_codes_dir";
/// Inside the folder: photos laid out and not printed yet.
const PENDING: &str = "_cho-in";
/// The most customers of a day.
const MOST_A_DAY: u32 = 999;
/// The widest a picture of a print is shown in the list.
const THUMB_PX: u32 = 96;

/// A day of the calendar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Day {
    y: i64,
    m: u32,
    d: u32,
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (i64::from(m) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

impl Day {
    /// Today, on this machine's clock.
    pub(crate) fn today() -> Self {
        // "dd/MM/yyyy HH:mm"
        let now = crate::diag::local_minute(std::time::SystemTime::now());
        let num = |r: std::ops::Range<usize>| now.get(r).and_then(|s| s.parse::<i64>().ok());
        match (num(6..10), num(3..5), num(0..2)) {
            (Some(y), Some(m), Some(d)) => Self {
                y,
                m: m as u32,
                d: d as u32,
            },
            _ => Self {
                y: 2026,
                m: 1,
                d: 1,
            },
        }
    }

    /// `n` days on (back, when negative).
    pub(crate) fn plus(self, n: i64) -> Self {
        let (y, m, d) = civil_from_days(days_from_civil(self.y, self.m, self.d) + n);
        Self { y, m, d }
    }

    /// The day a number was given on.
    fn of_code(code: &str) -> Option<Self> {
        let num = |r: std::ops::Range<usize>| code.get(r).and_then(|s| s.parse::<u32>().ok());
        let (yy, m, d) = (num(0..2)?, num(2..4)?, num(4..6)?);
        ((1..=12).contains(&m) && (1..=31).contains(&d)).then_some(Self {
            y: 2000 + i64::from(yy),
            m,
            d,
        })
    }

    /// The numbers of the day begin so: `yymmdd`.
    fn prefix(self) -> String {
        format!("{:02}{:02}{:02}", self.y.rem_euclid(100), self.m, self.d)
    }

    /// Its month's folder: `yyyy-MM`.
    fn month(self) -> String {
        format!("{:04}-{:02}", self.y, self.m)
    }

    pub(crate) fn label(self) -> String {
        format!("{:02}/{:02}/{:04}", self.d, self.m, self.y)
    }
}

/// The number of the `n`th customer of `day`.
fn code_of(day: Day, n: u32) -> String {
    format!("{}-{:03}", day.prefix(), n)
}

/// The folder the photos are kept in: the one chosen, or `ANH-THE` of the
/// shop's folder `D:\TiemIn` when the machine has one, or one in Documents.
fn default_folder() -> PathBuf {
    let shop = Path::new(r"D:\TiemIn");
    if shop.is_dir() {
        return shop.join("ANH-THE");
    }
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    home.join("Documents").join("iAi").join("Anh the da in")
}

/// The highest customer number of `day` in `dir` (kept or waiting), 0 when
/// none.
fn highest_of_day(dir: &Path, day: Day) -> u32 {
    let prefix = format!("{}-", day.prefix());
    [dir.join(day.month()), dir.join(PENDING)]
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let stem = name.split('.').next()?.to_string();
            (photo_code::is_code(&stem) && stem.starts_with(&prefix))
                .then(|| stem[7..].parse::<u32>().ok())
                .flatten()
        })
        .max()
        .unwrap_or(0)
}

/// The number a file kept in `dir` was kept under (a photo opened again
/// to lay out again keeps it).
fn code_of_file(path: &Path, dir: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_string_lossy().to_string();
    let inside = path
        .to_string_lossy()
        .to_lowercase()
        .starts_with(&dir.to_string_lossy().to_lowercase());
    (inside && photo_code::is_code(&stem)).then_some(stem)
}

/// Where a numbered photo is kept: its month's folder.
fn kept_dir(dir: &Path, code: &str) -> PathBuf {
    let month = Day::of_code(code).map_or_else(|| "khac".to_string(), Day::month);
    dir.join(month)
}

/// The photo of `code`, printed: out of `_cho-in` into its month's folder,
/// with `print` (the print as it went out) beside it. A photo printed again
/// keeps the photo it has; its picture is the last print.
fn keep(dir: &Path, code: &str, print: Option<image::RgbImage>) -> Result<(), String> {
    let month = kept_dir(dir, code);
    std::fs::create_dir_all(&month).map_err(|e| format!("{}: {e}", month.display()))?;
    let waiting = dir.join(PENDING).join(format!("{code}.iai"));
    let kept = month.join(format!("{code}.iai"));
    if waiting.is_file() {
        if kept.is_file() {
            let _ = std::fs::remove_file(&waiting);
        } else {
            std::fs::rename(&waiting, &kept)
                .or_else(|_| std::fs::copy(&waiting, &kept).map(|_| ()))
                .map_err(|e| format!("{}: {e}", kept.display()))?;
            let _ = std::fs::remove_file(&waiting);
        }
    }
    if let Some(print) = print {
        let path = month.join(format!("{code}.jpg"));
        let file = std::fs::File::create(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut out = std::io::BufWriter::new(file);
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90)
            .encode_image(&print)
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

/// One customer found.
#[derive(Clone, Debug, PartialEq)]
struct Found {
    code: String,
    /// The photo to open: the document kept, else the picture of the print.
    open: PathBuf,
    picture: Option<PathBuf>,
}

/// The customers `query` asks for: a whole number; the number of one of
/// `day`'s customers ("7", "007"); or, empty, every customer of `day`.
fn find(dir: &Path, query: &str, day: Day) -> Vec<Found> {
    let q: String = query.chars().filter(|c| !c.is_whitespace()).collect();
    let (day, only) = if photo_code::is_code(&q) {
        match Day::of_code(&q) {
            Some(d) => (d, Some(q)),
            None => return Vec::new(),
        }
    } else if !q.is_empty() && q.len() <= 3 && q.chars().all(|c| c.is_ascii_digit()) {
        let n = q.parse::<u32>().unwrap_or(0);
        (day, Some(code_of(day, n)))
    } else if q.is_empty() {
        (day, None)
    } else {
        return Vec::new();
    };
    let prefix = format!("{}-", day.prefix());
    let mut codes: Vec<String> = std::fs::read_dir(dir.join(day.month()))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let stem = name.split('.').next()?.to_string();
            (photo_code::is_code(&stem) && stem.starts_with(&prefix)).then_some(stem)
        })
        .filter(|c| only.as_ref().is_none_or(|o| o == c))
        .collect();
    codes.sort();
    codes.dedup();
    codes
        .into_iter()
        .filter_map(|code| {
            let month = dir.join(day.month());
            let doc = month.join(format!("{code}.iai"));
            let pic = month.join(format!("{code}.jpg"));
            let picture = pic.is_file().then_some(pic.clone());
            let open = if doc.is_file() {
                doc
            } else if pic.is_file() {
                pic
            } else {
                return None;
            };
            Some(Found {
                code,
                open,
                picture,
            })
        })
        .collect()
}

/// A print's pixels upright, as the customer holds the photo: a print laid
/// sideways on the sheet (wider than tall) is turned back.
fn upright(rgba: Vec<u8>, w: u32, h: u32) -> Option<image::RgbImage> {
    let img = image::RgbaImage::from_raw(w, h, rgba)?;
    let img = if w > h {
        image::imageops::rotate270(&img)
    } else {
        img
    };
    Some(image::DynamicImage::ImageRgba8(img).to_rgb8())
}

/// "Việc nhanh"'s list of customers kept, and what it needs.
#[derive(Default)]
pub(crate) struct Printed {
    /// Numbers on (read from prefs once).
    on: Option<bool>,
    dir: Option<PathBuf>,
    /// The day listed; today when not chosen.
    day: Option<Day>,
    query: String,
    found: Vec<Found>,
    stale: bool,
    /// The highest number given today in this run, as (day, n): a number
    /// laid out but whose photo could not be written is not given twice.
    given: Option<(Day, u32)>,
    pictures: HashMap<PathBuf, egui::TextureHandle>,
    note: String,
    /// The sheets of "Ảnh thẻ cho nhiều người" kept in the customer's folder,
    /// saved again once printed.
    pub(crate) keep_on_print: HashSet<DocumentId>,
}

impl Printed {
    fn on(&mut self) -> bool {
        *self.on.get_or_insert_with(|| {
            !cfg!(test) && crate::core::prefs_store::get::<bool>(PREF_ON).unwrap_or(false)
        })
    }

    fn dir(&mut self) -> PathBuf {
        self.dir
            .get_or_insert_with(|| {
                crate::core::prefs_store::get::<String>(PREF_DIR)
                    .filter(|d| !cfg!(test) && !d.trim().is_empty())
                    .map(PathBuf::from)
                    .unwrap_or_else(default_folder)
            })
            .clone()
    }

    fn day(&mut self) -> Day {
        *self.day.get_or_insert_with(Day::today)
    }

    /// A new number for a customer of today.
    fn next_code(&mut self, dir: &Path) -> String {
        let today = Day::today();
        let given = match self.given {
            Some((day, n)) if day == today => n,
            _ => 0,
        };
        let n = (highest_of_day(dir, today).max(given) + 1).min(MOST_A_DAY);
        self.given = Some((today, n));
        code_of(today, n)
    }
}

impl App {
    /// The number a sheet of the photo in front is to carry, when numbers
    /// are on: the one it was kept under, or a new one, the photo waiting
    /// under it until the sheet is printed.
    pub(in crate::app) fn id_photo_code_for_sheet(&mut self) -> Option<String> {
        let printed = &mut self.shell.quick.printed;
        if !printed.on() {
            return None;
        }
        let dir = printed.dir();
        let doc = self.docs.active();
        if doc.pdf_document.is_some() || !doc.pages.is_empty() {
            return None;
        }
        if let Some(code) = doc.path.as_deref().and_then(|p| code_of_file(p, &dir)) {
            return Some(code);
        }
        let code = self.shell.quick.printed.next_code(&dir);
        self.sync_brush_gpu_to_cpu();
        let waiting = dir.join(PENDING);
        let written = std::fs::create_dir_all(&waiting)
            .map_err(|e| e.to_string())
            .and_then(|()| {
                use crate::formats::Exporter;
                crate::formats::iai::IaiExporter.export(
                    &self.docs.active().canvas,
                    &waiting.join(format!("{code}.iai")),
                    &crate::formats::ExportOptions::default(),
                )
            });
        if let Err(e) = written {
            crate::diag::note("id-photo-code", &format!("{code}: {e}"));
        }
        Some(code)
    }

    /// A sheet of `id` went to the printer: the photos numbered on it are
    /// kept, and a sheet of many people's ID photos is saved again.
    pub(in crate::app) fn after_sheet_printed(&mut self, id: DocumentId) {
        let Some(idx) = self.docs.index_of(id) else {
            return;
        };
        if self.shell.quick.printed.keep_on_print.contains(&id)
            && self.docs.documents[idx].is_modified()
            && let Some(path) = self.docs.documents[idx].path.clone()
        {
            let front = self.docs.active_doc_idx;
            if front != idx {
                self.switch_to_doc(idx);
            }
            self.save_to(&path);
            if front != idx && front < self.docs.documents.len() {
                self.switch_to_doc(front);
            }
        }
        let Some(doc) = self.docs.documents.get(idx) else {
            return;
        };
        let numbered: Vec<(String, Vec<u8>, u32, u32)> = doc
            .canvas
            .layer_stack
            .layers
            .iter()
            .filter_map(|l| {
                let code = photo_code::code_in_layer_name(&l.name)?;
                Some((
                    code.to_string(),
                    l.tiles.flatten(),
                    l.tiles.width,
                    l.tiles.height,
                ))
            })
            .collect();
        if numbered.is_empty() {
            return;
        }
        let dir = self.shell.quick.printed.dir();
        let mut kept = Vec::new();
        for (code, rgba, w, h) in numbered {
            match keep(&dir, &code, upright(rgba, w, h)) {
                Ok(()) => kept.push(code),
                Err(e) => crate::diag::note("id-photo-code", &format!("keep {code}: {e}")),
            }
        }
        if !kept.is_empty() {
            self.shell.status_msg = format!(
                "{} — đã lưu ảnh thẻ mã {}",
                self.shell.status_msg,
                kept.join(", ")
            );
            self.shell.quick.printed.stale = true;
        }
    }

    /// The new tabs of "Ảnh thẻ cho nhiều người", saved in `dir` (the
    /// customer's results' folder) as they come.
    pub(in crate::app) fn keep_made_sheets(&mut self, before: &HashSet<DocumentId>, dir: &Path) {
        let made: Vec<DocumentId> = self
            .docs
            .documents
            .iter()
            .map(|d| d.id)
            .filter(|id| !before.contains(id))
            .collect();
        if made.is_empty() {
            return;
        }
        if let Err(e) = std::fs::create_dir_all(dir) {
            self.shell.status_msg = format!("Không lưu được ảnh thẻ vào {}: {e}", dir.display());
            return;
        }
        let front = self.docs.active().id;
        let now = crate::diag::local_minute(std::time::SystemTime::now());
        let hhmm = format!(
            "{}{}",
            now.get(11..13).unwrap_or("00"),
            now.get(14..16).unwrap_or("00")
        );
        let mut saved = 0;
        for id in made {
            let mut path = dir.join(format!("anh-the_{hhmm}.iai"));
            let mut k = 2;
            while path.exists() {
                path = dir.join(format!("anh-the_{hhmm}_{k}.iai"));
                k += 1;
            }
            let Some(idx) = self.docs.index_of(id) else {
                continue;
            };
            self.switch_to_doc(idx);
            self.save_to(&path);
            if self.docs.active().path.as_deref() == Some(path.as_path()) {
                self.shell.quick.printed.keep_on_print.insert(id);
                saved += 1;
            }
        }
        if let Some(idx) = self.docs.index_of(front) {
            self.switch_to_doc(idx);
        }
        if saved > 0 {
            self.shell.status_msg = format!(
                "{} — đã lưu {saved} tờ ảnh thẻ vào {}",
                self.shell.status_msg,
                dir.display()
            );
        }
    }

    /// Numbers on or off (from "Việc nhanh").
    pub(in crate::app) fn set_id_photo_codes(&mut self, on: bool) {
        self.shell.quick.printed.on = Some(on);
        crate::core::prefs_store::set(PREF_ON, &on);
        self.shell.quick.printed.stale = true;
    }

    pub(in crate::app) fn printed_query(&mut self, query: String) {
        let p = &mut self.shell.quick.printed;
        p.query = query;
        p.stale = true;
    }

    /// Another day listed: `n` days on, or today for 0.
    pub(in crate::app) fn printed_day(&mut self, n: i64) {
        let p = &mut self.shell.quick.printed;
        p.day = Some(if n == 0 {
            Day::today()
        } else {
            p.day().plus(n)
        });
        p.stale = true;
    }

    /// Open the photo kept under `code`, to lay it out again.
    pub(in crate::app) fn open_printed(&mut self, code: &str) {
        let Some(found) = self
            .shell
            .quick
            .printed
            .found
            .iter()
            .find(|f| f.code == code)
            .cloned()
        else {
            return;
        };
        self.shell.status_msg =
            format!("Mở ảnh thẻ mã {code}: bấm «Xếp ảnh in» như thường — tờ in giữ đúng mã cũ");
        self.open_files(vec![found.open]);
    }

    /// The list read again when asked for (every frame the window is open).
    pub(in crate::app) fn refresh_printed(&mut self) {
        let ctx = self.win.egui_ctx.clone();
        let p = &mut self.shell.quick.printed;
        if !p.stale {
            return;
        }
        p.stale = false;
        let dir = p.dir();
        let day = p.day();
        p.found = find(&dir, &p.query, day);
        p.note = if p.found.is_empty() {
            if p.query.trim().is_empty() {
                format!("Ngày {} chưa có ảnh thẻ nào đã in.", day.label())
            } else {
                "Không thấy mã này.".to_string()
            }
        } else {
            String::new()
        };
        let wanted: HashSet<PathBuf> = p.found.iter().filter_map(|f| f.picture.clone()).collect();
        p.pictures.retain(|path, _| wanted.contains(path));
        for path in wanted {
            if p.pictures.contains_key(&path) {
                continue;
            }
            let Ok(img) = image::open(&path) else {
                continue;
            };
            let small = img.thumbnail(THUMB_PX, THUMB_PX * 2).to_rgba8();
            let size = [small.width() as usize, small.height() as usize];
            let picture = egui::ColorImage::from_rgba_unmultiplied(size, small.as_raw());
            let name = format!("printed-{}", path.display());
            let texture = ctx.load_texture(name, picture, egui::TextureOptions::LINEAR);
            p.pictures.insert(path, texture);
        }
    }

    pub(in crate::app) fn printed_view(&self) -> PrintedView {
        let p = &self.shell.quick.printed;
        let day = p.day.unwrap_or_else(Day::today);
        PrintedView {
            on: p.on.unwrap_or(false),
            folder: p
                .dir
                .as_ref()
                .map(|d| d.display().to_string())
                .unwrap_or_default(),
            day: day.label(),
            today: day == Day::today(),
            query: p.query.clone(),
            items: p
                .found
                .iter()
                .map(|f| PrintedItem {
                    code: f.code.clone(),
                    picture: f
                        .picture
                        .as_ref()
                        .and_then(|path| p.pictures.get(path))
                        .map(|t| (t.id(), t.size_vec2())),
                })
                .collect(),
            note: p.note.clone(),
        }
    }

    /// Read the numbers' switch and folder, so the window shows them.
    pub(in crate::app) fn printed_settings_read(&mut self) {
        let p = &mut self.shell.quick.printed;
        p.on();
        p.dir();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("iai-codes-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn days_count_and_name_as_a_calendar_does() {
        let d = Day {
            y: 2026,
            m: 12,
            d: 31,
        };
        assert_eq!(
            d.plus(1),
            Day {
                y: 2027,
                m: 1,
                d: 1
            }
        );
        assert_eq!(d.plus(-31).label(), "30/11/2026");
        assert_eq!(
            Day {
                y: 2028,
                m: 3,
                d: 1
            }
            .plus(-1)
            .label(),
            "29/02/2028"
        );
        assert_eq!(code_of(d, 7), "261231-007");
        assert_eq!(Day::of_code("261231-007"), Some(d));
        assert_eq!(d.month(), "2026-12");
        assert!(Day::today().y >= 2026);
    }

    #[test]
    fn numbers_follow_on_from_the_days_highest_kept_or_waiting() {
        let dir = temp_dir("next");
        let today = Day::today();
        let mut printed = Printed::default();
        assert_eq!(printed.next_code(&dir), code_of(today, 1));
        // Given in this run, though nothing was written for it.
        assert_eq!(printed.next_code(&dir), code_of(today, 2));
        std::fs::create_dir_all(dir.join(today.month())).expect("month");
        std::fs::write(
            dir.join(today.month())
                .join(format!("{}.jpg", code_of(today, 9))),
            b"x",
        )
        .expect("kept");
        std::fs::create_dir_all(dir.join(PENDING)).expect("pending");
        std::fs::write(
            dir.join(PENDING).join(format!("{}.iai", code_of(today, 4))),
            b"x",
        )
        .expect("waiting");
        assert_eq!(printed.next_code(&dir), code_of(today, 10));
        // Another day's numbers do not count.
        let other = code_of(today.plus(-1), 50);
        std::fs::write(dir.join(PENDING).join(format!("{other}.iai")), b"x").expect("other");
        assert_eq!(printed.next_code(&dir), code_of(today, 11));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_printed_photo_is_kept_in_its_month_and_found_by_number_or_day() {
        let dir = temp_dir("keep");
        let day = Day {
            y: 2026,
            m: 12,
            d: 21,
        };
        std::fs::create_dir_all(dir.join(PENDING)).expect("pending");
        std::fs::write(dir.join(PENDING).join("261221-007.iai"), b"doc").expect("waiting");
        let print = upright(vec![200u8; 40 * 30 * 4], 40, 30).expect("print");
        // Laid sideways on the sheet: kept upright.
        assert_eq!(print.dimensions(), (30, 40));
        keep(&dir, "261221-007", Some(print)).expect("kept");
        let month = dir.join("2026-12");
        assert!(month.join("261221-007.iai").is_file());
        assert!(month.join("261221-007.jpg").is_file());
        assert!(!dir.join(PENDING).join("261221-007.iai").exists());
        // A print with no photo waiting (laid out from the kept one) keeps
        // only its picture.
        keep(&dir, "261221-012", upright(vec![9u8; 30 * 40 * 4], 30, 40)).expect("kept");
        assert!(!month.join("261221-012.iai").exists());

        let codes = |found: Vec<Found>| found.into_iter().map(|f| f.code).collect::<Vec<_>>();
        assert_eq!(codes(find(&dir, "", day)), ["261221-007", "261221-012"]);
        assert_eq!(codes(find(&dir, "7", day)), ["261221-007"]);
        assert_eq!(codes(find(&dir, " 012 ", day)), ["261221-012"]);
        assert_eq!(codes(find(&dir, "261221-012", day.plus(5))), ["261221-012"]);
        assert!(find(&dir, "", day.plus(1)).is_empty());
        assert!(find(&dir, "abc", day).is_empty());
        // The document kept opens; without one, the picture.
        let found = find(&dir, "", day);
        assert_eq!(found[0].open, month.join("261221-007.iai"));
        assert_eq!(found[1].open, month.join("261221-012.jpg"));
        // Opened from there, a photo keeps its number.
        assert_eq!(
            code_of_file(&month.join("261221-007.iai"), &dir),
            Some("261221-007".to_string())
        );
        assert_eq!(code_of_file(Path::new(r"C:\x\261221-007.iai"), &dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The whole round in the window: a sheet numbered, printed, kept, found.
    #[test]
    fn a_walk_in_customer_is_numbered_kept_once_printed_and_found_again() {
        use crate::core::imposition::{Paper, PhotoKind, Sheet, SheetOptions};
        let dir = temp_dir("round");
        let mut app = App::new();
        app.shell.ui.show_welcome = false;
        app.docs.documents[0].canvas = crate::pro::cmds::impose::test_id_photo();
        app.shell.quick.printed.on = Some(true);
        app.shell.quick.printed.dir = Some(dir.clone());
        let sheet = Sheet::Grid(Paper::P10x15, PhotoKind::Id3x4);
        app.do_impose_sheet(sheet, SheetOptions::default());
        app.finish_commands(std::time::Duration::from_secs(120));
        let today = Day::today();
        let code = code_of(today, 1);
        assert!(dir.join(PENDING).join(format!("{code}.iai")).is_file());
        let marked: Vec<String> = app
            .docs
            .active()
            .canvas
            .layer_stack
            .layers
            .iter()
            .filter_map(|l| photo_code::code_in_layer_name(&l.name).map(str::to_string))
            .collect();
        assert_eq!(marked, [code.clone()]);

        // Printed: kept in its month, the picture beside it.
        let printed = app.docs.active().id;
        app.after_sheet_printed(printed);
        let month = dir.join(today.month());
        assert!(month.join(format!("{code}.iai")).is_file());
        assert!(month.join(format!("{code}.jpg")).is_file());
        assert!(!dir.join(PENDING).join(format!("{code}.iai")).exists());
        assert!(
            app.shell.status_msg.contains(&code),
            "{}",
            app.shell.status_msg
        );

        // Found among today's, by its number too.
        app.printed_day(0);
        app.refresh_printed();
        let view = app.printed_view();
        assert!(view.today && view.on);
        assert_eq!(view.items.len(), 1);
        assert_eq!(view.items[0].code, code);
        assert!(view.items[0].picture.is_some());
        app.printed_query("1".to_string());
        app.refresh_printed();
        assert_eq!(app.printed_view().items.len(), 1);
        app.printed_query("2".to_string());
        app.refresh_printed();
        assert!(app.printed_view().items.is_empty());
        assert_eq!(app.printed_view().note, "Không thấy mã này.");

        // The next customer, the next number; with numbers off, none.
        app.switch_to_doc(0);
        app.do_impose_sheet(sheet, SheetOptions::default());
        app.finish_commands(std::time::Duration::from_secs(120));
        assert!(
            dir.join(PENDING)
                .join(format!("{}.iai", code_of(today, 2)))
                .is_file()
        );
        app.shell.quick.printed.on = Some(false);
        app.switch_to_doc(0);
        assert_eq!(app.id_photo_code_for_sheet(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Sheets of many people's ID photos are saved as they come, and again
    /// once printed after a change.
    #[test]
    fn many_peoples_sheets_are_saved_as_made_and_once_printed() {
        let dir = temp_dir("batch");
        let mut app = App::new();
        app.shell.ui.show_welcome = false;
        let before: HashSet<DocumentId> = app.docs.documents.iter().map(|d| d.id).collect();
        let sheet = crate::core::document::Document::from_canvas(
            DocumentId(0),
            crate::pro::cmds::impose::test_id_photo(),
            None,
        );
        app.adopt_documents(vec![sheet]);
        app.keep_made_sheets(&before, &dir);
        let made = app
            .docs
            .documents
            .iter()
            .find(|d| !before.contains(&d.id))
            .expect("made");
        let (id, path) = (made.id, made.path.clone().expect("saved"));
        assert!(path.starts_with(&dir) && path.is_file());
        assert!(!made.is_modified());
        assert!(app.shell.quick.printed.keep_on_print.contains(&id));
        assert!(app.shell.quick.printed.keep_on_print.len() == 1);
        // A sheet with no number is not kept by number when printed.
        let written = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        app.after_sheet_printed(id);
        assert_eq!(
            std::fs::metadata(&path).and_then(|m| m.modified()).ok(),
            written
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
