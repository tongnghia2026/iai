//! "Xếp căn cước từ thư mục" (`print.card_folder`): every photo of a folder
//! looked at, the ID cards in it found and laid flat, each front put beside
//! its back by the ID number both carry (read off the card: the front's
//! twelve digits, the back's machine-readable lines), and the lot laid out
//! on A4 in one document. No AI service: a small OCR model on this machine.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use iai_ai::ai::ocr::{self, LineReader};
use iai_engine::{
    Apply, CmdError, Command, CommandMeta, Effect, ErrorCode, Job, Plan, Session, Source, Validate,
};
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::card_sheet::{
    CARD_MM, CardSheetMade, From, MAX_PAGES, Ready, Row, Wanted, file_name, make, open, pages,
    turned,
};

/// The photos a folder may hold.
const PHOTOS: [&str; 7] = ["jpg", "jpeg", "png", "webp", "bmp", "tif", "tiff"];
/// The most photos one folder may hand over.
const MAX_PHOTOS: usize = 2000;
/// How clear the edges of a card whose print is not recognised must be for
/// it to be laid out (as `print.card_sheet` calls a card worth no look).
const CLEAR_EDGES: f32 = 0.3;
/// From one line of print to the next on a card, in millimetres (the
/// back's machine-readable lines; the front's lines are further apart).
pub(super) const LINE_PITCH_MM: f32 = 4.5;
/// The most cards looked for in one photo.
const MOST_IN_A_PHOTO: usize = 4;
/// A photo with no card in it this much taller than wide is a phone
/// screenshot (the electronic ID in the VNeID app, 16/11): laid out whole,
/// lying down, in a row of its own among the people, not left out. Phones
/// are 2:1 or so (older ones 16:9); a camera's portrait photo is 4:3.
const SCREEN_TALL: f32 = 1.7;
/// A front and a back left over whose numbers differ in so many digits at
/// most, all before the last `SERIAL_DIGITS` (which are the same), are one
/// person's, one of them read wrong. People registered together carry
/// numbers apart in their last digits only: those are never put together.
const NEAR_DIGITS: usize = 3;
const SERIAL_DIGITS: usize = 6;
/// Where the photos go once looked at, inside their folder: those whose
/// cards are laid out, and those left out, for the person to do by hand.
pub const DONE_FOLDER: &str = "Đã xếp";
pub const LEFT_FOLDER: &str = "Bỏ qua";

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CardFolderParams {
    /// The folder of photos (not its sub-folders).
    #[schemars(length(min = 1, max = 4096))]
    pub path: String,
    /// Prints of each person.
    #[serde(default = "one")]
    #[schemars(range(min = 1, max = 20))]
    pub copies: u32,
    /// Rows on a page.
    #[serde(default = "four")]
    #[schemars(range(min = 1, max = 5))]
    pub per_page: u32,
    /// Space between a card's front and back, in millimetres.
    #[serde(default = "ten")]
    #[schemars(range(min = 0.0, max = 30.0))]
    pub gap_mm: f32,
    /// Move the photos looked at into two folders inside the folder: «Đã
    /// xếp» (their cards laid out) and «Bỏ qua» (no card found in them).
    #[serde(default = "yes")]
    pub sort_photos: bool,
}

fn yes() -> bool {
    true
}

fn one() -> u32 {
    1
}

fn four() -> u32 {
    4
}

fn ten() -> f32 {
    10.0
}

impl Validate for CardFolderParams {}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CardFolderMade {
    #[serde(flatten)]
    pub sheet: CardSheetMade,
    /// People found: a front and its back, or one side alone.
    pub people: usize,
    /// Photos of one side whose other side was not found.
    pub alone: Vec<String>,
    /// Cards whose number could not be read.
    pub unread: Vec<String>,
    /// Photos with no ID card found in them (portraits…), not laid out.
    pub skipped: Vec<String>,
    /// Phone screenshots (the electronic ID): no card found in them, laid
    /// out whole, lying down, a row each, among the people in the order
    /// their photos came.
    pub screens: Vec<String>,
    /// Photos of a card already laid out (sent twice, or taken again), not
    /// laid out again.
    pub twice: Vec<String>,
    /// People whose front and back were put together by the number both
    /// carry.
    pub by_number: usize,
    /// Photos in the folder, and cards found in them (a photo may hold
    /// more than one).
    pub photos: usize,
    pub cards: usize,
    /// Where the photos were moved, when they were: their cards laid out,
    /// and none found.
    pub done_folder: Option<String>,
    pub left_folder: Option<String>,
}

static CARD_FOLDER: CommandMeta = CommandMeta {
    id: "print.card_folder",
    label_vi: "Xếp căn cước từ thư mục",
    label_en: "ID Cards From A Folder",
    doc: "Every photo of a folder: the Vietnamese ID cards in it found and laid flat upright, \
          each front put beside its back by the ID number both carry (read off the cards by \
          a small OCR model on this machine), people in the order their photos \
          came, four rows an A4 page, one new document; a card photographed twice is laid out \
          once; a photo of several cards gives each; a phone screenshot (the electronic ID, a photo \
          much taller than wide with no card found in it) is laid out whole, lying down, a row \
          of its own, among the people in the order the photos came. Cards worth a look are marked (their sides \
          put together by the order the photos came, or their number unread); photos with no card \
          are named. Unless told not to, the photos are then moved into two folders inside the \
          folder: «Đã xếp» (laid out) and «Bỏ qua» (no card found, to do by hand). \
          Prints nothing. The OCR model is fetched the first time the person runs it from the \
          window (File > Xếp căn cước từ thư mục).",
    effects: &[
        Effect::Edit,
        Effect::ReadFiles,
        Effect::WriteFiles,
        Effect::LocalAi,
    ],
    featured: true,
};

pub struct CardFolder;

/// One photo's card, laid flat, with what was read off it.
struct Seen {
    ready: Ready,
    path: String,
    front: bool,
    /// Which side it is, known from its print; a card found by its edges
    /// alone is laid out by itself.
    known: bool,
    /// The twelve digits of the ID number.
    number: Option<String>,
}

/// The photos of `dir`, in the order of their names (a chat's downloads are
/// named by when they came).
fn photos(dir: &Path) -> Result<Vec<PathBuf>, CmdError> {
    let read = std::fs::read_dir(dir).map_err(|e| {
        CmdError::new(ErrorCode::NotFound, format!("{}: {e}", dir.display()))
            .vi(format!("Không mở được thư mục {}", dir.display()))
    })?;
    let mut out: Vec<PathBuf> = read
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| PHOTOS.contains(&e.to_ascii_lowercase().as_str()))
        })
        .collect();
    out.sort();
    Ok(out)
}

impl Command for CardFolder {
    type Params = CardFolderParams;
    type Output = CardFolderMade;

    fn meta(&self) -> &'static CommandMeta {
        &CARD_FOLDER
    }

    fn plan(
        &self,
        s: &mut Session<'_>,
        p: CardFolderParams,
    ) -> Result<Plan<CardFolderMade>, CmdError> {
        // The model is fetched only for the person at the window: an agent's
        // or a script's session may not reach the network.
        let fetch = s.source() == Source::Gui;
        if !fetch && ocr::model_path().is_none() {
            return Err(CmdError::new(
                ErrorCode::ModelMissing,
                "the OCR model is not on this machine: have the person run File > Xếp căn cước \
                 từ thư mục once in iAi, which fetches it",
            )
            .vi(
                "Máy chưa có model đọc chữ: mở iAi, chạy File ▸ Xếp căn cước từ thư mục một lần \
                 để app tự tải",
            ));
        }
        let files = photos(Path::new(&p.path))?;
        // Made here, not first from the pool threads (see `CardSheet::plan`).
        super::card_sheet::known();
        if files.is_empty() {
            return Err(CmdError::new(ErrorCode::NotFound, "no photo in the folder")
                .vi("Thư mục không có ảnh nào"));
        }
        if files.len() > MAX_PHOTOS {
            return Err(CmdError::new(
                ErrorCode::TooLarge,
                format!("{} photos; at most {MAX_PHOTOS} at a time", files.len()),
            )
            .vi(format!(
                "Thư mục có {} ảnh — nhiều quá, mỗi lần tối đa {MAX_PHOTOS} ảnh",
                files.len()
            )));
        }
        let (copies, per_page, gap_mm) = (
            p.copies.clamp(1, 20),
            p.per_page.clamp(1, 5),
            p.gap_mm.clamp(0.0, 30.0),
        );
        let (dir, sort_photos) = (PathBuf::from(&p.path), p.sort_photos);
        Ok(Plan::Job(Job {
            doc: None,
            label_vi: "Đang xếp căn cước từ thư mục".into(),
            work: Box::new(move |cx| {
                cx.progress(0.02, "Đang chuẩn bị model đọc chữ…");
                let model = if fetch {
                    ocr::ensure_model(&|f| cx.progress(0.02 + 0.03 * f, "Đang tải model đọc chữ…"))
                } else {
                    ocr::model_path().ok_or_else(|| "not on this machine".to_string())
                };
                let model = model.map_err(|e| {
                    CmdError::new(ErrorCode::ModelMissing, format!("OCR model: {e}"))
                        .vi(format!("Không tải được model đọc chữ: {e}"))
                })?;
                let reader = Mutex::new(LineReader::load(&model).map_err(|e| {
                    CmdError::new(ErrorCode::ModelMissing, e.clone())
                        .vi(format!("Không mở được model đọc chữ: {e}"))
                })?);
                let total = files.len();
                let done = AtomicUsize::new(0);
                let seen: Vec<Result<Vec<Seen>, String>> = files
                    .into_par_iter()
                    .map(|file| {
                        let path = file.display().to_string();
                        let made = if cx.cancelled() {
                            Err(path)
                        } else {
                            let cards = look_all(&path, &reader);
                            if cards.is_empty() {
                                Err(path)
                            } else {
                                Ok(cards)
                            }
                        };
                        let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                        cx.progress(
                            0.05 + 0.8 * n as f32 / total as f32,
                            format!("Đang đọc thẻ {n}/{total}…"),
                        );
                        made
                    })
                    .collect();
                cx.check_cancelled()?;
                // Each card with the place of its photo in the folder, for
                // the screenshots to fall in among the people where they came.
                let mut cards = Vec::new();
                let mut card_photo = Vec::new();
                let mut left_out = Vec::new();
                for (photo, s) in seen.into_iter().enumerate() {
                    match s {
                        Ok(s) => {
                            card_photo.extend(std::iter::repeat_n(photo, s.len()));
                            cards.extend(s);
                        }
                        Err(path) => left_out.push((photo, path)),
                    }
                }
                // A photo with no card that is a phone screenshot is laid out
                // whole rather than left out (16/11: a folder's VNeID
                // screenshots all went to «Bỏ qua»).
                cx.progress(0.86, "Đang xếp ảnh chụp màn hình căn cước điện tử…");
                let shot: Vec<(usize, String, Option<Ready>)> = left_out
                    .into_par_iter()
                    .map(|(photo, path)| {
                        let ready = is_screen(&path)
                            .then(|| {
                                make(Wanted {
                                    from: From::File(path.clone()),
                                    corners: None,
                                    turn: 0,
                                    screen: true,
                                })
                                .ok()
                            })
                            .flatten();
                        (photo, path, ready)
                    })
                    .collect();
                let mut screens: Vec<(usize, String, Ready)> = Vec::new();
                let mut left_out = Vec::new();
                for (photo, path, ready) in shot {
                    match ready {
                        Some(ready) => screens.push((photo, path, ready)),
                        None => left_out.push(path),
                    }
                }
                if cards.is_empty() && screens.is_empty() {
                    return Err(
                        CmdError::new(ErrorCode::NotFound, "no ID card in the folder")
                            .vi("Không thấy thẻ căn cước nào trong thư mục"),
                    );
                }
                cx.progress(0.88, "Đang ghép mặt trước với mặt sau…");
                let Paired {
                    mut people,
                    mut twice,
                } = pair(&cards);
                cx.progress(0.9, "Đang tự kiểm lại việc ghép…");
                let wrong = check(&cards, &people, &twice);
                // A card the check found left out wrongly is laid out after all.
                twice.retain(|i| {
                    let back = wrong.contains(i);
                    if back {
                        people.push(Person {
                            front: cards[*i].front.then_some(*i),
                            back: (!cards[*i].front).then_some(*i),
                            by_number: false,
                            number: cards[*i].number.clone(),
                        });
                    }
                    !back
                });
                // The last look: every card found is on the page or left out
                // as one sent twice. One neither (it should not happen) is
                // laid out by itself, marked, rather than lost.
                let placed = |i: usize| {
                    twice.contains(&i)
                        || people
                            .iter()
                            .any(|p| p.front == Some(i) || p.back == Some(i))
                };
                let lost: Vec<usize> = (0..cards.len()).filter(|&i| !placed(i)).collect();
                for &i in &lost {
                    people.push(Person {
                        front: cards[i].front.then_some(i),
                        back: (!cards[i].front).then_some(i),
                        by_number: false,
                        number: cards[i].number.clone(),
                    });
                }
                let wrong: Vec<usize> = wrong.into_iter().chain(lost).collect();
                let unread: Vec<String> = cards
                    .iter()
                    .filter(|c| c.number.is_none())
                    .map(|c| file_name(&c.path))
                    .collect();
                let alone: Vec<String> = people
                    .iter()
                    .filter(|p| p.front.is_none() || p.back.is_none())
                    .flat_map(|p| p.front.or(p.back))
                    .map(|i| file_name(&cards[i].path))
                    .collect();
                // A card read and paired by its number is as sure as its edges,
                // and so is one read and alone (its other side not sent); one
                // paired by the order of the photos, or unread and alone, is
                // worth a look, as is any the check found wrong. The last look,
                // again: a front left alone and a back left alone in the same
                // folder may well be one person's whose numbers read too far
                // apart. Both kinds left, every one of them is marked.
                let lone = |front: bool| {
                    people.iter().any(|p| {
                        p.front.is_some() != p.back.is_some() && p.front.is_some() == front
                    })
                };
                let suspect_lone = lone(true) && lone(false);
                for person in &people {
                    if suspect_lone && person.front.is_some() != person.back.is_some() {
                        for i in [person.front, person.back].into_iter().flatten() {
                            if let Some(cut) = cards[i].ready.cut.as_mut() {
                                cut.doubtful = true;
                            }
                        }
                    }
                    let guessed = !person.by_number
                        && ((person.front.is_some() && person.back.is_some())
                            || person.number.is_none());
                    for i in [person.front, person.back].into_iter().flatten() {
                        if (guessed || wrong.contains(&i))
                            && let Some(cut) = cards[i].ready.cut.as_mut()
                        {
                            cut.doubtful = true;
                        }
                    }
                }
                let by_number = people.iter().filter(|p| p.by_number).count();
                let twice: Vec<String> = twice.iter().map(|&i| file_name(&cards[i].path)).collect();
                // People and screenshots in the order their photos came; a
                // screenshot's side is laid after the cards' (`ready` below).
                let mut order: Vec<(usize, Option<&Person>, Option<usize>)> = people
                    .iter()
                    .map(|p| {
                        let first = [p.front, p.back]
                            .into_iter()
                            .flatten()
                            .map(|i| card_photo[i])
                            .min()
                            .unwrap_or(0);
                        (first, Some(p), None)
                    })
                    .chain(
                        screens
                            .iter()
                            .enumerate()
                            .map(|(k, (photo, _, _))| (*photo, None, Some(cards.len() + k))),
                    )
                    .collect();
                order.sort_by_key(|(first, _, _)| *first);
                let mut rows = Vec::new();
                for (item, (_, person, screen)) in order.into_iter().enumerate() {
                    for copy in 1..=copies {
                        rows.push(Row {
                            item,
                            copy,
                            front: person.and_then(|p| p.front),
                            back: person.and_then(|p| p.back),
                            screen,
                            label: person.and_then(|p| p.number.clone()),
                        });
                    }
                }
                let pages_wanted = rows.len().div_ceil(per_page as usize);
                if pages_wanted > MAX_PAGES {
                    return Err(CmdError::new(
                        ErrorCode::TooLarge,
                        format!("{pages_wanted} pages; at most {MAX_PAGES} in one document"),
                    )
                    .vi(format!(
                        "Cần {pages_wanted} trang A4 — nhiều quá, mỗi tài liệu tối đa \
                         {MAX_PAGES} trang"
                    )));
                }
                // The photos looked at go out of the way: those laid out into
                // one folder, those left out into another, so what is left to
                // do by hand is found at once among hundreds (02/11). The
                // cards keep the photo where it went, for "Sửa góc thẻ".
                let (photo_count, card_count) = (total, cards.len());
                let skipped: Vec<String> = left_out.iter().map(|p| file_name(p)).collect();
                let (mut done_folder, mut left_folder) = (None, None);
                if sort_photos {
                    cx.progress(0.91, "Đang gom ảnh vào thư mục «Đã xếp» / «Bỏ qua»…");
                    let mut laid: Vec<String> = cards
                        .iter()
                        .map(|c| c.path.clone())
                        .chain(screens.iter().map(|(_, path, _)| path.clone()))
                        .collect();
                    laid.sort_unstable();
                    laid.dedup();
                    let moved = move_into(&dir.join(DONE_FOLDER), &laid);
                    if !moved.is_empty() {
                        done_folder = Some(dir.join(DONE_FOLDER).display().to_string());
                    }
                    for card in &mut cards {
                        if let Some(to) = moved.get(&card.path) {
                            card.path = to.clone();
                            if let Some(cut) = card.ready.cut.as_mut() {
                                cut.path = to.clone();
                            }
                            if let Some(found) = card.ready.found.as_mut() {
                                found.path = to.clone();
                            }
                        }
                    }
                    if !move_into(&dir.join(LEFT_FOLDER), &left_out).is_empty() {
                        left_folder = Some(dir.join(LEFT_FOLDER).display().to_string());
                    }
                }
                cx.progress(0.92, "Đang xếp trang…");
                let screen_names: Vec<String> =
                    screens.iter().map(|(_, path, _)| file_name(path)).collect();
                let ready: Vec<Ready> = cards
                    .into_iter()
                    .map(|c| c.ready)
                    .chain(screens.into_iter().map(|(_, _, ready)| ready))
                    .collect();
                let sheets = pages(&rows, &ready, per_page, gap_mm);
                let found = ready.iter().filter_map(|r| r.found.clone()).collect();
                let unsure = ready
                    .iter()
                    .filter_map(|r| r.cut.as_ref())
                    .filter(|c| c.doubtful)
                    .map(|c| file_name(&c.path))
                    .collect();
                let (row_count, count) = (rows.len(), people.len());
                Ok(Box::new(move |s: &mut Session<'_>| {
                    let sheet = open(s, sheets, row_count, found, unsure)?;
                    Ok(CardFolderMade {
                        sheet,
                        people: count,
                        alone,
                        unread,
                        skipped,
                        screens: screen_names,
                        twice,
                        by_number,
                        photos: photo_count,
                        cards: card_count,
                        done_folder,
                        left_folder,
                    })
                }) as Apply<CardFolderMade>)
            }),
        }))
    }
}

/// The cards of the photo `path`, laid flat and read: one mostly, each of
/// them when the photo holds several (two cards shot side by side gave one
/// and left the other out, 02/11); none when no ID card is there.
fn look_all(path: &str, reader: &Mutex<LineReader>) -> Vec<Seen> {
    let Some(first) = look(path, reader) else {
        return Vec::new();
    };
    let mut cards = vec![first];
    while cards.len() < MOST_IN_A_PHOTO {
        let covered: Vec<[(f32, f32); 4]> = cards
            .iter()
            .filter_map(|c| c.ready.cut.as_ref().map(|cut| cut.corners))
            .collect();
        let Some(ready) = super::card_sheet::another_by_print(path, &covered) else {
            break;
        };
        let kind = ready
            .cut
            .as_ref()
            .map(|c| c.kind.clone())
            .unwrap_or_default();
        let number = read_card(&ready.image, &kind, reader);
        cards.push(Seen {
            ready,
            path: path.to_string(),
            front: !kind.starts_with("back"),
            known: true,
            number,
        });
    }
    cards
}

/// Whether the photo `path` is shaped as a phone screenshot.
fn is_screen(path: &str) -> bool {
    image::image_dimensions(path).is_ok_and(|(w, h)| screen_shaped(w, h))
}

fn screen_shaped(w: u32, h: u32) -> bool {
    w > 0 && h as f32 >= SCREEN_TALL * w as f32
}

/// Move the photos `paths` into `folder` (made when need be), a name taken
/// already given a number. Returns where each one moved to; one that could
/// not be moved stays where it was.
fn move_into(folder: &Path, paths: &[String]) -> std::collections::HashMap<String, String> {
    let mut moved = std::collections::HashMap::new();
    if paths.is_empty() || std::fs::create_dir_all(folder).is_err() {
        return moved;
    }
    for path in paths {
        let from = Path::new(path);
        let (Some(stem), ext) = (
            from.file_stem().and_then(|s| s.to_str()),
            from.extension().and_then(|e| e.to_str()),
        ) else {
            continue;
        };
        let named = |n: u32| {
            let base = if n == 0 {
                stem.to_string()
            } else {
                format!("{stem} ({n})")
            };
            folder.join(match ext {
                Some(ext) => format!("{base}.{ext}"),
                None => base,
            })
        };
        let Some(to) = (0..1000).map(named).find(|p| !p.exists()) else {
            continue;
        };
        if std::fs::rename(from, &to).is_ok() {
            moved.insert(path.clone(), to.display().to_string());
        }
    }
    moved
}

/// The card of the photo `path`, laid flat and read; none when no ID card
/// of a known kind is there.
fn look(path: &str, reader: &Mutex<LineReader>) -> Option<Seen> {
    let Ok(mut ready) = make(Wanted {
        from: From::File(path.to_string()),
        corners: None,
        turn: 0,
        screen: false,
    }) else {
        // No card's edges in it at all: it may be one cut to the card.
        return whole_card(path, reader);
    };
    let kind = ready
        .cut
        .as_ref()
        .map(|c| c.kind.clone())
        .unwrap_or_default();
    let front = kind.starts_with("front");
    let known = front || kind.starts_with("back");
    if !known {
        // Its print not recognised: which side it is, and which way up, told
        // by what reads on it (a card already cut close to its edges, a
        // photocopy, a kind not among the prints), whatever its edges. 03/11:
        // a light card on a light ground (edges unclear) and one cut close
        // to its edges were left out unread.
        if let Some((front, number)) = read_unknown(&mut ready, reader) {
            read_as_known(&mut ready);
            return Some(Seen {
                ready,
                path: path.to_string(),
                front,
                known: true,
                number: Some(number),
            });
        }
        if let Some(seen) = whole_card(path, reader) {
            return Some(seen);
        }
        // Nothing read: a card all the same when its edges are clear, laid
        // out alone and marked, rather than left out unseen.
        let clear = ready
            .found
            .as_ref()
            .and_then(|f| f.found)
            .is_some_and(|score| score >= CLEAR_EDGES);
        if !clear {
            return None;
        }
    }
    let number = known
        .then(|| read_card(&ready.image, &kind, reader))
        .flatten();
    Some(Seen {
        ready,
        path: path.to_string(),
        front: !kind.starts_with("back"),
        known,
        number,
    })
}

/// A card whose print was not recognised, read after all: which side it is
/// and which way up are known from what read, so it is worth a look only
/// when its edges were unclear (02/11: backs paired by their number came
/// out marked).
fn read_as_known(ready: &mut Ready) {
    let unclear = ready
        .found
        .as_ref()
        .and_then(|f| f.found)
        .is_some_and(|score| score < super::card_sheet::UNSURE);
    if let Some(cut) = ready.cut.as_mut() {
        cut.doubtful = unclear;
    }
}

/// A photo cut to the card already (no edge of the card in it, the edges
/// found, if any, of something on it: its chip): the whole photo the card,
/// when its number reads.
fn whole_card(path: &str, reader: &Mutex<LineReader>) -> Option<Seen> {
    let mut whole = whole_photo(path)?;
    let (front, number) = read_unknown(&mut whole, reader)?;
    read_as_known(&mut whole);
    Some(Seen {
        ready: whole,
        path: path.to_string(),
        front,
        known: true,
        number: Some(number),
    })
}

/// The photo `path` laid flat whole as a card, when it is of a card's
/// shape, lying.
fn whole_photo(path: &str) -> Option<Ready> {
    let photo = super::card_sheet::read(path).ok()?;
    let (w, h) = (photo.width as f32, photo.height as f32);
    if ((w / h) / (CARD_MM.0 / CARD_MM.1) - 1.0).abs() > 0.06 {
        return None;
    }
    make(Wanted {
        from: From::File(path.to_string()),
        corners: Some([(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)]),
        turn: 0,
        screen: false,
    })
    .ok()
}

/// A card whose print was not recognised read as either side, either way
/// up: which side it is and its number when one reads, the card turned
/// upright.
fn read_unknown(ready: &mut Ready, reader: &Mutex<LineReader>) -> Option<(bool, String)> {
    for turn in [0, 180] {
        let image = turned(ready.image.clone(), turn);
        let read = ["back", "front-2021", "front-2024"]
            .iter()
            .find_map(|kind| {
                read_card(&image, kind, reader).map(|number| (kind.starts_with("front"), number))
            });
        if let Some(read) = read {
            ready.image = image;
            if let Some(cut) = ready.cut.as_mut() {
                cut.turn = (cut.turn + turn) % 360;
            }
            return Some(read);
        }
    }
    None
}

/// Where the number is on each kind, in millimetres from the top-left of
/// the card upright, with room for cards not printed quite in one place.
fn number_band(kind: &str) -> (f32, f32, f32, f32) {
    match kind {
        "front-2021" => (30.0, 18.0, 74.0, 30.0),
        "front-2024" => (20.0, 22.0, 66.0, 32.0),
        // The back's machine-readable lines.
        _ => (1.0, 33.0, 85.0, 54.0),
    }
}

/// The card's ID number, its twelve digits.
pub(super) fn read_card(
    card: &image::RgbaImage,
    kind: &str,
    reader: &Mutex<LineReader>,
) -> Option<String> {
    let per_mm = card.width() as f32 / CARD_MM.0;
    let (x0, y0, x1, y1) = number_band(kind);
    let (bx, by) = ((x0 * per_mm) as u32, (y0 * per_mm) as u32);
    let (bw, bh) = (
        ((x1 - x0) * per_mm) as u32,
        ((y1 - y0) * per_mm).min(card.height() as f32 - by as f32) as u32,
    );
    let band = image::imageops::crop_imm(card, bx, by, bw, bh).to_image();
    // The lines as the ink shows them; nothing read, the lines parted more
    // finely (a busy background between them, or a blurred photo, runs
    // them together into one).
    [None, Some(LINE_PITCH_MM * per_mm)]
        .into_iter()
        .find_map(|finer| {
            let lines: Vec<String> = text_lines(&band, finer)
                .into_iter()
                .filter_map(|strip| {
                    let rgb = image::DynamicImage::ImageRgba8(strip).to_rgb8();
                    let (w, h) = rgb.dimensions();
                    let mut reader = reader.lock().ok()?;
                    reader
                        .read(rgb.as_raw(), w as usize, h as usize)
                        .ok()
                        .map(|(text, _)| text)
                })
                .collect();
            number_in(kind, &lines)
        })
}

/// The ID number among the lines read off a card of `kind`.
fn number_in(kind: &str, lines: &[String]) -> Option<String> {
    if kind.starts_with("front") {
        lines.iter().find_map(|line| {
            let digits: String = line.chars().filter(char::is_ascii_digit).collect();
            (digits.len() >= 12).then(|| digits[digits.len() - 12..].to_string())
        })
    } else {
        machine_lines(lines)
    }
}

/// The lines of print in `band`, a strip each with a little room about it:
/// rows with ink in them, found by Otsu's threshold. `finer`, a line's
/// pitch in pixels: a row is inked only well above the band's least inked
/// rows, and a run of rows as tall as several lines is cut into lines.
pub(super) fn text_lines(band: &image::RgbaImage, finer: Option<f32>) -> Vec<image::RgbaImage> {
    let (w, h) = band.dimensions();
    if w < 8 || h < 8 {
        return Vec::new();
    }
    let grey: Vec<u8> = band
        .pixels()
        .map(|p| ((p[0] as u32 * 77 + p[1] as u32 * 150 + p[2] as u32 * 29) >> 8) as u8)
        .collect();
    let mut histogram = [0u32; 256];
    for &v in &grey {
        histogram[v as usize] += 1;
    }
    let threshold = otsu(&histogram, grey.len() as u32);
    let ink: Vec<f32> = (0..h as usize)
        .map(|y| {
            let row = &grey[y * w as usize..(y + 1) * w as usize];
            row.iter().filter(|&&v| v <= threshold).count() as f32 / w as f32
        })
        .collect();
    let least = match finer {
        Some(_) => {
            let mut sorted = ink.clone();
            sorted.sort_by(f32::total_cmp);
            let (low, high) = (sorted[sorted.len() / 10], sorted[sorted.len() * 9 / 10]);
            (low + 0.4 * (high - low)).max(0.06)
        }
        None => 0.06,
    };
    let strip = |a: usize, b: usize| {
        let pad = ((b - a) / 4).max(3);
        let top = a.saturating_sub(pad);
        let bottom = (b + pad).min(h as usize);
        image::imageops::crop_imm(band, 0, top as u32, w, (bottom - top) as u32).to_image()
    };
    let inked: Vec<bool> = ink
        .iter()
        .map(|&v| v > least)
        .chain(std::iter::once(false))
        .collect();
    let mut out = Vec::new();
    let mut start = None;
    for (y, &on) in inked.iter().enumerate() {
        match (on, start) {
            (true, None) => start = Some(y),
            (false, Some(a)) => {
                if y - a >= 8 {
                    let lines = finer
                        .map(|pitch| ((y - a) as f32 / pitch.max(1.0)).round().max(1.0) as usize)
                        .filter(|&n| n > 1)
                        .unwrap_or(1);
                    for i in 0..lines {
                        let (from, to) = (a + (y - a) * i / lines, a + (y - a) * (i + 1) / lines);
                        out.push(strip(from, to));
                    }
                }
                start = None;
            }
            _ => {}
        }
    }
    out
}

/// The grey level that best parts ink from paper (Otsu, 1979).
fn otsu(histogram: &[u32; 256], count: u32) -> u8 {
    let total: f64 = histogram
        .iter()
        .enumerate()
        .map(|(v, &n)| v as f64 * n as f64)
        .sum();
    let (mut below, mut sum_below, mut best, mut at) = (0f64, 0f64, 0f64, 128u8);
    for (v, &n) in histogram.iter().enumerate() {
        below += n as f64;
        if below == 0.0 {
            continue;
        }
        let above = count as f64 - below;
        if above == 0.0 {
            break;
        }
        sum_below += v as f64 * n as f64;
        let (m0, m1) = (sum_below / below, (total - sum_below) / above);
        let between = below * above * (m0 - m1) * (m0 - m1);
        if between > best {
            best = between;
            at = v as u8;
        }
    }
    at
}

/// The ID number off a back's machine-readable lines: the first line is
/// `IDVNM`, the document number (the ID number's last nine digits) and its
/// check digit, then the ID number. The nine digits are on the line twice:
/// read alike both times, they are read right. `IDVNM` not read (the card's
/// edge out of the photo), the two alike and the check digit right.
fn machine_lines(lines: &[String]) -> Option<String> {
    lines.iter().find_map(|line| {
        let line: String = line
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_uppercase();
        let chars: Vec<char> = line.chars().collect();
        let after = line.find("IDVNM").and_then(|at| {
            let rest: Vec<char> = line[at + 5..].chars().collect();
            let digits = |from: usize, n: usize| -> Option<String> {
                let s: String = rest.get(from..from + n)?.iter().collect();
                s.chars().all(|c| c.is_ascii_digit()).then_some(s)
            };
            let (document, id) = (digits(0, 9)?, digits(10, 12)?);
            id.ends_with(&document).then_some(id)
        });
        after.or_else(|| chars.windows(22).find_map(checked))
    })
}

/// The ID number of 22 characters of a machine-readable line: the document
/// number, its check digit, the ID number ending in the document number.
fn checked(w: &[char]) -> Option<String> {
    if !w.iter().all(char::is_ascii_digit) {
        return None;
    }
    let digit = |c: &char| c.to_digit(10).unwrap_or(0);
    // ICAO 9303: the digits weighed 7, 3, 1 in turn, the sum's last digit.
    let sum: u32 = w[..9]
        .iter()
        .zip([7, 3, 1].iter().cycle())
        .map(|(c, weight)| digit(c) * weight)
        .sum();
    let (document, id): (String, String) = (w[..9].iter().collect(), w[10..].iter().collect());
    (sum % 10 == digit(&w[9]) && id.ends_with(&document)).then_some(id)
}

/// One person: a front and its back (indices into the cards), or one side
/// alone, and how they were put together.
#[derive(Debug, PartialEq)]
struct Person {
    front: Option<usize>,
    back: Option<usize>,
    /// Both sides carry the same number, read.
    by_number: bool,
    /// Its ID number, read off either side.
    number: Option<String>,
}

/// What `pair` made of the cards.
struct Paired {
    people: Vec<Person>,
    /// Photos of a card already laid out (sent twice, or taken again).
    twice: Vec<usize>,
}

/// Fronts and backs put together: by the number both carry (of a number's
/// photos, the front and back sent nearest each other; the others are the
/// card again); what is left, a front with the back next to it among the
/// photos (sent one after the other); the rest alone, a card whose number
/// is already laid out left out. In the order the people's first photo
/// came.
fn pair(cards: &[Seen]) -> Paired {
    let n = cards.len();
    let mut taken = vec![false; n];
    let mut twice = Vec::new();
    let mut people: Vec<(usize, Person)> = Vec::new();
    let mut numbers: Vec<&str> = cards.iter().filter_map(|c| c.number.as_deref()).collect();
    numbers.sort_unstable();
    numbers.dedup();
    for number in numbers {
        let of: Vec<usize> = (0..n)
            .filter(|&i| cards[i].number.as_deref() == Some(number))
            .collect();
        let nearest = of
            .iter()
            .filter(|&&f| cards[f].front)
            .flat_map(|&f| {
                of.iter()
                    .filter(|&&b| !cards[b].front)
                    .map(move |&b| (f, b))
            })
            .min_by_key(|&(f, b)| f.abs_diff(b));
        let Some((f, b)) = nearest else {
            continue;
        };
        for &i in &of {
            taken[i] = true;
            if i != f && i != b {
                twice.push(i);
            }
        }
        people.push((
            f.min(b),
            Person {
                front: Some(f),
                back: Some(b),
                by_number: true,
                number: Some(number.to_string()),
            },
        ));
    }
    // Then a front and a back whose numbers differ in a digit or a few: one
    // of them read wrong (a front's twelve digits carry no check), not two
    // people. 02/11: a back sent last of the folder stood alone pages away
    // from its front. The closest numbers first, then the photos nearest
    // each other; the back's number (checked) is kept.
    let mut near: Vec<(usize, usize, usize, usize)> = Vec::new();
    let left = |i: usize, front: bool, taken: &[bool]| {
        !taken[i] && cards[i].known && cards[i].front == front
    };
    for f in (0..n).filter(|&i| left(i, true, &taken)) {
        for b in (0..n).filter(|&i| left(i, false, &taken)) {
            if let Some(d) = misread_apart(&cards[f], &cards[b])
                && d <= NEAR_DIGITS
            {
                near.push((d, f.abs_diff(b), f, b));
            }
        }
    }
    near.sort_unstable();
    for (_, _, f, b) in near {
        if taken[f] || taken[b] {
            continue;
        }
        taken[f] = true;
        taken[b] = true;
        people.push((
            f.min(b),
            Person {
                front: Some(f),
                back: Some(b),
                by_number: false,
                number: cards[b].number.clone(),
            },
        ));
    }
    // The numbers laid out; a card of one of them again is the card again.
    let mut laid: std::collections::HashSet<&str> = people
        .iter()
        .flat_map(|(_, p)| [p.front, p.back])
        .flatten()
        .filter_map(|i| cards[i].number.as_deref())
        .collect();
    let again = |c: &Seen, laid: &std::collections::HashSet<&str>| {
        c.number.as_deref().is_some_and(|x| laid.contains(x))
    };
    let mut alone = Vec::new();
    let mut i = 0;
    while i < n {
        if taken[i] {
            i += 1;
            continue;
        }
        if again(&cards[i], &laid) {
            taken[i] = true;
            twice.push(i);
            i += 1;
            continue;
        }
        let next = (i + 1..n).find(|&j| !taken[j]);
        match next {
            Some(j)
                if cards[i].known
                    && cards[j].known
                    && cards[i].front != cards[j].front
                    && !both_read_apart(&cards[i], &cards[j])
                    && !again(&cards[j], &laid) =>
            {
                let (f, b) = if cards[i].front { (i, j) } else { (j, i) };
                taken[i] = true;
                taken[j] = true;
                laid.extend(
                    [&cards[f], &cards[b]]
                        .iter()
                        .filter_map(|c| c.number.as_deref()),
                );
                people.push((
                    i,
                    Person {
                        front: Some(f),
                        back: Some(b),
                        by_number: false,
                        number: cards[f].number.clone().or_else(|| cards[b].number.clone()),
                    },
                ));
                i = j + 1;
            }
            _ => {
                taken[i] = true;
                alone.push(i);
                i += 1;
            }
        }
    }
    for i in alone {
        let c = &cards[i];
        if c.number
            .as_deref()
            .is_some_and(|number| !laid.insert(number))
        {
            twice.push(i);
            continue;
        }
        people.push((
            i,
            Person {
                front: c.front.then_some(i),
                back: (!c.front).then_some(i),
                by_number: false,
                number: c.number.clone(),
            },
        ));
    }
    people.sort_by_key(|(first, _)| *first);
    twice.sort_unstable();
    Paired {
        people: people.into_iter().map(|(_, p)| p).collect(),
        twice,
    }
}

/// The pairing looked over before anything is laid out: every card once,
/// a front beside a back of its own number, no number laid out twice, no
/// card of a number left out but for a card of it laid out. The cards of
/// anything wrong (none, unless `pair` is): marked to be looked at.
fn check(cards: &[Seen], people: &[Person], twice: &[usize]) -> Vec<usize> {
    let mut wrong = Vec::new();
    let mut seen = vec![0u32; cards.len()];
    for i in people
        .iter()
        .flat_map(|p| [p.front, p.back])
        .flatten()
        .chain(twice.iter().copied())
    {
        seen[i] += 1;
    }
    wrong.extend((0..cards.len()).filter(|&i| seen[i] != 1));
    let mut laid: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    let sides = |p: &Person| -> Vec<usize> { [p.front, p.back].into_iter().flatten().collect() };
    let number = |i: Option<usize>| i.and_then(|i| cards[i].number.as_deref());
    for (at, p) in people.iter().enumerate() {
        if p.front.is_some_and(|f| !cards[f].front) || p.back.is_some_and(|b| cards[b].front) {
            wrong.extend(sides(p));
        }
        if let (Some(x), Some(y)) = (number(p.front), number(p.back))
            && x != y
        {
            wrong.extend(sides(p));
        }
        for x in [number(p.front), number(p.back)].into_iter().flatten() {
            if laid.insert(x, at).is_some_and(|other| other != at) {
                wrong.extend(sides(p));
            }
        }
    }
    for &i in twice {
        if !cards[i]
            .number
            .as_deref()
            .is_some_and(|x| laid.contains_key(x))
        {
            wrong.push(i);
        }
    }
    wrong.sort_unstable();
    wrong.dedup();
    wrong
}

/// In how many places two cards' numbers differ, both read and as long,
/// when they end in the same serial (`SERIAL_DIGITS`): what a misreading
/// makes of one number, not two people's.
fn misread_apart(a: &Seen, b: &Seen) -> Option<usize> {
    let (x, y) = (a.number.as_deref()?, b.number.as_deref()?);
    let serial = x.len().checked_sub(SERIAL_DIGITS)?;
    (x.len() == y.len() && x[serial..] == y[serial..])
        .then(|| x.chars().zip(y.chars()).filter(|(p, q)| p != q).count())
}

/// Whether two cards' numbers are both read and differ: not one person's.
fn both_read_apart(a: &Seen, b: &Seen) -> bool {
    matches!((&a.number, &b.number), (Some(x), Some(y)) if x != y)
}

#[cfg(test)]
mod tests;
