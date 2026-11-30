//! ID photos of several people at once (`id_photo.batch`): each portrait
//! made into an ID photo as "Làm ảnh thẻ" makes it, then all of them laid out
//! together on photo paper, each person printed as many times as asked.
//!
//! A person may be printed in several sizes (three 3×4 and one 4×6): the ID
//! photo is made once, as wide as the widest size asks (every size frames
//! the eyes and chin alike, only the width differs), and each size cut from
//! it. The sizes share the sheets, row by row, so that fixing a print of the
//! person (`print.photo_put`) fixes every print of them, of every size.

use std::path::Path;

use iai_engine::{
    Apply, CmdError, Command, CommandMeta, Effect, ErrorCode, Job, Plan, Session, Validate,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::impose::{BackdropColour, PaperSize, PhotoSize, Print, Stamp, sheet_canvas, stamp};
use crate::core::canvas::Canvas;
use crate::core::id_photo::{self, IdPhotoOptions, Nudge};
use crate::core::imposition::{self, Backdrop, Paper, PhotoKind, SheetOptions};
use crate::core::select_subject::SelectSubjectModel;

const SEGMENT_MODEL: SelectSubjectModel = SelectSubjectModel::BiRefNetTiny;
/// What a print of an ID photo sheet is called in its layer's source.
pub(super) const ID_PHOTO: &str = "id-photo";
/// The most sheets one call lays out, as "Xếp ảnh in" allows a folder.
const MAX_SHEETS: usize = 24;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BatchParams {
    /// A portrait of each person, and how many prints of them.
    #[schemars(length(min = 1, max = 40))]
    pub items: Vec<Portrait>,
    /// "3x4" (cut 2.8×3.8 cm), "2x3", "4x6", "33x48" (3.3×4.8 cm),
    /// "35x45" (3.5×4.5 cm) or "5x5": the size of each item's `copies`.
    #[serde(default = "size_3x4")]
    pub size: PhotoSize,
    /// Prints of other sizes every person gets too, from the same photo, on
    /// the same sheets: three 3x4 and one 4x6 a person is `size` "3x4",
    /// `copies` 3 and `extra` [{"size": "4x6", "copies": 1}]. One call, one
    /// document: never a call per size.
    #[serde(default)]
    #[schemars(length(max = 4))]
    pub extra: Vec<Extra>,
    #[serde(default = "white")]
    pub backdrop: BackdropColour,
    /// "10x15" or "13x18"; when left out, 13x18 if any print is 4x6, else
    /// 10x15.
    pub paper: Option<PaperSize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Portrait {
    #[schemars(length(min = 1, max = 4096))]
    pub path: String,
    #[schemars(range(min = 1, max = 20))]
    pub copies: u32,
    /// What the person's prints are called on the sheet; the file's name
    /// when left out.
    #[schemars(length(min = 1, max = 120))]
    pub name: Option<String>,
    /// This person's prints of other sizes, in place of the call's `extra`
    /// ([] for none).
    #[schemars(length(max = 4))]
    pub extra: Option<Vec<Extra>>,
}

/// Prints of one more size.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Extra {
    pub size: PhotoSize,
    #[schemars(range(min = 1, max = 20))]
    pub copies: u32,
}

fn size_3x4() -> PhotoSize {
    PhotoSize::Id3x4
}

fn white() -> BackdropColour {
    BackdropColour::White
}

impl Validate for BatchParams {
    fn validate(&self) -> Result<(), CmdError> {
        let in_range = |copies: u32| (1..=20).contains(&copies);
        if let Some(i) = self.items.iter().position(|p| !in_range(p.copies)) {
            return Err(CmdError::bad_param(
                &format!("items[{i}].copies"),
                "1 to 20",
            ));
        }
        if self.extra.iter().any(|e| !in_range(e.copies)) {
            return Err(CmdError::bad_param("extra[].copies", "1 to 20"));
        }
        if let Some(i) = self.items.iter().position(|p| {
            p.extra
                .as_ref()
                .is_some_and(|extra| extra.iter().any(|e| !in_range(e.copies)))
        }) {
            return Err(CmdError::bad_param(
                &format!("items[{i}].extra[].copies"),
                "1 to 20",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Person {
    pub path: String,
    pub name: String,
    pub copies: u32,
    /// Prints of other sizes.
    pub extra: Vec<Extra>,
    /// Remarks: several faces, too little room, a small photo…
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Failed {
    pub path: String,
    pub why: String,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BatchMade {
    /// The new document, a page per sheet of paper.
    pub doc: u32,
    pub sheets: usize,
    pub prints: usize,
    /// Cells of the last sheet left blank (one size only).
    pub spare_cells: usize,
    pub people: Vec<Person>,
    /// Portraits no ID photo could be made of (no face found…): left out.
    pub failed: Vec<Failed>,
}

static BATCH: CommandMeta = CommandMeta {
    id: "id_photo.batch",
    label_vi: "Làm ảnh thẻ nhiều người",
    label_en: "ID Photos for Several People",
    doc: "Make an ID photo of each portrait (as `id_photo.make` does: framed from the eyes and \
          chin, levelled, cut out onto white or blue, local AI models) and lay them all out on \
          10x15 or 13x18 cm photo paper with cutting marks, each person `copies` times, side \
          by side. Several sizes a person (3x4 and 4x6): `extra`, in this one call — the sizes \
          share 13x18 sheets and one photo, so fixing a person fixes all their prints. Opens \
          one new document, a page per sheet; then stop: the person looks it over (each \
          print fixed from its right-click menu, `print.photo_put`) and prints it; \
          `export.pdf` only when asked. A portrait without a face is left out and said.",
    effects: &[Effect::Edit, Effect::LocalAi, Effect::ReadFiles],
    featured: true,
};

pub struct IdPhotoBatch;

fn file_name(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

/// The ID photo made of the portrait at `path`, flat on its backdrop.
fn make(
    path: &str,
    options: &IdPhotoOptions,
    report: &(dyn Fn(String) + Sync),
) -> Result<(image::RgbaImage, Vec<String>), String> {
    let mut canvas: Canvas = crate::formats::FormatRegistry::new().import(Path::new(path))?;
    if canvas.is_cmyk() {
        return Err("chưa hỗ trợ ảnh CMYK".to_string());
    }
    canvas.ensure_pixels();
    let (w, h) = (canvas.width, canvas.height);
    let pixels = canvas.pixels.clone();
    let mut segment = |px: &[u8], sw: u32, sh: u32| {
        crate::core::select_subject::segment_kept(SEGMENT_MODEL, px, sw, sh, &|| {})
            .map(|(mask, _)| mask)
    };
    let found = id_photo::analyse(&pixels, w, h, None, options.cut_out, &mut segment, report)?;
    let plan = id_photo::plan(&pixels, &found, options, Nudge::default(), report)?;
    if plan.frame.is_none() {
        return Err("không tìm thấy khuôn mặt".to_string());
    }
    let notes = plan.notes.clone();
    let enlarged = plan.frame.as_ref().map_or(1.0, |frame| {
        id_photo::print_px(plan.size).0 as f32 / frame.width.max(1.0)
    });
    id_photo::apply(&mut canvas, plan)?;
    id_photo::retouch(
        &mut canvas,
        &crate::core::portrait::PortraitSettings::default(),
        enlarged,
        report,
    );
    let (w, h) = (canvas.width, canvas.height);
    let photo = image::RgbaImage::from_raw(w, h, canvas.flatten_for_export())
        .ok_or_else(|| "ảnh rỗng".to_string())?;
    Ok((photo, notes))
}

/// The size, of `sizes`, whose photo is widest for its height: the photo
/// every other size is cut from.
fn widest(sizes: &[PhotoKind]) -> PhotoKind {
    let aspect = |k: &PhotoKind| {
        let (w, h) = id_photo::print_px(*k);
        w as f32 / h.max(1) as f32
    };
    sizes
        .iter()
        .copied()
        .max_by(|a, b| aspect(a).total_cmp(&aspect(b)))
        .unwrap_or(PhotoKind::Id3x4)
}

/// A person asked for: the portrait, its name, and how many prints of each
/// size (the call's `size` first).
struct Asked {
    path: String,
    name: String,
    copies: u32,
    extra: Vec<Extra>,
    orders: Vec<(PhotoKind, u32)>,
}

/// One print: whose, of what size, and what its layer is called.
struct OnePrint {
    person: usize,
    kind: PhotoKind,
    name: String,
}

/// Every print of `people`, a person's together, each size's in a run.
fn prints_of(people: &[(&str, &[(PhotoKind, u32)])]) -> Vec<OnePrint> {
    let sizes = people
        .iter()
        .flat_map(|(_, orders)| orders.iter().map(|o| o.0))
        .fold(Vec::new(), |mut all, k| {
            if !all.contains(&k) {
                all.push(k);
            }
            all
        });
    let several = sizes.len() > 1;
    people
        .iter()
        .enumerate()
        .flat_map(|(person, (name, orders))| {
            orders.iter().flat_map(move |&(kind, copies)| {
                (1..=copies).map(move |copy| {
                    let base = if several {
                        format!("{name} {}", kind.label())
                    } else {
                        (*name).to_string()
                    };
                    let name = match copy {
                        1 => base,
                        c => format!("{base} ({c})"),
                    };
                    OnePrint { person, kind, name }
                })
            })
        })
        .collect()
}

/// Where every print goes: per sheet, (print, top-left, sideways). One size
/// fills its grid as "Xếp ảnh in" does, a person's prints side by side;
/// several share the sheets row by row ([`imposition::rows`]). `None` when
/// a size does not fit on the paper.
fn arrange(
    paper: Paper,
    gap: u32,
    prints: &[OnePrint],
    copies: &[u32],
) -> Option<Vec<Vec<imposition::Placed>>> {
    let kind = prints.first()?.kind;
    if prints.iter().any(|p| p.kind != kind) {
        let kinds: Vec<PhotoKind> = prints.iter().map(|p| p.kind).collect();
        return imposition::rows(paper, gap, &kinds);
    }
    let layout = imposition::layout(paper, kind, gap);
    let per_sheet = layout.placements.len();
    if per_sheet == 0 {
        return None;
    }
    let same = copies.iter().all(|&c| Some(&c) == copies.first());
    let order = match (same, copies.first()) {
        (true, Some(&c)) => imposition::fill_order(&layout, c as usize),
        _ => (0..per_sheet).collect(),
    };
    let sheets = (0..prints.len())
        .collect::<Vec<_>>()
        .chunks(per_sheet)
        .map(|on_sheet| {
            on_sheet
                .iter()
                .zip(&order)
                .filter_map(|(&print, &cell)| {
                    Some(imposition::Placed {
                        print,
                        at: *layout.placements.get(cell)?,
                        rotated: layout.rotated,
                    })
                })
                .collect()
        })
        .collect();
    Some(sheets)
}

fn too_many(sheets: usize) -> CmdError {
    CmdError::new(
        ErrorCode::TooLarge,
        format!("{sheets} sheets asked; at most {MAX_SHEETS} at a time"),
    )
    .vi(format!(
        "Cần {sheets} tờ — nhiều quá, mỗi lần tối đa {MAX_SHEETS} tờ"
    ))
}

fn nothing_fits() -> CmdError {
    CmdError::new(ErrorCode::NotEnabled, "nothing fits on the paper")
        .vi("Không xếp được ảnh lên giấy này")
}

impl Command for IdPhotoBatch {
    type Params = BatchParams;
    type Output = BatchMade;

    fn meta(&self) -> &'static CommandMeta {
        &BATCH
    }

    fn plan(&self, _: &mut Session<'_>, p: BatchParams) -> Result<Plan<BatchMade>, CmdError> {
        if !SEGMENT_MODEL.is_installed() {
            return Err(iai_engine::cmds::ai::model_missing(SEGMENT_MODEL));
        }
        let main = p.size.core();
        let people: Vec<Asked> = p
            .items
            .into_iter()
            .map(|it| {
                let name = it.name.unwrap_or_else(|| file_name(&it.path));
                let copies = it.copies.clamp(1, 20);
                let extra = it.extra.unwrap_or_else(|| p.extra.clone());
                let mut orders: Vec<(PhotoKind, u32)> = vec![(main, copies)];
                for e in &extra {
                    let kind = e.size.core();
                    match orders.iter_mut().find(|o| o.0 == kind) {
                        Some(o) => o.1 = (o.1 + e.copies.clamp(1, 20)).min(40),
                        None => orders.push((kind, e.copies.clamp(1, 20))),
                    }
                }
                Asked {
                    path: it.path,
                    name,
                    copies,
                    extra,
                    orders,
                }
            })
            .collect();
        let any_4x6 = people
            .iter()
            .any(|a| a.orders.iter().any(|o| o.0 == PhotoKind::Id4x6));
        let paper = match p.paper {
            Some(paper) => paper.core(),
            None if any_4x6 => Paper::P13x18,
            None => Paper::P10x15,
        };
        let backdrop = p.backdrop.core();
        let sheet = SheetOptions::default();
        // Laid out as if every portrait makes an ID photo, to say at once
        // when it will not fit.
        let all: Vec<(&str, &[(PhotoKind, u32)])> = people
            .iter()
            .map(|a| (a.name.as_str(), a.orders.as_slice()))
            .collect();
        let copies: Vec<u32> = people.iter().map(|a| a.copies).collect();
        let sheets = arrange(paper, sheet.gap, &prints_of(&all), &copies)
            .ok_or_else(nothing_fits)?
            .len();
        if sheets > MAX_SHEETS {
            return Err(too_many(sheets));
        }
        Ok(Plan::Job(Job {
            doc: None,
            label_vi: "Đang làm ảnh thẻ".into(),
            work: Box::new(move |cx| {
                let count = people.len();
                let on_white = backdrop == Backdrop::White;
                let mut photos = Vec::new();
                let mut made = Vec::new();
                let mut failed = Vec::new();
                for (i, asked) in people.iter().enumerate() {
                    cx.check_cancelled()?;
                    let at = i as f32 / count as f32;
                    cx.progress(
                        0.05 + 0.85 * at,
                        format!("Đang làm ảnh thẻ {}/{count}…", i + 1),
                    );
                    let report = |line: String| {
                        cx.progress(0.05 + 0.85 * at, format!("Ảnh {}/{count}: {line}", i + 1));
                    };
                    let kinds: Vec<PhotoKind> = asked.orders.iter().map(|o| o.0).collect();
                    let options = IdPhotoOptions {
                        crop: true,
                        size: widest(&kinds),
                        widen: id_photo::DEFAULT_WIDEN,
                        straighten: true,
                        cut_out: true,
                        backdrop,
                    };
                    match make(&asked.path, &options, &report) {
                        Ok((photo, notes)) => {
                            photos.push(photo);
                            made.push((
                                i,
                                Person {
                                    path: asked.path.clone(),
                                    name: asked.name.clone(),
                                    copies: asked.copies,
                                    extra: asked.extra.clone(),
                                    notes,
                                },
                            ));
                        }
                        Err(why) => failed.push(Failed {
                            path: asked.path.clone(),
                            why,
                        }),
                    }
                }
                if made.is_empty() {
                    let why = failed
                        .iter()
                        .map(|f| format!("{}: {}", file_name(&f.path), f.why))
                        .collect::<Vec<_>>()
                        .join("; ");
                    return Err(CmdError::new(ErrorCode::NotEnabled, why.clone())
                        .vi(format!("Không làm được ảnh thẻ nào — {why}")));
                }
                cx.progress(0.92, "Đang xếp ảnh in…");
                let theirs: Vec<(&str, &[(PhotoKind, u32)])> = made
                    .iter()
                    .map(|(i, person)| (person.name.as_str(), people[*i].orders.as_slice()))
                    .collect();
                let prints = prints_of(&theirs);
                let copies: Vec<u32> = made.iter().map(|(_, p)| p.copies).collect();
                let placed =
                    arrange(paper, sheet.gap, &prints, &copies).ok_or_else(nothing_fits)?;
                // Each person's print of each size, as it lies.
                let mut stamps: Vec<(usize, PhotoKind, bool, Stamp)> = Vec::new();
                for p in placed.iter().flatten() {
                    let Some(print) = prints.get(p.print) else {
                        continue;
                    };
                    let key = (print.person, print.kind, p.rotated);
                    if stamps.iter().any(|s| (s.0, s.1, s.2) == key) {
                        continue;
                    }
                    let Some(photo) = photos.get(print.person) else {
                        continue;
                    };
                    let one = stamp(photo.clone(), print.kind, Some(on_white), sheet, p.rotated);
                    stamps.push((key.0, key.1, key.2, one));
                }
                let mut sizes: Vec<PhotoKind> = Vec::new();
                for print in &prints {
                    if !sizes.contains(&print.kind) {
                        sizes.push(print.kind);
                    }
                }
                let pages: Vec<Canvas> = placed
                    .iter()
                    .map(|on_sheet| {
                        let groups: Vec<(String, Vec<Print>)> = sizes
                            .iter()
                            .map(|&kind| {
                                let placed = on_sheet
                                    .iter()
                                    .filter_map(|p| {
                                        let print = prints.get(p.print)?;
                                        if print.kind != kind {
                                            return None;
                                        }
                                        let stamp = &stamps
                                            .iter()
                                            .find(|s| {
                                                (s.0, s.1, s.2) == (print.person, kind, p.rotated)
                                            })?
                                            .3;
                                        let (_, person) = made.get(print.person)?;
                                        Some(Print {
                                            name: print.name.clone(),
                                            stamp,
                                            at: p.at,
                                            // Its person's portrait, to make it again.
                                            cut: Some(iai_doc::cut_source::CutSource {
                                                path: person.path.clone(),
                                                corners: stamp.photo_corners(),
                                                turn: if p.rotated { 90 } else { 0 },
                                                kind: ID_PHOTO.to_string(),
                                                doubtful: false,
                                            }),
                                        })
                                    })
                                    .collect::<Vec<_>>();
                                (format!("Ảnh thẻ {}", kind.label()), placed)
                            })
                            .filter(|(_, placed)| !placed.is_empty())
                            .collect();
                        sheet_canvas(paper, &groups)
                    })
                    .collect();
                if pages.len() > MAX_SHEETS {
                    return Err(too_many(pages.len()));
                }
                let spare = match sizes.as_slice() {
                    [kind] => {
                        let per_sheet =
                            imposition::layout(paper, *kind, sheet.gap).placements.len();
                        (pages.len() * per_sheet).saturating_sub(prints.len())
                    }
                    _ => 0,
                };
                let total = prints.len();
                let labels: Vec<&str> = sizes.iter().map(|k| k.label()).collect();
                let title = format!(
                    "Ảnh thẻ {} — {} tờ {}",
                    labels.join(" + "),
                    pages.len(),
                    paper.label()
                );
                let made: Vec<Person> = made.into_iter().map(|(_, p)| p).collect();
                Ok(Box::new(move |s: &mut Session<'_>| {
                    open(s, pages, title, total, spare, made, failed)
                }) as Apply<BatchMade>)
            }),
        }))
    }
}

fn open(
    s: &mut Session<'_>,
    pages: Vec<Canvas>,
    title: String,
    prints: usize,
    spare_cells: usize,
    people: Vec<Person>,
    failed: Vec<Failed>,
) -> Result<BatchMade, CmdError> {
    let sheets = pages.len();
    let mut pages = pages.into_iter();
    let first = pages
        .next()
        .ok_or_else(|| CmdError::internal("no sheet was made"))?;
    let id = s.new_document_id();
    let mut doc = crate::core::document::Document::from_canvas(id, first, None);
    if sheets > 1 {
        doc.pages = std::iter::once(None).chain(pages.map(Some)).collect();
        doc.active_artboard = 0;
    }
    doc.title = title;
    s.add_document(doc);
    s.show(id.0)?;
    let mut message = format!(
        "Đã làm {} ảnh thẻ, {prints} tấm trên {sheets} tờ",
        people.len()
    );
    if !failed.is_empty() {
        message.push_str(&format!(" — BỎ QUA {} ảnh không làm được", failed.len()));
    }
    s.notice(message, "ID photos laid out");
    Ok(BatchMade {
        doc: id.0,
        sheets,
        prints,
        spare_cells,
        people,
        failed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Three 3×4 and one 4×6 each: the layers say whose and which size, and
    /// two people's eight prints share one 13×18 sheet.
    #[test]
    fn two_sizes_a_person_share_the_sheets() {
        let orders = [(PhotoKind::Id3x4, 3), (PhotoKind::Id4x6, 1)];
        let people: Vec<(&str, &[(PhotoKind, u32)])> = vec![("An", &orders), ("Bình", &orders)];
        let prints = prints_of(&people);
        let names: Vec<&str> = prints.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "An 3×4",
                "An 3×4 (2)",
                "An 3×4 (3)",
                "An 4×6",
                "Bình 3×4",
                "Bình 3×4 (2)",
                "Bình 3×4 (3)",
                "Bình 4×6"
            ]
        );
        let sheets = arrange(Paper::P13x18, 10, &prints, &[3, 3]).unwrap();
        assert_eq!(sheets.len(), 1);
        assert_eq!(sheets[0].len(), 8);
        // The 3×4 is the photo the 4×6 is cut from.
        assert_eq!(
            widest(&[PhotoKind::Id4x6, PhotoKind::Id3x4]),
            PhotoKind::Id3x4
        );
    }

    /// One size: laid out as before, a sheet of ten 3×4, the names bare.
    #[test]
    fn one_size_fills_its_grid() {
        let orders = [(PhotoKind::Id3x4, 4)];
        let people: Vec<(&str, &[(PhotoKind, u32)])> =
            vec![("An", &orders), ("Bình", &orders), ("Chi", &orders)];
        let prints = prints_of(&people);
        assert_eq!(prints[0].name, "An");
        assert_eq!(prints[1].name, "An (2)");
        let sheets = arrange(Paper::P10x15, 10, &prints, &[4, 4, 4]).unwrap();
        assert_eq!(sheets.iter().map(Vec::len).collect::<Vec<_>>(), vec![10, 2]);
    }

    /// Two people, three and five prints: eight 3×4 on one 10×15 sheet of
    /// ten; a photo with no one in it is left out and said.
    #[test]
    fn several_people_share_a_sheet_each_printed_as_often_as_asked() {
        // The workspace's `tmp`, two folders above this crate.
        let portrait = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tmp/model-sources/gfpgan/inputs/whole_imgs/00.jpg");
        let portrait = portrait.as_path();
        if !portrait.is_file() || !SEGMENT_MODEL.is_installed() {
            return;
        }
        crate::core::ai::take_model_test_turn();
        let dir = std::env::temp_dir().join(format!("iai-id-batch-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let empty = dir.join("trong.png");
        image::RgbImage::from_pixel(400, 500, image::Rgb([200, 200, 200]))
            .save(&empty)
            .unwrap();
        let mut engine = iai_engine::Engine::new(
            crate::pro::cmds::registry(),
            iai_engine::Source::Test,
            iai_engine::Policy::all(),
        );
        let mut ws = iai_engine::HeadlessWorkspace::new();
        let mut s = engine.session(&mut ws);
        let path = portrait.display().to_string();
        let reply = s
            .execute(iai_engine::CommandCall::new(
                "id_photo.batch",
                serde_json::json!({"items": [
                    {"path": path, "copies": 3, "name": "An"},
                    {"path": path, "copies": 5},
                    {"path": empty.display().to_string(), "copies": 2}
                ]}),
            ))
            .unwrap();
        let result = match reply {
            iai_engine::Reply::Done { result, .. } => result,
            iai_engine::Reply::Started { job } => {
                match s.wait(job, crate::core::ai::MODEL_TEST_PATIENCE) {
                    Some(iai_engine::JobState::Done { result, .. }) => result,
                    other => panic!("{other:?}"),
                }
            }
        };
        assert_eq!(
            (
                result["sheets"].clone(),
                result["prints"].clone(),
                result["spareCells"].clone()
            ),
            (
                serde_json::json!(1),
                serde_json::json!(8),
                serde_json::json!(2)
            )
        );
        assert_eq!(result["people"][0]["name"], serde_json::json!("An"));
        assert_eq!(result["people"][1]["name"], serde_json::json!("00"));
        assert_eq!(
            result["failed"][0]["path"],
            serde_json::json!(empty.display().to_string())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
