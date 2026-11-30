//! «Điền giấy tờ theo mẫu» in "Nhờ AI làm": the Word templates picked
//! from the shop's folder (one, or several for one customer), a box for each
//! person they name (Bên A, Bên B…, as `forms.learn` finds them) to drop
//! their ID card photos on, and the person's words in the errand's own box.
//! Gemini reads the cards, works out the rest and fills new Word files
//! beside the templates. A box's right click: its photos off, a paper for
//! each of many customers, a regular customer kept or brought back.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui_phosphor::regular as ph;
use serde::Deserialize;
use serde_json::json;

use crate::ui::UiActions;

pub(crate) const FORMS_TITLE: &str = "Điền giấy tờ theo mẫu";

/// What the panel asks of the app itself, never of the engine: `op` is
/// folder (choose the folder of templates), template (`path`: learn it, the
/// one template), toggle (`path`: one template more, or one less), pick
/// (`role`: choose that person's card photos), clear (`role`), each (`role`,
/// `on`: that box takes many customers, a paper each), keep (`role`, `name`:
/// its photos kept as a regular customer), recall (`role`, `name`), forget
/// (`name`), zones (`zones`: `[{role, rect: [x0, y0, x1, y1]}]`, the boxes as
/// drawn, so that photos dropped on one go to its person), open_file
/// (`path` or `paths`, in Word).
pub(crate) const FORMS_WINDOW: &str = "forms.window";

const WARNING: egui::Color32 = egui::Color32::from_rgb(235, 170, 100);
const ZONE_HEIGHT: f32 = 62.0;
const ZONE_GAP: f32 = 8.0;

/// A person the template names, as `forms.learn` lists them.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FormRole {
    pub role: String,
    pub role_vi: String,
    /// A table of people, one a row: the cards of all of them go in one box.
    #[serde(default)]
    pub many: bool,
}

/// The panel as the app shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FormsView {
    /// The folder of templates, and the templates in it.
    pub folder: Option<PathBuf>,
    pub templates: Arc<Vec<PathBuf>>,
    /// The templates picked, in the order picked, and the people they name
    /// (each once).
    pub picked: Vec<PathBuf>,
    pub roles: Vec<FormRole>,
    /// The ID card photos given each person, by role.
    pub cards: BTreeMap<String, Vec<PathBuf>>,
    /// The person whose box takes many customers' cards, a paper each.
    pub each: Option<String>,
    /// The regular customers kept, by name.
    pub regulars: Arc<Vec<String>>,
    /// The boxes as the app last heard of them.
    pub zones: Vec<(String, egui::Rect)>,
    pub error: Option<String>,
}

impl FormsView {
    /// There is enough for the AI to work from: a template, and a card or
    /// the person's words.
    pub fn ready(&self, words: bool) -> bool {
        let cards = self
            .roles
            .iter()
            .any(|r| self.cards.get(&r.role).is_some_and(|c| !c.is_empty()));
        !self.picked.is_empty() && self.error.is_none() && (cards || words)
    }
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The template's line: the templates of the folder, and the folder.
fn template_row(ui: &mut egui::Ui, view: &FormsView, actions: &mut UiActions) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Mẫu").strong());
        if view.templates.is_empty() {
            let pick = format!("{}  Chọn thư mục mẫu…", ph::FOLDER_OPEN);
            if ui.button(pick).clicked() {
                actions.run(FORMS_WINDOW, json!({"op": "folder"}));
            }
            if view.folder.is_some() {
                ui.label(egui::RichText::new("(không có file Word)").small().weak());
            }
            return;
        }
        let shown = if view.picked.is_empty() {
            "Chọn mẫu giấy…".to_string()
        } else {
            view.picked
                .iter()
                .map(|p| stem(p))
                .collect::<Vec<_>>()
                .join(" + ")
        };
        let width = (ui.available_width() - 36.0).max(120.0);
        // A name picks that template alone; its tick adds it to those
        // picked, or takes it off, and leaves the list open for more.
        egui::ComboBox::from_id_salt("forms_template")
            .selected_text(shown)
            .width(width)
            .height(420.0)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show_ui(ui, |ui| {
                for path in view.templates.iter() {
                    let picked = view.picked.contains(path);
                    let path_text = path.display().to_string();
                    ui.horizontal(|ui| {
                        let mut ticked = picked;
                        if ui.checkbox(&mut ticked, "").changed() {
                            actions.run(FORMS_WINDOW, json!({"op": "toggle", "path": path_text}));
                        }
                        let alone = picked && view.picked.len() == 1;
                        if ui.selectable_label(picked, stem(path)).clicked() {
                            if !alone {
                                actions.run(
                                    FORMS_WINDOW,
                                    json!({"op": "template", "path": path_text}),
                                );
                            }
                            ui.close();
                        }
                    });
                }
            });
        let folder = ui.button(ph::FOLDER_OPEN);
        if folder.on_hover_text("Đổi thư mục mẫu").clicked() {
            actions.run(FORMS_WINDOW, json!({"op": "folder"}));
        }
    });
}

/// `text` on one line at most `width` wide, cut with "…".
fn one_line(
    ui: &egui::Ui,
    text: &str,
    size: f32,
    color: egui::Color32,
    width: f32,
) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_string(),
        egui::TextFormat::simple(egui::FontId::proportional(size), color),
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    ui.fonts_mut(|f| f.layout_job(job))
}

/// A person's box, as the panel draws it.
struct Zone<'a> {
    role: &'a FormRole,
    cards: &'a [PathBuf],
    /// It takes many customers' cards, a paper each.
    each: bool,
    regulars: &'a [String],
}

/// What a box's right click offers: its photos off, a paper for each of
/// many customers, a regular customer kept, brought back or forgotten.
fn zone_menu(ui: &mut egui::Ui, z: &Zone, actions: &mut UiActions) {
    let role = &z.role.role;
    let mut run = |ui: &mut egui::Ui, args: serde_json::Value| {
        actions.run(FORMS_WINDOW, args);
        ui.close();
    };
    if !z.cards.is_empty() && ui.button("Bỏ ảnh").clicked() {
        run(ui, json!({"op": "clear", "role": role}));
    }
    if !z.role.many {
        let mut each = z.each;
        if ui
            .checkbox(&mut each, "Mỗi người một giấy (nhiều khách)")
            .clicked()
        {
            run(ui, json!({"op": "each", "role": role, "on": each}));
        }
    }
    if z.role.many || z.each {
        return;
    }
    if !z.cards.is_empty() {
        // A click in its name box must not close it.
        let typing = egui::containers::menu::MenuConfig::new()
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        let keep = egui::containers::menu::SubMenuButton::new("Lưu làm khách quen").config(typing);
        keep.ui(ui, |ui| {
            let id = egui::Id::new(("forms_regular_name", role));
            let mut name: String = ui.data_mut(|d| d.get_temp(id)).unwrap_or_default();
            let typed = ui.add(
                egui::TextEdit::singleline(&mut name)
                    .hint_text("Tên, ví dụ: Chủ trọ Lan")
                    .desired_width(180.0),
            );
            let entered = typed.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let save = ui.add_enabled(!name.trim().is_empty(), egui::Button::new("Lưu"));
            if (save.clicked() || entered) && !name.trim().is_empty() {
                run(ui, json!({"op": "keep", "role": role, "name": name}));
                name.clear();
            }
            ui.data_mut(|d| d.insert_temp(id, name));
        });
    }
    if !z.regulars.is_empty() {
        ui.menu_button("Khách quen", |ui| {
            for name in z.regulars {
                if ui.button(name).clicked() {
                    run(ui, json!({"op": "recall", "role": role, "name": name}));
                }
            }
        });
        ui.separator();
        ui.menu_button("Quên khách quen", |ui| {
            ui.label(egui::RichText::new("Xóa ảnh đã lưu của:").small().weak());
            for name in z.regulars {
                if ui.button(name).clicked() {
                    run(ui, json!({"op": "forget", "name": name}));
                }
            }
        });
    }
}

/// One person's box: their photos, or where to drop them. A click picks
/// them; a right click offers [`zone_menu`]. Its rect, for the app.
fn zone(
    ui: &mut egui::Ui,
    z: &Zone,
    width: f32,
    files_over: bool,
    actions: &mut UiActions,
) -> egui::Rect {
    let (role, cards) = (z.role, z.cards);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, ZONE_HEIGHT), egui::Sense::click());
    let visuals = ui.visuals();
    let lit = files_over || response.hovered();
    let (fill, stroke) = if lit {
        (
            visuals.selection.bg_fill.gamma_multiply(0.18),
            egui::Stroke::new(1.5_f32, visuals.selection.stroke.color),
        )
    } else {
        (
            visuals.faint_bg_color,
            egui::Stroke::new(1.0_f32, visuals.widgets.noninteractive.bg_stroke.color),
        )
    };
    let (strong, weak) = (visuals.strong_text_color(), visuals.weak_text_color());
    let painter = ui.painter_at(rect);
    painter.rect(rect, 6.0, fill, stroke, egui::StrokeKind::Inside);
    let inner = rect.width() - 20.0;
    let head = if z.each {
        format!("{} · mỗi người một giấy", role.role_vi)
    } else {
        role.role_vi.clone()
    };
    let head = one_line(ui, &head, 13.0, strong, inner);
    painter.galley(rect.left_top() + egui::vec2(10.0, 8.0), head, strong);
    let (first, second) = if cards.is_empty() {
        let whose = if z.each {
            "của mọi khách (mỗi khách một giấy), hoặc bấm để chọn"
        } else if role.many {
            "của mọi người, hoặc bấm để chọn"
        } else {
            "cả hai mặt, hoặc bấm để chọn"
        };
        (
            format!("{}  Kéo ảnh căn cước vào đây", ph::DOWNLOAD_SIMPLE),
            whose.to_string(),
        )
    } else {
        let names: Vec<String> = cards.iter().map(|p| file_name(p)).collect();
        (
            format!("{}  {} ảnh", ph::CHECK, cards.len()),
            names.join(", "),
        )
    };
    let color = if cards.is_empty() { weak } else { strong };
    let first = one_line(ui, &first, 12.0, color, inner);
    painter.galley(rect.left_top() + egui::vec2(10.0, 27.0), first, color);
    let second = one_line(ui, &second, 11.0, weak, inner);
    painter.galley(rect.left_top() + egui::vec2(10.0, 43.0), second, weak);
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.clicked() {
        actions.run(FORMS_WINDOW, json!({"op": "pick", "role": role.role}));
    }
    response.context_menu(|ui| zone_menu(ui, z, actions));
    rect
}

/// The boxes drawn this frame told to the app, when they moved.
fn tell_zones(view: &FormsView, zones: Vec<(String, egui::Rect)>, actions: &mut UiActions) {
    let same = |a: &egui::Rect, b: &egui::Rect| {
        (a.min - b.min).length() < 0.5 && (a.max - b.max).length() < 0.5
    };
    let unchanged = zones.len() == view.zones.len()
        && zones
            .iter()
            .zip(&view.zones)
            .all(|((ra, a), (rb, b))| ra == rb && same(a, b));
    if unchanged {
        return;
    }
    let zones: Vec<_> = zones
        .iter()
        .map(|(role, r)| json!({"role": role, "rect": [r.min.x, r.min.y, r.max.x, r.max.y]}))
        .collect();
    actions.run(FORMS_WINDOW, json!({"op": "zones", "zones": zones}));
}

/// The panel is not drawn: photos dropped go where they always went.
pub(crate) fn forget_zones(view: &FormsView, actions: &mut UiActions) {
    tell_zones(view, Vec::new(), actions);
}

/// The template and a box for each of its people, under "Việc".
pub(crate) fn forms_panel(ui: &mut egui::Ui, view: &FormsView, actions: &mut UiActions) {
    template_row(ui, view, actions);
    if let Some(error) = &view.error {
        ui.label(egui::RichText::new(error).small().color(WARNING));
    }
    let mut zones = Vec::new();
    if !view.picked.is_empty() && !view.roles.is_empty() {
        ui.add_space(4.0);
        let files_over = ui.input(|i| !i.raw.hovered_files.is_empty());
        let columns = if view.roles.len() > 1 { 2 } else { 1 };
        let width = (ui.available_width() - ZONE_GAP * (columns - 1) as f32) / columns as f32;
        for row in view.roles.chunks(columns) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = ZONE_GAP;
                for role in row {
                    let z = Zone {
                        role,
                        cards: view.cards.get(&role.role).map_or(&[][..], Vec::as_slice),
                        each: view.each.as_deref() == Some(role.role.as_str()),
                        regulars: &view.regulars,
                    };
                    let rect = zone(ui, &z, width, files_over, actions);
                    zones.push((role.role.clone(), rect));
                }
            });
        }
    }
    tell_zones(view, zones, actions);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::UiData;
    use crate::ui::dialogs::stage::Stage;
    use serde_json::Value;

    fn role(role: &str, vi: &str) -> FormRole {
        FormRole {
            role: role.to_string(),
            role_vi: vi.to_string(),
            many: false,
        }
    }

    /// A rental contract's two sides, as `forms.learn` names them.
    fn contract() -> FormsView {
        FormsView {
            folder: Some(PathBuf::from("C:/mau")),
            templates: Arc::new(vec![
                PathBuf::from("C:/mau/hợp đồng thuê nhà.docx"),
                PathBuf::from("C:/mau/đơn xin việc.docx"),
            ]),
            picked: vec![PathBuf::from("C:/mau/hợp đồng thuê nhà.docx")],
            roles: vec![
                role("ben_a", "Bên A (bên cho thuê)"),
                role("ben_b", "Bên B (bên thuê)"),
            ],
            ..FormsView::default()
        }
    }

    fn staged(view: FormsView) -> Stage {
        let mut data = UiData::default();
        data.chrome.errand.forms = view;
        Stage::on(data, egui::vec2(900.0, 700.0), |ctx, data, actions| {
            egui::Window::new("thu").show(ctx, |ui| {
                ui.set_width(400.0);
                forms_panel(ui, &data.chrome.errand.forms, actions);
            });
        })
    }

    fn calls(actions: &UiActions) -> Vec<(String, Value)> {
        actions
            .commands
            .iter()
            .map(|c| (c.command.clone(), c.args.clone()))
            .collect()
    }

    fn zones_told(actions: &UiActions) -> Option<Value> {
        calls(actions)
            .into_iter()
            .find(|(c, a)| c == FORMS_WINDOW && a["op"] == "zones")
            .map(|(_, a)| a["zones"].clone())
    }

    #[test]
    fn no_folder_yet_asks_for_one() {
        let shown = staged(FormsView::default());
        let asked = calls(&shown.click("Chọn thư mục mẫu…").0);
        assert!(asked.contains(&(FORMS_WINDOW.to_string(), json!({"op": "folder"}))));
        assert!(!shown.says("Kéo ảnh căn cước"));
    }

    #[test]
    fn each_person_of_the_template_has_a_box_to_drop_their_card_on() {
        let shown = staged(contract());
        assert!(shown.says("hợp đồng thuê nhà"));
        assert!(shown.says("Bên A (bên cho thuê)") && shown.says("Bên B (bên thuê)"));
        let empty_boxes = shown
            .texts()
            .iter()
            .filter(|(t, _)| t.contains("Kéo ảnh căn cước vào đây"))
            .count();
        assert_eq!(empty_boxes, 2);
        // A click on a box picks that person's photos.
        let asked = calls(&shown.click("Bên B (bên thuê)").0);
        let pick = (
            FORMS_WINDOW.to_string(),
            json!({"op": "pick", "role": "ben_b"}),
        );
        assert!(asked.contains(&pick), "{asked:?}");
        // The boxes are told to the app, side by side.
        let zones = zones_told(&shown.frame(vec![]).1).expect("the boxes are told");
        let zones = zones.as_array().unwrap();
        assert_eq!(zones.len(), 2);
        assert_eq!(zones[0]["role"], "ben_a");
        assert_eq!(zones[1]["role"], "ben_b");
        assert!(zones[0]["rect"][2].as_f64() <= zones[1]["rect"][0].as_f64());
    }

    #[test]
    fn the_boxes_are_told_again_only_when_they_move() {
        let mut view = contract();
        let told = zones_told(&staged(view.clone()).frame(vec![]).1).unwrap();
        view.zones = told
            .as_array()
            .unwrap()
            .iter()
            .map(|z| {
                let r: Vec<f32> = z["rect"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_f64().unwrap() as f32)
                    .collect();
                let rect = egui::Rect::from_min_max(egui::pos2(r[0], r[1]), egui::pos2(r[2], r[3]));
                (z["role"].as_str().unwrap().to_string(), rect)
            })
            .collect();
        assert_eq!(zones_told(&staged(view.clone()).frame(vec![]).1), None);
        // Not drawn: the app forgets them.
        let mut actions = UiActions::default();
        forget_zones(&view, &mut actions);
        assert_eq!(zones_told(&actions), Some(json!([])));
    }

    #[test]
    fn a_box_with_photos_names_them_and_another_template_is_learnt_when_picked() {
        let mut view = contract();
        view.cards.insert(
            "ben_a".to_string(),
            vec![
                PathBuf::from("C:/zalo/truoc.jpg"),
                PathBuf::from("C:/zalo/sau.jpg"),
            ],
        );
        let shown = staged(view.clone());
        assert!(shown.says("2 ảnh") && shown.says("truoc.jpg, sau.jpg"));
        assert!(view.ready(false));
        assert!(!contract().ready(false) && contract().ready(true));
        shown.click("hợp đồng thuê nhà");
        let asked = calls(&shown.click("đơn xin việc").0);
        let learn = (
            FORMS_WINDOW.to_string(),
            json!({"op": "template", "path": "C:/mau/đơn xin việc.docx"}),
        );
        assert!(asked.contains(&learn), "{asked:?}");
    }

    #[test]
    fn a_tick_adds_a_template_and_the_names_of_all_picked_head_the_list() {
        let shown = staged(contract());
        shown.click("hợp đồng thuê nhà");
        // The tick sits left of the name.
        let tick = shown.at("đơn xin việc") - egui::vec2(20.0, 0.0);
        let asked = calls(&shown.click_at(tick, egui::PointerButton::Primary).0);
        let toggle = (
            FORMS_WINDOW.to_string(),
            json!({"op": "toggle", "path": "C:/mau/đơn xin việc.docx"}),
        );
        assert!(asked.contains(&toggle), "{asked:?}");
        let mut both = contract();
        both.picked.push(PathBuf::from("C:/mau/đơn xin việc.docx"));
        assert!(staged(both).says("hợp đồng thuê nhà + đơn xin việc"));
    }

    #[test]
    fn a_right_click_on_a_box_makes_a_paper_each_or_brings_a_regular_back() {
        let mut view = contract();
        view.regulars = Arc::new(vec!["Chủ trọ Lan".to_string()]);
        let shown = staged(view.clone());
        let box_b = shown.at("Bên B (bên thuê)");
        shown.click_at(box_b, egui::PointerButton::Secondary);
        assert!(shown.says("Mỗi người một giấy (nhiều khách)"));
        // Nothing to keep in an empty box.
        assert!(!shown.says("Lưu làm khách quen"));
        let asked = calls(&shown.click("Mỗi người một giấy (nhiều khách)").0);
        let each = (
            FORMS_WINDOW.to_string(),
            json!({"op": "each", "role": "ben_b", "on": true}),
        );
        assert!(asked.contains(&each), "{asked:?}");

        let shown = staged(view.clone());
        shown.click_at(box_b, egui::PointerButton::Secondary);
        shown.click("Khách quen");
        let asked = calls(&shown.click("Chủ trọ Lan").0);
        let recall = (
            FORMS_WINDOW.to_string(),
            json!({"op": "recall", "role": "ben_b", "name": "Chủ trọ Lan"}),
        );
        assert!(asked.contains(&recall), "{asked:?}");

        // A box with photos keeps them under the name typed; a click in the
        // name box leaves the menu open.
        let mut carded = view.clone();
        carded
            .cards
            .insert("ben_a".to_string(), vec![PathBuf::from("C:/zalo/lan.jpg")]);
        let shown = staged(carded);
        shown.click_at(
            shown.at("Bên A (bên cho thuê)"),
            egui::PointerButton::Secondary,
        );
        shown.click("Lưu làm khách quen");
        shown.click("Tên, ví dụ: Chủ trọ Lan");
        shown.type_text("Chủ trọ Lan");
        let asked = calls(&shown.click("Lưu").0);
        let keep = (
            FORMS_WINDOW.to_string(),
            json!({"op": "keep", "role": "ben_a", "name": "Chủ trọ Lan"}),
        );
        assert!(asked.contains(&keep), "{asked:?}");

        // A box that takes many customers says so.
        view.each = Some("ben_b".to_string());
        let shown = staged(view);
        assert!(shown.says("Bên B (bên thuê) · mỗi người một giấy"));
        assert!(shown.says("của mọi khách (mỗi khách một giấy)"));
    }
}
