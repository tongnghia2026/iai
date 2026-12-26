//! The commands of this crate, registered beside the core's by the
//! app.

pub mod card_fix;
pub mod card_folder;
pub mod card_read;
pub mod card_sheet;
pub mod forms;
pub mod id_photo;
pub mod id_photo_batch;
pub mod id_photo_dress;
pub mod impose;
pub mod photo_code;
pub mod vector_beside;
pub mod vector_build;
pub mod vector_check_text;
pub mod vector_draw;
pub mod vector_frames;
pub mod vector_guard;
pub mod vector_next;
pub mod vector_note;
pub mod vector_place_art;
#[cfg(test)]
mod vector_probe;
pub mod vector_repeats;
pub mod vector_template;
pub mod vector_text_line;
pub mod vector_trace;

use iai_engine::Registry;

/// Every command of this crate.
pub fn register(r: &mut Registry) {
    r.register(id_photo::MakeIdPhoto);
    r.register(impose::ImposeSheet);
    r.register(card_sheet::CardSheet);
    r.register(card_fix::CardFix);
    r.register(card_fix::CardSourceCmd);
    r.register(card_fix::CardNext);
    r.register(card_fix::PhotoPutCmd);
    r.register(card_folder::CardFolder);
    r.register(id_photo_batch::IdPhotoBatch);
    r.register(id_photo_dress::DressInputCmd);
    r.register(id_photo_dress::DressCmd);
    r.register(forms::LearnForm);
    r.register(forms::FillForm);
    r.register(card_read::ReadCard);
    r.register(vector_trace::TraceCmd);
    r.register(vector_trace::CheckCmd);
    r.register(vector_trace::NodesCmd);
    r.register(vector_trace::SaveCmd);
    r.register(vector_beside::BesideCmd);
    r.register(vector_beside::SheetCmd);
    r.set_after_edit(iai_engine::command::AfterEdit {
        applies: after_edit_applies,
        settle: after_edit_settle,
    });
    r.set_agent_guard(iai_engine::command::AgentGuard {
        after: Some(vector_next::after),
        before: vector_guard::before,
    });
    r.set_sheet_frame(iai_engine::command::SheetFrame {
        on_picture: vector_beside::on_picture,
    });
    r.register(vector_draw::ObjectsCmd);
    r.register(vector_draw::LookCmd);
    r.register(vector_draw::FitCmd);
    r.register(vector_draw::DrawCmd);
    r.register(vector_draw::CloneCmd);
    r.register(vector_draw::TextArcCmd);
    r.register(vector_draw::PlanCmd);
    r.register(vector_build::OutlinedCmd);
    r.register(vector_build::BuildCmd);
    r.register(vector_place_art::PlaceArtCmd);
    r.register(vector_place_art::ArtSampleCmd);
    r.register(vector_place_art::KeepCmd);
    r.register(vector_text_line::TextLineCmd);
    r.register(vector_text_line::MatchFontCmd);
    r.register(vector_build::RepeatCmd);
    r.register(vector_build::ImportCmd);
    r.register(vector_build::TextLinesCmd);
    r.register(vector_build::LetteringCmd);
    r.register(vector_frames::FramesCmd);
    r.register(vector_next::RegionsCmd);
    r.register(vector_next::RegionsEditCmd);
    r.register(vector_next::BuildRegionCmd);
    r.register(vector_next::ScoreCmd);
    r.register(vector_next::NextCmd);
    r.register(vector_next::ReviewPackCmd);
    r.register(vector_next::ReviewCmd);
    r.register(vector_next::ReadyCmd);
    r.register(vector_build::GradientCmd);
    r.register(vector_build::GlowCmd);
    r.register(vector_build::ShadowCmd);
    r.register(vector_build::TextStrokeCmd);
    r.register(vector_build::FadeCmd);
    r.register(vector_build::BlendCmd);
    r.register(vector_build::ExtrudeCmd);
    r.register(vector_build::GridCmd);
    r.register(vector_build::ScatterCmd);
    r.register(vector_build::KnifeCmd);
    r.register(vector_build::RoundCornersCmd);
    r.register(vector_build::EnvelopeCmd);
    r.register(vector_build::FreeformCmd);
    r.register(vector_check_text::CheckTextCmd);
    r.register(vector_repeats::RepeatsCmd);
    r.register(vector_template::FillTemplateCmd);
    r.register(vector_build::TableCmd);
}

/// The core's commands and these, as the app has them.
pub fn registry() -> Registry {
    let mut r = iai_engine::cmds::core_registry();
    register(&mut r);
    r
}

/// The documents a pack's after-edit work is for: a redraw sheet, or a page
/// with light or shadow made from words.
fn after_edit_applies(canvas: &crate::core::canvas::Canvas) -> bool {
    vector_beside::is_beside(canvas) || vector_build::has_word_halos(canvas)
}

/// After each edit: the drawing moved beside its picture, and the words'
/// light and shadows following the words.
fn after_edit_settle(canvas: &mut crate::core::canvas::Canvas) {
    if vector_beside::is_beside(canvas) {
        vector_beside::settle(canvas);
    }
    if vector_build::has_word_halos(canvas) {
        vector_build::follow_word_halos(canvas);
    }
}
