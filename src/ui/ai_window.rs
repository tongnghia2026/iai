//! The "AI" window: the one window the "AI" button opens, of two tabs.
//! "AI online" is Ai Image Studio (`ai_panel`), "AI offline" the retouch
//! dialog (`dialogs::portrait`). The tab in front draws the window, with the
//! state and the rules about the canvas it always had. What makes the two one
//! window is here: the egui window itself (one id and one width, so it
//! stands still when the tab changes), its title, the row of tabs at the top,
//! and the height the online tab takes over from the offline one.

use super::dialogs::{DIALOG_ORDER, document_side_dialog_pos, load_pref, save_pref};
use super::{AiTab, UiActions, UiData};
use egui_phosphor::regular as ph;

pub(crate) const TITLE: &str = "Ảnh thẻ";
pub(crate) const ONLINE: &str = "AI online";
pub(crate) const OFFLINE: &str = "AI offline";
/// What the window's contents take of the screen, on either tab.
pub(crate) const WIDTH: f32 = 320.0;
/// The tab shown last, in prefs.json: the one the window opens on.
const TAB_KEY: &str = "ai_window_tab";

const TABS: [(AiTab, &str, &str); 2] = [
    (AiTab::Online, ph::GLOBE_HEMISPHERE_WEST, ONLINE),
    (AiTab::Offline, ph::CPU, OFFLINE),
];

fn id() -> egui::Id {
    egui::Id::new("ai_window")
}

/// The window, for the tab in front to fill.
pub(crate) fn window<'open>(ctx: &egui::Context, data: &UiData) -> egui::Window<'open> {
    // Room for either tab from the first frame on: what a tab is given to
    // fill is what the window took the frame before.
    let room = (ctx.content_rect().height() - 150.0).max(300.0);
    // It stays below the tabs and the ruler: dragged above them it would
    // cover the tabs the person changes photos with.
    let screen = ctx.content_rect();
    let top = super::work_area_top(data);
    let area = egui::Rect::from_min_max(egui::pos2(screen.left(), top), screen.max);
    egui::Window::new(TITLE)
        .id(id())
        .collapsible(false)
        .resizable(false)
        .movable(true)
        .constrain_to(area)
        .default_pos(document_side_dialog_pos(ctx, data, WIDTH, top + 8.0))
        .default_height(room)
        .order(DIALOG_ORDER)
        .min_width(WIDTH)
        .max_width(WIDTH)
}

/// The tab the window opens on: the one shown last.
pub(crate) fn last_tab() -> AiTab {
    load_pref(TAB_KEY).unwrap_or_default()
}

fn body_height_id() -> egui::Id {
    egui::Id::new("ai_window_body_height")
}

/// The offline tab drew what is below the tabs this tall.
pub(crate) fn note_body_height(ctx: &egui::Context, height: f32) {
    ctx.data_mut(|d| d.insert_temp(body_height_id(), height));
}

/// How tall the online tab draws what is below the tabs: as the offline tab
/// last did, so the window keeps its size when the tab changes. Before the
/// offline tab was ever shown, a fair share of the screen.
pub(crate) fn body_height(ctx: &egui::Context) -> f32 {
    let screen = ctx.content_rect().height();
    ctx.data(|d| d.get_temp::<f32>(body_height_id()))
        .unwrap_or(screen * 0.62)
        .clamp(200.0, (screen - 140.0).max(200.0))
}

/// The row of tabs at the top of the window, `front` the one shown. A click
/// on the other asks for it. Returns what the row takes of the window's
/// height, the same on both tabs.
pub(crate) fn tabs(ui: &mut egui::Ui, front: AiTab, actions: &mut UiActions) -> f32 {
    let top = ui.cursor().top();
    let width = ui.available_width() / TABS.len() as f32;
    // The tab's own spacing has no say in where the row ends.
    let spacing = std::mem::take(&mut ui.spacing_mut().item_spacing);
    let row = ui
        .horizontal(|ui| {
            for (tab, icon, name) in TABS {
                if tab_button(ui, width, icon, name, tab == front).clicked() && tab != front {
                    actions.ai.open_ai_window = Some(tab);
                    save_pref(TAB_KEY, &tab);
                }
            }
        })
        .response
        .rect;
    let line = ui.visuals().widgets.noninteractive.bg_stroke;
    ui.painter().hline(row.x_range(), row.bottom(), line);
    ui.add_space(8.0);
    ui.spacing_mut().item_spacing = spacing;
    ui.cursor().top() - top
}

/// One tab: its name, underlined while it is the one shown (also the tabs
/// of the "Việc nhanh" window).
pub(crate) fn tab_button(
    ui: &mut egui::Ui,
    width: f32,
    icon: &str,
    name: &str,
    front: bool,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 28.0), egui::Sense::click());
    let visuals = ui.visuals();
    let text = if front {
        visuals.strong_text_color()
    } else if response.hovered() {
        visuals.text_color()
    } else {
        visuals.weak_text_color()
    };
    let painter = ui.painter();
    if response.hovered() && !front {
        painter.rect_filled(rect, 4.0, visuals.widgets.hovered.weak_bg_fill);
    }
    let font = if front {
        crate::ui::theme::bold_font(ui.ctx(), 13.0)
    } else {
        egui::FontId::proportional(13.0)
    };
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        format!("{icon}  {name}"),
        font,
        text,
    );
    if front {
        let under = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 6.0, rect.bottom() - 2.0),
            egui::pos2(rect.right() - 6.0, rect.bottom()),
        );
        painter.rect_filled(under, 1.0, visuals.selection.stroke.color);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::dialogs::stage::Stage;

    /// The window with both its tabs open, `front` shown, as a frame of the
    /// app draws it.
    fn window(front: AiTab) -> Stage {
        let mut data = UiData::default();
        data.doc.has_doc = true;
        data.dialogs.show_portrait_dialog = true;
        data.ai.show_ai_panel = true;
        data.ai.tab = Some(front);
        Stage::on(data, egui::vec2(1200.0, 900.0), |ctx, data, actions| {
            crate::ui::dialogs::build(ctx, data, actions);
            crate::ui::ai_panel::build(ctx, data, actions);
        })
    }

    /// Opt-in: IAI_UI_SNAPSHOT is a folder; the window is drawn there on
    /// each of its tabs, `ai_<tab>.png`.
    #[test]
    #[ignore]
    fn probe_dialog_snapshot_of_the_ai_window() {
        let Ok(dir) = std::env::var("IAI_UI_SNAPSHOT") else {
            return;
        };
        for (name, tab) in [("online", AiTab::Online), ("offline", AiTab::Offline)] {
            let mut data = UiData::default();
            data.doc.has_doc = true;
            data.dialogs.show_portrait_dialog = true;
            data.ai.show_ai_panel = true;
            data.ai.tab = Some(tab);
            let image = crate::ui::snapshot::render(900.0, 1000.0, 1.5, None, |ctx| {
                let mut actions = UiActions::default();
                crate::ui::dialogs::build(ctx, &data, &mut actions);
                crate::ui::ai_panel::build(ctx, &data, &mut actions);
            });
            image
                .save(std::path::Path::new(&dir).join(format!("ai_{name}.png")))
                .unwrap();
        }
    }

    #[test]
    fn one_tab_is_drawn_at_a_time_and_its_row_asks_for_the_other() {
        let shown = window(AiTab::Offline);
        assert!(shown.says("Chân dung") && !shown.says("Nguồn xử lý"));
        assert!(shown.click(OFFLINE).0.ai.open_ai_window.is_none());
        assert_eq!(shown.click(ONLINE).0.ai.open_ai_window, Some(AiTab::Online));

        let shown = window(AiTab::Online);
        assert!(shown.says("Nguồn xử lý") && !shown.says("Chân dung"));
        assert!(shown.click(ONLINE).0.ai.open_ai_window.is_none());
        assert_eq!(
            shown.click(OFFLINE).0.ai.open_ai_window,
            Some(AiTab::Offline)
        );
        // The print sheets are the offline tab's, and the pipeline that ran
        // every stage at once is no more.
        assert!(!shown.says("Xếp ảnh in") && !shown.says("Auto Retouch"));
        assert!(!window(AiTab::Offline).says("Auto Retouch"));
    }

    #[test]
    fn behind_the_other_tab_a_retouch_stays_and_puts_its_brush_down() {
        let mut shown = window(AiTab::Online);
        shown.data.dialogs.portrait_session = true;
        shown.data.dialogs.portrait_brush = Some(crate::core::portrait::brush::MaskTarget::Skin);
        let (_, asked) = shown.frame(vec![]);
        assert_eq!(asked.dialogs.set_portrait_brush, Some(None));
        assert!(asked.dialogs.set_portrait_preview.is_none());
        assert!(!asked.dialogs.cancel_portrait_dialog && asked.dialogs.apply_portrait.is_none());
        // Nothing of it reads as a command from outside the retouch.
        assert!(!asked.reaches_past_retouch());
    }

    #[test]
    fn the_window_stands_still_and_keeps_its_size_when_the_tab_changes() {
        let mut shown = window(AiTab::Offline);
        let stands = |shown: &Stage| {
            // A tall window takes a few frames to come to rest.
            for _ in 0..8 {
                shown.frame(vec![]);
            }
            shown.ctx.memory(|m| m.area_rect(id())).expect("drawn")
        };
        let same = |a: egui::Rect, b: egui::Rect| {
            (a.min - b.min).length() < 0.5 && (a.max - b.max).length() < 0.5
        };
        let offline = stands(&shown);
        // The tabs are where the pointer left them.
        let tab_at = |shown: &Stage| {
            let texts = shown.texts();
            let at = |name: &str| {
                texts
                    .iter()
                    .find(|(text, _)| text.ends_with(name))
                    .unwrap()
                    .1
            };
            (at(ONLINE), at(OFFLINE))
        };
        let tabs_offline = tab_at(&shown);

        shown.data.ai.tab = Some(AiTab::Online);
        let online = stands(&shown);
        assert!(same(offline, online), "{offline:?} {online:?}");
        assert_eq!(tab_at(&shown), tabs_offline);

        shown.data.ai.tab = Some(AiTab::Offline);
        let back = stands(&shown);
        assert!(same(offline, back), "{offline:?} {back:?}");

        // Opened on the online tab first, it takes a fair share of the
        // screen.
        let first = stands(&window(AiTab::Online));
        assert!(first.height() > 0.6 * 900.0);
        // Below the tabs and the ruler, which it never covers; a window
        // taller than the room below its place is lifted, no higher.
        let top = crate::ui::work_area_top(&shown.data);
        assert_eq!(first.top(), top + 8.0);
        assert!(offline.top() >= top, "{offline:?}");

        // The offline tab on its other side is another height: the online
        // tab takes that one.
        shown.data.dialogs.portrait_id_side = true;
        let id_side = stands(&shown);
        assert!(!same(offline, id_side), "the two sides differ in height");
        shown.data.ai.tab = Some(AiTab::Online);
        let online = stands(&shown);
        assert!(same(id_side, online), "{id_side:?} {online:?}");
    }
}
