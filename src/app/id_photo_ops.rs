//! "Làm ảnh thẻ" (the Ảnh thẻ side of Auto retouch) in the window: the
//! panel's choices become an `id_photo.make` command (src/pro/cmds/id_photo.rs),
//! which runs the models on a worker and applies the photo as one undo step
//! when it lands. When the background model is missing it is downloaded first
//! and the command starts by itself once it is ready.
//!
//! What the models found is kept by the command while the photo made is the
//! document's last change: asking again with another size, framing or nudge
//! frames it anew without running the models again. The retouch (the
//! dialog's sliders) then starts over on the new photo, a moment after the
//! last change so that a run of nudges analyses the face once.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use serde_json::json;

use super::state::App;
use crate::core::document::DocumentId;
use crate::core::id_photo::IdPhotoRequest;
use crate::core::portrait::PortraitSettings;
use crate::core::select_subject::{SelectSubjectEngine, SelectSubjectModel, SubjectStatus};
use crate::pro::cmds::id_photo::{self as command, KeptInfo};
use crate::pro::cmds::impose::{BackdropColour, PhotoSize};

const SEGMENT_MODEL: SelectSubjectModel = SelectSubjectModel::BiRefNetTiny;
/// How long after a photo framed again the retouch starts on it.
const RETOUCH_DELAY: Duration = Duration::from_millis(600);

/// The `id_photo.make` job the panel started.
pub struct IdPhotoJob {
    id: iai_engine::JobId,
    doc_id: DocumentId,
    asked: IdPhotoRequest,
    /// The document held the ID photo made before, framed again.
    again: bool,
    started: Instant,
}

/// The panel's view of the document in front: status line, whether it is an
/// error, whether work runs or waits for it, and whether it holds an ID
/// photo that can be framed again.
#[derive(Clone, Debug, Default)]
pub struct IdPhotoState {
    pub status: String,
    pub error: bool,
    pub busy: bool,
    pub made: bool,
}

/// The ID photos asked for, tab by tab. One is made at a time, its retouch
/// included (the models take the machine); the others wait their turn, and
/// the person works on in the meantime, on any tab. A photo made while its
/// tab is not in front has the tab blink; its sliders come live (the
/// retouch reopened) when the tab comes back.
#[derive(Default)]
pub struct IdPhotoSession {
    job: Option<IdPhotoJob>,
    /// Waiting for the background model download, then runs.
    waiting: Option<(DocumentId, IdPhotoRequest)>,
    /// Asked for while another photo was being made: in turn, one a tab.
    queue: VecDeque<(DocumentId, IdPhotoRequest)>,
    /// When the retouch starts on the photo just made, on which tab, and
    /// from which sliders.
    retouch_due: Option<(DocumentId, Instant, Option<PortraitSettings>)>,
    /// Photos made while their tab was not in front, the sliders their
    /// retouch is to start from when it is shown again, and whether the tab
    /// blinks meanwhile (not when the person saw it made and went away
    /// before its retouch started).
    made_away: Vec<(DocumentId, Option<PortraitSettings>, bool)>,
    /// What the panel says for each tab.
    lines: HashMap<DocumentId, (String, bool)>,
}

impl IdPhotoSession {
    fn set(&mut self, doc: DocumentId, status: impl Into<String>, error: bool) {
        self.lines.insert(doc, (status.into(), error));
    }

    /// Whether `doc` has a photo being made, waiting for the model or its
    /// turn, or its retouch about to start.
    fn holds(&self, doc: DocumentId) -> bool {
        self.job.as_ref().is_some_and(|job| job.doc_id == doc)
            || self.waiting.as_ref().is_some_and(|(d, _)| *d == doc)
            || self.queue.iter().any(|(d, _)| *d == doc)
            || self.retouch_due.as_ref().is_some_and(|(d, _, _)| *d == doc)
    }

    /// `doc`'s place in the queue, from 1.
    fn turn(&self, doc: DocumentId) -> Option<usize> {
        self.queue
            .iter()
            .position(|(d, _)| *d == doc)
            .map(|at| at + 1)
    }

    /// Ask for `doc`'s photo in turn; asked again, the new ask takes the
    /// old one's place. `first`: before the others (the tab whose photo is
    /// being made, asked again).
    fn enqueue(&mut self, doc: DocumentId, asked: IdPhotoRequest, first: bool) {
        match self.queue.iter_mut().find(|(d, _)| *d == doc) {
            Some(entry) => entry.1 = asked,
            None if first => self.queue.push_front((doc, asked)),
            None => self.queue.push_back((doc, asked)),
        }
    }
}

/// The panel's request as the command's params, for document `doc`. The
/// retouch (the dialog's sliders) is made in the same job, so a photo is
/// done, its beauty steps too, before the next one starts.
fn args(doc: DocumentId, asked: &IdPhotoRequest) -> serde_json::Value {
    let o = asked.options;
    let mut args = json!({
        "doc": doc.0,
        "size": PhotoSize::of(o.size),
        "backdrop": BackdropColour::of(o.backdrop),
        "crop": o.crop,
        "cutOut": o.cut_out,
        "widen": o.widen.clamp(0.0, crate::core::id_photo::MAX_WIDEN),
        "straighten": o.straighten,
        "nudge": {
            "right": asked.nudge.right.clamp(-0.5, 0.5),
            "down": asked.nudge.down.clamp(-0.5, 0.5),
            "turn": asked.nudge.turn.clamp(-45.0, 45.0),
        },
    });
    if let Some(settings) = asked.settings
        && let Ok(retouch) = serde_json::to_value(settings)
    {
        args["retouch"] = retouch;
    }
    args
}

impl App {
    pub(crate) fn id_photo_state(&self) -> IdPhotoState {
        let session = &self.shell.id_photo;
        let doc = self.docs.active().id;
        let (status, error) = session.lines.get(&doc).cloned().unwrap_or_default();
        let mut state = IdPhotoState {
            status,
            error,
            ..Default::default()
        };
        if let Some(job) = session.job.as_ref().filter(|job| job.doc_id == doc) {
            if let Some((_, line)) = self.engine.job_progress(job.id)
                && !line.is_empty()
            {
                state.status = line;
            }
        } else if let Some(turn) = session.turn(doc)
            && session.job.is_some()
        {
            state.status = format!(
                "Đang chờ tới lượt (thứ {turn}): máy đang làm ảnh thẻ ở tab khác — cứ làm việc khác, xong sẽ có chuông"
            );
            state.error = false;
        }
        state.busy = self.id_photo_busy();
        state.made = self.kept_id_photo().is_some();
        state
    }

    /// Whether an ID photo is being made for the tab in front, or waits its
    /// turn there. Until the retouch has started on the photo just made,
    /// work is still to come. Other tabs' photos hold nothing here.
    pub(crate) fn id_photo_busy(&self) -> bool {
        self.shell.id_photo.holds(self.docs.active().id)
    }

    /// Whether all that holds the tab in front is its ID photo being made
    /// or waiting (no retouch previewed): moving to another tab, or opening
    /// a photo in a new one, lets it go on.
    pub(crate) fn photo_only_holds_tab(&self) -> bool {
        self.id_photo_busy() && self.shell.portrait.is_none()
    }

    /// The tabs whose photo was made while they were not in front, and are
    /// not yet shown again.
    pub(crate) fn id_photo_made_away(&self) -> Vec<DocumentId> {
        self.shell
            .id_photo
            .made_away
            .iter()
            .filter(|(_, _, blink)| *blink)
            .map(|(doc, _, _)| *doc)
            .collect()
    }

    /// What each tab shows of the ID photos: being made (with how long), or
    /// waiting its turn.
    pub(crate) fn id_photo_tab_work(&self) -> Vec<Option<crate::ui::DocAiBusy>> {
        let session = &self.shell.id_photo;
        self.docs
            .documents
            .iter()
            .map(|doc| {
                if let Some(job) = session.job.as_ref().filter(|job| job.doc_id == doc.id) {
                    return Some(crate::ui::DocAiBusy {
                        label: "Ảnh thẻ".to_string(),
                        elapsed_secs: Some(job.started.elapsed().as_secs()),
                        queue_pos: None,
                    });
                }
                if session.waiting.as_ref().is_some_and(|(d, _)| *d == doc.id) {
                    return Some(crate::ui::DocAiBusy {
                        label: "Ảnh thẻ (tải model)".to_string(),
                        elapsed_secs: None,
                        queue_pos: None,
                    });
                }
                session.turn(doc.id).map(|turn| crate::ui::DocAiBusy {
                    label: "Ảnh thẻ".to_string(),
                    elapsed_secs: None,
                    queue_pos: Some(turn),
                })
            })
            .collect()
    }

    /// Stop the work under way for the tab in front. The photo already made
    /// stays, and can still be framed again; the other tabs' go on.
    pub(crate) fn stop_id_photo(&mut self) {
        let doc = self.docs.active().id;
        self.stop_id_photo_of(doc);
    }

    fn stop_id_photo_of(&mut self, doc: DocumentId) {
        let ours = self
            .shell
            .id_photo
            .job
            .as_ref()
            .is_some_and(|job| job.doc_id == doc);
        let job = if ours {
            self.shell.id_photo.job.take()
        } else {
            None
        };
        if let Some(job) = &job {
            self.engine.cancel(job.id);
        }
        let session = &mut self.shell.id_photo;
        let waited = session.waiting.as_ref().is_some_and(|(d, _)| *d == doc);
        if waited {
            session.waiting = None;
        }
        let queued = session.turn(doc).is_some();
        session.queue.retain(|(d, _)| *d != doc);
        if session
            .retouch_due
            .as_ref()
            .is_some_and(|(d, _, _)| *d == doc)
        {
            session.retouch_due = None;
        }
        if job.is_some() || waited || queued {
            session.set(doc, "Đã dừng làm ảnh thẻ", false);
        }
        self.start_next_id_photo();
    }

    /// The ID photo kept, when the document in front still is that photo.
    fn kept_id_photo(&self) -> Option<KeptInfo> {
        self.kept_id_photo_of(self.docs.active().id)
    }

    fn kept_id_photo_of(&self, doc_id: DocumentId) -> Option<KeptInfo> {
        let doc = self.docs.by_id(doc_id)?;
        command::kept(&self.engine, doc_id.0, doc.canvas.history_revision())
    }

    /// Make the ID photo of the tab in front, or make it again as now asked.
    /// While another tab's photo is being made it waits its turn.
    pub(crate) fn run_id_photo(&mut self, asked: IdPhotoRequest) {
        let doc = self.docs.active().id;
        let session = &mut self.shell.id_photo;
        let mine = session.job.as_ref().is_some_and(|job| job.doc_id == doc)
            || session.waiting.as_ref().is_some_and(|(d, _)| *d == doc);
        if mine {
            // Asked again while it is being made: next, as now asked.
            session.enqueue(doc, asked, true);
            return;
        }
        if session.job.is_some() || session.waiting.is_some() {
            session.enqueue(doc, asked, false);
            let turn = session.turn(doc).unwrap_or(1);
            session.set(
                doc,
                format!(
                    "Đang chờ tới lượt (thứ {turn}): máy đang làm ảnh thẻ ở tab khác — cứ làm việc khác, xong sẽ có chuông"
                ),
                false,
            );
            return;
        }
        self.start_id_photo(doc, asked);
    }

    /// Start `doc`'s photo now. False when nothing was started (nothing to
    /// do, or it could not be), so the next in turn may go.
    fn start_id_photo(&mut self, doc: DocumentId, asked: IdPhotoRequest) -> bool {
        if self.docs.by_id(doc).is_none() {
            return false;
        }
        let kept = self.kept_id_photo_of(doc);
        if let Some(k) = kept
            && (asked.options, asked.nudge) == (k.options, k.nudge)
        {
            return false;
        }
        let masked = kept.is_some_and(|k| k.masked);
        if asked.options.cut_out
            && !masked
            && !SelectSubjectEngine::model_path_for(SEGMENT_MODEL).is_file()
        {
            self.download_segment_model();
            self.shell.id_photo.waiting = Some((doc, asked));
            let line = self.segment_model_status();
            self.shell.id_photo.set(doc, line, false);
            return true;
        }
        if self
            .shell
            .id_photo
            .waiting
            .as_ref()
            .is_some_and(|(d, _)| *d == doc)
        {
            self.shell.id_photo.waiting = None;
        }
        if kept.is_none() {
            // Nothing kept is this photo: it is made from what the document
            // shows, without a retouch preview on it.
            if self
                .shell
                .id_photo
                .retouch_due
                .as_ref()
                .is_some_and(|(d, _, _)| *d == doc)
            {
                self.shell.id_photo.retouch_due = None;
            }
            if self.portrait_session_on(doc) {
                self.cancel_portrait();
            }
        }
        let call = iai_engine::CommandCall::new("id_photo.make", args(doc, &asked)).in_background();
        match self.execute_command(call) {
            Ok(iai_engine::Reply::Started { job }) => {
                self.shell.id_photo.job = Some(IdPhotoJob {
                    id: job,
                    doc_id: doc,
                    asked,
                    again: kept.is_some(),
                    started: Instant::now(),
                });
                self.shell.id_photo.set(doc, "Đang chuẩn bị…", false);
                true
            }
            // Done at once: another backdrop under the same cut-out.
            Ok(iai_engine::Reply::Done { result, .. }) => {
                if let Some(message) = result["message"].as_str() {
                    self.shell.id_photo.set(doc, message, false);
                }
                false
            }
            Err(e) => {
                self.shell.id_photo.set(
                    doc,
                    format!("Không làm được: {}", super::engine::error_line(&e)),
                    true,
                );
                false
            }
        }
    }

    /// With nothing being made, start the next photo in turn.
    fn start_next_id_photo(&mut self) {
        while self.shell.id_photo.job.is_none() && self.shell.id_photo.waiting.is_none() {
            let Some((doc, asked)) = self.shell.id_photo.queue.pop_front() else {
                return;
            };
            self.start_id_photo(doc, asked);
        }
    }

    /// Whether the retouch previewed is on document `doc`.
    fn portrait_session_on(&self, doc: DocumentId) -> bool {
        self.shell
            .portrait
            .as_ref()
            .is_some_and(|session| session.doc_id == doc)
    }

    fn download_segment_model(&mut self) {
        self.jobs.select_subject.download_model_async();
    }

    fn segment_model_state(&self) -> Option<SubjectStatus> {
        Some(self.jobs.select_subject.status.lock().clone())
    }

    fn segment_model_status(&self) -> String {
        match self.segment_model_state() {
            Some(SubjectStatus::Downloading { progress }) => format!(
                "Đang tải model tách nền BiRefNet (~214 MB)… {:.0}% — tải xong sẽ tự chạy",
                progress * 100.0
            ),
            Some(SubjectStatus::Error(e)) => format!("Tải model tách nền lỗi: {e}"),
            _ => "Đang chuẩn bị tải model tách nền BiRefNet (~214 MB)…".to_string(),
        }
    }

    /// Every frame: start a job whose model has arrived, give up the photo of
    /// a tab that was closed, have a tab whose photo was made away start its
    /// retouch when it is shown, and start the retouch on a photo just made.
    /// The job itself lands through `poll_engine` (see
    /// [`Self::on_pro_job_finished`]).
    pub(crate) fn poll_id_photo(&mut self) {
        // Tabs closed meanwhile take their photos with them.
        let open = |app: &App, doc: DocumentId| app.docs.by_id(doc).is_some();
        if let Some(job) = &self.shell.id_photo.job
            && !open(self, job.doc_id)
        {
            let doc = job.doc_id;
            self.stop_id_photo_of(doc);
        }
        let closed: Vec<DocumentId> = {
            let session = &self.shell.id_photo;
            session
                .queue
                .iter()
                .map(|(d, _)| *d)
                .chain(session.made_away.iter().map(|(d, _, _)| *d))
                .filter(|d| !open(self, *d))
                .collect()
        };
        if !closed.is_empty() {
            let session = &mut self.shell.id_photo;
            session.queue.retain(|(d, _)| !closed.contains(d));
            session.made_away.retain(|(d, _, _)| !closed.contains(d));
            session.lines.retain(|d, _| !closed.contains(d));
        }
        // A tab whose photo was made while it was away is shown: it stops
        // blinking, and its retouch starts.
        let front = self.docs.active().id;
        if let Some(at) = self
            .shell
            .id_photo
            .made_away
            .iter()
            .position(|(d, _, _)| *d == front)
        {
            let (_, settings, _) = self.shell.id_photo.made_away.remove(at);
            // Its retouch is in the photo already; its sliders come live, as
            // on a photo made in front, while other tabs' photos are made.
            if self.shell.ui.show_portrait_dialog && self.kept_id_photo().is_some() {
                self.shell.id_photo.retouch_due = Some((front, Instant::now(), settings));
            }
        }
        if let Some((doc, asked)) = self.shell.id_photo.waiting {
            match self.segment_model_state() {
                Some(SubjectStatus::Ready) => {
                    self.shell.id_photo.waiting = None;
                    if !self.start_id_photo(doc, asked) {
                        self.start_next_id_photo();
                    }
                }
                Some(SubjectStatus::Error(_)) => {
                    self.shell.id_photo.waiting = None;
                    let line = self.segment_model_status();
                    self.shell.id_photo.set(doc, line, true);
                    self.start_next_id_photo();
                }
                _ => {
                    let line = self.segment_model_status();
                    self.shell.id_photo.set(doc, line, false);
                }
            }
            self.request_repaint();
            return;
        }
        if self.shell.id_photo.job.is_some() || !self.shell.id_photo.made_away.is_empty() {
            self.request_repaint();
        }
        self.start_due_retouch();
    }

    /// Open the retouch on the photo just made, once its moment has come and
    /// while its tab is in front.
    fn start_due_retouch(&mut self) {
        let Some((doc, at, settings)) = self.shell.id_photo.retouch_due else {
            return;
        };
        if doc != self.docs.active().id {
            // Gone to another tab before it started: it starts when the tab
            // is back.
            self.shell.id_photo.retouch_due = None;
            self.shell.id_photo.made_away.push((doc, settings, false));
            return;
        }
        if Instant::now() < at {
            self.request_repaint();
            return;
        }
        self.shell.id_photo.retouch_due = None;
        if !self.shell.ui.show_portrait_dialog {
            return;
        }
        if let Err(e) = self.begin_portrait_from(settings) {
            let status = self
                .shell
                .id_photo
                .lines
                .get(&doc)
                .map(|(s, _)| s.clone())
                .unwrap_or_default();
            self.shell.id_photo.set(
                doc,
                format!("{status} — chưa chỉnh chân dung được: {e}"),
                true,
            );
        }
        self.request_repaint();
    }

    /// How many times the ID photo document `doc_id` holds was enlarged from
    /// what was shot to its print's pixels: 1 when it holds none, was
    /// cropped from more pixels than the print has, or is no longer that
    /// photo.
    pub(crate) fn id_photo_enlarged(&self, doc_id: DocumentId) -> f32 {
        self.kept_id_photo_of(doc_id)
            .map_or(1.0, |k| k.enlarged.max(1.0))
    }

    /// Before the jobs `ended` are applied: a new ID photo replaces the one
    /// whose retouch may be under way on its tab, so that retouch is put away
    /// first. Another tab's retouch is left alone.
    pub(crate) fn before_pro_jobs_land(&mut self, ended: &[(iai_engine::JobId, &'static str)]) {
        let Some((ours, doc)) = self
            .shell
            .id_photo
            .job
            .as_ref()
            .map(|job| (job.id, job.doc_id))
        else {
            return;
        };
        if ended.iter().any(|(id, _)| *id == ours) {
            if self.portrait_session_on(doc) {
                self.cancel_portrait();
            }
            if self
                .shell
                .id_photo
                .retouch_due
                .as_ref()
                .is_some_and(|(d, _, _)| *d == doc)
            {
                self.shell.id_photo.retouch_due = None;
            }
        }
    }

    /// A job of iai-pro's commands has ended. A photo made rings the bell; made
    /// while its tab is not in front, the tab blinks until it is shown. The
    /// next photo in turn starts.
    pub(crate) fn on_pro_job_finished(
        &mut self,
        job: iai_engine::JobId,
        _command: &str,
        error: Option<&iai_engine::CmdError>,
    ) {
        if self.shell.id_photo.job.as_ref().map(|j| j.id) != Some(job) {
            return;
        }
        let Some(job) = self.shell.id_photo.job.take() else {
            return;
        };
        let doc = job.doc_id;
        let in_front = self.docs.active().id == doc;
        let result = self.engine.job_state(job.id);
        match (error, result) {
            (None, Some(iai_engine::JobState::Done { result, .. })) => {
                let message = result["message"].as_str().unwrap_or_default().to_string();
                self.shell.id_photo.set(doc, message.clone(), false);
                // The photo made replaces what was analysed on this tab
                // before. What the job found of its face is kept instead:
                // the sliders come live on it without analysing it again.
                self.forget_portrait_analysis(doc);
                if let Some(model) = self.docs.by_id(doc).and_then(|d| {
                    command::kept_retouch_model(&self.engine, doc.0, d.canvas.history_revision())
                }) {
                    self.keep_id_photo_analysis(doc, model);
                }
                if in_front {
                    self.shell.status_msg = format!("{message} (Ctrl+Z để hoàn tác)");
                    // The photo is done, retouch and all. Its sliders come
                    // live (the "Chân dung" layer reopened: "Xem trước"
                    // shows it before and after), whatever else is still to
                    // be made on other tabs.
                    let delay = if job.again {
                        RETOUCH_DELAY
                    } else {
                        Duration::ZERO
                    };
                    self.shell.id_photo.retouch_due =
                        Some((doc, Instant::now() + delay, job.asked.settings));
                } else {
                    let title = self
                        .docs
                        .by_id(doc)
                        .map(|d| d.title.clone())
                        .unwrap_or_default();
                    self.shell.status_msg =
                        format!("Ảnh thẻ «{title}» đã xong — bấm vào tab đang nhấp nháy để in");
                    let session = &mut self.shell.id_photo;
                    session.made_away.retain(|(d, _, _)| *d != doc);
                    session.made_away.push((doc, job.asked.settings, true));
                }
                // Asked again while it was being made: that ask runs next,
                // and the bell waits for it.
                let again_next = self
                    .shell
                    .id_photo
                    .queue
                    .front()
                    .is_some_and(|(d, _)| *d == doc);
                if !again_next {
                    self.notify_done(true);
                }
            }
            (Some(e), _) => {
                self.shell.id_photo.set(
                    doc,
                    format!("Không làm được: {}", super::engine::error_line(e)),
                    true,
                );
                if !in_front {
                    self.shell.status_msg = format!(
                        "Không làm được ảnh thẻ ở một tab khác: {}",
                        super::engine::error_line(e)
                    );
                }
                self.notify_done(false);
            }
            // Cancelled: the panel said so when it stopped it.
            _ => {}
        }
        self.start_next_id_photo();
        self.request_repaint();
    }

    fn request_repaint(&self) {
        if let Some(w) = &self.win.window {
            w.request_redraw();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::canvas::Canvas;
    use crate::core::id_photo::{self, IdPhotoOptions, Nudge};
    use crate::core::imposition::{Backdrop, PhotoKind};
    use crate::pro::cmds::id_photo::centimetres;

    #[test]
    fn sizes_read_as_centimetres() {
        assert_eq!(centimetres(PhotoKind::Id3x4), "2,8×3,8 cm");
        assert_eq!(centimetres(PhotoKind::Id2x3), "2×3 cm");
        assert_eq!(centimetres(PhotoKind::Id4x6), "4×6 cm");
    }

    /// The portrait the retouch tests use, when it and the models are here.
    fn photo() -> Option<image::RgbaImage> {
        let path =
            std::path::Path::new("tmp/model-sources/gfpgan/inputs/whole_imgs/Blake_Lively.jpg");
        if !path.is_file()
            || crate::core::ai::face_mesh::model_path().is_none()
            || !SelectSubjectEngine::model_path_for(SEGMENT_MODEL).is_file()
        {
            return None;
        }
        crate::core::ai::take_model_test_turn();
        Some(image::open(path).ok()?.to_rgba8())
    }

    /// Run the app's polls until `done`, for at most two minutes.
    fn wait(app: &mut App, what: &str, done: impl Fn(&App) -> bool) {
        let started = Instant::now();
        while !done(app) {
            assert!(
                started.elapsed() < crate::core::ai::MODEL_TEST_PATIENCE,
                "timed out: {what}"
            );
            std::thread::sleep(Duration::from_millis(20));
            app.poll_engine();
            app.poll_id_photo();
            app.poll_portrait();
        }
    }

    /// The photo is made, framed again with a nudge and another size without
    /// the models, its backdrop changed, and each time the retouch starts
    /// over.
    #[test]
    fn an_id_photo_is_framed_again_from_what_was_kept() {
        let Some(image) = photo() else {
            return;
        };
        let (w, h) = image.dimensions();
        let mut app = App::new();
        app.shell.ui.show_welcome = false;
        app.docs.documents[0].canvas = Canvas::from_rgba(image.into_raw(), w, h);
        app.shell.ui.show_portrait_dialog = true;
        let undo_before = app.docs.documents[0].canvas.undo_count();
        let mut asked = IdPhotoRequest {
            options: IdPhotoOptions::default(),
            nudge: Nudge::default(),
            settings: Some(PortraitSettings::NEUTRAL),
        };
        app.run_id_photo(asked);
        wait(&mut app, "the photo", |app| {
            app.shell.id_photo.job.is_none() && app.shell.portrait.is_some()
        });
        assert!(!app.id_photo_state().error, "{:?}", app.id_photo_state());
        let canvas = &app.docs.documents[0].canvas;
        assert_eq!((canvas.width, canvas.height), id_photo::PRINT_PX);
        // The photo, then its retouch as a "Chân dung" layer: the job made
        // both before it was done.
        assert_eq!(canvas.undo_count(), undo_before + 2);
        assert!(
            canvas
                .layer_stack
                .layers
                .iter()
                .any(|l| l.portrait.is_some()),
            "the retouch is in the photo"
        );
        assert!(app.id_photo_state().made);
        let first = canvas.flatten_for_export();

        // The person a tenth of the height lower, for a 4×6: no face model
        // runs for the framing, the history still holds the photo and its
        // retouch, the sliders come live again.
        asked.nudge.down = 0.1;
        asked.options.size = PhotoKind::Id4x6;
        let started = Instant::now();
        app.run_id_photo(asked);
        wait(&mut app, "the photo again", |app| {
            app.shell.id_photo.job.is_none()
        });
        let framed_again = started.elapsed();
        assert!(app.shell.portrait.is_none(), "the old retouch is over");
        wait(&mut app, "the retouch", |app| app.shell.portrait.is_some());
        let canvas = &app.docs.documents[0].canvas;
        assert_eq!((canvas.width, canvas.height), (945, 1417));
        assert_eq!(canvas.undo_count(), undo_before + 2);
        assert!(canvas.flatten_for_export() != first);
        println!("framed again in {} ms", framed_again.as_millis());

        // Blue instead of white is a step of its own, the retouch stays.
        asked.options.backdrop = Backdrop::Blue;
        app.run_id_photo(asked);
        assert!(app.shell.id_photo.job.is_none());
        let canvas = &app.docs.documents[0].canvas;
        assert_eq!(canvas.undo_count(), undo_before + 3);
        let flat = canvas.flatten_for_export();
        assert_eq!(&flat[0..3], &Backdrop::Blue.rgb());
        assert!(app.shell.portrait.is_some());

        // Framed once more, every step of it is undone first.
        asked.nudge.down = 0.0;
        app.run_id_photo(asked);
        wait(&mut app, "the photo once more", |app| {
            app.shell.id_photo.job.is_none()
        });
        let canvas = &app.docs.documents[0].canvas;
        assert_eq!(canvas.undo_count(), undo_before + 2);
        assert_eq!(
            &canvas.flatten_for_export()[0..3],
            &Backdrop::Blue.rgb(),
            "{:?}",
            app.id_photo_state()
        );
    }

    /// Photos asked for on other tabs wait in turn, one a tab: asked again,
    /// a tab keeps its place; the tab being made, asked again, is next.
    #[test]
    fn photos_asked_on_other_tabs_wait_their_turn_one_a_tab() {
        let asked = IdPhotoRequest {
            options: IdPhotoOptions::default(),
            nudge: Nudge::default(),
            settings: None,
        };
        let (a, b, c) = (DocumentId(1), DocumentId(2), DocumentId(3));
        let mut session = IdPhotoSession::default();
        session.enqueue(b, asked, false);
        session.enqueue(c, asked, false);
        assert_eq!((session.turn(b), session.turn(c)), (Some(1), Some(2)));
        let mut again = asked;
        again.nudge.down = 0.1;
        session.enqueue(b, again, false);
        assert_eq!(session.queue.len(), 2);
        assert_eq!(session.turn(b), Some(1));
        assert_eq!(session.queue[0].1.nudge.down, 0.1);
        session.enqueue(a, asked, true);
        assert_eq!(session.turn(a), Some(1));
        assert!(session.holds(c) && !session.holds(DocumentId(4)));
    }

    /// Two customers' photos on two tabs: the second, asked for while the
    /// first is being made, waits its turn; the person stays on the second
    /// tab meanwhile. Both are made, retouched in the same job, the first tab
    /// is marked to blink (it was made away from it), and showing it again
    /// stops that and brings its sliders back.
    #[test]
    fn a_second_tab_s_photo_waits_its_turn_and_the_first_tab_is_marked_done() {
        let Some(image) = photo() else {
            return;
        };
        let (w, h) = image.dimensions();
        let mut app = App::new();
        app.shell.ui.show_welcome = false;
        app.docs.documents[0].canvas = Canvas::from_rgba(image.clone().into_raw(), w, h);
        let first = app.docs.documents[0].id;
        let second = crate::core::document::DocumentId(9002);
        app.docs
            .documents
            .push(crate::core::document::Document::from_canvas(
                second,
                Canvas::from_rgba(image.into_raw(), w, h),
                None,
            ));
        app.shell.ui.show_portrait_dialog = true;
        let asked = IdPhotoRequest {
            options: IdPhotoOptions::default(),
            nudge: Nudge::default(),
            settings: Some(PortraitSettings::NEUTRAL),
        };

        app.run_id_photo(asked);
        assert!(app.photo_only_holds_tab());
        // On to the second tab: the first photo goes on.
        app.switch_to_doc(1);
        assert_eq!(app.docs.active().id, second);
        assert!(!app.id_photo_busy());
        app.run_id_photo(asked);
        assert!(app.id_photo_busy(), "the second photo waits its turn");
        let tabs = app.id_photo_tab_work();
        assert!(tabs[0].as_ref().is_some_and(|t| t.queue_pos.is_none()));
        assert_eq!(tabs[1].as_ref().and_then(|t| t.queue_pos), Some(1));
        assert!(app.id_photo_state().status.starts_with("Đang chờ tới lượt"));

        wait(&mut app, "both photos", |app| {
            app.shell.id_photo.job.is_none() && app.shell.id_photo.queue.is_empty()
        });
        for doc in &app.docs.documents {
            assert_eq!(
                (doc.canvas.width, doc.canvas.height),
                id_photo::PRINT_PX,
                "{:?}",
                app.shell.id_photo.lines
            );
            // Each was retouched before it was called done, the one made
            // away from its tab too.
            assert!(
                doc.canvas
                    .layer_stack
                    .layers
                    .iter()
                    .any(|l| l.portrait.is_some()),
                "{}: no retouch",
                doc.title
            );
        }
        assert_eq!(app.id_photo_made_away(), vec![first]);
        // The second was made in front: its retouch starts there.
        wait(&mut app, "the second's retouch", |app| {
            app.shell.portrait.is_some()
        });

        // Back on the first tab: it is no longer marked, and its retouch
        // starts (the second's is put away as the tab changes).
        app.cancel_portrait();
        app.switch_to_doc(0);
        app.poll_id_photo();
        assert!(app.id_photo_made_away().is_empty());
        wait(&mut app, "the first's retouch", |app| {
            app.shell.portrait.is_some()
        });
    }

    /// 27/10: three photos in a row, the person going to each finished tab
    /// while the others were still being made: "Xem trước" did nothing
    /// there, the retouch never came live. A tab whose photo is done shows
    /// its retouch live when it is in front, whatever else is being made.
    #[test]
    fn a_finished_tab_shows_its_retouch_live_while_another_photo_is_made() {
        let Some(image) = photo() else {
            return;
        };
        let (w, h) = image.dimensions();
        let mut app = App::new();
        app.shell.ui.show_welcome = false;
        app.docs.documents[0].canvas = Canvas::from_rgba(image.clone().into_raw(), w, h);
        for id in [9003, 9004] {
            app.docs
                .documents
                .push(crate::core::document::Document::from_canvas(
                    crate::core::document::DocumentId(id),
                    Canvas::from_rgba(image.clone().into_raw(), w, h),
                    None,
                ));
        }
        app.shell.ui.show_portrait_dialog = true;
        let asked = IdPhotoRequest {
            options: IdPhotoOptions::default(),
            nudge: Nudge::default(),
            settings: Some(PortraitSettings::NEUTRAL),
        };
        for tab in [0, 1, 2] {
            app.switch_to_doc(tab);
            app.run_id_photo(asked);
        }
        // The first done, the person goes to it while the others are made.
        let first = app.docs.documents[0].id;
        wait(&mut app, "the first photo", |app| {
            app.shell
                .id_photo
                .job
                .as_ref()
                .is_none_or(|j| j.doc_id != first)
                && app.id_photo_made_away().contains(&first)
        });
        assert!(app.shell.id_photo.job.is_some(), "another is being made");
        app.switch_to_doc(0);
        app.poll_id_photo();
        wait(&mut app, "its retouch live", |app| {
            app.shell
                .portrait
                .as_ref()
                .is_some_and(|s| s.doc_id == first)
        });
        app.stop_id_photo_of(app.docs.documents[1].id);
        app.stop_id_photo_of(app.docs.documents[2].id);
        wait(&mut app, "the rest stopped", |app| {
            app.shell.id_photo.job.is_none()
        });
    }

    /// 27/10: the "AI" window closed while photos are made on two tabs: both
    /// go on to the end, retouched. Opened again on the first, its retouch
    /// comes live from what the job found of the face, nothing analysed
    /// again.
    #[test]
    fn closing_the_window_leaves_the_photos_under_way_to_finish() {
        let Some(image) = photo() else {
            return;
        };
        let (w, h) = image.dimensions();
        let mut app = App::new();
        app.shell.ui.show_welcome = false;
        app.docs.documents[0].canvas = Canvas::from_rgba(image.clone().into_raw(), w, h);
        app.docs
            .documents
            .push(crate::core::document::Document::from_canvas(
                crate::core::document::DocumentId(9005),
                Canvas::from_rgba(image.into_raw(), w, h),
                None,
            ));
        app.shell.ui.show_portrait_dialog = true;
        let asked = IdPhotoRequest {
            options: IdPhotoOptions::default(),
            nudge: Nudge::default(),
            settings: Some(PortraitSettings::NEUTRAL),
        };
        app.run_id_photo(asked);
        app.switch_to_doc(1);
        app.run_id_photo(asked);

        // ✕ on the window.
        app.settle_portrait();
        app.close_portrait_dialog();
        assert!(!app.shell.ui.show_portrait_dialog);
        assert!(
            app.shell.id_photo.job.is_some() && !app.shell.id_photo.queue.is_empty(),
            "nothing is given up"
        );
        wait(&mut app, "both photos", |app| {
            app.shell.id_photo.job.is_none() && app.shell.id_photo.queue.is_empty()
        });
        for doc in &app.docs.documents {
            assert_eq!((doc.canvas.width, doc.canvas.height), id_photo::PRINT_PX);
            assert!(
                doc.canvas
                    .layer_stack
                    .layers
                    .iter()
                    .any(|l| l.portrait.is_some()),
                "{}: no retouch",
                doc.title
            );
        }
        assert!(app.shell.portrait.is_none(), "the window closed holds none");

        // Opened again on the first tab: its retouch is live at once.
        app.switch_to_doc(0);
        app.poll_id_photo();
        app.open_portrait_dialog();
        wait(&mut app, "its retouch", |app| {
            app.shell
                .portrait
                .as_ref()
                .is_some_and(|s| s.model.is_some())
        });
        let (status, ..) = app.portrait_dialog_state();
        assert!(status.contains("dùng lại"), "{status}");
    }
}
