//! The "AI" window as the app runs it: what its two tabs ask for, what they
//! are shown, and what the rest of the app asks of it while it
//! works.

use crate::app::state::App;
use crate::core::document::DocumentId;
use crate::ui::{AiTab, AiViewModel, DialogViewModel, UiActions};

fn web_ai_label(site: &str) -> &'static str {
    match site {
        "chatgpt" => "ChatGPT Web",
        "gemini" => "Gemini Web",
        _ => "AI Web",
    }
}

impl App {
    /// What the "AI" window asks for: its tabs, and what Ai Image Studio
    /// asks: its key, its runs.
    pub(super) fn handle_ai_actions(&mut self, actions: &mut UiActions) {
        if let Some(state) = actions.ai.set_ai_panel.take() {
            self.shell.ui.ai = state;
        }
        if let Some(tab) = actions.ai.open_ai_window.take() {
            self.open_ai_window(tab);
        }
        if let Some(open) = actions.ai.toggle_ai_panel.take() {
            self.set_ai_panel_open(open);
        }
        if actions.ai.ai_save_key {
            self.jobs.ai_engine.settings.api_key = self.shell.ui.ai.api_key.trim().to_string();
            self.jobs.ai_engine.settings.openai_api_key =
                self.shell.ui.ai.openai_api_key.trim().to_string();
            self.jobs.ai_engine.settings.provider = self.shell.ui.ai.provider;
            self.shell.ui.ai_status = match self.jobs.ai_engine.settings.save() {
                Ok(()) => "Đã lưu API key".to_string(),
                Err(e) => format!("Lỗi lưu key: {e}"),
            };
        }
        if let Some(prompt) = actions.ai.ai_run.take() {
            self.do_ai_edit(prompt);
        }
        if let Some(prompt) = actions.ai.ext_run.take() {
            self.do_ext_edit(prompt);
        }
        if actions.ai.ai_cancel_active {
            self.cancel_active_ai();
        }
        if let Some((sheet, options)) = actions.doc.impose_sheet.take() {
            self.do_impose_sheet(sheet, options);
        }
        if std::mem::take(&mut actions.doc.pick_print_folder) {
            self.pick_print_folder();
        }
        if let Some((ask, options)) = actions.doc.impose_folder.take() {
            self.do_impose_folder(ask, options);
        }
    }

    /// The tab in front of the "AI" window, while it is open. Each tab is
    /// open once it has been asked for, and stays so behind the other.
    pub(crate) fn ai_window_tab(&self) -> Option<AiTab> {
        let ui = &self.shell.ui;
        match (ui.show_ai_panel, ui.show_portrait_dialog) {
            (false, false) => None,
            (true, false) => Some(AiTab::Online),
            (false, true) => Some(AiTab::Offline),
            (true, true) => Some(ui.ai_tab),
        }
    }

    /// Whether Ai Image Studio is in front on a web source: what the
    /// extension reports is then shown as it comes.
    pub(crate) fn ai_web_shown(&self) -> bool {
        self.ai_window_tab() == Some(AiTab::Online) && self.shell.ui.ai.source.is_web()
    }

    /// Open the "AI" window on `tab`, or bring `tab` to the front of the
    /// window already open: what the other tab has under way stays.
    pub(super) fn open_ai_window(&mut self, tab: AiTab) {
        let open = match tab {
            AiTab::Online => self.shell.ui.show_ai_panel,
            AiTab::Offline => self.shell.ui.show_portrait_dialog,
        };
        if open {
            self.shell.ui.ai_tab = tab;
        } else {
            self.open_ai_tab(tab);
        }
    }

    /// Open `tab` of the "AI" window, in front.
    pub(super) fn open_ai_tab(&mut self, tab: AiTab) {
        match tab {
            AiTab::Online => self.set_ai_panel_open(true),
            AiTab::Offline => self.open_portrait_dialog(),
        }
    }

    /// Open Ai Image Studio in front of the "AI" window, or close the window.
    pub(super) fn set_ai_panel_open(&mut self, open: bool) {
        self.shell.ui.show_ai_panel = open;
        if !open && self.shell.ui.show_portrait_dialog {
            // Closed, the window keeps the photo as it shows it.
            self.settle_portrait();
            self.close_portrait_dialog();
        }
        if open {
            self.shell.ui.ai_tab = AiTab::Online;
            // Pre-fill the panel from the keys/provider saved on disk.
            if self.shell.ui.ai.api_key.trim().is_empty() {
                self.shell.ui.ai.api_key = self.jobs.ai_engine.settings.api_key.clone();
            }
            if self.shell.ui.ai.openai_api_key.trim().is_empty() {
                self.shell.ui.ai.openai_api_key =
                    self.jobs.ai_engine.settings.openai_api_key.clone();
            }
            self.shell.ui.ai.provider = self.jobs.ai_engine.settings.provider;
        }
    }

    /// Reopen the "Chân dung" layer at `idx` in the retouch dialog.
    pub(super) fn edit_portrait_layer(&mut self, idx: usize) {
        match self.reopen_portrait_layer(idx) {
            Ok(()) => {
                // This tab's ID photo, if one is still being made, stops;
                // other tabs' go on.
                self.stop_id_photo();
                self.shell.portrait_error = None;
                self.shell.ui.portrait_id_side = false;
                self.shell.ui.show_portrait_dialog = true;
                self.shell.ui.ai_tab = AiTab::Offline;
            }
            Err(message) => self.shell.status_msg = message,
        }
    }

    /// What the "AI offline" tab asks for: its retouch, its ID photo.
    pub(super) fn handle_retouch_actions(&mut self, actions: &mut UiActions) {
        if let Some(id_side) = actions.dialogs.set_portrait_side.take() {
            self.shell.ui.portrait_id_side = id_side;
        }
        if std::mem::take(&mut actions.dialogs.start_portrait_retouch) {
            self.start_portrait_retouch();
        }
        if let Some(asked) = actions.dialogs.run_id_photo.take() {
            self.run_id_photo(asked);
        }
        if let Some(idx) = actions.dialogs.edit_portrait_layer.take() {
            self.edit_portrait_layer(idx);
        }
        if let Some(open) = actions.dialogs.show_portrait_dialog.take() {
            if !open {
                // Closed by the person: the photo stays as it is shown.
                self.settle_portrait();
                self.close_portrait_dialog();
            } else {
                self.open_portrait_dialog();
            }
        }
        if let Some(target) = actions.dialogs.set_portrait_brush.take() {
            self.set_portrait_brush_target(target);
        }
        if std::mem::take(&mut actions.dialogs.portrait_brush_undo) {
            self.portrait_brush_step(false);
        }
        if std::mem::take(&mut actions.dialogs.portrait_brush_redo) {
            self.portrait_brush_step(true);
        }
        if let Some((settings, faces)) = actions.dialogs.portrait_restored.take() {
            self.portrait_restored(settings, faces);
        }
        if let Some((settings, faces, preview, masks)) = actions.dialogs.set_portrait_preview.take()
        {
            self.set_portrait_preview(settings, faces, preview, masks);
        }
        // Hủy gives the retouch on show up and leaves the window open; with
        // none under way the button reads "Đóng" and closes it.
        if std::mem::take(&mut actions.dialogs.cancel_portrait_dialog) {
            if self.shell.portrait.is_some() {
                self.cancel_portrait();
                self.shell.portrait_error = None;
            } else {
                self.close_portrait_dialog();
            }
        }
        if let Some((settings, faces)) = actions.dialogs.apply_portrait.take() {
            let sheet = actions.dialogs.portrait_sheet.take();
            self.finish_portrait_dialog(settings, faces, sheet);
        }
    }

    /// What the "AI offline" tab is shown of the retouch and the ID photo,
    /// into the dialogs' view.
    pub(super) fn fill_retouch_view(&self, dialogs: &mut DialogViewModel) {
        let open = self.shell.ui.show_portrait_dialog;
        let id_photo = if open {
            self.id_photo_state()
        } else {
            Default::default()
        };
        let portrait_state = if open {
            self.portrait_dialog_state()
        } else {
            (String::new(), false, Vec::new(), false)
        };
        let portrait_brush = self.portrait_brush_view();
        let portrait_restore = if open {
            self.portrait_restore()
        } else {
            (false, None, None)
        };
        dialogs.portrait_session = self.shell.portrait.is_some();
        dialogs.portrait_status = portrait_state.0;
        dialogs.portrait_ready = portrait_state.1;
        dialogs.portrait_faces = portrait_state.2;
        dialogs.portrait_hair = portrait_state.3;
        if open {
            dialogs.portrait_body = self.portrait_body_note();
            dialogs.portrait_detail = self.portrait_detail_note();
            dialogs.portrait_neck = self.portrait_neck_note();
            dialogs.portrait_clothes = self.portrait_clothes_note();
        }
        dialogs.portrait_brush = portrait_brush.0;
        dialogs.portrait_brush_undo = portrait_brush.1;
        dialogs.portrait_brush_redo = portrait_brush.2;
        dialogs.portrait_overlay = portrait_brush.3;
        dialogs.portrait_adds_nothing = open && self.portrait_adds_nothing(None);
        dialogs.portrait_reopened = portrait_restore.0;
        dialogs.portrait_restore_settings = portrait_restore.1;
        dialogs.portrait_restore_faces = portrait_restore.2;
        dialogs.id_photo_status = id_photo.status;
        dialogs.id_photo_error = id_photo.error;
        dialogs.id_photo_busy = id_photo.busy;
        dialogs.id_photo_made = id_photo.made;
        dialogs.portrait_resumable = open && self.portrait_resumable();
        dialogs.print_folder = self
            .shell
            .print_folder
            .as_ref()
            .map(|folder| (folder.name(), folder.photos.len()));
    }

    /// What AI work, if any, each tab is waiting on: Gemini / ChatGPT, or an
    /// ID photo being made or waiting its turn.
    pub(super) fn doc_ai_busy(&self) -> std::sync::Arc<Vec<Option<crate::ui::DocAiBusy>>> {
        let photos = self.id_photo_tab_work();
        std::sync::Arc::new(
            self.docs
                .documents
                .iter()
                .zip(photos)
                .map(|(doc, photo)| {
                    let doc_id = doc.id.0;
                    if let Some(job) = self.jobs.ai_engine.job_for_doc(doc_id) {
                        let label = match job.provider {
                            crate::core::ai::AiProvider::Gemini => "Gemini API",
                            crate::core::ai::AiProvider::OpenAi => "OpenAI API",
                        };
                        return Some(crate::ui::DocAiBusy {
                            label: label.to_string(),
                            elapsed_secs: Some(job.started.elapsed().as_secs()),
                            queue_pos: None,
                        });
                    }
                    if self
                        .jobs
                        .ext
                        .origin
                        .is_some_and(|origin| origin.doc_id == doc_id)
                    {
                        let site = self.jobs.ext.awaiting_site.as_deref().unwrap_or("web");
                        return Some(crate::ui::DocAiBusy {
                            label: web_ai_label(site).to_string(),
                            elapsed_secs: self
                                .jobs
                                .ext
                                .awaiting_started()
                                .map(|started| started.elapsed().as_secs()),
                            queue_pos: None,
                        });
                    }
                    self.jobs
                        .ext
                        .queued_for_doc(doc_id)
                        .map(|job| crate::ui::DocAiBusy {
                            label: web_ai_label(&job.site).to_string(),
                            elapsed_secs: None,
                            queue_pos: self.jobs.ext.queued_pos(doc_id),
                        })
                        .or(photo)
                })
                .collect(),
        )
    }

    /// The AI panel and extension-bridge status.
    pub(super) fn ai_view_model(&self) -> AiViewModel {
        AiViewModel {
            tab: self.ai_window_tab(),
            show_ai_panel: self.shell.ui.show_ai_panel,
            ai: self.shell.ui.ai.clone(),
            ai_status: self.shell.ui.ai_status.clone(),
            ai_history: self.jobs.ai_engine.settings.history.clone(),
            ext_connected: self.jobs.ext.connected,
            ext_queue_len: self.jobs.ext.queue_len(),
            ext_status: self.jobs.ext.status.clone(),
            ext_log: self.jobs.ext.log.iter().cloned().collect(),
            ext_token: self.jobs.ext.token.clone(),
        }
    }

    /// The AI window's jobs of a document that is being closed are given up.
    pub(crate) fn drop_doc_ai_jobs(&mut self, id: DocumentId) {
        self.jobs.ai_engine.abandon_doc_job(id.0);
        self.jobs.ext.remove_doc_jobs(id.0);
        self.jobs.ext_uploads.retain(|job| job.doc_id != id.0);
    }

    /// Each frame: what the AI window's workers have finished is collected.
    pub(crate) fn poll_pro_jobs(&mut self) {
        self.poll_ai_edits();
        self.poll_portrait();
        self.poll_id_photo();
        self.poll_ext_bridge();
    }

    /// Whether an edit sent to Gemini / ChatGPT is still out.
    pub(crate) fn pro_jobs_running(&self) -> bool {
        self.ai_api_running() || self.ai_web_running()
    }

    /// Whether a retouch holds a layer's pixels as a preview.
    pub(crate) fn portrait_in_session(&self) -> bool {
        self.shell.portrait.is_some()
    }
}

#[cfg(test)]
mod portrait_side_tests {
    use super::*;
    use crate::core::canvas::Canvas;

    #[test]
    fn the_dialog_opens_idle_and_retouches_only_when_asked() {
        let mut app = App::new();
        app.shell.ui.show_welcome = false;
        let grey = [128u8, 128, 128, 255].repeat(64 * 64);
        app.docs.documents[0].canvas = Canvas::from_rgba(grey, 64, 64);
        let mut actions = UiActions::default();

        // Opening shows the dialog and analyses nothing, on either side.
        actions.dialogs.show_portrait_dialog = Some(true);
        app.handle_misc_dialog_actions(&mut actions);
        assert!(app.shell.ui.show_portrait_dialog);
        assert!(app.shell.portrait.is_none(), "nothing is analysed yet");
        for id_side in [true, false] {
            actions.dialogs.set_portrait_side = Some(id_side);
            app.handle_misc_dialog_actions(&mut actions);
            assert_eq!(app.shell.ui.portrait_id_side, id_side);
            assert!(app.shell.portrait.is_none());
        }

        // "Tự động làm đẹp" starts the retouch; a tile leaves it under way.
        actions.dialogs.start_portrait_retouch = true;
        app.handle_misc_dialog_actions(&mut actions);
        assert!(app.shell.portrait.is_some());
        actions.dialogs.set_portrait_side = Some(true);
        app.handle_misc_dialog_actions(&mut actions);
        assert!(app.shell.ui.portrait_id_side && app.shell.portrait.is_some());

        // "Hủy" gives the retouch up and leaves the window open; with none
        // under way it reads "Đóng" and closes it.
        actions.dialogs.cancel_portrait_dialog = true;
        app.handle_misc_dialog_actions(&mut actions);
        assert!(app.shell.ui.show_portrait_dialog && app.shell.portrait.is_none());
        actions.dialogs.cancel_portrait_dialog = true;
        app.handle_misc_dialog_actions(&mut actions);
        assert!(!app.shell.ui.show_portrait_dialog);

        // ✕ closes it whatever is under way.
        actions.dialogs.show_portrait_dialog = Some(true);
        app.handle_misc_dialog_actions(&mut actions);
        actions.dialogs.start_portrait_retouch = true;
        app.handle_misc_dialog_actions(&mut actions);
        actions.dialogs.show_portrait_dialog = Some(false);
        app.handle_misc_dialog_actions(&mut actions);
        assert!(!app.shell.ui.show_portrait_dialog && app.shell.portrait.is_none());

        // A layer that cannot be retouched says why in the dialog.
        app.docs.documents[0].canvas.layer_stack.layers[0].locked = true;
        app.docs.documents[0].canvas.layer_stack.layers[0].is_background = false;
        actions.dialogs.show_portrait_dialog = Some(true);
        app.handle_misc_dialog_actions(&mut actions);
        actions.dialogs.start_portrait_retouch = true;
        app.handle_misc_dialog_actions(&mut actions);
        assert!(app.shell.ui.show_portrait_dialog && app.shell.portrait.is_none());
        let (line, ready, ..) = app.portrait_dialog_state();
        assert!(!ready && line.contains("layer ảnh"), "{line}");
        actions.dialogs.cancel_portrait_dialog = true;
        app.handle_misc_dialog_actions(&mut actions);
        assert!(app.portrait_dialog_state().0.is_empty());
    }

    /// One frame that asks for `ask`.
    fn frame(app: &mut App, ask: impl FnOnce(&mut UiActions)) {
        let mut actions = UiActions::default();
        ask(&mut actions);
        app.handle_ai_actions(&mut actions);
        app.handle_misc_dialog_actions(&mut actions);
    }

    #[test]
    fn the_window_keeps_what_each_tab_has_under_way_and_closes_with_both() {
        let mut app = App::new();
        app.shell.ui.show_welcome = false;
        let grey = [128u8, 128, 128, 255].repeat(64 * 64);
        app.docs.documents[0].canvas = crate::core::canvas::Canvas::from_rgba(grey, 64, 64);
        assert_eq!(app.ai_window_tab(), None);
        frame(&mut app, |a| a.ai.open_ai_window = Some(AiTab::Offline));
        assert_eq!(app.ai_window_tab(), Some(AiTab::Offline));
        assert!(app.shell.ui.show_portrait_dialog && !app.shell.ui.show_ai_panel);

        // A retouch under way stays while the other tab is in front, and is
        // there on the way back: a tab asked for is no command from outside.
        frame(&mut app, |a| a.dialogs.start_portrait_retouch = true);
        assert!(app.shell.portrait.is_some() && app.portrait_under_way());
        for tab in [AiTab::Online, AiTab::Offline, AiTab::Offline] {
            let mut actions = UiActions::default();
            actions.ai.open_ai_window = Some(tab);
            app.portrait_gives_way(&mut actions);
            app.handle_ai_actions(&mut actions);
            assert_eq!(app.ai_window_tab(), Some(tab));
            assert!(app.shell.portrait.is_some() && app.portrait_under_way());
            assert!(app.shell.ui.show_ai_panel && app.shell.ui.show_portrait_dialog);
        }

        // Hủy on the one tab gives the retouch up and leaves the window open;
        // "Đóng" (Hủy with nothing under way) closes it, and so does the X
        // of the other.
        frame(&mut app, |a| a.dialogs.cancel_portrait_dialog = true);
        assert!(app.shell.portrait.is_none());
        assert_eq!(app.ai_window_tab(), Some(AiTab::Offline));
        frame(&mut app, |a| a.dialogs.cancel_portrait_dialog = true);
        assert_eq!(app.ai_window_tab(), None);
        assert!(app.shell.portrait.is_none() && !app.shell.ui.show_ai_panel);

        frame(&mut app, |a| a.ai.open_ai_window = Some(AiTab::Online));
        assert_eq!(app.ai_window_tab(), Some(AiTab::Online));
        assert!(!app.shell.ui.show_portrait_dialog);
        frame(&mut app, |a| a.ai.open_ai_window = Some(AiTab::Offline));
        frame(&mut app, |a| a.dialogs.start_portrait_retouch = true);
        frame(&mut app, |a| a.ai.open_ai_window = Some(AiTab::Online));
        assert!(app.shell.portrait.is_some());
        frame(&mut app, |a| a.ai.toggle_ai_panel = Some(false));
        assert_eq!(app.ai_window_tab(), None);
        assert!(app.shell.portrait.is_none() && !app.shell.ui.show_portrait_dialog);
    }
}
