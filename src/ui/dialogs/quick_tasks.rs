//! "Việc nhanh", one window of two tabs, as the "Ảnh thẻ" window:
//! "Người làm", where iAi does a job on the customer's folder by itself, no
//! AI and no network, and "Nhờ AI làm" (`ai_errand`), where Gemini does it.
//! The folder of photos, which both use, is chosen below the tabs. Each tab
//! shows where its job stands and stops it; the window stays free while
//! they run.

use super::*;
use crate::ui::{ErrandIntent, QuickField, QuickForm, QuickIntent, QuickTask, QuickValue};

pub(crate) const QUICK_TITLE: &str = "Việc nhanh";
/// The side where iAi does the job by itself.
pub(crate) const BY_HAND_TITLE: &str = "Người làm";
/// The width of the window's contents, on either tab.
const SIDE_WIDTH: f32 = 400.0;
/// The tab shown last, in prefs.json: the one the window opens on (true:
/// "Nhờ AI làm").
const TAB_KEY: &str = "quick_window_by_ai";
const OK_GREEN: egui::Color32 = egui::Color32::from_rgb(40, 160, 70);
const FAIL_RED: egui::Color32 = egui::Color32::from_rgb(200, 60, 60);
pub(crate) const QUICK_SCAN: &str = "Làm sạch ảnh chụp giấy tờ";
pub(crate) const QUICK_IDS: &str = "Ảnh thẻ cho nhiều người";
pub(crate) const QUICK_CARDS: &str = "Xếp căn cước lên A4 (tự ghép mặt trước – sau)";
pub(crate) const QUICK_PRINTED: &str = "In lại ảnh thẻ khách lẻ (tìm theo mã)";
/// How wide a customer's print is shown in the list.
const PRINTED_THUMB_W: f32 = 64.0;

/// The ID photo sizes a job can ask for: the command's name, the label.
pub(super) const ID_PHOTO_SIZES: &[(&str, &str)] = &[
    ("3x4", "3×4"),
    ("2x3", "2×3"),
    ("4x6", "4×6"),
    ("33x48", "3,3×4,8"),
    ("35x45", "3,5×4,5"),
    ("5x5", "5×5"),
];

fn form_id() -> egui::Id {
    egui::Id::new("quick_form")
}

/// The last job asked for from elsewhere that the window took.
fn preset_id() -> egui::Id {
    egui::Id::new("quick_preset_taken")
}

fn combo(ui: &mut egui::Ui, id: &str, value: &mut String, choices: &[(&str, &str)], width: f32) {
    let shown = choices
        .iter()
        .find(|(v, _)| v == value)
        .map_or(value.as_str(), |(_, text)| text)
        .to_string();
    egui::ComboBox::from_id_salt(id)
        .selected_text(shown)
        .width(width)
        .show_ui(ui, |ui| {
            for (v, text) in choices {
                ui.selectable_value(value, (*v).to_string(), *text);
            }
        });
}

/// A saved skill's values, as the person fills them.
fn skill_fields(ui: &mut egui::Ui, fields: &mut [QuickField]) {
    for (k, field) in fields.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ui.label(&field.label);
            match &mut field.value {
                QuickValue::Text(text) => {
                    ui.add(egui::TextEdit::singleline(text).desired_width(140.0));
                }
                QuickValue::Number(n) => {
                    ui.add(egui::DragValue::new(n).speed(1.0).max_decimals(2));
                }
                QuickValue::Bool(b) => {
                    ui.push_id(k, |ui| ui.checkbox(b, ""));
                }
            }
        });
    }
}

fn tab_id() -> egui::Id {
    egui::Id::new("quick_window_by_ai")
}

/// Which tab is in front (true: "Nhờ AI làm"). A job asked for from
/// elsewhere brings its own tab to the front; otherwise the one shown last.
fn front_tab(ctx: &egui::Context, data: &UiData) -> bool {
    let asked = |id: &str, n: Option<u64>| {
        let id = egui::Id::new(id);
        let fresh = n.is_some() && ctx.data(|d| d.get_temp::<u64>(id)) != n;
        if let Some(n) = n {
            ctx.data_mut(|d| d.insert_temp(id, n));
        }
        fresh
    };
    let by_hand = asked(
        "quick_tab_preset",
        data.chrome.quick.preset.as_ref().map(|(n, _)| *n),
    );
    let by_ai = asked(
        "errand_tab_preset",
        data.chrome.errand.preset.map(|(n, _)| n),
    );
    let mut front = ctx
        .data(|d| d.get_temp::<bool>(tab_id()))
        .unwrap_or_else(|| load_pref(TAB_KEY).unwrap_or(false));
    if by_ai {
        front = true;
    } else if by_hand {
        front = false;
    }
    front
}

/// The window: its two tabs, the folder of photos, then the tab in front.
pub(crate) fn tasks_window(ctx: &egui::Context, data: &UiData, actions: &mut UiActions) {
    let mut open = true;
    let screen = ctx.content_rect();
    // Below the tabs and the ruler, as the "Ảnh thẻ" window.
    let top = crate::ui::work_area_top(data);
    let area = egui::Rect::from_min_max(egui::pos2(screen.left(), top), screen.max);
    let corner = egui::pos2(screen.right() - SIDE_WIDTH - 60.0, top + 8.0);
    let mut by_ai = front_tab(ctx, data);
    egui::Window::new(QUICK_TITLE)
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .fixed_size([SIDE_WIDTH, 0.0])
        .default_pos(corner)
        .constrain_to(area)
        .order(DIALOG_ORDER)
        .show(ctx, |ui| {
            by_ai = tabs(ui, data, by_ai);
            folder_row(ui, data, actions);
            ui.add_space(6.0);
            if by_ai {
                super::ai_errand::errand_body(ui, data, actions);
            } else {
                quick_body(ui, data, actions);
            }
        });
    ctx.data_mut(|d| d.insert_temp(tab_id(), by_ai));
    // Photos dropped go to a person's box only while the boxes are shown.
    if !open || !by_ai {
        super::forms::forget_zones(&data.chrome.errand.forms, actions);
    }
    if !open {
        actions.chrome.quick = Some(QuickIntent::Close);
        actions.chrome.errand = Some(ErrandIntent::Close);
    }
}

/// The row of tabs, `by_ai` the one in front; returns the one in front
/// after a click. While a tab's job runs, its name says so.
fn tabs(ui: &mut egui::Ui, data: &UiData, by_ai: bool) -> bool {
    let width = ui.available_width() / 2.0;
    let spacing = std::mem::take(&mut ui.spacing_mut().item_spacing);
    let hand_busy = data.chrome.quick.run.as_ref().is_some_and(|r| r.running);
    let ai_busy = data.chrome.errand.run.as_ref().is_some_and(|r| r.running);
    let mut front = by_ai;
    let row = ui
        .horizontal(|ui| {
            for (ai, icon, name, busy) in [
                (false, ph::USER, BY_HAND_TITLE, hand_busy),
                (true, ph::SPARKLE, ERRAND_TITLE, ai_busy),
            ] {
                let name = if busy {
                    format!("{name} …")
                } else {
                    name.to_string()
                };
                let tab = crate::ui::ai_window::tab_button(ui, width, icon, &name, ai == by_ai);
                if tab.clicked() && ai != by_ai {
                    front = ai;
                    save_pref(TAB_KEY, &ai);
                }
            }
        })
        .response
        .rect;
    let line = ui.visuals().widgets.noninteractive.bg_stroke;
    ui.painter().hline(row.x_range(), row.bottom(), line);
    ui.add_space(8.0);
    ui.spacing_mut().item_spacing = spacing;
    front
}

/// The customer's folder, for whichever side works on one.
fn folder_row(ui: &mut egui::Ui, data: &UiData, actions: &mut UiActions) {
    let view = &data.chrome.quick;
    let running = view.run.as_ref().is_some_and(|r| r.running)
        || data.chrome.errand.run.as_ref().is_some_and(|r| r.running);
    ui.add_enabled_ui(!running, |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Thư mục ảnh của khách").strong());
            if ui.button("Chọn thư mục…").clicked() {
                actions.chrome.quick = Some(QuickIntent::PickFolder);
            }
            let folder = if view.folder.is_empty() {
                egui::RichText::new("Chưa chọn").weak()
            } else {
                egui::RichText::new(&view.folder).small()
            };
            ui.add(egui::Label::new(folder).truncate());
        });
    });
}

/// "In lại ảnh thẻ khách lẻ": numbers on or off, and the customers
/// printed, found by number or by day, a click opening one's photo.
fn printed_body(ui: &mut egui::Ui, view: &crate::ui::PrintedView, actions: &mut UiActions) {
    let mut on = view.on;
    if ui
        .checkbox(&mut on, "Đánh mã cho ảnh thẻ khách lẻ")
        .on_hover_text("Khi «Xếp ảnh in»: in số nhỏ ở góc 1 tấm, in xong tự lưu ảnh theo số")
        .changed()
    {
        actions.chrome.quick = Some(QuickIntent::Codes(on));
    }
    ui.label(
        egui::RichText::new(
            "Mỗi khách lẻ một mã (vd 261221-007 = ngày 21/12/26, khách thứ 7), in nhỏ ở góc \
             tấm cuối. In xong ảnh tự lưu theo mã. Ảnh thẻ hàng loạt không đánh mã.",
        )
        .small()
        .weak(),
    );
    if !view.folder.is_empty() {
        ui.label(
            egui::RichText::new(format!("Lưu ở: {}", view.folder))
                .small()
                .weak(),
        );
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label("Mã");
        let mut query = view.query.clone();
        let edit = egui::TextEdit::singleline(&mut query)
            .hint_text("vd 7 = khách thứ 7 của ngày")
            .desired_width(150.0);
        if ui.add(edit).changed() {
            actions.chrome.quick = Some(QuickIntent::PrintedQuery(query));
        }
    });
    ui.horizontal(|ui| {
        if ui
            .button(ph::CARET_LEFT)
            .on_hover_text("Ngày trước")
            .clicked()
        {
            actions.chrome.quick = Some(QuickIntent::PrintedDay(-1));
        }
        ui.label(egui::RichText::new(format!("Ngày {}", view.day)).strong());
        if ui
            .add_enabled(!view.today, egui::Button::new(ph::CARET_RIGHT))
            .on_hover_text("Ngày sau")
            .clicked()
        {
            actions.chrome.quick = Some(QuickIntent::PrintedDay(1));
        }
        if !view.today && ui.button("Hôm nay").clicked() {
            actions.chrome.quick = Some(QuickIntent::PrintedDay(0));
        }
    });
    ui.add_space(4.0);
    if view.items.is_empty() {
        ui.label(egui::RichText::new(&view.note).weak());
        return;
    }
    // As tall as its rows (a print is about 4:3 tall), at most 280 points:
    // a scroll area does not learn the height of wrapped rows by itself.
    let gap = ui.spacing().item_spacing;
    let per_row = ((ui.available_width() + gap.x) / (PRINTED_THUMB_W + gap.x))
        .floor()
        .max(1.0);
    let rows = (view.items.len() as f32 / per_row).ceil();
    let row_h = PRINTED_THUMB_W * 4.0 / 3.0 + 16.0 + gap.y;
    let height = (rows * row_h).min(280.0);
    egui::ScrollArea::vertical()
        .id_salt("printed_list")
        .min_scrolled_height(height)
        .max_height(height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for item in &view.items {
                    let tall = item
                        .picture
                        .map_or(PRINTED_THUMB_W * 4.0 / 3.0, |(_, size)| {
                            PRINTED_THUMB_W * size.y / size.x.max(1.0)
                        });
                    // The print, its number below it: one thing to click.
                    let (rect, response) = ui.allocate_exact_size(
                        egui::vec2(PRINTED_THUMB_W, tall + 16.0),
                        egui::Sense::click(),
                    );
                    let picture =
                        egui::Rect::from_min_size(rect.min, egui::vec2(PRINTED_THUMB_W, tall));
                    let painter = ui.painter();
                    match item.picture {
                        Some((texture, _)) => painter.image(
                            texture,
                            picture,
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            egui::Color32::WHITE,
                        ),
                        None => {
                            painter.rect_filled(picture, 2.0, ui.visuals().widgets.inactive.bg_fill)
                        }
                    };
                    painter.text(
                        egui::pos2(rect.center().x, picture.bottom() + 2.0),
                        egui::Align2::CENTER_TOP,
                        &item.code,
                        egui::FontId::proportional(11.0),
                        ui.visuals().text_color(),
                    );
                    if response.hovered() {
                        painter.rect_stroke(
                            rect,
                            2.0,
                            ui.visuals().selection.stroke,
                            egui::StrokeKind::Outside,
                        );
                    }
                    if response.on_hover_text("Mở ảnh này").clicked() {
                        actions.chrome.quick = Some(QuickIntent::OpenPrinted(item.code.clone()));
                    }
                }
            });
        });
    ui.label(
        egui::RichText::new("Bấm vào ảnh để mở, rồi «Xếp ảnh in» như thường: tờ in giữ mã cũ.")
            .small()
            .weak(),
    );
}

/// "Người làm": the job iAi does by itself.
fn quick_body(ui: &mut egui::Ui, data: &UiData, actions: &mut UiActions) {
    let ctx = ui.ctx().clone();
    let view = &data.chrome.quick;
    let mut form = ctx
        .data(|d| d.get_temp::<QuickForm>(form_id()))
        .unwrap_or_default();
    if let Some((n, task)) = &view.preset
        && ctx.data(|d| d.get_temp::<u64>(preset_id())) != Some(*n)
    {
        form.task = task.clone();
        let n = *n;
        ctx.data_mut(|d| d.insert_temp(preset_id(), n));
    }
    let offered = |task: &QuickTask| match task {
        QuickTask::ScanCleanup | QuickTask::IdPhotos | QuickTask::IdCards | QuickTask::Printed => {
            true
        }
        QuickTask::Skill(name) => view.skills.iter().any(|s| &s.name == name),
    };
    if !offered(&form.task) {
        form.task = QuickTask::ScanCleanup;
    }
    // A skill chosen anew: its own values.
    if let QuickTask::Skill(name) = &form.task
        && let Some(skill) = view.skills.iter().find(|s| &s.name == name)
    {
        let same = skill.fields.len() == form.fields.len()
            && skill
                .fields
                .iter()
                .zip(&form.fields)
                .all(|(a, b)| a.name == b.name);
        if !same {
            form.fields = skill.fields.clone();
        }
    }
    {
        {
            ui.label(
                egui::RichText::new(
                    "iAi tự làm trên máy này: không cần AI, không cần mạng. Bạn vẫn làm việc \
                     khác được trong lúc chờ.",
                )
                .small()
                .weak(),
            );
            ui.add_space(4.0);
            let running = view.run.as_ref().is_some_and(|r| r.running);
            ui.add_enabled_ui(!running, |ui| {
                ui.label(egui::RichText::new("Việc").strong());
                ui.radio_value(&mut form.task, QuickTask::ScanCleanup, QUICK_SCAN);
                ui.radio_value(&mut form.task, QuickTask::IdPhotos, QUICK_IDS);
                ui.radio_value(&mut form.task, QuickTask::IdCards, QUICK_CARDS);
                ui.radio_value(&mut form.task, QuickTask::Printed, QUICK_PRINTED);
                if !view.skills.is_empty() {
                    ui.add_space(2.0);
                    ui.label(egui::RichText::new("Kỹ năng đã lưu").small().weak());
                    egui::ScrollArea::vertical()
                        .id_salt("quick_skills")
                        .max_height(120.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            for s in &view.skills {
                                ui.horizontal(|ui| {
                                    ui.radio_value(
                                        &mut form.task,
                                        QuickTask::Skill(s.name.clone()),
                                        &s.title,
                                    );
                                    ui.label(egui::RichText::new(&s.status).small().weak());
                                });
                            }
                        });
                }
                ui.add_space(6.0);
                match &form.task {
                    QuickTask::ScanCleanup => {
                        ui.horizontal(|ui| {
                            ui.label("Kiểu");
                            combo(
                                ui,
                                "quick_look",
                                &mut form.look,
                                &[
                                    ("grayscale", "Xám, nền trắng"),
                                    ("bilevel", "Đen trắng (chữ rõ nhất)"),
                                ],
                                170.0,
                            );
                        });
                    }
                    QuickTask::IdPhotos => {
                        ui.label(
                            egui::RichText::new(
                                "Mỗi ảnh trong thư mục là một người. Ảnh không thấy rõ mặt sẽ được \
                                 báo lại.",
                            )
                            .small()
                            .weak(),
                        );
                        ui.horizontal(|ui| {
                            ui.label("Cỡ");
                            combo(ui, "quick_size", &mut form.size, ID_PHOTO_SIZES, 78.0);
                            ui.label("Nền");
                            combo(
                                ui,
                                "quick_backdrop",
                                &mut form.backdrop,
                                &[("white", "Trắng"), ("blue", "Xanh")],
                                78.0,
                            );
                        });
                        ui.horizontal(|ui| {
                            ui.label("Giấy");
                            combo(
                                ui,
                                "quick_paper",
                                &mut form.paper,
                                &[("10x15", "10×15"), ("13x18", "13×18")],
                                78.0,
                            );
                            ui.label("Mỗi người");
                            ui.add(egui::DragValue::new(&mut form.copies).range(1..=20));
                            ui.label("tấm");
                        });
                    }
                    QuickTask::IdCards => {
                        ui.label(
                            egui::RichText::new(
                                "Mọi ảnh căn cước trong thư mục: máy đọc số căn cước để ghép mặt \
                                 trước với mặt sau của cùng người, xếp tất cả vào một tab, mỗi \
                                 người một bản. Thẻ có viền đỏ là thẻ nên xem lại: bấm chuột phải \
                                 lên thẻ để sửa.",
                            )
                            .small()
                            .weak(),
                        );
                    }
                    QuickTask::Printed => printed_body(ui, &view.printed, actions),
                    QuickTask::Skill(name) => {
                        if let Some(s) = view.skills.iter().find(|s| &s.name == name)
                            && !s.description.trim().is_empty()
                        {
                            ui.label(egui::RichText::new(&s.description).small().weak());
                        }
                        skill_fields(ui, &mut form.fields);
                    }
                }
                if form.task == QuickTask::Printed {
                    return;
                }
                ui.add_space(4.0);
                let note = match form.task {
                    QuickTask::ScanCleanup | QuickTask::Skill(_) => {
                        "Kết quả lưu vào thư mục iAi_ket_qua trong thư mục ảnh."
                    }
                    _ => "Kết quả mở ở tab mới; soát xong thì in thẳng hoặc xuất PDF.",
                };
                ui.label(egui::RichText::new(note).small().weak());
                ui.add_space(6.0);
                let ready = !view.folder.is_empty();
                let go = egui::Button::new(
                    egui::RichText::new(format!("{}  Làm", ph::LIGHTNING)).strong(),
                );
                if ui.add_enabled(ready, go).clicked() {
                    actions.chrome.quick = Some(QuickIntent::Start(form.clone()));
                }
            });
            if let Some(run) = &view.run {
                ui.add_space(6.0);
                ui.separator();
                ui.label(egui::RichText::new(&run.title).strong());
                let stage = egui::RichText::new(&run.stage);
                let stage = if run.failed {
                    stage.color(FAIL_RED)
                } else if !run.running {
                    stage.color(OK_GREEN)
                } else {
                    stage
                };
                ui.label(stage);
                ui.horizontal(|ui| {
                    if run.running && ui.button("Dừng").clicked() {
                        actions.chrome.quick = Some(QuickIntent::Stop);
                    }
                    if run.results.is_some() && ui.button("Mở thư mục kết quả").clicked() {
                        actions.chrome.quick = Some(QuickIntent::OpenResults);
                    }
                });
                if run.running {
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(300));
                }
            }
        }
    }
    ctx.data_mut(|d| d.insert_temp(form_id(), form));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::dialogs::stage::Stage;
    use crate::ui::{QuickRunView, QuickSkill, QuickView};

    /// The "Người làm" side alone, in a window of its own.
    fn alone(ctx: &egui::Context, data: &UiData, actions: &mut UiActions) {
        egui::Window::new(BY_HAND_TITLE)
            .fixed_size([SIDE_WIDTH, 0.0])
            .show(ctx, |ui| quick_body(ui, data, actions));
    }

    fn staged(view: QuickView) -> Stage {
        let mut data = UiData::default();
        data.chrome.quick = view;
        Stage::on(data, egui::vec2(1000.0, 800.0), alone)
    }

    /// "In lại ảnh thẻ khách lẻ": the switch, the day's customers, a click
    /// opening one; no "Làm", the job runs on no folder.
    #[test]
    fn printed_id_photos_are_listed_and_opened_by_a_click() {
        use crate::ui::{PrintedItem, PrintedView};
        let shown = staged(QuickView {
            open: true,
            preset: Some((1, QuickTask::Printed)),
            printed: PrintedView {
                on: true,
                folder: r"D:\TiemIn\ANH-THE".to_string(),
                day: "21/12/2026".to_string(),
                today: true,
                items: vec![PrintedItem {
                    code: "261221-007".to_string(),
                    picture: None,
                }],
                ..PrintedView::default()
            },
            ..QuickView::default()
        });
        assert!(shown.says("Đánh mã cho ảnh thẻ khách lẻ"));
        assert!(shown.says("Ngày 21/12/2026"));
        assert!(!shown.says("Hôm nay"));
        assert!(!shown.says(&format!("{}  Làm", ph::LIGHTNING)));
        assert_eq!(
            shown.click("261221-007").0.chrome.quick,
            Some(QuickIntent::OpenPrinted("261221-007".to_string()))
        );
        assert_eq!(
            shown.click("Đánh mã cho ảnh thẻ khách lẻ").0.chrome.quick,
            Some(QuickIntent::Codes(false))
        );
        assert_eq!(
            shown.click(ph::CARET_LEFT).0.chrome.quick,
            Some(QuickIntent::PrintedDay(-1))
        );
    }

    /// The whole window: two tabs, the folder below them, one close.
    #[test]
    fn one_window_holds_both_tabs_under_one_folder() {
        use crate::ui::{AntigravityState, ErrandView};
        let mut data = UiData::default();
        data.chrome.quick = QuickView {
            open: true,
            folder: String::new(),
            ..QuickView::default()
        };
        data.chrome.errand = ErrandView {
            open: true,
            antigravity: AntigravityState::Ready,
            // A job iAi also does by itself, chosen on the AI side.
            preset: Some((1, crate::ui::ErrandJob::ScanCleanup)),
            ..ErrandView::default()
        };
        let shown = Stage::on(data, egui::vec2(1400.0, 900.0), tasks_window);
        let hand_tab = format!("{}  {BY_HAND_TITLE}", ph::USER);
        let ai_tab = format!("{}  {ERRAND_TITLE}", ph::SPARKLE);
        // Two tabs; the job asked for brings "Nhờ AI làm" to the front.
        assert!(shown.says(&hand_tab) && shown.says(&ai_tab));
        assert!(shown.says("Chưa chọn") && shown.says("Gửi cho Gemini"));
        assert!(!shown.says("không cần mạng"));
        assert_eq!(
            shown.click("Chọn thư mục…").0.chrome.quick,
            Some(QuickIntent::PickFolder)
        );
        // Sent from the AI tab, a job iAi does by itself is picked on the
        // other.
        assert_eq!(
            shown
                .click(&format!("{}  {BY_HAND_TITLE}", ph::ARROW_LEFT))
                .0
                .chrome
                .quick,
            Some(QuickIntent::OpenFor(QuickTask::ScanCleanup))
        );
        // A click on the other tab shows it instead.
        shown.click(&hand_tab);
        assert!(shown.says("không cần mạng") && !shown.says("Gửi cho Gemini"));
        shown.click(&ai_tab);
        assert!(shown.says("Gửi cho Gemini") && !shown.says("không cần mạng"));
        // The window stays below the tabs and the ruler.
        let rect = shown
            .ctx
            .memory(|m| m.area_rect(egui::Id::new(QUICK_TITLE)))
            .expect("drawn");
        assert!(
            rect.top() >= crate::ui::work_area_top(&shown.data),
            "{rect:?}"
        );
    }

    fn skill() -> QuickSkill {
        QuickSkill {
            name: "anh-the-hang-loat".to_string(),
            title: "Ảnh thẻ hàng loạt → tờ in → PDF".to_string(),
            description: "Làm ảnh thẻ cho mọi ảnh chân dung trong một thư mục.".to_string(),
            status: "đã dùng 2 lần".to_string(),
            fields: vec![QuickField {
                name: "copies".to_string(),
                label: "Số tấm mỗi người".to_string(),
                value: QuickValue::Number(2.0),
            }],
        }
    }

    #[test]
    fn a_job_starts_on_the_folder_chosen_and_never_without_one() {
        let ready = |folder: &str| {
            staged(QuickView {
                open: true,
                folder: folder.to_string(),
                skills: vec![skill()],
                ..QuickView::default()
            })
        };
        let empty = ready("");
        assert!(empty.says("không cần AI"));
        assert_eq!(empty.click("Làm").0.chrome.quick, None);
        let chosen = ready(r"C:\khach");
        match chosen.click("Làm").0.chrome.quick {
            Some(QuickIntent::Start(form)) => {
                assert_eq!(form.task, QuickTask::ScanCleanup);
                assert_eq!(form.look, "grayscale");
            }
            other => panic!("{other:?}"),
        }
        // A saved skill: its description and its values.
        chosen.click("Ảnh thẻ hàng loạt → tờ in → PDF");
        assert!(chosen.says("Số tấm mỗi người") && chosen.says("mọi ảnh chân dung"));
        match chosen.click("Làm").0.chrome.quick {
            Some(QuickIntent::Start(form)) => {
                assert_eq!(form.task, QuickTask::Skill("anh-the-hang-loat".to_string()));
                assert_eq!(form.fields, skill().fields);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_job_asked_for_is_shown_chosen() {
        let view = |preset| QuickView {
            open: true,
            folder: r"C:\khach".to_string(),
            preset,
            ..QuickView::default()
        };
        let asked = staged(view(Some((1, QuickTask::IdPhotos))));
        assert!(asked.says("Mỗi người") && asked.says("tấm"));
        match asked.click("Làm").0.chrome.quick {
            Some(QuickIntent::Start(form)) => {
                assert_eq!(form.task, QuickTask::IdPhotos);
                assert_eq!((form.size.as_str(), form.copies), ("3x4", 4));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_job_under_way_shows_where_it_stands_and_can_be_stopped() {
        let shown = staged(QuickView {
            open: true,
            folder: r"C:\khach".to_string(),
            run: Some(QuickRunView {
                title: "Làm sạch ảnh chụp giấy tờ · khach".to_string(),
                stage: "Đang làm ảnh 3 / 8…".to_string(),
                running: true,
                failed: false,
                results: Some(r"C:\khach\iAi_ket_qua".to_string()),
            }),
            ..QuickView::default()
        });
        assert!(shown.says("Đang làm ảnh 3 / 8…"));
        assert_eq!(shown.click("Dừng").0.chrome.quick, Some(QuickIntent::Stop));
        assert_eq!(
            shown.click("Mở thư mục kết quả").0.chrome.quick,
            Some(QuickIntent::OpenResults)
        );
        // Nothing new starts while it runs.
        assert_eq!(shown.click("Làm").0.chrome.quick, None);
    }

    /// Opt-in: IAI_UI_SNAPSHOT is a folder; the whole window is drawn there
    /// on each tab, `viec_nhanh_tab_<tab>.png`.
    #[test]
    #[ignore]
    fn probe_dialog_snapshot_of_the_tasks_window() {
        use crate::ui::{AntigravityState, ErrandView};
        let Ok(dir) = std::env::var("IAI_UI_SNAPSHOT") else {
            return;
        };
        for (name, by_ai) in [("nguoi_lam", false), ("nho_ai", true)] {
            let mut data = UiData::default();
            data.chrome.quick = QuickView {
                open: true,
                skills: vec![skill()],
                ..QuickView::default()
            };
            data.chrome.errand = ErrandView {
                open: true,
                antigravity: AntigravityState::Ready,
                ..ErrandView::default()
            };
            let image = crate::ui::snapshot::render(1000.0, 760.0, 1.5, None, |ctx| {
                ctx.data_mut(|d| d.insert_temp(tab_id(), by_ai));
                #[allow(deprecated)]
                egui::CentralPanel::default().show(ctx, |_| {});
                tasks_window(ctx, &data, &mut UiActions::default());
            });
            image
                .save(std::path::Path::new(&dir).join(format!("viec_nhanh_tab_{name}.png")))
                .unwrap();
        }
    }

    /// Opt-in: IAI_UI_SNAPSHOT is a folder; the window is drawn there,
    /// `viec_nhanh_<state>.png`.
    #[test]
    #[ignore]
    fn probe_dialog_snapshot_of_the_quick_window() {
        let Ok(dir) = std::env::var("IAI_UI_SNAPSHOT") else {
            return;
        };
        let base = QuickView {
            open: true,
            folder: r"C:\Users\Admin\Downloads\New folder (11)".to_string(),
            skills: vec![skill()],
            ..QuickView::default()
        };
        let running = QuickView {
            run: Some(QuickRunView {
                title: "Ảnh thẻ cho nhiều người · New folder (11)".to_string(),
                stage: "Đang làm ảnh thẻ 3 / 12…".to_string(),
                running: true,
                failed: false,
                results: None,
            }),
            ..base.clone()
        };
        let done = QuickView {
            run: Some(QuickRunView {
                title: "Làm sạch ảnh chụp giấy tờ · New folder (11)".to_string(),
                stage: "Xong: 8 ảnh đã làm sạch, lưu trong thư mục iAi_ket_qua.".to_string(),
                running: false,
                failed: false,
                results: Some(r"C:\x".to_string()),
            }),
            ..base.clone()
        };
        for (name, view, task) in [
            ("giay_to", base.clone(), QuickTask::ScanCleanup),
            ("anh_the", base.clone(), QuickTask::IdPhotos),
            (
                "ky_nang",
                base,
                QuickTask::Skill("anh-the-hang-loat".to_string()),
            ),
            ("dang_lam", running, QuickTask::IdPhotos),
            ("xong", done, QuickTask::ScanCleanup),
        ] {
            let mut data = UiData::default();
            data.chrome.quick = view;
            let image = crate::ui::snapshot::render(560.0, 640.0, 1.5, None, |ctx| {
                ctx.data_mut(|d| {
                    d.insert_temp(
                        form_id(),
                        QuickForm {
                            task: task.clone(),
                            ..QuickForm::default()
                        },
                    )
                });
                #[allow(deprecated)]
                egui::CentralPanel::default().show(ctx, |_| {});
                alone(ctx, &data, &mut UiActions::default());
            });
            image
                .save(std::path::Path::new(&dir).join(format!("viec_nhanh_{name}.png")))
                .unwrap();
        }
    }
}
