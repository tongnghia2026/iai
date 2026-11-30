//! What a frame asks for, as a retouch previewed on the canvas takes it:
//! which asks reach past the "AI offline" tab, so that the retouch gives
//! way, and which layer an ask is for once the retouch has a layer of its own.

use super::*;

impl UiActions {
    /// Whether the frame asks for more than the Auto retouch dialog asks
    /// itself and than looking at the photo does: a command from outside the
    /// dialog, which the retouch it previews gives way to. A field counts as
    /// one until it is listed here.
    pub fn reaches_past_retouch(&self) -> bool {
        let doc = DocumentIntent {
            fit_to_screen: self.doc.fit_to_screen,
            zoom_in: self.doc.zoom_in,
            zoom_out: self.doc.zoom_out,
            zoom_100: self.doc.zoom_100,
            hovered_doc: self.doc.hovered_doc,
            // Choosing a folder lays nothing out yet.
            pick_print_folder: self.doc.pick_print_folder,
            ..Default::default()
        };
        let layers = LayerIntent {
            toggle_group_expanded: self.layers.toggle_group_expanded,
            ..Default::default()
        };
        let tool = ToolIntent {
            // A tool picked has its own rule (`App::portrait_tool_picked`).
            select_tool: self.tool.select_tool,
            consume_text_focus: self.tool.consume_text_focus,
            text_drag_handle_hovered: self.tool.text_drag_handle_hovered,
            text_panel_hovered: self.tool.text_panel_hovered,
            brush_popup_close: self.tool.brush_popup_close,
            transform_ctx_menu_close: self.tool.transform_ctx_menu_close,
            object_ctx_menu_close: self.tool.object_ctx_menu_close,
            ..Default::default()
        };
        let sel = SelectionIntent {
            set_refine_brush_size: self.sel.set_refine_brush_size,
            set_refine_brush_hardness: self.sel.set_refine_brush_hardness,
            set_refine_brush_mode: self.sel.set_refine_brush_mode,
            selection_ctx_menu_close: self.sel.selection_ctx_menu_close,
            ..Default::default()
        };
        let print = PrintIntent {
            toggle_proof_colors: self.print.toggle_proof_colors,
            toggle_gamut_warning: self.print.toggle_gamut_warning,
            set_proof_target: self.print.set_proof_target.clone(),
            load_proof_profile: self.print.load_proof_profile,
            display_cms_off: self.print.display_cms_off,
            display_cms_from_system: self.print.display_cms_from_system,
            display_cms_load: self.print.display_cms_load,
            ..Default::default()
        };
        let dialogs = DialogIntent {
            paint_dialog_hovered: self.dialogs.paint_dialog_hovered,
            show_portrait_dialog: self.dialogs.show_portrait_dialog,
            start_portrait_retouch: self.dialogs.start_portrait_retouch,
            set_portrait_side: self.dialogs.set_portrait_side,
            run_id_photo: self.dialogs.run_id_photo,
            set_portrait_preview: self.dialogs.set_portrait_preview.clone(),
            cancel_portrait_dialog: self.dialogs.cancel_portrait_dialog,
            apply_portrait: self.dialogs.apply_portrait.clone(),
            portrait_sheet: self.dialogs.portrait_sheet,
            set_portrait_brush: self.dialogs.set_portrait_brush,
            portrait_brush_undo: self.dialogs.portrait_brush_undo,
            portrait_brush_redo: self.dialogs.portrait_brush_redo,
            portrait_restored: self.dialogs.portrait_restored,
            show_preferences: self.dialogs.show_preferences,
            ..Default::default()
        };
        let ai = AiIntent {
            // The other tab of the dialog's own window.
            open_ai_window: self.ai.open_ai_window,
            set_ai_panel: self.ai.set_ai_panel.clone(),
            toggle_ai_panel: self.ai.toggle_ai_panel,
            ai_save_key: self.ai.ai_save_key,
            ai_cancel_active: self.ai.ai_cancel_active,
            ..Default::default()
        };
        self.doc != doc
            || self.layers != layers
            || self.tool != tool
            || self.sel != sel
            || self.develop != DevelopIntent::default()
            || self.print != print
            || self.dialogs != dialogs
            || self.chrome.show_welcome == Some(true)
            || self.chrome.show_library == Some(true)
            || self.library != LibraryIntent::default()
            || self.channels != ChannelsIntent::default()
            || self.ai != ai
            || !self.commands.is_empty()
    }

    /// The retouch of the photo at `photo` was applied to the layer now at
    /// `retouched`, and stands for the photo from here on. When that layer
    /// is `added` to the stack, what the frame asks of a layer by its place
    /// there is asked of that same layer still, and what it asks of the
    /// photo is asked of the retouched one.
    pub fn retarget_layers(&mut self, photo: usize, retouched: usize, added: bool) {
        let layers = &mut self.layers;
        if !added {
            return;
        }
        let moved = |idx: &mut usize| {
            if *idx == photo {
                *idx = retouched;
            } else if *idx >= retouched {
                *idx += 1;
            }
        };
        for idx in [
            &mut layers.toggle_group_expanded,
            &mut self.tool.edit_text_layer,
            &mut self.dialogs.edit_adjustment_layer,
            &mut self.dialogs.edit_portrait_layer,
        ]
        .into_iter()
        .flatten()
        {
            moved(idx);
        }
        if let Some((idx, ..)) = &mut layers.select_layer {
            moved(idx);
        }
        if let Some((idx, _)) = &mut layers.set_opacity {
            moved(idx);
        }
        if let Some((idx, _)) = &mut layers.set_paint_target {
            moved(idx);
        }
        if let Some((from, to)) = &mut layers.move_layer_to {
            moved(from);
            moved(to);
        }
        if let Some((_, idx)) = &mut self.dialogs.show_rename_dialog {
            moved(idx);
        }
    }

    /// The commands of the frame, as [`Self::retarget_layers`] has the asks
    /// by place: what is asked of the photo (layer id `photo`) is asked of
    /// its retouch `retouched` once that is a layer of its own (`added`),
    /// and the eye of either of the two is settled by applying.
    pub fn retarget_commands(&mut self, photo: Option<u32>, retouched: Option<u32>, added: bool) {
        let of = |call: &iai_engine::CommandCall| call.args.get("layer").and_then(|v| v.as_u64());
        let is =
            |id: Option<u32>, layer: Option<u64>| id.is_some_and(|i| Some(u64::from(i)) == layer);
        let eye_only = |call: &iai_engine::CommandCall| {
            call.command == "layer.set"
                && call.args.as_object().is_some_and(|fields| {
                    fields.contains_key("visible")
                        && fields
                            .keys()
                            .all(|k| matches!(k.as_str(), "layer" | "visible" | "doc"))
                })
        };
        self.commands.retain(|call| {
            let layer = of(call);
            let settled = is(photo, layer) || (!added && is(retouched, layer));
            !(settled && eye_only(call))
        });
        let (true, Some(photo), Some(retouched)) = (added, photo, retouched) else {
            return;
        };
        for call in &mut self.commands {
            if is(Some(photo), of(call))
                && let Some(fields) = call.args.as_object_mut()
            {
                fields.insert("layer".to_string(), retouched.into());
            }
        }
    }
}

#[cfg(test)]
mod retouch_gate_tests {
    use super::*;

    fn asked(set: impl FnOnce(&mut UiActions)) -> bool {
        let mut actions = UiActions::default();
        set(&mut actions);
        actions.reaches_past_retouch()
    }

    #[test]
    fn only_a_command_from_outside_reaches_past_the_retouch() {
        assert!(!UiActions::default().reaches_past_retouch());
        // What the dialog asks itself, and looking at the photo.
        let sliders = crate::core::portrait_recipe::PortraitSettings::default();
        assert!(!asked(
            |a| a.dialogs.set_portrait_preview = Some((sliders, vec![true], true, false))
        ));
        assert!(!asked(
            |a| a.dialogs.apply_portrait = Some((sliders, vec![true]))
        ));
        assert!(!asked(|a| a.dialogs.cancel_portrait_dialog = true));
        assert!(!asked(|a| a.dialogs.start_portrait_retouch = true));
        assert!(!asked(|a| a.sel.set_refine_brush_size = Some(40.0)));
        assert!(!asked(|a| a.doc.zoom_in = true));
        assert!(!asked(|a| a.doc.hovered_doc = Some(1)));
        assert!(!asked(|a| a.chrome.toggle_layer_panel = true));
        assert!(!asked(|a| a.tool.select_tool = Some(ToolId::Brush)));
        assert!(!asked(|a| a.dialogs.show_preferences = Some(true)));
        assert!(!asked(|a| a.ai.toggle_ai_panel = Some(true)));
        assert!(!asked(|a| a.ai.open_ai_window = Some(AiTab::Online)));
        // Choosing the folder to lay out makes no sheet yet.
        assert!(!asked(|a| a.doc.pick_print_folder = true));
        // Anything else is a command.
        assert!(asked(|a| {
            use crate::core::imposition::{FolderSheets, Paper, PhotoKind};
            let folder = FolderSheets {
                paper: Paper::P13x18,
                kind: PhotoKind::Id3x4,
                copies: 2,
            };
            a.doc.impose_folder = Some((folder, Default::default()));
        }));
        assert!(asked(|a| a.run("layer.new", serde_json::json!({}))));
        assert!(asked(|a| a.layers.select_layer = Some((0, false, false))));
        assert!(asked(|a| a.doc.cut = true));
        assert!(asked(|a| a.doc.save = true));
        assert!(asked(|a| a.doc.switch_doc = Some(1)));
        assert!(asked(
            |a| a.dialogs.open_adjustment_dialog = Some(AdjustmentType::default_levels())
        ));
        assert!(asked(|a| a.run("image.auto_levels", serde_json::json!({}))));
        assert!(asked(|a| a.dialogs.edit_portrait_layer = Some(1)));
        assert!(asked(|a| a.print.show_print_dialog = Some(true)));
        assert!(asked(|a| a.tool.start_transform = true));
        assert!(asked(|a| a
            .tool
            .brush
            .push(crate::ui::intent::BrushParam::Size(12.0))));
        assert!(asked(|a| a.ai.ai_run = Some(String::new())));
        assert!(asked(
            |a| a.run("channel.edit", serde_json::json!({"op": "new"}))
        ));
        assert!(asked(|a| a.chrome.show_welcome = Some(true)));
    }

    #[test]
    fn a_layer_asked_for_by_its_place_is_that_layer_still_once_the_retouch_has_its_own() {
        // The photo at 1, its retouch added at 2: the layers above moved up
        // one, and what was asked of the photo is asked of the retouch.
        let mut a = UiActions::default();
        a.layers.set_opacity = Some((1, 0.5));
        a.layers.toggle_group_expanded = Some(3);
        a.layers.select_layer = Some((0, false, true));
        a.layers.move_layer_to = Some((2, 0));
        a.dialogs.edit_adjustment_layer = Some(2);
        a.retarget_layers(1, 2, true);
        assert_eq!(a.layers.set_opacity, Some((2, 0.5)));
        assert_eq!(a.layers.toggle_group_expanded, Some(4));
        assert_eq!(a.layers.select_layer, Some((0, false, true)));
        assert_eq!(a.layers.move_layer_to, Some((3, 0)));
        assert_eq!(a.dialogs.edit_adjustment_layer, Some(3));

        // A retouch updated in its layer moves nothing.
        let mut a = UiActions::default();
        a.layers.set_opacity = Some((2, 0.5));
        a.retarget_layers(1, 2, false);
        assert_eq!(a.layers.set_opacity, Some((2, 0.5)));
    }

    /// The same for the commands, which name layers by id: the photo is
    /// layer 11, its retouch layer 12.
    #[test]
    fn a_command_for_the_photo_is_for_its_retouch_once_that_is_its_own_layer() {
        use serde_json::json;
        let asked = |a: &UiActions| -> Vec<(String, serde_json::Value)> {
            a.commands
                .iter()
                .map(|c| (c.command.clone(), c.args.clone()))
                .collect()
        };
        let mut a = UiActions::default();
        a.run("layer.set", json!({"layer": 11, "visible": false}));
        a.run("layer.set", json!({"layer": 11, "locked": true}));
        a.run("layer.delete", json!({"layer": 30, "picked": true}));
        a.retarget_commands(Some(11), Some(12), true);
        // Applying hid the photo for its retouch: its eye is not asked
        // again; the rest asked of it goes to the retouch.
        assert_eq!(
            asked(&a),
            vec![
                (
                    "layer.set".to_string(),
                    json!({"layer": 12, "locked": true})
                ),
                (
                    "layer.delete".to_string(),
                    json!({"layer": 30, "picked": true})
                ),
            ]
        );

        // Updated in its layer: the eye of either of the two is settled,
        // another layer's is not, and nothing moves.
        let mut a = UiActions::default();
        a.run("layer.set", json!({"layer": 12, "visible": true}));
        a.run("layer.set", json!({"layer": 13, "visible": true}));
        a.run("layer.set", json!({"layer": 11, "blend": "multiply"}));
        a.retarget_commands(Some(11), Some(12), false);
        assert_eq!(
            asked(&a),
            vec![
                (
                    "layer.set".to_string(),
                    json!({"layer": 13, "visible": true})
                ),
                (
                    "layer.set".to_string(),
                    json!({"layer": 11, "blend": "multiply"})
                ),
            ]
        );
    }
}
