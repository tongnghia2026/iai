// "Xếp ảnh in" in the window: the dialog's choices become one
// `print.impose_sheet` command, which builds the sheets on a worker and opens
// each in a tab of its own (src/pro/cmds/impose.rs).

use std::path::PathBuf;

use serde_json::json;

use crate::app::state::App;
use crate::core::imposition::{self, FolderSheets, Sheet, SheetOptions};
pub(crate) use crate::pro::cmds::impose::PrintFolder;
use crate::pro::cmds::impose::{BackdropColour, PaperSize, PhotoSize};

/// The dialog's sheet, as the command names it.
fn sheet_args(sheet: Sheet, options: SheetOptions) -> serde_json::Value {
    match sheet {
        Sheet::Grid(paper, kind) => json!({
            "kind": "grid",
            "paper": PaperSize::of(paper),
            "photo": PhotoSize::of(kind),
        }),
        Sheet::Mixed => json!({
            "kind": "mixed",
            "backdrop3x4": BackdropColour::of(options.backdrop_3x4),
            "backdrop4x6": BackdropColour::of(options.backdrop_4x6),
        }),
    }
}

impl App {
    /// Ask for the folder of photos to lay out. The answer comes back through
    /// `poll_file_dialog`, to [`Self::set_print_folder`].
    pub(crate) fn pick_print_folder(&mut self) {
        if self.jobs.pending_file_dialog.is_some() {
            return;
        }
        let Some(window) = self.win.window.as_ref() else {
            return;
        };
        let parent = crate::file_io::dialog_parent(window);
        let job = crate::app::jobs::Job::spawn("file-dialog", move || {
            let title = "Chọn thư mục ảnh cần xếp";
            if let Some(dir) = crate::file_io::dialog_pick_folder(parent, title) {
                return Some(crate::file_io::FileDialogResult::PickedPrintFolder(dir));
            }
            None
        });
        self.jobs.pending_file_dialog = Some(job);
        if let Some(w) = &self.win.window {
            w.request_redraw();
        }
    }

    pub(crate) fn set_print_folder(&mut self, dir: PathBuf) {
        let folder = PrintFolder::read(dir);
        self.shell.status_msg = match folder.photos.len() {
            0 => format!("Thư mục \"{}\" không có ảnh nào", folder.name()),
            count => format!("Thư mục \"{}\": {count} ảnh", folder.name()),
        };
        self.shell.print_folder = Some(folder);
        if let Some(w) = &self.win.window {
            w.request_redraw();
        }
    }

    /// Lay the chosen folder's photos out: `ask.copies` prints of each, on as
    /// many sheets of `ask.paper` as they take, a tab per sheet.
    pub(crate) fn do_impose_folder(&mut self, ask: FolderSheets, options: SheetOptions) {
        if self.modal_lock_active() {
            self.deny_modal_action();
            return;
        }
        let Some(dir) = self.shell.print_folder.as_ref().map(|f| f.dir.clone()) else {
            self.shell.status_msg = "Hãy chọn thư mục ảnh trước".to_string();
            return;
        };
        // Read again: the folder may have changed since it was chosen.
        self.shell.print_folder = Some(PrintFolder::read(dir.clone()));
        let args = json!({
            "source": {"kind": "folder", "path": dir.display().to_string()},
            "sheet": sheet_args(Sheet::Grid(ask.paper, ask.kind), options),
            "copies": ask.copies.clamp(1, imposition::MAX_FOLDER_COPIES),
            "gapPx": options.gap.min(240),
            "cutMarkPx": options.line_px(),
        });
        self.start_command("print.impose_sheet", args);
    }

    pub(crate) fn do_impose_sheet(&mut self, sheet: Sheet, options: SheetOptions) {
        if self.modal_lock_active() {
            self.deny_modal_action();
            return;
        }
        if self.has_only_welcome_placeholder() {
            self.shell.status_msg = "Hãy mở ảnh đã crop trước".to_string();
            return;
        }
        let mut args = json!({
            "source": {"kind": "document"},
            "sheet": sheet_args(sheet, options),
            "gapPx": options.gap.min(240),
            "cutMarkPx": options.line_px(),
        });
        // A walk-in customer's number, when numbers are on.
        if let Some(code) = self.id_photo_code_for_sheet() {
            args["code"] = json!(code);
        }
        self.start_command("print.impose_sheet", args);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::canvas::Canvas;
    use crate::core::imposition::{self, BORDER_RGB, Backdrop, Paper, PhotoKind, SHEET_DPI};
    use crate::core::tile::TileMap;
    use crate::pro::cmds::impose::test_id_photo as id_photo;
    use std::path::PathBuf;

    /// Lay the sheet out as the window does, and wait for it.
    fn impose(app: &mut App, sheet: Sheet, options: SheetOptions) {
        app.do_impose_sheet(sheet, options);
        app.finish_commands(std::time::Duration::from_secs(120));
    }

    fn impose_folder(app: &mut App, ask: FolderSheets, options: SheetOptions) {
        app.do_impose_folder(ask, options);
        app.finish_commands(std::time::Duration::from_secs(120));
    }

    #[test]
    fn the_mixed_sheet_has_blue_3x4_and_lined_white_4x6() {
        let mut app = App::new();
        app.shell.ui.show_welcome = false;
        app.docs.documents[0].canvas = id_photo();
        let options = SheetOptions::default();
        impose(&mut app, Sheet::Mixed, options);

        assert_eq!(app.docs.documents.len(), 2);
        let doc = app.docs.active();
        assert_eq!(doc.title, "Trang 13×18 — 6 tấm 3×4 + 2 tấm 4×6");
        let (pw, ph) = Paper::P13x18.size_px();
        assert_eq!((doc.canvas.width, doc.canvas.height), (pw, ph));
        assert_eq!(doc.canvas.metadata.resolution_ppi, SHEET_DPI);
        // Background, six 3×4 and their group, two 4×6 and theirs.
        let layers = &doc.canvas.layer_stack.layers;
        let groups: Vec<&str> = layers
            .iter()
            .filter(|l| l.is_group())
            .map(|l| l.name.as_str())
            .collect();
        assert_eq!(
            (layers.len(), groups),
            (11, vec!["Ảnh thẻ 3×4", "Ảnh thẻ 4×6"])
        );

        let sheet = doc.canvas.flatten_for_export();
        let at = |x: u32, y: u32| -> [u8; 3] {
            let o = ((y * pw + x) * 4) as usize;
            [sheet[o], sheet[o + 1], sheet[o + 2]]
        };
        let blocks = Sheet::Mixed.blocks(options.gap);
        let (small, large) = (&blocks[0].layout, &blocks[1].layout);
        for &(x, y) in &small.placements {
            // Blue to its very edge, white paper around, the person inside.
            assert_eq!(at(x + 1, y + 1), Backdrop::Blue.rgb());
            assert_eq!(
                at(x + small.cell_w - 2, y + small.cell_h - 2),
                Backdrop::Blue.rgb()
            );
            assert_eq!(at(x - 2, y + 30), [255; 3]);
            assert_eq!(at(x + small.cell_w / 4, y + small.cell_h / 2), [90, 80, 70]);
        }
        for &(x, y) in &large.placements {
            // White, with a cutting mark just outside each corner.
            assert_eq!(at(x + 1, y + 1), [255; 3]);
            for (lx, ly) in [
                (x - 1, y - 1),
                (x - 1, y + 4),
                (x + 4, y - 1),
                (x + large.cell_w, y + 4),
                (x + 4, y + large.cell_h),
                (x + large.cell_w, y + large.cell_h),
            ] {
                assert_eq!(at(lx, ly), BORDER_RGB, "({lx}, {ly})");
            }
            // One pixel of it, then paper; and paper along the sides.
            assert_eq!(at(x - 2, y + 4), [255; 3]);
            assert_eq!(at(x - 1, y + large.cell_h / 2), [255; 3]);
            assert_eq!(at(x + large.cell_w / 2, y - 1), [255; 3]);
            assert_eq!(at(x + large.cell_w / 4, y + large.cell_h / 2), [90, 80, 70]);
        }
        // The lower half of the sheet stays blank.
        assert_eq!(at(pw / 2, ph * 3 / 4), [255; 3]);
        assert!(
            app.shell.status_msg.contains("lệch tỷ lệ 4×6"),
            "{}",
            app.shell.status_msg
        );

        // A flat photo keeps its own background on every size.
        app.docs.active_doc_idx = 0;
        let (w, h) = PhotoKind::Id3x4.cell_px();
        let grey = [120u8, 130, 140, 255].repeat((w * h) as usize);
        app.docs.documents[0].canvas = Canvas::from_rgba(grey, w, h);
        impose(&mut app, Sheet::Mixed, options);
        let doc = app.docs.active();
        let sheet = doc.canvas.flatten_for_export();
        for block in Sheet::Mixed.blocks(options.gap) {
            let (x, y) = block.layout.placements[0];
            let o = (((y + 1) * doc.canvas.width + x + 1) * 4) as usize;
            assert_eq!(&sheet[o..o + 3], &[120, 130, 140]);
        }
        assert!(
            app.shell.status_msg.contains("giữ nguyên nền"),
            "{}",
            app.shell.status_msg
        );
    }

    #[test]
    fn a_sheet_of_one_size_prints_the_photo_on_the_background_it_has() {
        // Whatever "Xếp ảnh in" remembers for the mixed sheet.
        let options = SheetOptions {
            backdrop_3x4: Backdrop::White,
            backdrop_4x6: Backdrop::White,
            ..SheetOptions::default()
        };
        let blue = Backdrop::Blue.rgb();
        for (sheet, title) in [
            (
                Sheet::Grid(Paper::P10x15, PhotoKind::Id2x3),
                "Trang 10×15 — 21 tấm 2×3",
            ),
            (
                Sheet::Grid(Paper::P10x15, PhotoKind::Id4x6),
                "Trang 10×15 — 4 tấm 4×6",
            ),
        ] {
            let mut app = App::new();
            app.shell.ui.show_welcome = false;
            let mut photo = id_photo();
            let (w, h) = (photo.width, photo.height);
            photo.layer_stack.layers[0].tiles =
                TileMap::new_solid(w, h, blue[0], blue[1], blue[2], 255);
            photo.pixels_stale = true;
            app.docs.documents[0].canvas = photo;
            impose(&mut app, sheet, options);

            let doc = app.docs.active();
            assert_eq!(doc.title, title);
            let pixels = doc.canvas.flatten_for_export();
            let layout = &sheet.blocks(options.gap)[0].layout;
            assert_eq!(layout.placements.len(), sheet.count(options.gap));
            for &(x, y) in &layout.placements {
                let o = (((y + 1) * doc.canvas.width + x + 1) * 4) as usize;
                assert_eq!(&pixels[o..o + 3], &blue, "{title}");
            }
            assert!(
                !app.shell.status_msg.contains("giữ nguyên nền"),
                "{}",
                app.shell.status_msg
            );
        }

        // On white the photo is white, with its cutting marks.
        let mut app = App::new();
        app.shell.ui.show_welcome = false;
        app.docs.documents[0].canvas = id_photo();
        let sheet = Sheet::Grid(Paper::P13x18, PhotoKind::Id3x4);
        impose(
            &mut app,
            sheet,
            SheetOptions {
                backdrop_3x4: Backdrop::Blue,
                ..options
            },
        );
        let doc = app.docs.active();
        let pixels = doc.canvas.flatten_for_export();
        let (x, y) = sheet.blocks(options.gap)[0].layout.placements[0];
        let at = |x: u32, y: u32| {
            let o = ((y * doc.canvas.width + x) * 4) as usize;
            [pixels[o], pixels[o + 1], pixels[o + 2]]
        };
        assert_eq!(at(x + 1, y + 1), [255; 3]);
        assert_eq!(at(x - 1, y + 4), BORDER_RGB);
        assert_eq!(at(x - 2, y + 4), [255; 3]);
    }
    /// A folder of its own under the temp directory, removed when dropped.
    struct TempFolder(PathBuf);

    impl TempFolder {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("iai_{name}_{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        /// A 3:4 photo of one colour.
        fn photo(&self, file: &str, rgb: [u8; 3]) {
            image::RgbImage::from_pixel(75, 100, image::Rgb(rgb))
                .save(self.0.join(file))
                .unwrap();
        }
    }

    impl Drop for TempFolder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_folder_is_laid_out_two_of_each_person_side_by_side() {
        let folder = TempFolder::new("folder_sheets");
        // Six people, by the order of their names.
        let people = [
            ("1.png", [200, 30, 30]),
            ("2.png", [30, 200, 30]),
            ("10.png", [30, 30, 200]),
            ("An.png", [200, 200, 30]),
            ("bình.jpg", [200, 30, 200]),
            ("Chi.png", [30, 200, 200]),
        ];
        for (file, rgb) in people {
            folder.photo(file, rgb);
        }
        std::fs::write(folder.0.join("hong.png"), b"not a picture").unwrap();
        std::fs::write(folder.0.join("ghi chu.txt"), b"note").unwrap();
        std::fs::create_dir(folder.0.join("cu")).unwrap();

        let mut app = App::new();
        let ask = FolderSheets {
            paper: Paper::P10x15,
            kind: PhotoKind::Id3x4,
            copies: 2,
        };
        let options = SheetOptions::default();
        // Nothing chosen yet: nothing made.
        impose_folder(&mut app, ask, options);
        assert_eq!(app.docs.documents.len(), 1);
        assert!(app.shell.status_msg.contains("chọn thư mục"));

        app.set_print_folder(folder.0.clone());
        let chosen = app.shell.print_folder.as_ref().unwrap();
        assert_eq!(chosen.photos.len(), 7, "the six and the broken one");
        impose_folder(&mut app, ask, options);

        // Twelve prints, ten to a sheet: two sheets, the first over the
        // welcome page and shown.
        let name = folder.0.file_name().unwrap().to_string_lossy();
        let titles: Vec<&str> = app
            .docs
            .documents
            .iter()
            .map(|d| d.title.as_str())
            .collect();
        assert_eq!(
            titles,
            [
                format!("{name} — tờ 1/2 (10×15, 3×4)"),
                format!("{name} — tờ 2/2 (10×15, 3×4)")
            ]
        );
        assert_eq!(app.docs.active_doc_idx, 0);
        assert!(!app.shell.ui.show_welcome);
        assert_eq!(
            app.shell.status_msg,
            "Đã xếp 6 ảnh × 2 = 12 tấm 3×4 lên 2 tờ 10×15 — tờ cuối còn trống 8 ô — BỎ QUA 1 file không đọc được: hong.png"
        );

        let layout = imposition::layout(ask.paper, ask.kind, options.gap);
        let (pw, ph) = ask.paper.size_px();
        let colour = |doc: usize, cell: usize| -> [u8; 3] {
            let canvas = &app.docs.documents[doc].canvas;
            assert_eq!((canvas.width, canvas.height), (pw, ph));
            assert_eq!(canvas.metadata.resolution_ppi, SHEET_DPI);
            let (x, y) = layout.placements[cell];
            let o = (((y + 40) * pw + x + 40) * 4) as usize;
            let pixels = canvas.flatten_for_export();
            [pixels[o], pixels[o + 1], pixels[o + 2]]
        };
        // JPEG keeps a flat colour to within a few levels.
        let same = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 6);
        // Two across: a row is one person, twice.
        for (row, (file, rgb)) in people.iter().take(5).enumerate() {
            assert!(same(colour(0, row * 2), *rgb), "{file}");
            assert!(same(colour(0, row * 2 + 1), *rgb), "{file}");
        }
        assert_eq!(colour(1, 0), people[5].1);
        assert_eq!(colour(1, 1), people[5].1);
        assert_eq!(
            colour(1, 2),
            [255; 3],
            "the rest of the last sheet is paper"
        );

        // A layer per print, named after the person, under one group.
        let names = |doc: usize| -> Vec<String> {
            app.docs.documents[doc]
                .canvas
                .layer_stack
                .layers
                .iter()
                .map(|l| l.name.clone())
                .collect()
        };
        assert_eq!(names(0).len(), 12);
        assert_eq!(&names(0)[1..5], ["1", "1 (2)", "2", "2 (2)"]);
        assert_eq!(&names(1)[1..], ["Chi", "Chi (2)", "Ảnh thẻ 3×4"]);
    }

    #[test]
    fn a_folder_with_no_photo_or_too_many_makes_no_sheet() {
        let folder = TempFolder::new("folder_sheets_none");
        let mut app = App::new();
        let ask = FolderSheets {
            paper: Paper::P10x15,
            kind: PhotoKind::Id4x6,
            copies: 2,
        };
        app.set_print_folder(folder.0.clone());
        impose_folder(&mut app, ask, SheetOptions::default());
        assert_eq!(app.docs.documents.len(), 1);
        assert!(app.shell.status_msg.contains("không có ảnh nào"));

        // Four 4×6 to a sheet: sixty people, twice each, are thirty sheets.
        for i in 0..60 {
            std::fs::write(folder.0.join(format!("{i}.png")), b"").unwrap();
        }
        impose_folder(&mut app, ask, SheetOptions::default());
        assert_eq!(app.docs.documents.len(), 1);
        assert!(
            app.shell.status_msg.contains("cần 30 tờ 10×15"),
            "{}",
            app.shell.status_msg
        );
    }

    /// Opt-in: IAI_CUT_MARKS_OUT is a folder; a sheet of 3×4 prints on white
    /// is laid out and saved there as `cut_100.png` (where four prints meet,
    /// at full size) and `cut_25.png` (the sheet as it fits a screen).
    #[test]
    #[ignore]
    fn probe_cut_marks() {
        let Ok(out) = std::env::var("IAI_CUT_MARKS_OUT") else {
            return;
        };
        let mut app = App::new();
        app.shell.ui.show_welcome = false;
        app.docs.documents[0].canvas = id_photo();
        let sheet = Sheet::Grid(Paper::P10x15, PhotoKind::Id3x4);
        let options = SheetOptions::default();
        impose(&mut app, sheet, options);
        let canvas = &app.docs.active().canvas;
        let full =
            image::RgbaImage::from_raw(canvas.width, canvas.height, canvas.flatten_for_export())
                .unwrap();
        let layout = &sheet.blocks(options.gap)[0].layout;
        let (x, y) = layout.placements[0];
        let out = std::path::Path::new(&out);
        image::imageops::crop_imm(
            &full,
            x + layout.cell_w - 300,
            y + layout.cell_h - 220,
            600,
            440,
        )
        .to_image()
        .save(out.join("cut_100.png"))
        .unwrap();
        image::imageops::resize(
            &full,
            canvas.width / 4,
            canvas.height / 4,
            image::imageops::FilterType::Triangle,
        )
        .save(out.join("cut_25.png"))
        .unwrap();
    }

    /// Opt-in: IAI_FOLDER_SHEET_PROBE is a folder of ID photos; it is laid
    /// out two of each on both papers and the sheets are saved, at half size,
    /// as `to_<paper>_<n>.jpg` in the folder IAI_FOLDER_SHEET_OUT.
    #[test]
    #[ignore]
    fn probe_folder_sheets() {
        let (Ok(dir), Ok(out)) = (
            std::env::var("IAI_FOLDER_SHEET_PROBE"),
            std::env::var("IAI_FOLDER_SHEET_OUT"),
        ) else {
            return;
        };
        for paper in Paper::ALL {
            let mut app = App::new();
            app.set_print_folder(PathBuf::from(&dir));
            let ask = FolderSheets {
                paper,
                kind: PhotoKind::Id3x4,
                copies: 2,
            };
            let started = std::time::Instant::now();
            impose_folder(&mut app, ask, SheetOptions::default());
            println!("{:.1?}: {}", started.elapsed(), app.shell.status_msg);
            for (i, doc) in app.docs.documents.iter().enumerate() {
                println!("  {}", doc.title);
                let sheet = &doc.canvas;
                let full = image::RgbaImage::from_raw(
                    sheet.width,
                    sheet.height,
                    sheet.flatten_for_export(),
                )
                .unwrap();
                let half = image::imageops::resize(
                    &full,
                    sheet.width / 2,
                    sheet.height / 2,
                    image::imageops::FilterType::Triangle,
                );
                image::DynamicImage::ImageRgba8(half)
                    .to_rgb8()
                    .save(std::path::Path::new(&out).join(format!(
                        "to_{}_{}.jpg",
                        paper.label().replace('×', "x"),
                        i + 1
                    )))
                    .unwrap();
            }
        }
    }

    /// Opt-in visual probe: IAI_PRINT_SHEET_PROBE is a folder of portraits;
    /// each is made an ID photo ("Làm ảnh thẻ"), laid out on the mixed sheet
    /// and saved beside it as `sheet_<name>.png` at half size.
    #[test]
    #[ignore]
    fn probe_mixed_sheets() {
        use crate::core::id_photo::{self, IdPhotoOptions};
        use crate::core::select_subject::{SelectSubjectModel, segment_blocking};
        let Ok(dir) = std::env::var("IAI_PRINT_SHEET_PROBE") else {
            return;
        };
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            if name.starts_with("sheet_") || !name.ends_with(".jpg") {
                continue;
            }
            let image = image::open(&path).unwrap().to_rgba8();
            let (w, h) = image.dimensions();
            let mut segment = |px: &[u8], sw: u32, sh: u32| {
                segment_blocking(SelectSubjectModel::BiRefNetTiny, px, sw, sh, false)
            };
            let options = IdPhotoOptions::default();
            let plan = match id_photo::prepare(
                image.as_raw(),
                w,
                h,
                None,
                &options,
                &mut segment,
                &|_| {},
            ) {
                Ok(plan) => plan,
                Err(e) => {
                    println!("{name}: {e}");
                    continue;
                }
            };
            let mut canvas = Canvas::from_rgba(image.into_raw(), w, h);
            id_photo::apply(&mut canvas, plan).unwrap();
            let mut app = App::new();
            app.shell.ui.show_welcome = false;
            app.docs.documents[0].canvas = canvas;
            impose(&mut app, Sheet::Mixed, SheetOptions::default());
            println!("{name}: {}", app.shell.status_msg);
            let sheet = &app.docs.active().canvas;
            let full =
                image::RgbaImage::from_raw(sheet.width, sheet.height, sheet.flatten_for_export())
                    .unwrap();
            image::imageops::resize(
                &full,
                sheet.width / 2,
                sheet.height / 2,
                image::imageops::FilterType::Triangle,
            )
            .save(path.with_file_name(format!("sheet_{name}.png")))
            .unwrap();
        }
    }
}
