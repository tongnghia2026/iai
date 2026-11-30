//! Fixing a card of an ID card sheet from the window: its photo opened in a
//! tab of its own with Perspective Crop's frame on the corners it was cut
//! with; Enter cuts it again into its place on the sheet (`print.card_fix`)
//! and goes back there, Esc leaves it as it was. Likewise a print of an ID
//! photo sheet: its photo (or the portrait it was made of) in a tab of its
//! own, worked on as any photo; "Áp dụng" of the retouch, or "Xong" of the
//! right-click menu, puts it into every print of the person
//! (`print.photo_put`) and goes back to the sheet. And "Xếp căn cước từ thư
//! mục…", whose folder is asked for here.

use std::path::PathBuf;

use iai_engine::{CommandCall, Reply};
use serde_json::{Value, json};

use crate::app::App;
use crate::core::document::DocumentId;

/// A card being fixed: where it is, the tab its photo is open in, and the
/// tool to go back to.
#[derive(Clone, Copy)]
pub(crate) struct CardEdit {
    sheet: DocumentId,
    page: usize,
    layer: u32,
    photo: DocumentId,
    tool: crate::tools::ToolId,
    /// A print of an ID photo sheet, not a card.
    photo_fix: bool,
}

/// What the right-click menu of an ID photo print adds to `print.card_source`
/// (taken off before the engine sees it): open the portrait it was made of,
/// not the photo as it is.
const FROM_PORTRAIT: &str = "fromPortrait";

impl App {
    /// What a command asked from a menu needs of the window first: the
    /// folder of `print.card_folder`. True when the call is taken care of.
    pub(in crate::app) fn card_window_step(&mut self, call: &CommandCall) -> bool {
        // An ID photo print to make again from its portrait.
        if call.command == "print.card_source" && call.args.get(FROM_PORTRAIT).is_some() {
            let mut args = call.args.clone();
            if let Some(fields) = args.as_object_mut() {
                fields.remove(FROM_PORTRAIT);
            }
            if let Ok(Reply::Done { result, .. }) =
                self.execute_command(CommandCall::new("print.card_source", args))
            {
                self.begin_photo_fix(&result, true);
            }
            return true;
        }
        // "Xong" / "Bỏ" of the right-click menu in an ID photo's tab.
        if call.command == "print.photo_put" && call.args.get("from").is_none() {
            if call.args.get("cancel").is_some() {
                self.photo_fix_cancel();
            } else {
                self.photo_fix_commit();
            }
            return true;
        }
        if call.command != "print.card_folder" || call.args.get("path").is_some() {
            return false;
        }
        if self.jobs.pending_file_dialog.is_some() {
            return true;
        }
        let Some(window) = self.win.window.as_ref() else {
            return true;
        };
        let parent = crate::file_io::dialog_parent(window);
        let job = crate::app::jobs::Job::spawn("file-dialog", move || {
            let title = "Chọn thư mục ảnh căn cước";
            if let Some(dir) = crate::file_io::dialog_pick_folder(parent, title) {
                return Some(crate::file_io::FileDialogResult::PickedCardFolder(dir));
            }
            None
        });
        self.jobs.pending_file_dialog = Some(job);
        true
    }

    /// The folder of ID card photos chosen: laid out as one document.
    pub(in crate::app) fn card_folder_picked(&mut self, dir: PathBuf) {
        self.start_command(
            "print.card_folder",
            json!({"path": dir.display().to_string()}),
        );
    }

    /// After a command from a menu: `print.card_source` answered opens the
    /// card's photo to fix it.
    pub(in crate::app) fn card_window_after(&mut self, command: &str, reply: &Option<Reply>) {
        if command != "print.card_source" {
            return;
        }
        if let Some(Reply::Done { result, .. }) = reply {
            if result.get("kind").and_then(Value::as_str) == Some("id-photo") {
                self.begin_photo_fix(result, false);
            } else {
                self.begin_card_edit(result);
            }
        }
    }

    /// A print of an ID photo sheet opened to be worked on: its photo as it
    /// is on the sheet, upright, or (`portrait`) the portrait it was made of.
    fn begin_photo_fix(&mut self, print: &Value, portrait: bool) {
        let number = |key: &str| print.get(key).and_then(Value::as_u64);
        let (Some(sheet), Some(page), Some(layer), Some(path)) = (
            number("doc"),
            number("page"),
            number("layer"),
            print.get("path").and_then(Value::as_str),
        ) else {
            return;
        };
        let sheet = DocumentId(sheet as u32);
        let photo = if portrait {
            match crate::formats::FormatRegistry::new().import(std::path::Path::new(path)) {
                Ok(photo) => photo,
                Err(_) => {
                    self.shell.status_msg =
                        format!("Không mở được ảnh chụp gốc: {path} — ảnh đã bị dời hay xóa?");
                    return;
                }
            }
        } else {
            let Some(photo) = self.print_photo(sheet, layer as u32) else {
                return;
            };
            photo
        };
        let id = DocumentId(self.docs.next_doc_id);
        self.docs.next_doc_id += 1;
        let mut doc = crate::core::document::Document::from_canvas(id, photo, None);
        let name = std::path::Path::new(path)
            .file_stem()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        doc.title = format!("Sửa ảnh thẻ — {name}");
        let before = self.edit.tools.active_id();
        self.activate_new_document(doc);
        self.touch_doc_mru();
        self.shell.card_edit = Some(CardEdit {
            sheet,
            page: page as usize,
            layer: layer as u32,
            photo: id,
            tool: before,
            photo_fix: true,
        });
        self.shell.status_msg = "Sửa ảnh thẻ: chỉnh xong bấm Áp dụng trong cửa sổ chỉnh ảnh, \
             hoặc chuột phải lên ảnh ▸ «Xong — thay vào tờ in»"
            .to_string();
        if let Some(w) = &self.win.window {
            w.request_redraw();
        }
    }

    /// The photo of print `layer` of `sheet`'s page shown, upright, as a
    /// canvas at the sheet's resolution. When the person has prints of other
    /// shapes in the sheet (3×4 and 4×6), the photo every one of them is cut
    /// from: as wide as the widest, as sharp as the sharpest, so that what is
    /// fixed on it goes into each without one zoomed or its sides lost.
    fn print_photo(&self, sheet: DocumentId, layer: u32) -> Option<crate::core::canvas::Canvas> {
        let doc = self.docs.by_id(sheet)?;
        let page = &doc.canvas;
        let print = page.layer_stack.layers.iter().find(|l| l.id == layer)?;
        let cut = print.cut.as_ref()?;
        let mut shapes = vec![upright_photo(print)?];
        if cut.kind == "id-photo" {
            let pages = std::iter::once(&doc.canvas).chain(doc.pages.iter().flatten());
            for other in pages.flat_map(|c| c.layer_stack.layers.iter()) {
                let theirs = other
                    .cut
                    .as_ref()
                    .is_some_and(|c| c.kind == cut.kind && c.path == cut.path);
                if !theirs {
                    continue;
                }
                if let Some(photo) = upright_photo(other)
                    && !shapes.iter().any(|s| same_shape(s, &photo))
                {
                    shapes.push(photo);
                }
            }
        }
        let image = whole_photo(shapes)?;
        let (w, h) = image.dimensions();
        let mut canvas = crate::core::canvas::Canvas::from_rgba(image.into_raw(), w, h);
        canvas.metadata.resolution_ppi = page.metadata.resolution_ppi;
        Some(canvas)
    }

    /// Whether the tab in front holds an ID photo print being worked on.
    pub(in crate::app) fn photo_fix_in_front(&self) -> bool {
        self.shell
            .card_edit
            .as_ref()
            .is_some_and(|e| e.photo_fix && e.photo == self.docs.active().id)
    }

    /// The photo in front put into every print of its person, and back to
    /// the sheet.
    pub(in crate::app) fn photo_fix_commit(&mut self) {
        let Some(edit) = self.shell.card_edit.filter(|e| e.photo_fix) else {
            return;
        };
        if self.docs.index_of(edit.sheet).is_none() {
            self.shell.status_msg = "Tờ in đã đóng — không thay được ảnh thẻ".to_string();
            return;
        }
        let doc = edit.sheet.0;
        if self
            .docs
            .by_id(edit.sheet)
            .is_some_and(|d| d.active_artboard != edit.page)
        {
            let _ = self.execute_command(CommandCall::new(
                "page.select",
                json!({"doc": doc, "page": edit.page}),
            ));
        }
        let put = self.execute_command(CommandCall::new(
            "print.photo_put",
            json!({"doc": doc, "layer": edit.layer, "from": edit.photo.0}),
        ));
        if let Err(e) = put {
            self.shell.status_msg = e.message_vi.unwrap_or(e.message);
            return;
        }
        self.card_edit_leave(&edit);
    }

    /// Back to the sheet, its prints as they were.
    pub(in crate::app) fn photo_fix_cancel(&mut self) {
        if let Some(edit) = self.shell.card_edit.filter(|e| e.photo_fix) {
            self.card_edit_leave(&edit);
            self.shell.status_msg = "Đã bỏ sửa ảnh thẻ".to_string();
        }
    }

    fn begin_card_edit(&mut self, card: &Value) {
        let number = |key: &str| card.get(key).and_then(Value::as_u64);
        let (Some(sheet), Some(page), Some(layer), Some(path)) = (
            number("doc"),
            number("page"),
            number("layer"),
            card.get("path").and_then(Value::as_str),
        ) else {
            return;
        };
        let corners: Vec<(f32, f32)> = card
            .get("corners")
            .and_then(Value::as_array)
            .map(|c| {
                c.iter()
                    .filter_map(|p| {
                        let p = p.as_array()?;
                        Some((p.first()?.as_f64()? as f32, p.get(1)?.as_f64()? as f32))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let [a, b, c, d] = corners[..] else {
            return;
        };
        let photo = match crate::formats::FormatRegistry::new().import(std::path::Path::new(path)) {
            Ok(photo) => photo,
            Err(_) => {
                self.shell.status_msg =
                    format!("Không mở được ảnh gốc của thẻ: {path} — ảnh đã bị dời hay xóa?");
                return;
            }
        };
        let id = DocumentId(self.docs.next_doc_id);
        self.docs.next_doc_id += 1;
        let mut doc =
            crate::core::document::Document::from_canvas(id, photo, Some(PathBuf::from(path)));
        doc.title = format!("Sửa thẻ — {}", doc.title);
        let before = self.edit.tools.active_id();
        self.activate_new_document(doc);
        self.touch_doc_mru();
        self.edit
            .tools
            .select(crate::tools::ToolId::PerspectiveCrop);
        let tool = self.edit.tools.perspective_crop_mut();
        tool.points.clear();
        tool.corners = [a, b, c, d];
        tool.initialized = true;
        self.shell.card_edit = Some(CardEdit {
            sheet: DocumentId(sheet as u32),
            page: page as usize,
            layer: layer as u32,
            photo: id,
            tool: before,
            photo_fix: false,
        });
        self.shell.status_msg =
            "Sửa thẻ: kéo 4 góc vào đúng mép thẻ (góc trên-trái của thẻ là góc trên-trái \
             của khung), Enter để thay vào trang, Esc để bỏ"
                .to_string();
        if let Some(w) = &self.win.window {
            w.request_redraw();
        }
    }

    /// Enter on the card's photo: its frame cuts the card again into the
    /// sheet. False when no card is being fixed in the tab in front.
    pub(in crate::app) fn card_edit_commit(&mut self) -> bool {
        let Some(edit) = self.card_edit_in_front() else {
            return false;
        };
        let corners = self.edit.tools.perspective_crop().corners;
        self.card_edit_leave(&edit);
        let Some(sheet) = self.docs.index_of(edit.sheet) else {
            self.shell.status_msg = "Trang căn cước đã đóng — không sửa được thẻ".to_string();
            return true;
        };
        let doc = edit.sheet.0;
        if self.docs.documents[sheet].active_artboard != edit.page {
            let _ = self.execute_command(CommandCall::new(
                "page.select",
                json!({"doc": doc, "page": edit.page}),
            ));
        }
        let corners: Vec<[f32; 2]> = corners.iter().map(|&(x, y)| [x, y]).collect();
        self.start_command(
            "print.card_fix",
            json!({"doc": doc, "layer": edit.layer, "corners": corners}),
        );
        true
    }

    /// Esc on the card's photo: back to the sheet, the card as it was.
    pub(in crate::app) fn card_edit_cancel(&mut self) -> bool {
        let Some(edit) = self.card_edit_in_front() else {
            return false;
        };
        self.card_edit_leave(&edit);
        self.shell.status_msg = "Đã bỏ sửa thẻ".to_string();
        true
    }

    /// The card being fixed, when its photo is the tab in front.
    fn card_edit_in_front(&self) -> Option<CardEdit> {
        self.shell
            .card_edit
            .filter(|e| !e.photo_fix && self.docs.active().id == e.photo)
    }

    /// The photo's tab closed (nothing in it to keep) and the sheet shown.
    fn card_edit_leave(&mut self, edit: &CardEdit) {
        self.shell.card_edit = None;
        if !edit.photo_fix {
            self.edit.tools.perspective_crop_mut().begin_placing();
            let tool = match edit.tool {
                crate::tools::ToolId::PerspectiveCrop => crate::tools::ToolId::Move,
                tool => tool,
            };
            self.edit.tools.select(tool);
        }
        if let Some(photo) = self.docs.index_of(edit.photo) {
            self.close_doc_confirmed(photo);
        }
        if let Some(sheet) = self.docs.index_of(edit.sheet) {
            self.switch_to_doc(sheet);
        }
    }
}

/// The photo of `print` (a layer of a sheet, its cutting marks round it),
/// upright.
fn upright_photo(print: &iai_doc::layer::Layer) -> Option<image::RgbaImage> {
    let cut = print.cut.as_ref()?;
    let [(x0, y0), _, (x1, y1), _] = cut
        .corners
        .map(|(x, y)| (x.max(0.0) as u32, y.max(0.0) as u32));
    let (w, h) = (
        x1.min(print.width).saturating_sub(x0),
        y1.min(print.height).saturating_sub(y0),
    );
    if w == 0 || h == 0 {
        return None;
    }
    let image = image::RgbaImage::from_raw(w, h, print.flatten_tiles_region(x0, y0, w, h))?;
    Some(if cut.turn % 180 == 90 {
        image::imageops::rotate270(&image)
    } else {
        image
    })
}

fn aspect(image: &image::RgbaImage) -> f32 {
    let (w, h) = image.dimensions();
    w as f32 / h.max(1) as f32
}

/// Photos of one shape (width for height), whatever their pixels.
fn same_shape(a: &image::RgbaImage, b: &image::RgbaImage) -> bool {
    (aspect(a) - aspect(b)).abs() <= 0.02 * aspect(a)
}

/// One photo of a person printed in several shapes, cut alike from one
/// photo of theirs (an ID photo frames the eyes and chin the same at every
/// size; only the width differs): as tall as the tallest in pixels, as wide
/// as the widest shape, each narrower one laid over its middle (where it was
/// cut from), so its own pixels, often sharper, are kept.
fn whole_photo(mut shapes: Vec<image::RgbaImage>) -> Option<image::RgbaImage> {
    if shapes.len() == 1 {
        return shapes.pop();
    }
    let tall = shapes.iter().map(|s| s.height()).max()?;
    shapes.sort_by(|a, b| aspect(b).total_cmp(&aspect(a)));
    let width = (tall as f32 * aspect(shapes.first()?)).round().max(1.0) as u32;
    let mut whole = image::RgbaImage::new(width, tall);
    for shape in &shapes {
        let w = ((tall as f32 * aspect(shape)).round() as u32).clamp(1, width);
        let fitted = if shape.dimensions() == (w, tall) {
            shape.clone()
        } else {
            image::imageops::resize(shape, w, tall, image::imageops::FilterType::Lanczos3)
        };
        image::imageops::replace(&mut whole, &fitted, i64::from((width - w) / 2), 0);
    }
    Some(whole)
}

#[cfg(test)]
mod tests {
    use crate::app::App;
    use crate::core::canvas::Canvas;

    /// A 3×4 print and a 4×6 one of a person, cut from one photo: the photo
    /// opened to fix them is as wide as the 3×4, as tall (and sharp) as the
    /// 4×6, the 4×6's pixels in its middle.
    #[test]
    fn a_person_in_two_sizes_is_fixed_on_one_photo_of_both() {
        let narrow = image::RgbaImage::from_pixel(60, 90, image::Rgba([200, 0, 0, 255]));
        let wide = image::RgbaImage::from_pixel(33, 45, image::Rgba([0, 0, 200, 255]));
        let whole = super::whole_photo(vec![narrow, wide]).unwrap();
        assert_eq!(whole.dimensions(), (66, 90));
        assert_eq!(whole.get_pixel(33, 45).0, [200, 0, 0, 255]);
        assert_eq!(whole.get_pixel(1, 45).0[2], 200);
        assert!(super::same_shape(
            &image::RgbaImage::new(1043, 1417),
            &image::RgbaImage::new(661, 898)
        ));
    }

    #[test]
    fn a_right_click_on_a_card_of_a_sheet_offers_its_menu_where_it_was() {
        let mut app = App::new();
        app.docs.documents[0].canvas = Canvas::new(100, 100);
        let canvas = &mut app.docs.documents[0].canvas;
        let card = canvas.layer_stack.add_layer(100, 100);
        let layer = &mut canvas.layer_stack.layers[card];
        layer.selected = true;
        // A plain picture layer: no menu of its own.
        assert!(!app.has_right_click_object());
        let canvas = &mut app.docs.documents[0].canvas;
        canvas.layer_stack.layers[card].cut =
            Some(std::sync::Arc::new(iai_doc::cut_source::CutSource {
                path: "the.jpg".to_string(),
                corners: [(0.0, 0.0), (10.0, 0.0), (10.0, 6.0), (0.0, 6.0)],
                turn: 0,
                kind: String::new(),
                doubtful: true,
            }));
        assert!(app.has_right_click_object());
    }
}
