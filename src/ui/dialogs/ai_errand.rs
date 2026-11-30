//! "Nhờ AI làm", a side of the "Việc nhanh" window: pick a job (the
//! customer's folder is chosen above the two sides), and Gemini (in
//! Antigravity) does it on this window; where it stands, and "Dừng". It does
//! not hold the window: the person watches the work on the canvas.

use super::*;
use crate::ui::{AntigravityState, ErrandForm, ErrandIntent, ErrandJob, QuickIntent, QuickTask};

pub(crate) const ERRAND_TITLE: &str = "Nhờ AI làm";
/// The switch for online AI's hard cases; off, iAi's own AI does all.
const ONLINE_SWITCH: &str = "Dùng AI online cho ca khó (thay áo, xóa chữ, nền quá rối)";
const OK_GREEN: egui::Color32 = egui::Color32::from_rgb(40, 160, 70);
/// The most Word files "Nhờ AI làm" opens with one click.
const OPEN_AT_ONCE: usize = 4;
const FAIL_RED: egui::Color32 = egui::Color32::from_rgb(200, 60, 60);

fn form_id() -> egui::Id {
    egui::Id::new("errand_form")
}

/// The last job asked for from elsewhere that the window took.
fn preset_id() -> egui::Id {
    egui::Id::new("errand_preset_taken")
}

/// The clothes online AI is to put on (empty keeps them). `change`: only
/// other clothes are offered ("Thay áo AI"), a white shirt unless picked.
fn shirt_combo(ui: &mut egui::Ui, shirt: &mut String, change: bool) {
    if change && shirt.is_empty() {
        *shirt = "white_shirt".to_string();
    }
    ui.horizontal(|ui| {
        ui.label("Áo");
        let shown = crate::ui::ERRAND_SHIRTS
            .iter()
            .find(|(v, _)| v == shirt)
            .map_or("Giữ nguyên áo", |(_, text)| text);
        egui::ComboBox::from_id_salt("errand_shirt")
            .selected_text(shown)
            .width(170.0)
            .show_ui(ui, |ui| {
                for (v, text) in crate::ui::ERRAND_SHIRTS {
                    if !(change && v.is_empty()) {
                        ui.selectable_value(shirt, v.to_string(), text);
                    }
                }
            });
    });
}

/// A job iAi does by itself on a folder: picks it on the "Người làm" side,
/// which needs no AI.
fn quick_offer(ui: &mut egui::Ui, actions: &mut UiActions, task: QuickTask) {
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("Việc này iAi tự làm được, không cần AI:")
                .small()
                .weak(),
        );
        let go = egui::Button::new(
            egui::RichText::new(format!("{}  {}", ph::ARROW_LEFT, BY_HAND_TITLE)).small(),
        );
        if ui.add(go).clicked() {
            actions.chrome.quick = Some(QuickIntent::OpenFor(task));
        }
    });
}

fn combo(ui: &mut egui::Ui, id: &str, value: &mut String, choices: &[(&str, &str)]) {
    let shown = choices
        .iter()
        .find(|(v, _)| v == value)
        .map_or(value.as_str(), |(_, text)| text)
        .to_string();
    egui::ComboBox::from_id_salt(id)
        .selected_text(shown)
        .width(78.0)
        .show_ui(ui, |ui| {
            for (v, text) in choices {
                ui.selectable_value(value, (*v).to_string(), *text);
            }
        });
}

/// "Nhờ AI làm" as its side of the "Việc nhanh" window shows it.
pub(super) fn errand_body(ui: &mut egui::Ui, data: &UiData, actions: &mut UiActions) {
    let ctx = ui.ctx().clone();
    let view = &data.chrome.errand;
    let mut form = ctx
        .data(|d| d.get_temp::<ErrandForm>(form_id()))
        .unwrap_or_default();
    if let Some((n, job)) = view.preset
        && ctx.data(|d| d.get_temp::<u64>(preset_id())) != Some(n)
    {
        form.job = job;
        ctx.data_mut(|d| d.insert_temp(preset_id(), n));
    }
    if !ErrandJob::ALL.contains(&form.job) {
        form.job = ErrandJob::ScanCleanup;
    }
    errand_controls(ui, data, actions, &mut form);
    // Photos dropped go to a person's box only while the boxes are shown.
    let boxes_shown =
        form.job == ErrandJob::FillForm && view.antigravity == AntigravityState::Ready;
    if !boxes_shown {
        super::forms::forget_zones(&view.forms, actions);
    }
    ctx.data_mut(|d| d.insert_temp(form_id(), form));
}

/// "Nối với Claude / ChatGPT": the person then asks in that app, and it
/// works on this window.
fn assistant_links(ui: &mut egui::Ui, view: &crate::ui::ErrandView, actions: &mut UiActions) {
    if view.assistants.is_empty() {
        return;
    }
    egui::CollapsingHeader::new("Nối Claude, ChatGPT với iAi")
        .id_salt("errand_assistants")
        .default_open(view.assistants.iter().any(|a| a.installed && !a.connected))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(
                    "Nối một lần, rồi nhắn việc ngay trong Claude hoặc ChatGPT (Codex):                      AI làm trên ảnh đang mở ở đây.",
                )
                .small()
                .weak(),
            );
            ui.horizontal_wrapped(|ui| {
                for a in &view.assistants {
                    let name = a.which.label();
                    let text = if a.connected {
                        format!("{} {name} đã nối", ph::CHECK)
                    } else {
                        format!("Nối với {name}")
                    };
                    let button = ui
                        .add_enabled(a.installed, egui::Button::new(text))
                        .on_disabled_hover_text(format!("Máy này chưa có {name}"));
                    if button.clicked() {
                        actions.chrome.errand = Some(ErrandIntent::ConnectAssistant(a.which));
                    }
                }
            });
            if let Some(note) = &view.assistant_note {
                ui.label(egui::RichText::new(note).small());
            }
        });
    ui.add_space(4.0);
}

fn errand_controls(
    ui: &mut egui::Ui,
    data: &UiData,
    actions: &mut UiActions,
    form: &mut ErrandForm,
) {
    let view = &data.chrome.errand;
    assistant_links(ui, view, actions);
    {
        {
            match view.antigravity {
                AntigravityState::Absent => {
                    ui.label(
                        "Tính năng này nhờ Gemini trong Antigravity (ứng dụng AI của Google) làm \
                         việc ngay trên iAi. Máy này chưa có Antigravity: cài và đăng nhập \
                         Antigravity trước, rồi mở lại hộp này.",
                    );
                    ui.add_space(4.0);
                    quick_offer(ui, actions, QuickTask::ScanCleanup);
                    return;
                }
                AntigravityState::NotConnected => {
                    ui.label(
                        "iAi chưa nối với Antigravity. Bấm nút dưới để iAi tự cài (làm một lần). \
                         Antigravity sẽ khởi động lại: việc đang chạy trong Antigravity sẽ dừng.",
                    );
                    ui.add_space(4.0);
                    if ui.button("Nối với Antigravity").clicked() {
                        actions.chrome.errand = Some(ErrandIntent::Connect);
                    }
                    if let Some(note) = &view.connect_note {
                        ui.label(egui::RichText::new(note).small().color(FAIL_RED));
                    }
                    return;
                }
                AntigravityState::Ready => {}
            }
            if let Some(note) = &view.connect_note {
                ui.label(egui::RichText::new(note).small().weak());
            }
            let running = view.run.as_ref().is_some_and(|r| r.running);
            ui.add_enabled_ui(!running, |ui| {
                ui.label(egui::RichText::new("Việc").strong());
                for job in ErrandJob::ALL {
                    ui.radio_value(&mut form.job, job, job.label());
                }
                // The author's video of the job, once the news names one.
                if let Some(url) = data.chrome.news.news.videos.get(form.job.key()) {
                    let watch = format!("{}  Xem video hướng dẫn", ph::PLAY_CIRCLE);
                    if ui.link(watch).clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                    }
                }
                ui.add_space(6.0);
                if form.job.on_open_doc() {
                    let dress = form.job == ErrandJob::DressIdPhoto;
                    let vector = form.job == ErrandJob::Vectorize;
                    let (what, none) = if vector {
                        (
                            "Hình cần vẽ lại",
                            "Chưa mở hình nào: mở ảnh hoa văn / logo trước",
                        )
                    } else {
                        ("Ảnh cần sửa", "Chưa mở ảnh nào: mở ảnh cần sửa trước")
                    };
                    ui.label(egui::RichText::new(what).strong());
                    let photo = match &view.photo {
                        Some(title) => egui::RichText::new(title.as_str()).small(),
                        None => egui::RichText::new(none).weak(),
                    };
                    ui.add(egui::Label::new(photo).truncate());
                    let about = if vector {
                        "Gemini vẽ lại từng đối tượng như người làm: vòng tròn ra vòng tròn, \
                         chữ ra chữ thật sửa được, mỗi thứ một lớp trong nhóm «Vẽ lại vector»; \
                         danh sách việc hiện ở đây, bấm Dừng lúc nào cũng được. Lưu SVG + PDF \
                         vào thư mục iAi_ket_qua cạnh ảnh. Ảnh nhỏ thì phóng to trước. Logo phải \
                         là của khách hoặc khách được phép dùng."
                    } else if dress {
                        "Gemini vẽ lại ảnh với áo mới, về thành một lớp mới trên ảnh này: tô mặt \
                         nạ để chỉ giữ phần áo, chỉnh lại chỗ cổ nếu cần."
                    } else {
                        "Ảnh AI vẽ về thành lớp mới trên chính ảnh này (che mặt nạ để giữ \
                         lại phần nào của ảnh gốc), một bản lưu trong thư mục iAi_ket_qua cạnh \
                         ảnh. Xem kỹ khuôn mặt trước khi in."
                    };
                    ui.label(egui::RichText::new(about).small().weak());
                    if dress {
                        ui.add_space(4.0);
                        shirt_combo(ui, &mut form.shirt, true);
                    }
                } else if form.job == ErrandJob::FillForm {
                    super::forms::forms_panel(ui, &view.forms, actions);
                } else if view.folder.is_empty() {
                    ui.label(
                        egui::RichText::new("Chọn thư mục ảnh của khách ở trên trước.")
                            .small()
                            .weak(),
                    );
                }
                if form.job == ErrandJob::IdPhotos {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label("Cỡ");
                        combo(
                            ui,
                            "errand_size",
                            &mut form.size,
                            super::quick_tasks::ID_PHOTO_SIZES,
                        );
                        ui.label("Nền");
                        combo(
                            ui,
                            "errand_backdrop",
                            &mut form.backdrop,
                            &[("white", "Trắng"), ("blue", "Xanh")],
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label("Giấy");
                        combo(
                            ui,
                            "errand_paper",
                            &mut form.paper,
                            &[("10x15", "10×15"), ("13x18", "13×18")],
                        );
                        ui.label("Mỗi người");
                        ui.add(egui::DragValue::new(&mut form.copies).range(1..=40));
                        ui.label("tấm");
                    });
                }
                if form.job == ErrandJob::Vectorize {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label("Cỡ in");
                        combo(
                            ui,
                            "errand_print",
                            &mut form.print,
                            &[("A5", "A5"), ("A4", "A4"), ("A3", "A3"), ("A2", "A2")],
                        );
                    });
                }
                let by_itself = match form.job {
                    ErrandJob::ScanCleanup => Some(QuickTask::ScanCleanup),
                    ErrandJob::IdPhotos if !form.online => Some(QuickTask::IdPhotos),
                    _ => None,
                };
                if let Some(task) = by_itself {
                    ui.add_space(2.0);
                    quick_offer(ui, actions, task);
                }
                if form.job.online_ok() {
                    ui.add_space(4.0);
                    ui.checkbox(&mut form.online, ONLINE_SWITCH);
                    if form.online {
                        ui.label(
                            egui::RichText::new(
                                "Gemini vẽ lại những ảnh này: xem kỹ khuôn mặt trước khi in. \
                                 Ảnh khác vẫn làm bằng AI offline của iAi.",
                            )
                            .small()
                            .weak(),
                        );
                        if form.job == ErrandJob::IdPhotos {
                            shirt_combo(ui, &mut form.shirt, false);
                        }
                    }
                }
                ui.add_space(6.0);
                let hint = match form.job {
                    ErrandJob::Other => {
                        "Viết việc cần làm, ví dụ: ghép 4 ảnh thành một tờ A4 rồi xuất PDF"
                    }
                    ErrandJob::EditPhoto => {
                        "Sửa gì, ví dụ: thay áo sơ mi trắng, nền xanh trơn; xóa chữ trên áo"
                    }
                    ErrandJob::DressIdPhoto => "Dặn thêm (không bắt buộc), ví dụ: áo cổ tròn",
                    ErrandJob::Vectorize => {
                        "Dặn thêm (không bắt buộc), ví dụ: chỉ vẽ logo góc trên; tô màu đỏ đô"
                    }
                    ErrandJob::FillForm => {
                        "Yêu cầu, ví dụ: thuê 12 tháng từ 01/12/2026, 5 triệu một tháng, cọc 2 \
                         tháng"
                    }
                    _ => "Dặn thêm (không bắt buộc), ví dụ: chị Lan 8 tấm",
                };
                ui.add(
                    egui::TextEdit::multiline(&mut form.note)
                        .hint_text(hint)
                        .desired_rows(2)
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(6.0);
                let needs_words = matches!(form.job, ErrandJob::Other | ErrandJob::EditPhoto);
                let has_input = if form.job.on_open_doc() {
                    view.photo.is_some()
                } else if form.job == ErrandJob::FillForm {
                    view.forms.ready(!form.note.trim().is_empty())
                } else {
                    !view.folder.is_empty()
                };
                let ready = has_input && (!needs_words || !form.note.trim().is_empty());
                let send = egui::Button::new(
                    egui::RichText::new(format!("{}  Gửi cho Gemini", ph::PAPER_PLANE_TILT))
                        .strong(),
                );
                if ui.add_enabled(ready, send).clicked() {
                    actions.chrome.errand = Some(ErrandIntent::Send(form.clone()));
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
                if run.steps > 0 {
                    ui.label(
                        egui::RichText::new(format!("{} bước · vừa làm: {}", run.steps, run.last))
                            .small()
                            .weak(),
                    );
                }
                if let Some(progress) = &run.progress {
                    ui.label(egui::RichText::new(progress).small().strong());
                }
                // The person's own judgement of a redraw: no more rounds, or
                // one more (told the agent).
                if run.judged {
                    match run.verdict {
                        Some(true) => {
                            ui.label(
                                egui::RichText::new("Bạn đã duyệt: Đạt")
                                    .small()
                                    .color(OK_GREEN),
                            );
                        }
                        Some(false) => {
                            ui.label(
                                egui::RichText::new("Bạn đã yêu cầu soát thêm một vòng").small(),
                            );
                        }
                        None => {}
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Đạt").clicked() {
                            actions.chrome.errand = Some(ErrandIntent::Approve);
                        }
                        if ui.button("Soát thêm một vòng").clicked() {
                            actions.chrome.errand = Some(ErrandIntent::ReviewAgain);
                        }
                    });
                }
                if !run.faults.is_empty() {
                    ui.label(egui::RichText::new("Bên soát ghi:").small());
                    for f in &run.faults {
                        ui.label(egui::RichText::new(format!("· {f}")).small().weak());
                    }
                }
                if !run.plan.is_empty() {
                    let done = run.plan.iter().filter(|(_, d)| *d).count();
                    ui.label(
                        egui::RichText::new(format!("Đã vẽ {done}/{} phần", run.plan.len()))
                            .small(),
                    );
                    egui::ScrollArea::vertical()
                        .id_salt("errand_plan")
                        .max_height(140.0)
                        .show(ui, |ui| {
                            // The first not yet drawn is the one under way.
                            let now = run.plan.iter().position(|(_, d)| !*d);
                            for (k, (item, drawn)) in run.plan.iter().enumerate() {
                                let mark = if *drawn {
                                    ph::CHECK
                                } else if Some(k) == now && run.running {
                                    ph::HOURGLASS
                                } else {
                                    "·"
                                };
                                let text = egui::RichText::new(format!("{mark} {item}")).small();
                                ui.label(if *drawn { text.weak() } else { text });
                            }
                        });
                }
                ui.horizontal(|ui| {
                    if run.running && ui.button("Dừng").clicked() {
                        actions.chrome.errand = Some(ErrandIntent::Stop);
                    }
                    // A few files open at once (a customer's set of papers);
                    // many (a paper each for a house of tenants) are in the
                    // folder.
                    let open = match run.files.len() {
                        0 => None,
                        1 => Some(format!("{}  Mở file Word", ph::FILE_DOC)),
                        n if n <= OPEN_AT_ONCE => {
                            Some(format!("{}  Mở {n} file Word", ph::FILE_DOC))
                        }
                        _ => None,
                    };
                    if let Some(open) = open
                        && ui.button(open).clicked()
                    {
                        actions.run(
                            super::forms::FORMS_WINDOW,
                            serde_json::json!({"op": "open_file", "paths": run.files}),
                        );
                    }
                    if run.results.is_some() && ui.button("Mở thư mục kết quả").clicked() {
                        actions.chrome.errand = Some(ErrandIntent::OpenResults);
                    }
                });
                if run.running {
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(500));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::dialogs::stage::Stage;
    use crate::ui::{ErrandRunView, ErrandView};

    /// The "Nhờ AI làm" side alone, in a window of its own.
    fn alone(ctx: &egui::Context, data: &UiData, actions: &mut UiActions) {
        egui::Window::new(ERRAND_TITLE)
            .fixed_size([400.0, 0.0])
            .show(ctx, |ui| errand_body(ui, data, actions));
    }

    fn staged(view: ErrandView) -> Stage {
        let mut data = UiData::default();
        data.chrome.errand = view;
        Stage::on(data, egui::vec2(1000.0, 800.0), alone)
    }

    #[test]
    fn the_authors_video_of_the_job_shows_once_the_news_names_one() {
        let ready = ErrandView {
            open: true,
            antigravity: AntigravityState::Ready,
            ..ErrandView::default()
        };
        assert!(!staged(ready.clone()).says("Xem video hướng dẫn"));
        let mut data = UiData::default();
        data.chrome.errand = ready;
        let mut loaded = crate::author_news::Loaded::default();
        let url = "https://youtu.be/in-can-cuoc";
        loaded
            .news
            .videos
            .insert(ErrandJob::IdCards.key().to_string(), url.to_string());
        data.chrome.news = std::sync::Arc::new(loaded);
        let shown = Stage::on(data, egui::vec2(1000.0, 800.0), alone);
        let (_, opened) = shown.click("Xem video hướng dẫn");
        assert_eq!(opened, vec![url.to_string()]);
        // Another job has none.
        shown.click(ErrandJob::ScanCleanup.label());
        assert!(!shown.says("Xem video hướng dẫn"));
    }

    #[test]
    fn it_asks_to_connect_first_then_sends_the_job_on_the_folder() {
        let absent = staged(ErrandView {
            open: true,
            ..ErrandView::default()
        });
        assert!(absent.says("chưa có Antigravity"));

        let unconnected = staged(ErrandView {
            open: true,
            antigravity: AntigravityState::NotConnected,
            ..ErrandView::default()
        });
        assert_eq!(
            unconnected.click("Nối với Antigravity").0.chrome.errand,
            Some(ErrandIntent::Connect)
        );

        let ready = |folder: &str| {
            staged(ErrandView {
                open: true,
                antigravity: AntigravityState::Ready,
                folder: folder.to_string(),
                ..ErrandView::default()
            })
        };
        // No folder yet: nothing is sent, and the folder is asked for above.
        let empty = ready("");
        assert!(empty.says("Chọn thư mục ảnh của khách ở trên"));
        assert_eq!(empty.click("Gửi cho Gemini").0.chrome.errand, None);
        // A folder: the job picked goes.
        let chosen = ready(r"C:\khach");
        chosen.click(ErrandJob::ScanCleanup.label());
        let sent = chosen.click("Gửi cho Gemini").0.chrome.errand;
        match sent {
            Some(ErrandIntent::Send(form)) => assert_eq!(form.job, ErrandJob::ScanCleanup),
            other => panic!("{other:?}"),
        }
        // "Việc khác" needs words first.
        chosen.click(ErrandJob::Other.label());
        assert!(chosen.says("Viết việc cần làm"));
        assert_eq!(chosen.click("Gửi cho Gemini").0.chrome.errand, None);
    }

    #[test]
    fn online_ai_is_a_switch_off_by_default_and_never_for_id_cards() {
        let shown = staged(ErrandView {
            open: true,
            antigravity: AntigravityState::Ready,
            folder: r"C:\khach".to_string(),
            ..ErrandView::default()
        });
        // ID cards: no switch.
        assert!(!shown.says(ONLINE_SWITCH));
        // ID photos have it.
        {
            shown.click(ErrandJob::IdPhotos.label());
            assert!(shown.says(ONLINE_SWITCH) && !shown.says("Giữ nguyên áo"));
            let off = shown.click("Gửi cho Gemini").0.chrome.errand;
            assert!(matches!(off, Some(ErrandIntent::Send(f)) if !f.online));
            shown.click(ONLINE_SWITCH);
            assert!(shown.says("Giữ nguyên áo") && shown.says("xem kỹ khuôn mặt"));
            let on = shown.click("Gửi cho Gemini").0.chrome.errand;
            assert!(matches!(on, Some(ErrandIntent::Send(f)) if f.online && f.shirt.is_empty()));
        }
        // "Việc khác", in every build: the switch, no clothes to pick.
        shown.click(ErrandJob::Other.label());
        assert!(shown.says(ONLINE_SWITCH) && !shown.says("Giữ nguyên áo"));
        shown.click(ErrandJob::ScanCleanup.label());
        assert!(!shown.says(ONLINE_SWITCH));
    }

    #[test]
    fn the_open_photo_is_edited_with_words_and_no_folder() {
        let staged_with = |photo: Option<&str>| {
            staged(ErrandView {
                open: true,
                antigravity: AntigravityState::Ready,
                photo: photo.map(str::to_string),
                ..ErrandView::default()
            })
        };
        // No photo open: nothing to send.
        let none = staged_with(None);
        none.click(ErrandJob::EditPhoto.label());
        assert!(none.says("Chưa mở ảnh nào") && !none.says("Chọn thư mục ảnh"));
        assert_eq!(none.click("Gửi cho Gemini").0.chrome.errand, None);
        // A photo: the words first, then it goes; no folder is asked for.
        let open = staged_with(Some("chi_lan.jpg"));
        open.click(ErrandJob::EditPhoto.label());
        assert!(open.says("chi_lan.jpg") && open.says("lớp mới"));
        assert!(!open.says(ONLINE_SWITCH));
        assert_eq!(open.click("Gửi cho Gemini").0.chrome.errand, None);
        open.click("Sửa gì, ví dụ: thay áo sơ mi trắng, nền xanh trơn; xóa chữ trên áo");
        open.type_text("thay áo sơ mi trắng");
        match open.click("Gửi cho Gemini").0.chrome.errand {
            Some(ErrandIntent::Send(form)) => {
                assert_eq!(form.job, ErrandJob::EditPhoto);
                assert_eq!(form.note, "thay áo sơ mi trắng");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_id_photo_is_dressed_on_the_window_shown_chosen_when_asked_for() {
        let view = |preset| ErrandView {
            open: true,
            antigravity: AntigravityState::Ready,
            photo: Some("chi_lan.jpg".to_string()),
            preset,
            ..ErrandView::default()
        };
        let asked = staged(view(Some((1, ErrandJob::DressIdPhoto))));
        assert!(asked.says("Thay áo AI") && asked.says("chi_lan.jpg"));
        // Other clothes only: a white shirt unless picked, nothing of
        // shoulders.
        assert!(asked.says("Sơ mi trắng") && !asked.says("Giữ nguyên áo"));
        assert!(!asked.says("lấp") && asked.says("lớp mới"));
        assert!(!asked.says(ONLINE_SWITCH) && !asked.says("Chọn thư mục ảnh"));
        // No words needed: it goes as it is, in a white shirt.
        match asked.click("Gửi cho Gemini").0.chrome.errand {
            Some(ErrandIntent::Send(form)) => {
                assert_eq!(form.job, ErrandJob::DressIdPhoto);
                assert_eq!(form.shirt, "white_shirt");
            }
            other => panic!("{other:?}"),
        }
        // Once taken, the person's own pick stands.
        asked.click(ErrandJob::ScanCleanup.label());
        assert!(!asked.says("Sơ mi trắng"));
    }

    #[test]
    fn a_form_goes_with_the_cards_dropped_on_its_people_and_its_file_opens_in_word() {
        use crate::ui::dialogs::{FORMS_WINDOW, FormRole, FormsView};
        use std::path::PathBuf;
        let side = |role: &str, vi: &str| FormRole {
            role: role.to_string(),
            role_vi: vi.to_string(),
            many: false,
        };
        let template = PathBuf::from("C:/mau/hợp đồng thuê nhà.docx");
        let forms = FormsView {
            templates: std::sync::Arc::new(vec![template.clone()]),
            picked: vec![template],
            roles: vec![side("ben_a", "Bên A"), side("ben_b", "Bên B")],
            ..FormsView::default()
        };
        let view = |forms: FormsView| ErrandView {
            open: true,
            antigravity: AntigravityState::Ready,
            folder: r"C:\khach".to_string(),
            forms,
            ..ErrandView::default()
        };
        let hint = "Yêu cầu, ví dụ: thuê 12 tháng từ 01/12/2026, 5 triệu một tháng, cọc 2 tháng";
        let empty = staged(view(forms.clone()));
        empty.click(ErrandJob::FillForm.label());
        assert!(empty.says("Bên A") && empty.says("Bên B") && empty.says("Kéo ảnh căn cước"));
        assert!(!empty.says("Chọn thư mục ảnh") && !empty.says(ONLINE_SWITCH));
        // No card and no words: nothing to work from.
        assert_eq!(empty.click("Gửi cho Gemini").0.chrome.errand, None);
        // Words alone will do.
        empty.click(hint);
        empty.type_text("hợp đồng 12 tháng");
        match empty.click("Gửi cho Gemini").0.chrome.errand {
            Some(ErrandIntent::Send(form)) => {
                assert_eq!(form.job, ErrandJob::FillForm);
                assert_eq!(form.note, "hợp đồng 12 tháng");
            }
            other => panic!("{other:?}"),
        }
        // The cards of one side will too.
        let mut carded = forms.clone();
        carded
            .cards
            .insert("ben_a".to_string(), vec![PathBuf::from("C:/zalo/a.jpg")]);
        let carded = staged(view(carded));
        carded.click(ErrandJob::FillForm.label());
        assert!(carded.says("1 ảnh"));
        assert!(matches!(
            carded.click("Gửi cho Gemini").0.chrome.errand,
            Some(ErrandIntent::Send(_))
        ));
        // Another job: the boxes are forgotten.
        let mut drawn = forms;
        drawn.zones = vec![(
            "ben_a".to_string(),
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(9.0, 9.0)),
        )];
        let other = staged(view(drawn));
        let actions = other.click(ErrandJob::ScanCleanup.label()).0;
        let forgot = actions.commands.iter().any(|c| {
            c.command == FORMS_WINDOW && c.args == serde_json::json!({"op": "zones", "zones": []})
        });
        assert!(forgot);
        // Done: the Word file it made opens.
        let done = staged(ErrandView {
            run: Some(ErrandRunView {
                title: "iAi · Điền giấy · hợp đồng thuê nhà".to_string(),
                stage: "Xong. Xem lại kết quả trước khi in.".to_string(),
                files: vec![r"C:\mau\Đã điền\HĐ - A.docx".to_string()],
                ..ErrandRunView::default()
            }),
            ..view(FormsView::default())
        });
        let asked = done.click("Mở file Word").0;
        assert_eq!(asked.commands[0].command, FORMS_WINDOW);
        assert_eq!(
            asked.commands[0].args,
            serde_json::json!({"op": "open_file", "paths": [r"C:\mau\Đã điền\HĐ - A.docx"]})
        );
        // A customer's set of papers opens at once; a house of tenants' is
        // left to the folder.
        let papers = |n: usize| {
            staged(ErrandView {
                run: Some(ErrandRunView {
                    title: "iAi · Điền giấy · đơn xin việc + sơ yếu lý lịch".to_string(),
                    stage: "Xong. Xem lại kết quả trước khi in.".to_string(),
                    results: Some(r"C:\mau\Đã điền".to_string()),
                    files: (0..n)
                        .map(|k| format!(r"C:\mau\Đã điền\{k}.docx"))
                        .collect(),
                    ..ErrandRunView::default()
                }),
                ..view(FormsView::default())
            })
        };
        let two = papers(2);
        assert_eq!(
            two.click("Mở 2 file Word").0.commands[0].args["paths"]
                .as_array()
                .map(Vec::len),
            Some(2)
        );
        let many = papers(OPEN_AT_ONCE + 1);
        assert!(!many.says("file Word") && many.says("Mở thư mục kết quả"));
    }

    #[test]
    fn an_errand_under_way_shows_where_it_stands_and_can_be_stopped() {
        let shown = staged(ErrandView {
            open: true,
            antigravity: AntigravityState::Ready,
            folder: r"C:\khach".to_string(),
            run: Some(ErrandRunView {
                title: "iAi · In căn cước lên A4 · khach".to_string(),
                stage: "Gemini đang làm trên iAi".to_string(),
                steps: 3,
                last: "Cắt phối cảnh".to_string(),
                running: true,
                failed: false,
                results: Some(r"C:\khach\iAi_ket_qua".to_string()),
                files: Vec::new(),
                plan: vec![
                    ("Vòng viền".to_string(), true),
                    ("Bông lúa trái".to_string(), false),
                    ("Chữ".to_string(), false),
                ],
                progress: Some("Đã vẽ 30/75 vùng · đang vẽ".to_string()),
                faults: vec!["Vùng 12: chữ nhỏ quá".to_string()],
                judged: false,
                verdict: None,
            }),
            ..ErrandView::default()
        });
        assert!(
            shown.says("Gemini đang làm trên iAi") && shown.says("3 bước · vừa làm: Cắt phối cảnh")
        );
        // A redraw's plan: what is drawn, what is under way.
        assert!(shown.says("Đã vẽ 1/3 phần") && shown.says("Bông lúa trái"));
        // A guided redraw: its regions and what the review found.
        assert!(shown.says("Đã vẽ 30/75 vùng · đang vẽ") && shown.says("Vùng 12: chữ nhỏ quá"));
        // A redraw the person may judge: «Đạt» and «Soát thêm một vòng».
        let judged = staged(ErrandView {
            open: true,
            antigravity: AntigravityState::Ready,
            run: Some(ErrandRunView {
                title: "iAi · Vẽ lại".to_string(),
                judged: true,
                ..ErrandRunView::default()
            }),
            ..ErrandView::default()
        });
        assert_eq!(
            judged.click("Đạt").0.chrome.errand,
            Some(ErrandIntent::Approve)
        );
        assert_eq!(
            judged.click("Soát thêm một vòng").0.chrome.errand,
            Some(ErrandIntent::ReviewAgain)
        );
        assert_eq!(
            shown.click("Dừng").0.chrome.errand,
            Some(ErrandIntent::Stop)
        );
        assert_eq!(
            shown.click("Mở thư mục kết quả").0.chrome.errand,
            Some(ErrandIntent::OpenResults)
        );
        // Nothing new is sent while it runs.
        assert_eq!(shown.click("Gửi cho Gemini").0.chrome.errand, None);
    }

    /// Opt-in: IAI_UI_SNAPSHOT is a folder; the window is drawn there,
    /// `nho_ai_lam_<state>.png`.
    #[test]
    #[ignore]
    fn probe_dialog_snapshot_of_the_errand_window() {
        let Ok(dir) = std::env::var("IAI_UI_SNAPSHOT") else {
            return;
        };
        let base = ErrandView {
            open: true,
            antigravity: AntigravityState::Ready,
            folder: r"C:\Users\Admin\Downloads\New folder (11)".to_string(),
            ..ErrandView::default()
        };
        let running = ErrandView {
            run: Some(ErrandRunView {
                title: "iAi · In căn cước lên A4 · New folder (11)".to_string(),
                stage: "Gemini đang làm trên iAi".to_string(),
                steps: 7,
                last: "Xếp căn cước lên A4".to_string(),
                running: true,
                failed: false,
                results: Some(r"C:\x".to_string()),
                files: Vec::new(),
                plan: Vec::new(),
                ..ErrandRunView::default()
            }),
            ..base.clone()
        };
        let unconnected = ErrandView {
            antigravity: AntigravityState::NotConnected,
            ..base.clone()
        };
        let form = {
            use crate::ui::dialogs::{FormRole, FormsView};
            use std::path::PathBuf;
            let side = |role: &str, vi: &str| FormRole {
                role: role.to_string(),
                role_vi: vi.to_string(),
                many: false,
            };
            let template = PathBuf::from(r"C:\Users\Admin\Documents\mau\Hợp đồng thuê nhà.docx");
            let mut forms = FormsView {
                templates: std::sync::Arc::new(vec![template.clone()]),
                picked: vec![template],
                roles: vec![
                    side("ben_a", "Bên A (bên cho thuê)"),
                    side("ben_b", "Bên B (bên thuê)"),
                ],
                ..FormsView::default()
            };
            forms.cards.insert(
                "ben_a".to_string(),
                vec![
                    PathBuf::from(r"C:\zalo\z6012_mat_truoc.jpg"),
                    PathBuf::from(r"C:\zalo\z6012_mat_sau.jpg"),
                ],
            );
            ErrandView {
                forms,
                ..base.clone()
            }
        };
        for (name, view, job, online) in [
            ("dien_mau", form, ErrandJob::FillForm, false),
            ("san_sang", base.clone(), ErrandJob::IdCards, false),
            ("anh_the", base.clone(), ErrandJob::IdPhotos, false),
            ("anh_the_online", base.clone(), ErrandJob::IdPhotos, true),
            (
                "thay_ao",
                ErrandView {
                    photo: Some("chi_lan.jpg".to_string()),
                    ..base
                },
                ErrandJob::DressIdPhoto,
                false,
            ),
            ("dang_lam", running, ErrandJob::IdCards, false),
            ("chua_noi", unconnected, ErrandJob::IdCards, false),
        ] {
            let mut data = UiData::default();
            data.chrome.errand = view;
            let image = crate::ui::snapshot::render(560.0, 640.0, 1.5, None, |ctx| {
                ctx.data_mut(|d| {
                    d.insert_temp(
                        form_id(),
                        ErrandForm {
                            job,
                            online,
                            shirt: if online { "white_shirt" } else { "" }.to_string(),
                            ..ErrandForm::default()
                        },
                    )
                });
                #[allow(deprecated)]
                egui::CentralPanel::default().show(ctx, |_| {});
                alone(ctx, &data, &mut UiActions::default());
            });
            image
                .save(std::path::Path::new(&dir).join(format!("nho_ai_lam_{name}.png")))
                .unwrap();
        }
    }
}
