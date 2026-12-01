//! The retouch dialog (the "AI offline" tab of the "AI" window), its Chân dung side: skin, blemish, under-eye, eye
//! and teeth retouching with a live canvas preview. The photo is analysed once
//! on a worker thread (`core::portrait::analyze`); each slider change then only
//! recombines the cached layers of the analysis, also on a worker so dragging
//! never stalls the window (a drag skips to the latest values). The "Tô vùng"
//! brush (`portrait_brush`) edits the skin and hair masks in between. OK adds
//! the result as a new layer above the source, holding just the retouched
//! pixels and the recipe (sliders, faces, painted masks, selection) so the
//! dialog can reopen that layer and update it in place.

use crate::core::portrait::{RecipeRetouch, RetouchSettings, selection_clip};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};

use super::portrait_brush::PortraitBrush;
use super::render::CanvasEvent;
use super::state::App;
use crate::core::imposition::{Sheet, SheetOptions};
use crate::core::layer::Layer;
use crate::core::portrait::correct;
use crate::core::portrait::looks::{self, LookLut};
use crate::core::portrait::{
    self, FaceEdits, PortraitModel, PortraitRecipe, PortraitSettings, Region,
};
use crate::core::tile::TileMap;
use crate::tools::ToolId;
use crate::ui::UiActions;

const RESULT_LAYER: &str = "Chân dung";

/// What the preview shows: settings, faces on, retouch on, areas tinted, and
/// a revision of what they act on: the brush edits, how many faces have
/// their clothes found, their clothes drawn, their neck's detail and their AI
/// detail, and whether bodies are analysed.
type PreviewKey = (PortraitSettings, Vec<bool>, bool, bool, u64);
type Rendered = Option<(Region, Vec<u8>)>;
/// What "Áp dụng" did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Applied {
    /// The retouch went into a new "Chân dung" layer.
    Added,
    /// It went into the "Chân dung" layer that was reopened.
    Updated,
}

pub struct PortraitSession {
    pub doc_id: crate::core::document::DocumentId,
    pub layer_id: u32,
    pub w: u32,
    pub h: u32,
    /// Where the layer sits on the canvas.
    pub offset: (i32, i32),
    pub original_tiles: TileMap,
    /// The photo was hidden (under an applied "Chân dung" layer) and is shown
    /// meanwhile, the preview drawn on it; hidden again when the session ends.
    /// Never with a reopened layer, which takes the preview itself.
    photo_shown: bool,
    pub src: Arc<Vec<u8>>,
    /// Latest progress line from the analysis worker.
    pub progress: Arc<Mutex<String>>,
    pub rx: Option<Receiver<Result<Arc<PortraitModel>, String>>>,
    /// The analysis came from the last session on this photo.
    reused: bool,
    pub model: Option<Arc<PortraitModel>>,
    pub error: Option<String>,
    /// The sliders and faces the dialog last sent, as sent.
    asked: Option<(PortraitSettings, Vec<bool>)>,
    /// What the dialog last asked to see, and what the canvas shows now.
    pub wanted: Option<PreviewKey>,
    pub shown: Option<PreviewKey>,
    /// The preview render running on a worker, and what it will show.
    rendering: Option<(PreviewKey, Receiver<Rendered>)>,
    /// The body analysis running on a worker (started by the first body
    /// slider moved); it fills the model's bodies, then signals.
    body_rx: Option<Receiver<()>>,
    /// The AI face detail being made on a worker (started by "Chi tiết mặt
    /// (AI)" leaving 0); it fills the faces' detail, then signals.
    detail_rx: Option<Receiver<()>>,
    /// The neck's AI detail being made on a worker (started by "Da cổ"
    /// leaving 0 or the brush picking the neck); it fills the faces' necks,
    /// then signals.
    neck_rx: Option<Receiver<()>>,
    /// The clothes being found on a worker (started by a clothes slider
    /// leaving rest, the tinted areas or the brush asking for them); it
    /// fills the faces' clothes areas, then signals.
    area_rx: Option<Receiver<()>>,
    /// The clothes being found and drawn sharp on a worker (started by "Nét
    /// áo" leaving 0); it fills the faces' clothes, then signals.
    clothes_rx: Option<Receiver<()>>,
    /// How many times the photo was enlarged from what was shot (an ID photo
    /// cropped from a small one); 1 when it was not, or it is not known.
    enlarged: f32,
    /// Masks painted with the brush, per face, and their revision.
    pub edits: Vec<FaceEdits>,
    pub edit_rev: u64,
    pub brush: PortraitBrush,
    /// The "Chân dung" layer being reopened, if any.
    pub reopened: Option<Reopened>,
    /// Its saved sliders and which faces were on, for the dialog to take
    /// once (the faces once the analysis has found them again).
    pub restore_settings: Option<PortraitSettings>,
    pub restore_faces: Option<Vec<bool>>,
    /// A reopened layer's brush revision and faces as restored: what it
    /// already holds, to tell a session that changed nothing.
    restored_rev: Option<u64>,
    restored_faces: Option<Vec<bool>>,
}

impl PortraitSession {
    /// Whether this session would change nothing: a "Chân dung" layer
    /// reopened and shown as it is (its own sliders, faces and painted
    /// masks), or one whose face is still being found. Given way, it is put
    /// back rather than applied: no step in the history, no render.
    fn unchanged(&self) -> bool {
        let Some(reopened) = &self.reopened else {
            return false;
        };
        let Some(rev) = self.restored_rev else {
            return self.model.is_none();
        };
        self.edit_rev == rev
            && self.asked.as_ref().is_none_or(|(settings, enabled)| {
                *settings == reopened.recipe.settings
                    && self
                        .restored_faces
                        .as_ref()
                        .is_none_or(|faces| faces == enabled)
            })
    }

    /// Whether the retouch has nothing to add to the photo with its sliders
    /// at `settings`: its analysis has not come (or found no face), and the
    /// sliders are those the photo holds already, a reopened "Chân dung"
    /// layer's own or none.
    fn adds_nothing(&self, settings: &PortraitSettings) -> bool {
        if self.model.is_some() {
            return false;
        }
        let held = self
            .reopened
            .as_ref()
            .map_or(PortraitSettings::NEUTRAL, |r| r.recipe.settings);
        self.error.is_some() || *settings == held
    }
}

/// The analyses of the photos retouched lately, the newest first, each with
/// what it was made from, so a photo shown again (its tab back, its retouch
/// reopened, a little painted since) starts at once, with its AI detail and
/// bodies too. ID photos made in a row bring theirs from the job.
#[derive(Default)]
pub struct PortraitCache {
    entries: Vec<Analysed>,
}

/// One kept analysis: the document and layer it was made on, the size, the
/// exact pixels (a hash) and a small grey picture of them.
struct Analysed {
    doc_id: crate::core::document::DocumentId,
    layer_id: u32,
    size: (u32, u32),
    hash: u64,
    look: Vec<f32>,
    model: Arc<PortraitModel>,
}

/// How many photos' analyses are kept.
const KEPT_ANALYSES: usize = 8;
/// How far (in standard deviations, on average) the small grey picture of a
/// layer may have moved from the one analysed for the analysis still to
/// hold. Measured on a portrait (700 px wide): spots painted out, a face
/// smoothed, sharpened, lighter or more contrast stay under 0.045; moved by
/// 2 px, turned 1° or scaled 1 % go past 0.08, and the face found would no
/// longer sit on it.
const SAME_PHOTO: f32 = 0.06;
/// The small picture's longer side.
const LOOK_SIDE: u32 = 64;

/// A hash of `pixels`, to tell them unchanged.
fn pixels_hash(pixels: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    pixels.hash(&mut hasher);
    hasher.finish()
}

/// `rgba` (`w` × `h`) as a small grey picture of zero mean and unit spread:
/// brightness or contrast changed all over leave it as it was.
fn photo_look(rgba: &[u8], w: u32, h: u32) -> Vec<f32> {
    let scale = (w.max(h) as f32 / LOOK_SIDE as f32).max(1.0);
    let (lw, lh) = (
        ((w as f32 / scale).round() as u32).max(1),
        ((h as f32 / scale).round() as u32).max(1),
    );
    let mut look = Vec::with_capacity((lw * lh) as usize);
    for ly in 0..lh {
        for lx in 0..lw {
            let (x0, y0) = (lx * w / lw, ly * h / lh);
            let x1 = ((lx + 1) * w / lw).max(x0 + 1).min(w);
            let y1 = ((ly + 1) * h / lh).max(y0 + 1).min(h);
            let (mut sum, mut n) = (0.0f32, 0u32);
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = (y as usize * w as usize + x as usize) * 4;
                    if let Some(px) = rgba.get(i..i + 3) {
                        sum += 0.299 * px[0] as f32 + 0.587 * px[1] as f32 + 0.114 * px[2] as f32;
                        n += 1;
                    }
                }
            }
            look.push(if n == 0 { 0.0 } else { sum / n as f32 });
        }
    }
    let count = look.len().max(1) as f32;
    let mean = look.iter().sum::<f32>() / count;
    let spread = (look.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / count)
        .sqrt()
        .max(1.0);
    look.iter_mut().for_each(|v| *v = (*v - mean) / spread);
    look
}

fn look_distance(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return f32::INFINITY;
    }
    a.iter().zip(b).map(|(x, y)| (x - y).abs()).sum::<f32>() / a.len() as f32
}

fn same_clip(a: Option<&portrait::Clip>, b: Option<&portrait::Clip>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.region == b.region && a.mask == b.mask,
        _ => false,
    }
}

impl PortraitCache {
    /// The analysis kept for layer `layer_id` of document `doc_id` (`size`,
    /// pixels `src`, selection `clip`): one made from these very pixels, or
    /// from this layer or the photo this "Chân dung" layer was made from
    /// (`made_from`) while it is still that photo, only a little edited.
    fn matching(
        &self,
        doc_id: crate::core::document::DocumentId,
        layer_id: u32,
        made_from: Option<u32>,
        size: (u32, u32),
        src: &[u8],
        clip: Option<&portrait::Clip>,
    ) -> Option<Arc<PortraitModel>> {
        let fits = |e: &&Analysed| {
            e.doc_id == doc_id && e.size == size && same_clip(e.model.clip.as_ref(), clip)
        };
        let hash = pixels_hash(src);
        if let Some(e) = self.entries.iter().filter(fits).find(|e| e.hash == hash) {
            return Some(Arc::clone(&e.model));
        }
        let look = photo_look(src, size.0, size.1);
        self.entries
            .iter()
            .filter(fits)
            .filter(|e| e.layer_id == layer_id || Some(e.layer_id) == made_from)
            .map(|e| (look_distance(&e.look, &look), e))
            .filter(|(d, _)| *d < SAME_PHOTO)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, e)| Arc::clone(&e.model))
    }

    /// Keep `model`, made on layer `layer_id` of `doc_id` from `src`.
    fn keep(
        &mut self,
        doc_id: crate::core::document::DocumentId,
        layer_id: u32,
        size: (u32, u32),
        src: &[u8],
        model: Arc<PortraitModel>,
    ) {
        let hash = pixels_hash(src);
        self.entries
            .retain(|e| !(e.doc_id == doc_id && (e.layer_id == layer_id || e.hash == hash)));
        self.entries.insert(
            0,
            Analysed {
                doc_id,
                layer_id,
                size,
                hash,
                look: photo_look(src, size.0, size.1),
                model,
            },
        );
        self.entries.truncate(KEPT_ANALYSES);
    }

    fn forget(&mut self, doc_id: crate::core::document::DocumentId) {
        self.entries.retain(|e| e.doc_id != doc_id);
    }
}

/// A "Chân dung" layer reopened for more edits: the dialog previews on it,
/// where the retouch shows, and its pixels as made are put back when the
/// session ends. Its eye is left alone (31/10: hidden meanwhile, it looked
/// switched off, and an edit made on it seemed to do nothing); one hidden
/// by hand shows while it is worked on.
pub struct Reopened {
    pub layer_id: u32,
    visible: bool,
    tiles: TileMap,
    recipe: Arc<PortraitRecipe>,
}

impl App {
    /// Open the dialog's session: snapshot the active raster layer and start
    /// the analysis in the background. Returns a message when the layer cannot
    /// be retouched.
    pub(crate) fn begin_portrait(&mut self) -> Result<(), String> {
        self.cancel_portrait();
        let idx = self.docs.active_doc_idx;
        self.docs.documents[idx].canvas.selection.refresh_bbox();
        let canvas = &self.docs.documents[idx].canvas;
        if canvas.is_cmyk() {
            return Err("AI offline chưa hỗ trợ chế độ CMYK".to_string());
        }
        let (source_idx, reopen) =
            reopen_target(&canvas.layer_stack.layers, canvas.layer_stack.active_idx)?;
        let Some(layer) = canvas.layer_stack.layers.get(source_idx) else {
            return Err("Không có layer để chỉnh".to_string());
        };
        if (!layer.is_background && layer.locked) || !layer.is_raster() {
            return Err("Hãy chọn layer ảnh (không khóa) để chỉnh chân dung".to_string());
        }
        // A "Chân dung" layer that is no longer what its recipe was made on
        // (cropped since) is retouched as the photo it now is. It holds a
        // retouch already: more is added from nothing.
        let retouched = reopen.is_none() && layer.portrait.is_some();
        let (w, h) = (layer.width, layer.height);
        let offset = layer.offset;
        let clip = if canvas.selection.active {
            Some(
                selection_clip(&canvas.selection, offset, w, h)
                    .ok_or_else(|| "Vùng chọn nằm ngoài layer ảnh".to_string())?,
            )
        } else {
            // Reopening keeps to the selection it was made with.
            reopen
                .as_ref()
                .and_then(|(_, recipe)| recipe.clip.clone())
                .filter(|c| {
                    let r = c.region;
                    r.x + r.w <= w && r.y + r.h <= h && c.mask.len() == r.len()
                })
        };
        let src = Arc::new(layer.flatten_tiles());
        if w == 0 || h == 0 || src.len() != w as usize * h as usize * 4 {
            return Err("Layer ảnh không hợp lệ".to_string());
        }
        let progress = Arc::new(Mutex::new("Đang chuẩn bị…".to_string()));
        let (tx, rx) = mpsc::channel();
        let doc_id = self.docs.documents[idx].id;
        // A "Chân dung" layer retouched as a photo of its own keeps the
        // face of the photo it was made from.
        let made_from = layer.portrait.as_ref().map(|recipe| recipe.source);
        let kept = self.shell.portrait_cache.matching(
            doc_id,
            layer.id,
            made_from,
            (w, h),
            &src,
            clip.as_ref(),
        );
        let reused = kept.is_some();
        if let Some(model) = kept {
            let _ = tx.send(Ok(model));
        } else {
            let src = Arc::clone(&src);
            let progress = Arc::clone(&progress);
            let prefer_gpu = crate::core::ai::ort_ep::prefer_gpu();
            std::thread::spawn(move || {
                let report = |line: String| {
                    if let Ok(mut slot) = progress.lock() {
                        *slot = line;
                    }
                };
                let analysed = portrait::analyze(&src, w, h, prefer_gpu, clip, &report);
                let _ = tx.send(analysed.map(Arc::new));
            });
        }
        let layer_id = layer.id;
        let original_tiles = layer.tiles.clone();
        let source_visible = layer.visible;
        // A reopened layer takes the preview itself: shown, as it already is
        // unless hidden by hand.
        let reopened = reopen.map(|(result_idx, recipe)| {
            let canvas = &mut self.docs.documents[idx].canvas;
            let layer = &mut canvas.layer_stack.layers[result_idx];
            let reopened = Reopened {
                layer_id: layer.id,
                visible: layer.visible,
                tiles: layer.tiles.clone(),
                recipe,
            };
            if !layer.visible {
                layer.visible = true;
                canvas.layer_revision += 1;
            }
            reopened
        });
        let hidden_by_hand = reopened.as_ref().is_some_and(|r| !r.visible);
        // A reopened layer brings back its own sliders; a new photo starts
        // from the usual levels, never from the last photo's (not everyone wants
        // a slimmer face or lipstick).
        let restore_settings = Some(match &reopened {
            Some(reopened) => reopened.recipe.settings,
            None if retouched => PortraitSettings::NEUTRAL,
            None => crate::ui::dialogs::portrait_start(),
        });
        let restore_faces = reopened.is_none().then(Vec::new);
        // Otherwise the preview is drawn on the photo layer: it has to show.
        let photo_shown = reopened.is_none() && !source_visible;
        if photo_shown {
            let canvas = &mut self.docs.documents[idx].canvas;
            canvas.layer_stack.layers[source_idx].visible = true;
            canvas.layer_revision += 1;
        }
        if hidden_by_hand || photo_shown {
            self.apply_canvas_event(CanvasEvent::LayerStructureChanged);
        }
        let enlarged = self.id_photo_enlarged(doc_id);
        self.shell.portrait = Some(PortraitSession {
            doc_id,
            layer_id,
            w,
            h,
            offset,
            original_tiles,
            photo_shown,
            src,
            progress,
            rx: Some(rx),
            reused,
            model: None,
            error: None,
            asked: None,
            wanted: None,
            shown: None,
            rendering: None,
            body_rx: None,
            detail_rx: None,
            neck_rx: None,
            area_rx: None,
            clothes_rx: None,
            enlarged,
            edits: Vec::new(),
            edit_rev: 0,
            brush: PortraitBrush::default(),
            reopened,
            restore_settings,
            restore_faces,
            restored_rev: None,
            restored_faces: None,
        });
        Ok(())
    }

    /// `begin_portrait` on a new photo, its sliders starting from `settings`
    /// (a preset) rather than the defaults. A reopened layer keeps its own.
    pub(crate) fn begin_portrait_from(
        &mut self,
        settings: Option<PortraitSettings>,
    ) -> Result<(), String> {
        self.begin_portrait()?;
        if let (Some(settings), Some(session)) = (settings, self.shell.portrait.as_mut())
            && session.reopened.is_none()
        {
            session.restore_settings = Some(settings);
        }
        Ok(())
    }

    /// Open the dialog. Nothing is analysed until the owner asks ("Tự động
    /// làm đẹp", or "Làm ảnh thẻ"): opening only shows it. A "Chân dung"
    /// layer picked to be edited further is the exception, reopened at once.
    pub(crate) fn open_portrait_dialog(&mut self) {
        self.cancel_portrait();
        self.shell.portrait_error = None;
        self.shell.ui.show_portrait_dialog = true;
        self.shell.ui.ai_tab = crate::ui::AiTab::Offline;
        let stack = &self.docs.active().canvas.layer_stack;
        let reopening = matches!(
            reopen_target(&stack.layers, stack.active_idx),
            Ok((_, Some(_)))
        );
        if reopening {
            self.shell.ui.portrait_id_side = false;
            self.start_portrait_retouch();
        }
    }

    /// "Tự động làm đẹp": analyse the photo and retouch it from the usual
    /// sliders. Why it could not start is kept for the dialog.
    pub(crate) fn start_portrait_retouch(&mut self) {
        if self.shell.portrait.is_some() || self.id_photo_state().busy {
            return;
        }
        self.shell.portrait_error = self.begin_portrait().err();
        if let Some(message) = &self.shell.portrait_error {
            self.shell.status_msg = message.clone();
        }
    }

    /// Whether the dialog holds the canvas: a retouch is previewed on it, or
    /// an ID photo is being made. Open and idle it holds nothing, and every
    /// tool and command works as with any other panel.
    pub(crate) fn portrait_under_way(&self) -> bool {
        self.shell.ui.show_portrait_dialog
            && (self.shell.portrait.is_some() || self.id_photo_busy())
    }

    /// Whether a retouch under way is all that holds the canvas. It gives
    /// way to any command from outside the dialog (`yield_portrait`), so
    /// nothing outside is locked meanwhile.
    pub(crate) fn portrait_yields(&self) -> bool {
        self.portrait_under_way() && !self.is_blocking_modal() && !self.locked_beside_retouch()
    }

    /// A command from outside the dialog, with only its retouch holding the
    /// canvas: the retouch previewed is applied as it stands, so the command
    /// works on what shows, and work still running (the face being found,
    /// an ID photo being made) is given up. The dialog stays open, holding
    /// the canvas no more. Returns the places in the layer stack of the
    /// photo and of the retouch applied.
    pub(crate) fn yield_portrait(&mut self) -> Option<(usize, usize)> {
        if !self.portrait_yields() {
            return None;
        }
        let making = self.id_photo_busy();
        // Nothing changed (its layer reopened as it is): put back as it was,
        // quietly; the next look at the sliders opens it again at once.
        if self
            .shell
            .portrait
            .as_ref()
            .is_some_and(PortraitSession::unchanged)
        {
            self.cancel_portrait();
            if making {
                self.stop_id_photo();
            }
            return None;
        }
        let (layers, finding, asked) = match self.shell.portrait.as_ref() {
            Some(session) => (
                Some((
                    session.doc_id,
                    session.layer_id,
                    session.reopened.as_ref().map(|r| r.layer_id),
                )),
                session.model.is_none() && session.error.is_none(),
                session.asked.clone(),
            ),
            None => (None, false, None),
        };
        let applied =
            asked.and_then(|(settings, enabled)| self.apply_portrait(settings, enabled).ok());
        // The ID photo's framing can no longer be done again either, the
        // document moves on.
        self.cancel_portrait();
        // This tab's photo stops; other tabs' photos go on.
        self.stop_id_photo();
        self.shell.portrait_error = None;
        self.shell.status_msg = match applied {
            Some(_) => "AI offline: đã áp dụng vào layer \"Chân dung\"",
            None if finding => "AI offline: đã dừng nhận diện khuôn mặt",
            None if making => "AI offline: đã dừng làm ảnh thẻ",
            None => "AI offline: không có gì để áp dụng",
        }
        .to_string();
        applied?;
        let (doc_id, photo, reopened) = layers?;
        let doc = self.docs.active();
        let stack = &doc.canvas.layer_stack;
        let place = |id: u32| stack.layers.iter().position(|l| l.id == id);
        // A new layer is the active one.
        let retouched = reopened.map_or(Some(stack.active_idx), place)?;
        (doc.id == doc_id).then_some((place(photo)?, retouched))
    }

    /// What the frame asks from outside the dialog while only its retouch
    /// holds the canvas. Undo gives the preview up (a "Tô vùng" stroke
    /// first); any other command has the retouch applied, then runs on it
    /// (`yield_portrait`).
    pub(crate) fn portrait_gives_way(&mut self, actions: &mut UiActions) {
        if !self.portrait_yields() {
            return;
        }
        // Asked for again from a menu, the dialog is already here.
        if actions.dialogs.show_portrait_dialog == Some(true) {
            actions.dialogs.show_portrait_dialog = None;
        }
        let doc = &mut actions.doc;
        if doc.undo || doc.redo {
            let forward = !doc.undo;
            (doc.undo, doc.redo) = (false, false);
            if self.portrait_painting() {
                self.portrait_brush_step(forward);
            } else if !forward {
                self.drop_portrait_preview();
            }
        } else if doc.jump_history.is_some() {
            self.drop_portrait_preview();
        } else if actions.reaches_past_retouch() {
            let count = |app: &App| {
                let doc = app.docs.active();
                doc.canvas.layer_stack.layers.len()
            };
            let before = count(self);
            if let Some((photo, retouched)) = self.yield_portrait() {
                let added = count(self) > before;
                actions.retarget_layers(photo, retouched, added);
                // The same layers by id, as commands name them; the photo
                // moved up one when the retouch went in below it.
                let id_at = |app: &App, i: usize| {
                    app.docs
                        .active()
                        .canvas
                        .layer_stack
                        .layers
                        .get(i)
                        .map(|l| l.id)
                };
                let photo_now = if added && photo >= retouched {
                    photo.saturating_add(1)
                } else {
                    photo
                };
                let (photo_id, retouched_id) = (id_at(self, photo_now), id_at(self, retouched));
                actions.retarget_commands(photo_id, retouched_id, added);
            }
        }
    }

    /// Ctrl+Z from outside the dialog: the preview is given up rather than
    /// applied and then undone, and work still running is stopped. The
    /// dialog stays open; an ID photo already made stays too, one more
    /// Ctrl+Z away.
    pub(crate) fn drop_portrait_preview(&mut self) {
        self.cancel_portrait();
        self.stop_id_photo();
        self.shell.portrait_error = None;
        self.shell.status_msg = "AI offline: đã bỏ phần xem trước".to_string();
    }

    /// A tool other than the view ones was picked with the dialog open: a
    /// command from outside like any other. The dialog stays open.
    pub(crate) fn portrait_tool_picked(&mut self, crop: bool) {
        self.yield_portrait();
        if crop && !self.portrait_under_way() {
            self.lock_crop_to_id_photo();
        }
    }

    /// Whether the retouch that gives way is on show: the face found (or
    /// not), no worker of the analysis or of an ID photo still running.
    pub(crate) fn portrait_on_show(&self) -> bool {
        let found = |s: &PortraitSession| s.model.is_some() || s.error.is_some();
        self.portrait_yields()
            && !self.id_photo_busy()
            && self.shell.portrait.as_ref().is_some_and(found)
    }

    /// Whether the tool in hand gets the canvas while the dialog holds it:
    /// the view tools always, any other once the retouch is on show (its
    /// press then applies it, see `portrait_pressed`). A stray press is not
    /// to stop the face being found or an ID photo being made.
    pub(crate) fn portrait_frees_canvas(&self) -> bool {
        matches!(self.edit.tools.active_id(), ToolId::Hand | ToolId::Zoom)
            || self.portrait_on_show()
    }

    /// The tool in hand was pressed on the canvas: any but a view tool and
    /// the dialog's own brush has the retouch applied first.
    pub(crate) fn portrait_pressed(&mut self) {
        let view = matches!(self.edit.tools.active_id(), ToolId::Hand | ToolId::Zoom);
        if !view && !self.portrait_painting() {
            self.yield_portrait();
        }
    }

    /// An ID photo cropped again stays the print it is: the Crop tool is set
    /// to the document's own pixel size and resolution.
    fn lock_crop_to_id_photo(&mut self) {
        let canvas = &self.docs.active().canvas;
        let (w, h, dpi) = (canvas.width, canvas.height, canvas.metadata.resolution_ppi);
        if crate::core::imposition::PhotoKind::detect(w, h, dpi).is_none() {
            return;
        }
        self.edit
            .tools
            .crop_mut()
            .apply_preset(&crate::tools::crop::CropPreset {
                name: String::new(),
                width: w as f32,
                height: h as f32,
                unit: crate::core::units::Unit::Pixels,
                dpi,
            });
    }

    /// Close the dialog, and with it the "AI" window it is a tab of: the
    /// retouch under way is given up, an ID photo made stays (Ctrl+Z undoes
    /// it). ID photos being made or waiting, on any tab, go on: the window
    /// is the person's to open and close.
    pub(crate) fn close_portrait_dialog(&mut self) {
        self.shell.ui.show_portrait_dialog = false;
        self.shell.ui.show_ai_panel = false;
        self.shell.portrait_error = None;
        self.cancel_portrait();
    }

    /// The window closed with a retouch on show: it stays as it is shown
    /// (applied), unless it changed nothing.
    pub(crate) fn settle_portrait(&mut self) {
        let Some(session) = self.shell.portrait.as_ref() else {
            return;
        };
        if !session.unchanged()
            && session.model.is_some()
            && let Some((settings, enabled)) = session.asked.clone()
        {
            let _ = self.apply_portrait(settings, enabled);
        }
        self.cancel_portrait();
    }

    /// Whether the retouch of the photo in front can come live by itself: the
    /// window open on it, no retouch or ID photo under way there, and its
    /// "Chân dung" layer (or the photo under it) the one picked, as made and
    /// shown: one hidden by hand stays hidden.
    pub(crate) fn portrait_resumable(&self) -> bool {
        if !self.shell.ui.show_portrait_dialog
            || self.shell.portrait.is_some()
            || self.id_photo_busy()
        {
            return false;
        }
        let stack = &self.docs.active().canvas.layer_stack;
        matches!(
            reopen_target(&stack.layers, stack.active_idx),
            Ok((_, Some((result, _)))) if stack.layers[result].visible
        )
    }

    /// Make the "Chân dung" layer at `idx` the active one and reopen it in
    /// the dialog (a double-click on it in the Layers panel).
    pub(crate) fn reopen_portrait_layer(&mut self, idx: usize) -> Result<(), String> {
        let stack = &mut self.docs.active_mut().canvas.layer_stack;
        if stack.layers.get(idx).is_none_or(|l| l.portrait.is_none()) {
            return Err("Layer này không phải layer \"Chân dung\"".to_string());
        }
        for (i, layer) in stack.layers.iter_mut().enumerate() {
            layer.selected = i == idx;
        }
        stack.active_idx = idx;
        self.apply_canvas_event(CanvasEvent::LayerStructureChanged);
        self.begin_portrait()
    }

    /// Collect a finished analysis or preview render; keep repainting while
    /// either runs so the progress line and the preview stay live.
    pub(crate) fn poll_portrait(&mut self) {
        let Some(session) = self.shell.portrait.as_mut() else {
            return;
        };
        let busy = session.rx.is_some()
            || session.rendering.is_some()
            || session.body_rx.is_some()
            || session.detail_rx.is_some()
            || session.neck_rx.is_some()
            || session.area_rx.is_some()
            || session.clothes_rx.is_some();
        // Bodies analysed, AI detail made, necks or clothes found or drawn:
        // the preview redraws with them.
        let done = |rx: &Option<Receiver<()>>| {
            rx.as_ref()
                .is_some_and(|rx| !matches!(rx.try_recv(), Err(TryRecvError::Empty)))
        };
        let bodies_done = done(&session.body_rx);
        if bodies_done {
            session.body_rx = None;
        }
        let details_done = done(&session.detail_rx);
        if details_done {
            session.detail_rx = None;
        }
        let necks_done = done(&session.neck_rx);
        if necks_done {
            session.neck_rx = None;
        }
        let clothes_done = done(&session.clothes_rx);
        if clothes_done {
            session.clothes_rx = None;
        }
        let areas_done = done(&session.area_rx);
        if areas_done {
            session.area_rx = None;
        }
        let finished = session.rx.take().and_then(|rx| match rx.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => {
                session.rx = Some(rx);
                None
            }
            Err(TryRecvError::Disconnected) => Some(Err("phân tích dừng bất thường".to_string())),
        });
        match finished {
            Some(Ok(model)) => {
                session.model = Some(Arc::clone(&model));
                let restored = session.reopened.as_ref().map(|r| r.recipe.restore(&model));
                if let Some(restored) = restored {
                    session.restore_faces = Some(restored.iter().map(|f| f.enabled).collect());
                    self.restore_portrait_masks(restored);
                    if let Some(session) = self.shell.portrait.as_mut() {
                        session.restored_rev = Some(session.edit_rev);
                        session.restored_faces = session.restore_faces.clone();
                    }
                }
                // Necks an analysis kept from before brings found already.
                self.neck_found();
                self.refresh_portrait_preview();
            }
            Some(Err(error)) => session.error = Some(error),
            None => {}
        }
        if areas_done || clothes_done {
            self.clothes_found();
        }
        if necks_done {
            self.neck_found();
        }
        if bodies_done || details_done || necks_done || clothes_done || areas_done {
            self.refresh_portrait_preview();
        }
        self.poll_portrait_brush();
        self.collect_portrait_render();
        if (busy || self.shell.portrait.as_ref().is_some_and(|s| s.brush.busy()))
            && let Some(window) = &self.win.window
        {
            window.request_redraw();
        }
    }

    /// The dialog streams its sliders every frame; re-render only on change.
    /// `preview` off shows the photo; `masks` tints the detected areas instead.
    pub(crate) fn set_portrait_preview(
        &mut self,
        settings: PortraitSettings,
        enabled: Vec<bool>,
        preview: bool,
        masks: bool,
    ) {
        if let Some(session) = self.shell.portrait.as_mut() {
            session.asked = Some((settings, enabled.clone()));
            session.wanted = Some((settings, enabled, preview, masks, 0));
        }
        self.refresh_portrait_preview();
    }

    /// Start rendering what the dialog wants unless it is on screen or a
    /// render is already running (that one's completion starts the next).
    /// While the brush paints, its overlay shows the mask instead of the
    /// tinted areas.
    pub(super) fn refresh_portrait_preview(&mut self) {
        let idx = self.docs.active_doc_idx;
        let Some(session) = self.shell.portrait.as_mut() else {
            return;
        };
        let painting = session.brush.target.is_some();
        let bodies = session
            .model
            .as_ref()
            .is_some_and(|m| m.bodies.get().is_some());
        let details = session.model.as_ref().map_or(0, |m| {
            m.faces
                .iter()
                .filter(|f| f.ai_detail.get().is_some())
                .count()
        });
        let necks = session.model.as_ref().map_or(0, |m| {
            m.faces.iter().filter(|f| f.neck.get().is_some()).count()
        });
        let clothes = session.model.as_ref().map_or(0, |m| {
            m.faces.iter().filter(|f| f.clothes.get().is_some()).count()
        });
        let areas = session.model.as_ref().map_or(0, |m| {
            m.faces
                .iter()
                .filter(|f| f.clothes_area.get().is_some())
                .count()
        });
        // The clothes are found for the sliders, the tinted areas and the
        // brush alike, whatever is on screen; "Nét áo" has them drawn too.
        let asked = session
            .wanted
            .as_ref()
            .map(|key| (key.0, key.1.clone(), key.3));
        if let (Some(model), Some((settings, enabled, masks))) = (session.model.clone(), asked) {
            let wanted = settings.clothes_active() || masks || session.brush.wants_clothes();
            if settings.clothes_sharpen > 0.0 {
                if session.clothes_rx.is_none() && lacks_clothes(&model, &enabled) {
                    session.clothes_rx = Some(start_clothes_analysis(
                        &session.src,
                        &model,
                        &enabled,
                        session.enlarged,
                    ));
                }
            } else if wanted
                && session.area_rx.is_none()
                && session.clothes_rx.is_none()
                && lacks_clothes_area(&model, &enabled)
            {
                session.area_rx = Some(start_clothes_search(&session.src, &model, &enabled));
            }
            // The neck is found, and its detail made, for its slider and for
            // the brush; one run of the face model at a time.
            if (settings.neck > 0.0 || session.brush.wants_neck())
                && session.neck_rx.is_none()
                && session.detail_rx.is_none()
                && lacks_neck(&model, &enabled)
            {
                session.neck_rx = Some(start_neck_analysis(&session.src, &model, &enabled));
            }
        }
        if let Some(key) = session.wanted.as_mut() {
            key.3 &= !painting;
            // Analysed bodies, AI detail and clothes found or drawn change
            // what the same sliders show.
            key.4 = (session.edit_rev << 32)
                | ((areas as u64) << 24)
                | ((clothes as u64) << 16)
                | ((necks as u64) << 8)
                | ((details as u64) << 1)
                | bodies as u64;
            // The brush paints the face as shot: show it unreshaped meanwhile.
            if painting {
                key.0 = key.0.without_shape();
            }
        }
        if session.doc_id != self.docs.documents[idx].id
            || session.wanted == session.shown
            || session.rendering.is_some()
        {
            return;
        }
        let Some(key) = session.wanted.clone() else {
            return;
        };
        let Some(model) = session.model.clone() else {
            return;
        };
        let (settings, enabled, preview, masks, _) = key.clone();
        if !settings.body_shape().is_neutral()
            && model.bodies.get().is_none()
            && session.body_rx.is_none()
        {
            session.body_rx = Some(start_body_analysis(&session.src, &model));
        }
        if settings.ai_detail > 0.0 && session.detail_rx.is_none() && lacks_detail(&model, &enabled)
        {
            session.detail_rx = Some(start_detail_analysis(&session.src, &model, &enabled));
        }
        if !preview && !masks {
            self.show_portrait_preview(key, None);
            return;
        }
        let src = Arc::clone(&session.src);
        let edits = session.edits.clone();
        let (w, h) = (session.w, session.h);
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let rendered = if masks {
                portrait::render_masks(&src, &model, &settings, &enabled, &edits)
            } else {
                let retouched = portrait::render(&src, &model, &settings, &enabled, &edits);
                let fix = settings
                    .fixes()
                    .and_then(|fixes| correct::fix_lut(&model.light, &fixes));
                let look = settings.studio_look();
                let clip = model.clip.as_ref();
                looks::preview_graded(&src, w, h, retouched, fix.as_ref(), look, clip)
            };
            let _ = tx.send(rendered);
        });
        session.rendering = Some((key, rx));
    }

    /// Put a finished preview render on the canvas, then start the next one
    /// if the sliders moved meanwhile.
    fn collect_portrait_render(&mut self) {
        let Some(session) = self.shell.portrait.as_mut() else {
            return;
        };
        let Some((key, rx)) = session.rendering.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(rendered) => {
                self.show_portrait_preview(key, rendered);
                self.refresh_portrait_preview();
            }
            Err(TryRecvError::Empty) => session.rendering = Some((key, rx)),
            Err(TryRecvError::Disconnected) => {}
        }
    }

    fn show_portrait_preview(&mut self, key: PreviewKey, rendered: Rendered) {
        let Some(session) = self.shell.portrait.as_mut() else {
            return;
        };
        let Some(idx) = self.docs.index_of(session.doc_id) else {
            return;
        };
        // The render is of the photo: drawn on the photo's pixels, shown on
        // the reopened layer when there is one.
        let mut tiles = session.original_tiles.clone();
        if let Some((region, pixels)) = rendered {
            tiles.write_region(region.x, region.y, region.w, region.h, &pixels);
        }
        let layer_id = session
            .reopened
            .as_ref()
            .map_or(session.layer_id, |r| r.layer_id);
        session.shown = Some(key);
        self.docs.documents[idx]
            .canvas
            .preview_layer_tiles(layer_id, tiles);
        if idx == self.docs.active_doc_idx {
            self.apply_canvas_event(CanvasEvent::LayerPixelsChanged);
        }
        if let Some(window) = &self.win.window {
            window.request_redraw();
        }
    }

    /// Drop the session and put the layer back as it was.
    pub(crate) fn cancel_portrait(&mut self) {
        self.end_portrait_brush();
        let Some(session) = self.shell.portrait.take() else {
            return;
        };
        let hidden_by_hand = session.reopened.as_ref().is_some_and(|r| !r.visible);
        if let Some(doc) = self.docs.by_id_mut(session.doc_id) {
            let hide = |doc: &mut crate::core::document::Document, id: u32| {
                if let Some(layer) = doc
                    .canvas
                    .layer_stack
                    .layers
                    .iter_mut()
                    .find(|l| l.id == id)
                {
                    layer.visible = false;
                }
                doc.canvas.layer_revision += 1;
            };
            match session.reopened {
                Some(reopened) => {
                    doc.canvas
                        .restore_layer_tiles(reopened.layer_id, reopened.tiles);
                    if !reopened.visible {
                        hide(doc, reopened.layer_id);
                    }
                }
                None => {
                    doc.canvas
                        .restore_layer_tiles(session.layer_id, session.original_tiles);
                    if session.photo_shown {
                        hide(doc, session.layer_id);
                    }
                }
            }
        }
        self.apply_canvas_event(if hidden_by_hand || session.photo_shown {
            CanvasEvent::LayerStructureChanged
        } else {
            CanvasEvent::LayerPixelsChanged
        });
        if let Some(model) = session.model {
            self.shell.portrait_cache.keep(
                session.doc_id,
                session.layer_id,
                (session.w, session.h),
                &session.src,
                model,
            );
        }
        if let Some(window) = &self.win.window {
            window.request_redraw();
        }
    }

    /// Drop the kept analysis of a document that is closing.
    pub(crate) fn forget_portrait_analysis(&mut self, doc_id: crate::core::document::DocumentId) {
        self.shell.portrait_cache.forget(doc_id);
    }

    /// Keep what the ID photo job of document `doc_id` found of the face
    /// for its retouch: the analysis of the photo under the "Chân dung"
    /// layer it made, so that layer reopens at once.
    pub(crate) fn keep_id_photo_analysis(
        &mut self,
        doc_id: crate::core::document::DocumentId,
        model: Arc<PortraitModel>,
    ) {
        let Some(doc) = self.docs.by_id(doc_id) else {
            return;
        };
        let layers = &doc.canvas.layer_stack.layers;
        let Some(photo) = layers
            .iter()
            .filter_map(|l| l.portrait.as_ref())
            .find_map(|recipe| layers.iter().find(|l| l.id == recipe.source))
        else {
            return;
        };
        let (w, h) = (photo.width, photo.height);
        if (model.width, model.height) != (w, h) {
            return;
        }
        let src = photo.flatten_tiles();
        let layer_id = photo.id;
        self.shell
            .portrait_cache
            .keep(doc_id, layer_id, (w, h), &src, model);
    }

    /// Add the retouched photo as a new layer above the source, with its
    /// recipe, and hide the source: the new layer holds the whole photo, so
    /// nothing of the unretouched one shows (or prints) around a reshaped
    /// face. A reopened "Chân dung" layer is updated in place. Returns
    /// whether a layer was updated rather than added.
    /// "Áp dụng" of the dialog: the retouch lands in its layer, the dialog
    /// stays open; then, when "Xếp ảnh in" asked for one, the result is laid
    /// out on that print sheet.
    pub(crate) fn finish_portrait_dialog(
        &mut self,
        settings: PortraitSettings,
        enabled: Vec<bool>,
        sheet: Option<(Sheet, SheetOptions)>,
    ) {
        // An ID photo print being worked on goes back into its sheet, not
        // onto a new one.
        let fixing = self.photo_fix_in_front();
        let sheet = if fixing { None } else { sheet };
        // Nothing changed (the layer reopened as it is): nothing to apply.
        if self
            .shell
            .portrait
            .as_ref()
            .is_some_and(PortraitSession::unchanged)
        {
            self.cancel_portrait();
            self.shell.status_msg =
                "AI offline: chưa đổi thanh nào — layer \"Chân dung\" giữ nguyên".to_string();
            if let Some((sheet, options)) = sheet {
                self.do_impose_sheet(sheet, options);
            }
            if fixing {
                self.photo_fix_commit();
            }
            return;
        }
        // A sheet does not wait for an analysis that would add nothing: it
        // is given up, and the photo laid out as it is.
        if sheet.is_some() && self.portrait_adds_nothing(Some(&settings)) {
            self.cancel_portrait();
        }
        let applied = self.apply_portrait(settings, enabled);
        // A sheet asked for with no retouch to apply (none under way, or
        // every slider at 0) lays out the photo as it is.
        let as_it_is = sheet.is_some() && self.shell.portrait.is_none();
        match applied {
            Ok(applied) => {
                // The window stays open: it is the person's to close.
                self.shell.portrait_error = None;
                self.shell.status_msg = match applied {
                    Applied::Updated => "AI offline: đã cập nhật layer \"Chân dung\"",
                    Applied::Added => "AI offline: đã thêm layer \"Chân dung\"",
                }
                .to_string();
            }
            Err(_) if as_it_is && !self.id_photo_state().busy => {}
            Err(message) => {
                self.shell.status_msg = message;
                return;
            }
        }
        if let Some((sheet, options)) = sheet {
            self.do_impose_sheet(sheet, options);
        }
        if fixing {
            self.photo_fix_commit();
        }
    }

    pub(crate) fn apply_portrait(
        &mut self,
        settings: PortraitSettings,
        enabled: Vec<bool>,
    ) -> Result<Applied, String> {
        let (doc_id, layer_id, w, h, src, model, reopened, enlarged) = {
            let Some(session) = self.shell.portrait.as_ref() else {
                return Err("Chưa bấm Tự động làm đẹp".to_string());
            };
            let Some(model) = session.model.clone() else {
                return Err("Đang phân tích ảnh — đợi xong rồi bấm Áp dụng".to_string());
            };
            (
                session.doc_id,
                session.layer_id,
                session.w,
                session.h,
                Arc::clone(&session.src),
                model,
                session.reopened.as_ref().map(|r| r.layer_id),
                session.enlarged,
            )
        };
        // The clothes sliders, and a clothes mask kept by a reopened layer,
        // need the clothes found, and "Nét áo" needs them drawn: wait for a
        // run under way (it may be for other faces), then make the rest.
        let kept = self
            .shell
            .portrait
            .as_ref()
            .is_some_and(|s| s.brush.wants_clothes());
        if settings.clothes_active() || kept {
            let running = self
                .shell
                .portrait
                .as_mut()
                .map(|s| (s.area_rx.take(), s.clothes_rx.take()));
            if let Some((areas, drawn)) = running {
                for rx in [areas, drawn].into_iter().flatten() {
                    let _ = rx.recv();
                }
            }
            if settings.clothes_sharpen > 0.0 {
                if lacks_clothes(&model, &enabled) {
                    let _ = start_clothes_analysis(&src, &model, &enabled, enlarged).recv();
                }
            } else if lacks_clothes_area(&model, &enabled) {
                let _ = start_clothes_search(&src, &model, &enabled).recv();
            }
            self.clothes_found();
        }
        let edits = self.finished_portrait_edits();
        // The body sliders need the bodies: wait for their analysis.
        if !settings.body_shape().is_neutral() && model.bodies.get().is_none() {
            let running = self.shell.portrait.as_mut().and_then(|s| s.body_rx.take());
            let rx = running.unwrap_or_else(|| start_body_analysis(&src, &model));
            let _ = rx.recv();
        }
        // "Chi tiết mặt (AI)" needs the model's detail for every face on: wait
        // for a run under way (it may be for other faces), then make the rest.
        if settings.ai_detail > 0.0 {
            if let Some(rx) = self
                .shell
                .portrait
                .as_mut()
                .and_then(|s| s.detail_rx.take())
            {
                let _ = rx.recv();
            }
            if lacks_detail(&model, &enabled) {
                let _ = start_detail_analysis(&src, &model, &enabled).recv();
            }
        }
        // "Da cổ" needs the neck of every face on, the same way.
        if settings.neck > 0.0 {
            if let Some(rx) = self.shell.portrait.as_mut().and_then(|s| s.neck_rx.take()) {
                let _ = rx.recv();
            }
            if lacks_neck(&model, &enabled) {
                let _ = start_neck_analysis(&src, &model, &enabled).recv();
            }
        }
        self.cancel_portrait();
        let Some((region, pixels)) = portrait::render(&src, &model, &settings, &enabled, &edits)
        else {
            return Err("Không có khuôn mặt nào được chọn".to_string());
        };
        let row = region.w as usize * 4;
        let changed = (0..region.h as usize).any(|y| {
            let s = ((region.y as usize + y) * w as usize + region.x as usize) * 4;
            pixels[y * row..(y + 1) * row] != src[s..s + row]
        });
        // The layer holds the whole photo: the retouch, then the corrections
        // and the studio look at its strength.
        let fix = settings
            .fixes()
            .and_then(|fixes| correct::fix_lut(&model.light, &fixes));
        let look = settings
            .studio_look()
            .and_then(|(look, strength)| Some((LookLut::new(look)?, strength)));
        if !changed && reopened.is_none() && fix.is_none() && look.is_none() {
            return Err("Các thanh trượt đang ở 0 — ảnh không đổi".to_string());
        }
        let mut full = looks::with_retouch(&src, w, Some((region, pixels)));
        let look = look.as_ref().map(|(lut, strength)| (lut, *strength));
        looks::grade(&mut full, w, fix.as_ref(), look, model.clip.as_ref());
        let tiles = TileMap::from_rgba(&full, w, h);
        let mut recipe = PortraitRecipe::new(layer_id, (w, h), settings, &model, &enabled, &edits);
        recipe.made = Some(tiles.content_hash());
        let recipe = Arc::new(recipe);
        let Some(idx) = self.docs.index_of(doc_id) else {
            return Err("Tài liệu đã đóng".to_string());
        };
        let canvas = &mut self.docs.documents[idx].canvas;
        let Some(source_idx) = canvas
            .layer_stack
            .layers
            .iter()
            .position(|l| l.id == layer_id)
        else {
            return Err("Layer gốc không còn".to_string());
        };
        let offset = canvas.layer_stack.layers[source_idx].offset;
        // The retouch shows only where its photo does (a cut-out keeps its
        // old background hidden).
        let source_mask = canvas.layer_stack.layers[source_idx].mask.clone();
        let (cw, ch) = (canvas.width, canvas.height);
        let mut cmd = crate::core::command::LayerStructureCommand::capture_before(
            RESULT_LAYER,
            &canvas.layer_stack,
            cw,
            ch,
        );
        let result_idx =
            reopened.and_then(|id| canvas.layer_stack.layers.iter().position(|l| l.id == id));
        if let Some(result_idx) = result_idx {
            let layer = &mut canvas.layer_stack.layers[result_idx];
            layer.tiles = tiles;
            (layer.width, layer.height, layer.offset) = (w, h, offset);
            layer.visible = true;
            layer.portrait = Some(recipe);
            set_result_mask(layer, source_mask);
        } else {
            for layer in &mut canvas.layer_stack.layers {
                layer.selected = false;
            }
            canvas.layer_stack.active_idx = source_idx;
            let new_idx = canvas.layer_stack.add_layer(w, h);
            {
                let layer = &mut canvas.layer_stack.layers[new_idx];
                layer.name = RESULT_LAYER.to_string();
                layer.tiles = tiles;
                layer.offset = offset;
                layer.selected = true;
                layer.portrait = Some(recipe);
                set_result_mask(layer, source_mask);
            }
            canvas.layer_stack.active_idx = new_idx;
        }
        // The photo under it would show around a reshaped face, and print.
        if let Some(source) = canvas
            .layer_stack
            .layers
            .iter_mut()
            .find(|l| l.id == layer_id)
        {
            source.visible = false;
        }
        cmd.capture_after(&canvas.layer_stack, cw, ch);
        canvas.record(Box::new(cmd));
        canvas.layer_revision += 1;
        if idx == self.docs.active_doc_idx {
            self.upload_full();
            self.apply_canvas_event(CanvasEvent::LayerStructureChanged);
        }
        Ok(if result_idx.is_some() {
            Applied::Updated
        } else {
            Applied::Added
        })
    }

    /// The brush edits with every stroke's skin rebuilt (waits for workers
    /// still running).
    fn finished_portrait_edits(&mut self) -> Vec<FaceEdits> {
        self.poll_portrait_brush();
        self.end_portrait_stroke();
        while self.shell.portrait.as_ref().is_some_and(|s| s.brush.busy()) {
            std::thread::sleep(std::time::Duration::from_millis(5));
            self.poll_portrait_brush();
        }
        self.shell
            .portrait
            .as_ref()
            .map(|s| s.edits.clone())
            .unwrap_or_default()
    }

    /// Dialog view of the session: progress/status line, whether sliders can
    /// preview yet, per face whether its part masks are trusted, and whether
    /// any hair was found.
    pub(crate) fn portrait_dialog_state(&self) -> (String, bool, Vec<bool>, bool) {
        // No retouch yet: none was asked for, or it could not start.
        let Some(session) = self.shell.portrait.as_ref() else {
            let line = self.shell.portrait_error.clone().unwrap_or_default();
            return (line, false, Vec::new(), false);
        };
        if let Some(error) = &session.error {
            return (
                format!("Không chỉnh được: {error}"),
                false,
                Vec::new(),
                false,
            );
        }
        let Some(model) = &session.model else {
            let line = session
                .progress
                .lock()
                .map(|p| p.clone())
                .unwrap_or_default();
            return (line, false, Vec::new(), false);
        };
        let faces: Vec<bool> = model
            .faces
            .iter()
            .map(|face| !model.parts_used || face.trusted())
            .collect();
        let seconds = model.timings.iter().sum::<u128>() as f32 / 1000.0;
        let analysed = if session.reused {
            "dùng lại phân tích lần trước".to_string()
        } else {
            format!("phân tích {seconds:.1} s")
        };
        let mut line = format!(
            "{}{}Tìm thấy {} khuôn mặt · {analysed}",
            if session.reopened.is_some() {
                "Chỉnh tiếp layer \"Chân dung\" · "
            } else {
                ""
            },
            if model.clip.is_some() {
                "Trong vùng chọn · "
            } else {
                ""
            },
            faces.len()
        );
        if !model.parts_used {
            line.push_str(" · chỉ dùng mốc mặt");
        }
        // The AI detail is on for a new photo: say why the preview is about
        // to sharpen.
        if session.detail_rx.is_some() {
            line.push_str(" · đang tạo chi tiết AI…");
        }
        if session.neck_rx.is_some() {
            line.push_str(" · đang làm da cổ…");
        }
        if session.clothes_rx.is_some() {
            line.push_str(" · đang làm nét áo…");
        } else if session.area_rx.is_some() {
            line.push_str(" · đang tìm áo…");
        }
        let hair = model.faces.iter().any(|face| !face.hair_region.is_empty());
        (line, true, faces, hair)
    }

    /// A note for the dialog's body group, and whether it is a warning: the
    /// body analysis still to come or running, or failed or finding no one.
    pub(crate) fn portrait_body_note(&self) -> Option<(String, bool)> {
        let session = self.shell.portrait.as_ref()?;
        let model = session.model.as_ref()?;
        if session.body_rx.is_some() {
            return Some(("Đang phân tích dáng người…".to_string(), false));
        }
        match model.bodies.get() {
            None if crate::core::ai::pose::model_path().is_none() => Some((
                "Cần model khung xương (models\\pose) — chưa cài".to_string(),
                true,
            )),
            None => Some((
                "Lần đầu kéo thanh, app phân tích dáng người vài giây.".to_string(),
                false,
            )),
            Some(Err(error)) => Some((format!("Không phân tích được dáng người: {error}"), true)),
            Some(Ok(bodies)) if bodies.iter().all(Option::is_none) => Some((
                "Không nhận ra dáng người (cần thấy rõ hai vai)".to_string(),
                true,
            )),
            Some(Ok(_)) => None,
        }
    }

    /// A note for the dialog's skin group, and whether it is a warning: the
    /// AI detail being made, or why it could not be.
    pub(crate) fn portrait_detail_note(&self) -> Option<(String, bool)> {
        let session = self.shell.portrait.as_ref()?;
        let model = session.model.as_ref()?;
        if session.detail_rx.is_some() {
            return Some(("Đang tạo chi tiết bằng AI…".to_string(), false));
        }
        if !crate::core::ai::retouch::FaceRestorer::installed() {
            return Some((
                "Chi tiết mặt (AI) cần model GFPGAN (models\\gfpgan) — chưa cài".to_string(),
                true,
            ));
        }
        let failed = model
            .faces
            .iter()
            .find_map(|face| face.ai_detail.get()?.as_ref().err())
            .map(|error| (format!("Không tạo được chi tiết (AI): {error}"), true));
        if failed.is_some() {
            return failed;
        }
        // Hair is found by the part model alone: without it the AI detail
        // stops at the face, which is worth saying once the slider is on.
        let on = session
            .wanted
            .as_ref()
            .is_some_and(|key| key.0.ai_detail > 0.0);
        let no_hair = model.faces.iter().all(|f| f.hair_region.is_empty());
        (on && no_hair).then(|| {
            (
                "AI chỉ làm nét khuôn mặt: chưa nhận ra tóc (cần model tách vùng models\\sapiens2-seg)"
                    .to_string(),
                false,
            )
        })
    }

    /// A note under "Da cổ", and whether it is a warning: the neck's detail
    /// being made, or why it could not be.
    pub(crate) fn portrait_neck_note(&self) -> Option<(String, bool)> {
        let session = self.shell.portrait.as_ref()?;
        let model = session.model.as_ref()?;
        if session.neck_rx.is_some() {
            return Some(("Đang tìm da cổ và tạo chi tiết bằng AI…".to_string(), false));
        }
        let asked = session.brush.wants_neck()
            || session.wanted.as_ref().is_some_and(|key| key.0.neck > 0.0);
        if !asked {
            return None;
        }
        if !crate::core::ai::retouch::FaceRestorer::installed() {
            return Some((
                "Da cổ cần model GFPGAN (models\\gfpgan) — chưa cài".to_string(),
                true,
            ));
        }
        model
            .faces
            .iter()
            .find_map(|face| face.neck.get()?.as_ref().err())
            .map(|error| (format!("Không làm được da cổ: {error}"), true))
    }

    /// A note for the dialog's clothes group, and whether it is a warning:
    /// the clothes being found or drawn, or why they could not be.
    pub(crate) fn portrait_clothes_note(&self) -> Option<(String, bool)> {
        let session = self.shell.portrait.as_ref()?;
        let model = session.model.as_ref()?;
        if session.clothes_rx.is_some() {
            return Some(("Đang tìm áo và làm nét bằng AI…".to_string(), false));
        }
        if session.area_rx.is_some() {
            return Some(("Đang tìm áo…".to_string(), false));
        }
        let lost = model
            .faces
            .iter()
            .find_map(|face| face.clothes_area.get()?.as_ref().err())
            .map(|error| (format!("Không tìm được áo: {error}"), true));
        if lost.is_some() {
            return lost;
        }
        if !crate::core::ai::retouch::Upscaler::installed() {
            return Some((
                "Nét áo cần model Real-ESRGAN (models\\realesrgan) — chưa cài".to_string(),
                true,
            ));
        }
        let failed = model
            .faces
            .iter()
            .find_map(|face| face.clothes.get()?.as_ref().err())
            .map(|error| (format!("Không làm nét được áo: {error}"), true));
        if failed.is_some() {
            return failed;
        }
        model
            .faces
            .iter()
            .all(|face| face.clothes_area.get().is_none())
            .then(|| {
                (
                    "Lần đầu kéo thanh, app tìm áo rồi làm nét vài giây.".to_string(),
                    false,
                )
            })
    }

    /// Dialog view of a reopened layer: whether one is reopened, and the
    /// saved sliders and faces the dialog has not taken yet.
    pub(crate) fn portrait_restore(&self) -> (bool, Option<PortraitSettings>, Option<Vec<bool>>) {
        self.shell
            .portrait
            .as_ref()
            .map_or((false, None, None), |s| {
                (
                    s.reopened.is_some(),
                    s.restore_settings,
                    s.restore_faces.clone(),
                )
            })
    }

    /// Whether "Xếp ảnh in" need not wait for the retouch under way: it has
    /// nothing to add to the photo with its sliders at `settings` (with none
    /// given, those the dialog shows), and no ID photo is being made.
    pub(crate) fn portrait_adds_nothing(&self, settings: Option<&PortraitSettings>) -> bool {
        let Some(session) = self.shell.portrait.as_ref() else {
            return false;
        };
        // Sliders the dialog is yet to take are the ones it is about to show.
        let shown = session
            .restore_settings
            .or_else(|| session.asked.as_ref().map(|(s, _)| *s));
        let settings = settings.copied().or(shown);
        !self.id_photo_busy() && settings.is_some_and(|s| session.adds_nothing(&s))
    }

    /// The dialog took the saved sliders and/or faces.
    pub(crate) fn portrait_restored(&mut self, settings: bool, faces: bool) {
        if let Some(session) = self.shell.portrait.as_mut() {
            if settings {
                session.restore_settings = None;
            }
            if faces {
                session.restore_faces = None;
            }
        }
    }
}

/// Analyse the bodies below `model`'s faces on a worker; the receiver hears
/// once the model holds them.
fn start_body_analysis(src: &Arc<Vec<u8>>, model: &Arc<PortraitModel>) -> Receiver<()> {
    let (tx, rx) = mpsc::channel();
    let (src, model) = (Arc::clone(src), Arc::clone(model));
    let prefer_gpu = crate::core::ai::ort_ep::prefer_gpu();
    std::thread::spawn(move || {
        let bodies = portrait::body::analyze_bodies(&src, &model, prefer_gpu);
        let _ = model.bodies.set(bodies);
        let _ = tx.send(());
    });
    rx
}

/// Whether a face that is on has no AI detail yet.
fn lacks_detail(model: &PortraitModel, enabled: &[bool]) -> bool {
    model
        .faces
        .iter()
        .zip(enabled.iter().chain(std::iter::repeat(&true)))
        .any(|(face, &on)| on && face.ai_detail.get().is_none())
}

/// Whether a face that is on has no neck found yet.
fn lacks_neck(model: &PortraitModel, enabled: &[bool]) -> bool {
    model
        .faces
        .iter()
        .zip(enabled.iter().chain(std::iter::repeat(&true)))
        .any(|(face, &on)| on && face.neck.get().is_none())
}

/// Find the neck of `model`'s faces that are on and make its AI detail, on a
/// worker; the receiver hears once the faces hold it.
fn start_neck_analysis(
    src: &Arc<Vec<u8>>,
    model: &Arc<PortraitModel>,
    enabled: &[bool],
) -> Receiver<()> {
    let (tx, rx) = mpsc::channel();
    let (src, model, enabled) = (Arc::clone(src), Arc::clone(model), enabled.to_vec());
    std::thread::spawn(move || {
        let began = std::time::Instant::now();
        portrait::neck::analyze_necks(&src, &model, &enabled);
        crate::diag::note(
            "perf",
            &format!(
                "portrait neck detail made in {} ms ({} x {})",
                began.elapsed().as_millis(),
                model.width,
                model.height
            ),
        );
        let _ = tx.send(());
    });
    rx
}

/// Whether a face that is on has not had its clothes looked for yet.
fn lacks_clothes_area(model: &PortraitModel, enabled: &[bool]) -> bool {
    model
        .faces
        .iter()
        .zip(enabled.iter().chain(std::iter::repeat(&true)))
        .any(|(face, &on)| on && face.clothes_area.get().is_none())
}

/// Find the clothes of `model`'s faces that are on, on a worker; the
/// receiver hears once the faces hold where they lie.
fn start_clothes_search(
    src: &Arc<Vec<u8>>,
    model: &Arc<PortraitModel>,
    enabled: &[bool],
) -> Receiver<()> {
    let (tx, rx) = mpsc::channel();
    let (src, model, enabled) = (Arc::clone(src), Arc::clone(model), enabled.to_vec());
    let prefer_gpu = crate::core::ai::ort_ep::prefer_gpu();
    std::thread::spawn(move || {
        let began = std::time::Instant::now();
        portrait::clothes::analyze_clothes_areas(&src, &model, &enabled, prefer_gpu);
        crate::diag::note(
            "perf",
            &format!(
                "portrait clothes found in {} ms ({} x {})",
                began.elapsed().as_millis(),
                model.width,
                model.height
            ),
        );
        let _ = tx.send(());
    });
    rx
}

/// Whether a face that is on has no clothes drawn yet.
fn lacks_clothes(model: &PortraitModel, enabled: &[bool]) -> bool {
    model
        .faces
        .iter()
        .zip(enabled.iter().chain(std::iter::repeat(&true)))
        .any(|(face, &on)| on && face.clothes.get().is_none())
}

/// Find and draw the clothes of `model`'s faces that are on, on a worker;
/// the receiver hears once the faces hold them.
fn start_clothes_analysis(
    src: &Arc<Vec<u8>>,
    model: &Arc<PortraitModel>,
    enabled: &[bool],
    enlarged: f32,
) -> Receiver<()> {
    let (tx, rx) = mpsc::channel();
    let (src, model, enabled) = (Arc::clone(src), Arc::clone(model), enabled.to_vec());
    let prefer_gpu = crate::core::ai::ort_ep::prefer_gpu();
    std::thread::spawn(move || {
        let began = std::time::Instant::now();
        portrait::clothes::analyze_clothes(&src, &model, &enabled, prefer_gpu, enlarged);
        crate::diag::note(
            "perf",
            &format!(
                "portrait clothes drawn in {} ms ({} x {}, enlarged {enlarged:.2})",
                began.elapsed().as_millis(),
                model.width,
                model.height
            ),
        );
        let _ = tx.send(());
    });
    rx
}

/// Make the AI detail of `model`'s faces that are on, on a worker; the
/// receiver hears once the faces hold it.
fn start_detail_analysis(
    src: &Arc<Vec<u8>>,
    model: &Arc<PortraitModel>,
    enabled: &[bool],
) -> Receiver<()> {
    let (tx, rx) = mpsc::channel();
    let (src, model, enabled) = (Arc::clone(src), Arc::clone(model), enabled.to_vec());
    std::thread::spawn(move || {
        portrait::ai_detail::analyze_details(&src, &model, &enabled);
        let _ = tx.send(());
    });
    rx
}

/// The photo layer to analyse and, when reopening, the "Chân dung" layer
/// made from it with its recipe: that layer is active, or sits right above
/// the active photo.
#[allow(clippy::type_complexity)]
fn reopen_target(
    layers: &[Layer],
    active: usize,
) -> Result<(usize, Option<(usize, Arc<PortraitRecipe>)>), String> {
    let made_from = |result: usize, recipe: &PortraitRecipe| {
        layers
            .iter()
            .position(|l| l.id == recipe.source)
            .filter(|&s| s != result && (layers[s].width, layers[s].height) == recipe.source_size)
    };
    let unlocked = |result: usize| {
        if layers[result].locked {
            Err("Layer \"Chân dung\" đang khóa — mở khóa để chỉnh tiếp".to_string())
        } else {
            Ok(())
        }
    };
    // Reopened, a layer is made again from the photo: one worked on since
    // its retouch (painted, adjusted) would lose that work.
    let as_made = |result: usize, recipe: &PortraitRecipe| {
        recipe
            .made
            .is_none_or(|made| layers[result].tiles.content_hash() == made)
    };
    // A "Chân dung" layer whose photo is gone or no longer its size (cropped
    // since), or that was worked on since, cannot be reopened: it is
    // retouched as a photo of its own.
    if let Some(recipe) = layers.get(active).and_then(|l| l.portrait.clone())
        && let Some(source) = made_from(active, &recipe).filter(|_| as_made(active, &recipe))
    {
        unlocked(active)?;
        return Ok((source, Some((active, recipe))));
    }
    if let Some(recipe) = layers.get(active + 1).and_then(|l| l.portrait.clone())
        && made_from(active + 1, &recipe) == Some(active)
    {
        if !as_made(active + 1, &recipe) {
            return Err(
                "Layer \"Chân dung\" phía trên đã được sửa thêm — chọn layer đó để chỉnh tiếp"
                    .to_string(),
            );
        }
        unlocked(active + 1)?;
        return Ok((active, Some((active + 1, recipe))));
    }
    Ok((active, None))
}

fn set_result_mask(layer: &mut Layer, mask: Option<crate::core::layer::LayerMask>) {
    layer.mask = mask;
    layer.mask_active = false;
    layer.paint_target = crate::core::layer::PaintTarget::Pixels;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::canvas::Canvas;
    use crate::core::portrait::looks::StudioLook;
    use std::time::{Duration, Instant};

    fn app_with_photo() -> Option<App> {
        let path =
            std::path::Path::new("tmp/model-sources/gfpgan/inputs/whole_imgs/Blake_Lively.jpg");
        if !path.is_file() || crate::core::ai::face_mesh::model_path().is_none() {
            return None;
        }
        crate::core::ai::take_model_test_turn();
        let image = image::open(path).ok()?.to_rgba8();
        let (w, h) = image.dimensions();
        let mut app = App::new();
        app.shell.ui.show_welcome = false;
        app.docs.documents[0].canvas = Canvas::from_rgba(image.into_raw(), w, h);
        Some(app)
    }

    /// Let the preview worker catch up with the last slider values.
    fn wait_for_preview(app: &mut App) {
        let started = Instant::now();
        while app
            .shell
            .portrait
            .as_ref()
            .is_some_and(|s| s.wanted != s.shown)
        {
            assert!(
                started.elapsed() < crate::core::ai::MODEL_TEST_PATIENCE,
                "preview hung"
            );
            std::thread::sleep(Duration::from_millis(10));
            app.poll_portrait();
        }
    }

    /// Whether the "Chân dung" layer differs from the photo under it at
    /// (x, y): it holds the whole photo, retouched.
    fn changed_at(app: &App, x: u32, y: u32) -> bool {
        let layers = &app.docs.documents[0].canvas.layer_stack.layers;
        layers[1].tiles.get_pixel(x, y) != layers[0].tiles.get_pixel(x, y)
    }

    fn photo_pixels(app: &App) -> Vec<u8> {
        app.docs.documents[0].canvas.layer_stack.layers[0]
            .tiles
            .flatten()
    }

    /// The face found on a photo still holds when the photo is lighter all
    /// over, retouched or a little painted; not when it is flipped or framed
    /// otherwise.
    #[test]
    fn a_kept_analysis_holds_for_the_same_photo_only() {
        let (w, h) = (120u32, 160u32);
        let shade = |x: u32, y: u32| -> u8 {
            // A light ramp across, and a dark "head" left of centre.
            let ramp = 60.0 + 120.0 * x as f32 / w as f32 + 40.0 * y as f32 / h as f32;
            let (dx, dy) = (x as f32 - 45.0, y as f32 - 60.0);
            let head = if dx * dx + dy * dy < 25.0 * 25.0 {
                -50.0
            } else {
                0.0
            };
            (ramp + head).clamp(0.0, 255.0) as u8
        };
        let picture = |f: &dyn Fn(u32, u32) -> u8| -> Vec<u8> {
            (0..w * h)
                .flat_map(|i| {
                    let v = f(i % w, i / w);
                    [v, v, v, 255]
                })
                .collect()
        };
        let photo = picture(&|x, y| shade(x, y));
        let look = photo_look(&photo, w, h);
        let near = |other: &[u8]| look_distance(&look, &photo_look(other, w, h)) < SAME_PHOTO;

        assert!(near(&photo));
        assert!(
            near(&picture(&|x, y| shade(x, y).saturating_add(30))),
            "lighter"
        );
        let painted = picture(&|x, y| {
            if (50..58).contains(&x) && (40..48).contains(&y) {
                220
            } else {
                shade(x, y)
            }
        });
        assert!(near(&painted), "a blemish painted out");
        assert!(!near(&picture(&|x, y| shade(w - 1 - x, y))), "flipped");
        assert!(
            !near(&picture(&|x, y| shade(x, (y + 16).min(h - 1)))),
            "framed lower"
        );
    }

    #[test]
    fn a_sheet_asked_in_the_dialog_applies_the_retouch_then_lays_it_out() {
        let Some(mut app) = app_with_photo() else {
            return;
        };
        app.shell.ui.show_portrait_dialog = true;
        app.begin_portrait().unwrap();
        let started = Instant::now();
        let faces = loop {
            app.poll_portrait();
            let (status, ready, faces, _) = app.portrait_dialog_state();
            if ready {
                break faces.len();
            }
            assert!(
                started.elapsed() < crate::core::ai::MODEL_TEST_PATIENCE,
                "analysis hung: {status}"
            );
            std::thread::sleep(Duration::from_millis(50));
        };
        let settings = PortraitSettings {
            smooth: 50.0,
            ..PortraitSettings::NEUTRAL
        };
        app.finish_portrait_dialog(
            settings,
            vec![true; faces],
            Some((Sheet::Mixed, SheetOptions::default())),
        );
        // The sheet is laid out on a worker.
        app.finish_commands(crate::core::ai::MODEL_TEST_PATIENCE);
        // The retouch landed in its "Chân dung" layer, the window stays
        // open, and the sheet is a new document in front.
        assert!(app.shell.ui.show_portrait_dialog && app.shell.portrait.is_none());
        assert_eq!((app.docs.documents.len(), app.docs.active_doc_idx), (2, 1));
        let photo = &app.docs.documents[0].canvas.layer_stack.layers;
        assert!(photo.iter().any(|l| l.name == "Chân dung"));
        let sheet = &app.docs.documents[1];
        assert_eq!(sheet.title, "Trang 13×18 — 6 tấm 3×4 + 2 tấm 4×6");
        assert_eq!(sheet.canvas.layer_stack.layers.len(), 11);
        assert!(
            app.shell.status_msg.starts_with("Đã xếp trang"),
            "{}",
            app.shell.status_msg
        );
    }

    #[test]
    fn preview_toggles_and_apply_adds_one_undoable_layer() {
        let Some(mut app) = app_with_photo() else {
            return;
        };
        let original = photo_pixels(&app);
        let undo_before = app.docs.documents[0].canvas.undo_count();
        app.begin_portrait().unwrap();
        // A new photo starts as an ID photo does, with every face on.
        let start = crate::core::portrait::presets::id_photo_start();
        assert_eq!(
            app.portrait_restore(),
            (false, Some(start), Some(Vec::new()))
        );
        let started = Instant::now();
        while app
            .shell
            .portrait
            .as_ref()
            .is_some_and(|s| s.model.is_none() && s.error.is_none())
        {
            assert!(
                started.elapsed() < crate::core::ai::MODEL_TEST_PATIENCE,
                "analysis hung"
            );
            std::thread::sleep(Duration::from_millis(50));
            app.poll_portrait();
        }
        let (status, ready, faces, _) = app.portrait_dialog_state();
        assert!(ready, "{status}");
        assert!(!faces.is_empty());
        let on = vec![true; faces.len()];

        app.set_portrait_preview(PortraitSettings::default(), on.clone(), true, false);
        wait_for_preview(&mut app);
        assert_ne!(photo_pixels(&app), original, "preview shows the retouch");
        app.set_portrait_preview(PortraitSettings::default(), on.clone(), false, false);
        wait_for_preview(&mut app);
        assert_eq!(photo_pixels(&app), original, "preview off shows the photo");
        // A drag: only the last values need to end up on screen.
        let mut strong = PortraitSettings::default();
        for step in 0..5 {
            strong.brighten = step as f32 * 20.0;
            app.set_portrait_preview(strong, on.clone(), true, false);
        }
        wait_for_preview(&mut app);
        let shown = app.shell.portrait.as_ref().and_then(|s| s.shown.clone());
        assert_eq!(shown.map(|k| k.0), Some(strong));
        app.set_portrait_preview(PortraitSettings::default(), on.clone(), true, false);
        wait_for_preview(&mut app);

        // Skin sliders alone leave the photo's corner as it is.
        let skin_only = PortraitSettings {
            smooth: 40.0,
            blemish: 60.0,
            ..PortraitSettings::NEUTRAL
        };
        app.apply_portrait(skin_only, on).unwrap();
        let canvas = &app.docs.documents[0].canvas;
        assert_eq!(canvas.layer_stack.layers.len(), 2);
        assert_eq!(canvas.layer_stack.layers[1].name, RESULT_LAYER);
        assert_eq!(photo_pixels(&app), original, "the photo layer is untouched");
        assert_eq!(canvas.undo_count(), undo_before + 1);
        assert!(app.shell.portrait.is_none());
        // The new layer holds the whole photo and the photo under it is
        // hidden, so none of it shows or prints; undo brings it back.
        let layers = &canvas.layer_stack.layers;
        assert!(!layers[0].visible && layers[1].visible);
        assert_eq!(
            layers[1].tiles.get_pixel(0, 0),
            layers[0].tiles.get_pixel(0, 0)
        );
        app.docs.documents[0].canvas.undo();
        let layers = &app.docs.documents[0].canvas.layer_stack.layers;
        assert_eq!(layers.len(), 1);
        assert!(layers[0].visible, "shown again by undo");
    }

    #[test]
    fn brush_paints_hair_and_skin_with_undo_and_apply() {
        use crate::core::portrait::brush::MaskTarget;
        use crate::core::refine::{MaskBrushEvent, StampOp};
        use crate::tools::ToolId;
        let Some(mut app) = app_with_photo() else {
            return;
        };
        let tool_before = app.edit.tools.active_id();
        app.shell.ui.show_portrait_dialog = true;
        app.begin_portrait().unwrap();
        let started = Instant::now();
        while app
            .shell
            .portrait
            .as_ref()
            .is_some_and(|s| s.model.is_none())
        {
            assert!(
                started.elapsed() < crate::core::ai::MODEL_TEST_PATIENCE,
                "analysis hung"
            );
            std::thread::sleep(Duration::from_millis(50));
            app.poll_portrait();
        }
        let model = app.shell.portrait.as_ref().unwrap().model.clone().unwrap();
        let face = &model.faces[0];
        if face.hair_region.is_empty() {
            return;
        }
        let (centre, extent, _) = face.mesh.frame();
        let at = (centre[0], centre[1]);
        let stroke = |app: &mut App, op: StampOp| {
            let queue = app.docs.documents[0].canvas.mask_brush.as_mut().unwrap();
            queue.push(MaskBrushEvent::Begin(op));
            queue.push(MaskBrushEvent::Dabs {
                points: vec![at],
                radius: extent * 0.05,
                hardness: 1.0,
            });
            queue.push(MaskBrushEvent::End);
            app.poll_portrait_brush();
        };
        let hair_here = |app: &App| {
            let s = app.shell.portrait.as_ref().unwrap();
            let r = s.model.as_ref().unwrap().faces[0].hair_region;
            let k = (at.1 as u32 - r.y) * r.w + at.0 as u32 - r.x;
            let mask = s.edits.first().and_then(|e| e.hair.clone());
            mask.map_or(
                s.model.as_ref().unwrap().faces[0].hair_mask()[k as usize],
                |m| m[k as usize],
            )
        };
        let skin_here = |app: &App| {
            let s = app.shell.portrait.as_ref().unwrap();
            let r = s.model.as_ref().unwrap().faces[0].skin.region();
            let k = ((at.1 as u32 - r.y) * r.w + at.0 as u32 - r.x) as usize;
            s.edits
                .first()
                .and_then(|e| e.skin.clone())
                .map(|l| l.mask()[k])
        };
        let analysed = hair_here(&app);

        app.set_portrait_brush_target(Some(MaskTarget::Hair));
        assert!(app.portrait_painting());
        assert_eq!(app.edit.tools.active_id(), ToolId::RefineBrush);
        assert!(app.portrait_brush_view().3.is_some(), "overlay shown");
        stroke(&mut app, StampOp::Add);
        assert_eq!(hair_here(&app), 255);
        app.portrait_brush_step(false);
        assert_eq!(hair_here(&app), analysed, "undo");
        app.portrait_brush_step(true);
        assert_eq!(hair_here(&app), 255, "redo");

        app.set_portrait_brush_target(Some(MaskTarget::Skin));
        stroke(&mut app, StampOp::Subtract);
        let started = Instant::now();
        while app.shell.portrait.as_ref().is_some_and(|s| s.brush.busy()) {
            assert!(
                started.elapsed() < crate::core::ai::MODEL_TEST_PATIENCE,
                "skin rebuild hung"
            );
            std::thread::sleep(Duration::from_millis(10));
            app.poll_portrait_brush();
        }
        assert_eq!(skin_here(&app), Some(0));

        app.set_portrait_brush_target(None);
        assert_eq!(app.edit.tools.active_id(), tool_before, "tool given back");
        assert!(app.docs.documents[0].canvas.mask_brush.is_none());
        let strong = PortraitSettings {
            hair_hue: 200.0,
            hair_tint: 100.0,
            ..PortraitSettings::default()
        };
        app.apply_portrait(strong, vec![true; model.faces.len()])
            .unwrap();
        let layer = &app.docs.documents[0].canvas.layer_stack.layers[1];
        let (x, y) = (at.0 as u32, at.1 as u32);
        assert!(
            layer.tiles.get_pixel(x, y).3 > 0,
            "the painted hair at the face centre was retouched"
        );
    }

    #[test]
    fn a_preset_given_at_the_start_is_what_the_dialog_opens_with() {
        let Some(mut app) = app_with_photo() else {
            return;
        };
        let preset = PortraitSettings {
            smooth: 55.0,
            ..PortraitSettings::default()
        };
        app.begin_portrait_from(Some(preset)).unwrap();
        assert_eq!(
            app.portrait_restore(),
            (false, Some(preset), Some(Vec::new()))
        );
        app.cancel_portrait();
        // Without one, as an ID photo does.
        app.begin_portrait_from(None).unwrap();
        assert_eq!(
            app.portrait_restore().1,
            Some(crate::core::portrait::presets::id_photo_start())
        );
        app.cancel_portrait();
    }

    fn analysed(app: &mut App) -> Result<Arc<PortraitModel>, String> {
        app.begin_portrait()?;
        let started = Instant::now();
        loop {
            let session = app.shell.portrait.as_ref().unwrap();
            if let Some(model) = &session.model {
                return Ok(Arc::clone(model));
            }
            if let Some(error) = &session.error {
                return Err(error.clone());
            }
            assert!(
                started.elapsed() < crate::core::ai::MODEL_TEST_PATIENCE,
                "analysis hung"
            );
            std::thread::sleep(Duration::from_millis(50));
            app.poll_portrait();
        }
    }

    #[test]
    fn asking_for_the_crop_tool_applies_the_retouch_and_the_cropped_photo_is_retouched_anew() {
        let Some(mut app) = app_with_photo() else {
            return;
        };
        // Open and idle, the dialog holds nothing.
        app.shell.ui.show_portrait_dialog = true;
        assert!(!app.portrait_under_way() && !app.modal_lock_active());
        app.begin_portrait().unwrap();
        assert!(app.portrait_under_way() && app.modal_lock_active());
        // A tool picked while the face is being found stops the finding.
        app.portrait_tool_picked(true);
        assert!(app.shell.ui.show_portrait_dialog && app.shell.portrait.is_none());
        let model = analysed(&mut app).unwrap();
        app.set_portrait_preview(
            PortraitSettings::default(),
            vec![true; model.faces.len()],
            true,
            false,
        );
        wait_for_preview(&mut app);

        // The retouch as it stands lands in its layer; the dialog stays
        // open and holds the canvas no more.
        app.portrait_tool_picked(true);
        assert!(app.shell.ui.show_portrait_dialog && app.shell.portrait.is_none());
        assert!(!app.portrait_under_way() && !app.modal_lock_active());
        let canvas = &mut app.docs.documents[0].canvas;
        let result = canvas.layer_stack.layers[1].id;
        assert_eq!(canvas.layer_stack.layers.len(), 2);
        assert_eq!(canvas.layer_stack.layers[1].name, RESULT_LAYER);
        assert!(canvas.layer_stack.layers[1].portrait.is_some());
        // The photo is no ID print: the Crop tool is left as it was.
        assert!(app.edit.tools.crop().mode != crate::tools::crop::CropMode::FixedSize);

        // "Tự động làm đẹp" again takes that layer up where it was left.
        app.start_portrait_retouch();
        let session = app.shell.portrait.as_ref().unwrap();
        assert_eq!(session.reopened.as_ref().map(|r| r.layer_id), Some(result));
        assert_eq!(session.restore_settings, Some(PortraitSettings::default()));
        app.cancel_portrait();

        // Cropped, the layer is no longer what its recipe was made on: it is
        // retouched as the photo it now is, from nothing.
        let canvas = &mut app.docs.documents[0].canvas;
        let (w, h) = (canvas.width, canvas.height);
        assert!(canvas.crop(20, 20, w - 40, h - 40, true));
        app.begin_portrait().unwrap();
        let session = app.shell.portrait.as_ref().unwrap();
        assert!(session.reopened.is_none());
        assert_eq!(session.layer_id, result);
        assert_eq!((session.w, session.h), (w - 40, h - 40));
        assert_eq!(session.restore_settings, Some(PortraitSettings::NEUTRAL));
        app.cancel_portrait();
    }

    #[test]
    fn a_command_from_outside_applies_the_previewed_retouch_and_runs_on_it() {
        use winit::keyboard::{KeyCode, PhysicalKey};
        let Some(mut app) = app_with_photo() else {
            return;
        };
        let original = photo_pixels(&app);
        app.shell.ui.show_portrait_dialog = true;
        let previewed = |app: &mut App, settings: PortraitSettings| {
            let model = analysed(app).unwrap();
            let on = vec![true; model.faces.len()];
            app.set_portrait_preview(settings, on, true, false);
            wait_for_preview(app);
        };
        previewed(&mut app, PortraitSettings::default());
        assert_ne!(photo_pixels(&app), original, "preview shows the retouch");
        // On show, the tool in hand gets the canvas.
        app.edit.tools.select(ToolId::Brush);
        app.win.cursor_ownership.pointer_inside = true;
        let view = &mut app.edit.view;
        (view.zoom, view.offset_x, view.offset_y) = (1.0, 300.0, 200.0);
        app.refresh_pointer_ui_state(600.0, 400.0);
        assert!(!app.edit.input.was_over_ui);

        // Ctrl+Z gives the preview up: nothing is added, nothing undone.
        let mut actions = UiActions::default();
        actions.doc.undo = true;
        app.portrait_gives_way(&mut actions);
        assert!(!actions.doc.undo && app.shell.portrait.is_none());
        assert!(app.shell.ui.show_portrait_dialog);
        assert_eq!((layer_count(&app), undo_count(&app)), (1, 0));
        assert_eq!(photo_pixels(&app), original);

        // The Layers panel asks for the photo at half opacity: the retouch
        // lands in its layer, the dialog stays open, and the ask is of that
        // layer.
        previewed(&mut app, PortraitSettings::default());
        let mut actions = UiActions::default();
        actions.layers.set_opacity = Some((0, 0.5));
        app.portrait_gives_way(&mut actions);
        assert!(app.shell.portrait.is_none() && app.shell.ui.show_portrait_dialog);
        assert!(!app.modal_lock_active());
        assert_eq!((layer_count(&app), undo_count(&app)), (2, 1));
        assert_eq!(actions.layers.set_opacity, Some((1, 0.5)));
        let layers = &app.docs.documents[0].canvas.layer_stack.layers;
        assert_eq!(layers[1].name, RESULT_LAYER);
        assert!(!layers[0].visible && layers[1].visible);
        assert_eq!(photo_pixels(&app), original, "the photo layer is untouched");
        let applied = layers[1].tiles.flatten();
        assert_ne!(applied, original);

        // Taken up again, that layer is updated in place by a press of the
        // brush in hand...
        let stronger = PortraitSettings {
            smooth: 90.0,
            ..PortraitSettings::default()
        };
        previewed(&mut app, stronger);
        assert!(app.shell.portrait.as_ref().unwrap().reopened.is_some());
        app.portrait_pressed();
        assert!(app.shell.portrait.is_none() && app.shell.ui.show_portrait_dialog);
        assert_eq!((layer_count(&app), undo_count(&app)), (2, 2));
        let layers = &app.docs.documents[0].canvas.layer_stack.layers;
        assert_ne!(layers[1].tiles.flatten(), applied);

        // ...by Ctrl+L, which goes on to Levels...
        previewed(&mut app, PortraitSettings::default());
        app.edit.input.ctrl_held = true;
        assert!(app.portrait_key_passes(PhysicalKey::Code(KeyCode::KeyL), false));
        app.edit.input.ctrl_held = false;
        assert!(app.shell.portrait.is_none());
        assert_eq!((layer_count(&app), undo_count(&app)), (2, 3));

        // ...and by its own eye in the Layers panel, hidden while the
        // preview shows on the photo: applying shows it, the click is spent.
        previewed(&mut app, stronger);
        let mut actions = UiActions::default();
        let retouched = app.docs.documents[0].canvas.layer_stack.layers[1].id;
        actions.run(
            "layer.set",
            serde_json::json!({"layer": retouched, "visible": true}),
        );
        app.portrait_gives_way(&mut actions);
        assert!(actions.commands.is_empty());
        let layers = &app.docs.documents[0].canvas.layer_stack.layers;
        assert!(!layers[0].visible && layers[1].visible);
        assert_eq!(layer_count(&app), 2);

        // The view tools look without applying.
        previewed(&mut app, PortraitSettings::default());
        app.edit.tools.select(ToolId::Hand);
        app.portrait_pressed();
        assert!(app.shell.portrait.is_some());
        app.cancel_portrait();

        // Worked on since (a stroke, an adjustment), the layer is not made
        // again from the photo over that work: it is retouched as a photo
        // of its own, from nothing. Undone, it reopens as before.
        let canvas = &mut app.docs.documents[0].canvas;
        let result = canvas.layer_stack.layers[1].id;
        let was = canvas.layer_stack.layers[1].tiles.clone();
        canvas.layer_stack.layers[1]
            .tiles
            .set_pixel(5, 5, 1, 2, 3, 255);
        analysed(&mut app).unwrap();
        let session = app.shell.portrait.as_ref().unwrap();
        assert!(session.reopened.is_none());
        assert_eq!(session.layer_id, result);
        assert_eq!(session.restore_settings, Some(PortraitSettings::NEUTRAL));
        app.cancel_portrait();
        // The photo under it does not reopen it either, and says why.
        let stack = &mut app.docs.documents[0].canvas.layer_stack;
        stack.active_idx = 0;
        let refused = app.begin_portrait().unwrap_err();
        assert!(refused.contains("đã được sửa thêm"), "{refused}");
        let stack = &mut app.docs.documents[0].canvas.layer_stack;
        stack.layers[1].tiles = was;
        stack.active_idx = 1;
        previewed(&mut app, PortraitSettings::default());
        let session = app.shell.portrait.as_ref().unwrap();
        assert_eq!(session.reopened.as_ref().map(|r| r.layer_id), Some(result));

        // Leaving the app applies the retouch on show too, to be saved
        // with the rest.
        let undone = undo_count(&app);
        assert!(app.portrait_on_show());
        app.request_app_exit();
        assert!(app.shell.portrait.is_none());
        assert_eq!((layer_count(&app), undo_count(&app)), (2, undone + 1));
    }

    /// An app whose one document is a blank `w × h` photo at `ppi`.
    fn app_with_blank(w: u32, h: u32, ppi: f32) -> App {
        let mut app = App::new();
        app.shell.ui.show_welcome = false;
        let grey = [128u8, 128, 128, 255].repeat((w * h) as usize);
        let mut canvas = Canvas::from_rgba(grey, w, h);
        canvas.metadata.resolution_ppi = ppi;
        app.docs.documents[0].canvas = canvas;
        app
    }

    #[test]
    fn the_crop_tool_keeps_an_id_photo_the_print_it_is() {
        use crate::core::id_photo::{PRINT_PPI, PRINT_PX};
        use crate::tools::crop::CropMode;
        // The dialog open and idle on an ID photo: it stays, and the Crop
        // tool is set to the photo's own pixels and resolution.
        let mut app = app_with_blank(PRINT_PX.0, PRINT_PX.1, PRINT_PPI);
        app.shell.ui.show_portrait_dialog = true;
        app.portrait_tool_picked(true);
        assert!(app.shell.ui.show_portrait_dialog);
        let crop = app.edit.tools.crop();
        assert!(crop.mode == CropMode::FixedSize);
        assert_eq!(
            crop.fixed_size_pixels(PRINT_PX.0, PRINT_PX.1),
            (PRINT_PX.0 as f32, PRINT_PX.1 as f32)
        );
        assert_eq!(crop.dpi, PRINT_PPI);

        // Any other photo leaves the tool as the owner set it, and so does
        // any other tool picked on an ID photo.
        let mut app = app_with_blank(800, 600, 72.0);
        app.shell.ui.show_portrait_dialog = true;
        app.portrait_tool_picked(true);
        assert!(app.edit.tools.crop().mode != CropMode::FixedSize);
        let mut app = app_with_blank(PRINT_PX.0, PRINT_PX.1, PRINT_PPI);
        app.shell.ui.show_portrait_dialog = true;
        app.portrait_tool_picked(false);
        assert!(app.edit.tools.crop().mode != CropMode::FixedSize);
    }

    /// Start a retouch whose face is still being found, with no worker
    /// behind it: a test that ends while one loads its models can hang the
    /// process on its way out.
    fn being_found(app: &mut App) {
        let doc = &app.docs.documents[0];
        let stack = &doc.canvas.layer_stack;
        let layer = &stack.layers[stack.active_idx];
        let (_tx, rx) = mpsc::channel();
        app.shell.portrait = Some(PortraitSession {
            doc_id: doc.id,
            layer_id: layer.id,
            w: layer.width,
            h: layer.height,
            offset: layer.offset,
            original_tiles: layer.tiles.clone(),
            photo_shown: false,
            src: Arc::new(layer.flatten_tiles()),
            progress: Arc::new(Mutex::new(String::new())),
            rx: Some(rx),
            reused: false,
            model: None,
            error: None,
            asked: None,
            wanted: None,
            shown: None,
            rendering: None,
            body_rx: None,
            detail_rx: None,
            neck_rx: None,
            area_rx: None,
            clothes_rx: None,
            enlarged: 1.0,
            edits: Vec::new(),
            edit_rev: 0,
            brush: PortraitBrush::default(),
            reopened: None,
            restore_settings: None,
            restore_faces: None,
            restored_rev: None,
            restored_faces: None,
        });
    }

    fn undo_count(app: &App) -> usize {
        app.docs.documents[0].canvas.undo_count()
    }

    fn layer_count(app: &App) -> usize {
        app.docs.documents[0].canvas.layer_stack.layers.len()
    }

    #[test]
    fn work_still_running_gives_way_to_a_command_and_ctrl_z_without_a_trace() {
        let mut app = app_with_blank(64, 64, 72.0);
        app.shell.ui.show_portrait_dialog = true;
        being_found(&mut app);
        // Only the retouch holds the canvas: nothing outside is locked.
        assert!(app.modal_lock_active() && !app.locked_beside_retouch());
        assert!(app.portrait_yields());
        // The app is not left while a worker loads its models.
        assert!(!app.portrait_on_show());
        assert_eq!(app.exit_blocking_operation(), Some("live preview"));
        assert!(!app.collect_ui_data().chrome.is_tool_modal);
        // A stray press is not to stop the face being found: the canvas is
        // left to the view tools meanwhile.
        let canvas_is_the_tools = |app: &mut App, tool: ToolId| {
            app.edit.tools.select(tool);
            app.win.cursor_ownership.pointer_inside = true;
            let view = &mut app.edit.view;
            (view.zoom, view.offset_x, view.offset_y) = (10.0, 300.0, 200.0);
            app.refresh_pointer_ui_state(600.0, 400.0);
            !app.edit.input.was_over_ui
        };
        assert!(!canvas_is_the_tools(&mut app, ToolId::Brush));
        assert!(canvas_is_the_tools(&mut app, ToolId::Hand));

        // What the dialog asks itself, and looking at the photo, leave it be.
        let mut actions = UiActions::default();
        actions.doc.zoom_in = true;
        actions.dialogs.set_portrait_preview =
            Some((PortraitSettings::default(), Vec::new(), true, false));
        actions.dialogs.show_portrait_dialog = Some(true);
        app.portrait_gives_way(&mut actions);
        assert!(app.shell.portrait.is_some());
        assert_eq!(actions.dialogs.show_portrait_dialog, None, "already open");

        // A command stops the finding and runs; the dialog stays.
        let mut actions = UiActions::default();
        actions.run("layer.new", serde_json::json!({}));
        app.portrait_gives_way(&mut actions);
        assert!(app.shell.portrait.is_none() && app.shell.ui.show_portrait_dialog);
        assert!(actions.runs("layer.new"));
        assert!(!app.modal_lock_active());
        assert_eq!((layer_count(&app), undo_count(&app)), (1, 0));
        assert!(
            app.shell.status_msg.contains("dừng nhận diện"),
            "{}",
            app.shell.status_msg
        );

        // Ctrl+Z gives the work up and undoes nothing; redo is not for it.
        for (undo, kept) in [(false, true), (true, false)] {
            being_found(&mut app);
            let mut actions = UiActions::default();
            (actions.doc.undo, actions.doc.redo) = (undo, !undo);
            app.portrait_gives_way(&mut actions);
            assert!(!actions.doc.undo && !actions.doc.redo);
            assert_eq!(app.shell.portrait.is_some(), kept);
            assert!(app.shell.ui.show_portrait_dialog);
            app.cancel_portrait();
        }

        // Under another operation's lock the retouch gives way to nothing.
        being_found(&mut app);
        app.shell.ui.show_adjustment_dialog = true;
        assert!(!app.portrait_yields());
        assert!(app.collect_ui_data().chrome.is_tool_modal);
        let mut actions = UiActions::default();
        actions.run("layer.new", serde_json::json!({}));
        app.portrait_gives_way(&mut actions);
        assert_eq!(app.yield_portrait(), None);
        assert!(app.shell.portrait.is_some());
        app.shell.ui.show_adjustment_dialog = false;
        app.cancel_portrait();
    }

    /// 05/11: "Thay áo AI" sent from the "Ảnh thẻ" window waited for good
    /// on the retouch it left on show. A retouch on show gives way to an
    /// agent's change as to a tool picked; one still finding the face does
    /// not, and looking is never held up.
    #[test]
    fn a_retouch_on_show_gives_way_to_an_agent_and_one_being_found_does_not() {
        use crate::app::agent_link::{retouch_gives_way, wait_for_person};
        let mut app = app_with_blank(64, 64, 72.0);
        app.shell.ui.show_portrait_dialog = true;
        being_found(&mut app);
        let busy = wait_for_person(&app, "layer.new").map(|e| e.code);
        assert_eq!(busy, Some(iai_engine::ErrorCode::Busy));
        assert!(wait_for_person(&app, "doc.inspect").is_none());
        // On show: the agent's change goes, the retouch applied first.
        if let Some(session) = app.shell.portrait.as_mut() {
            session.error = Some("không thấy mặt".to_string());
        }
        assert!(app.portrait_on_show());
        assert!(retouch_gives_way(&app, "layer.new"));
        assert!(!retouch_gives_way(&app, "doc.inspect"));
        assert!(wait_for_person(&app, "layer.new").is_none());
        // Another lock beside it still holds the agent.
        app.shell.ui.show_adjustment_dialog = true;
        assert!(wait_for_person(&app, "layer.new").is_some());
        app.shell.ui.show_adjustment_dialog = false;
        app.cancel_portrait();
    }

    #[test]
    fn a_key_that_edits_goes_on_once_the_retouch_gave_way_and_the_rest_leave_it() {
        use winit::keyboard::{KeyCode, PhysicalKey};
        let mut app = app_with_blank(64, 64, 72.0);
        app.shell.ui.show_portrait_dialog = true;
        let key = |app: &mut App, ctrl: bool, code: KeyCode| {
            if app.shell.portrait.is_none() {
                being_found(app);
            }
            app.edit.input.ctrl_held = ctrl;
            let passes = app.portrait_key_passes(PhysicalKey::Code(code), false);
            (passes, app.shell.portrait.is_some())
        };
        // Enter and Esc are the dialog's, an unbound key is nobody's.
        for code in [KeyCode::Enter, KeyCode::Escape, KeyCode::F9, KeyCode::Tab] {
            assert_eq!(key(&mut app, false, code), (false, true), "{code:?}");
        }
        // Copy, the tip size and the paint colours change no pixel.
        assert_eq!(key(&mut app, true, KeyCode::KeyC), (true, true));
        for code in [KeyCode::BracketLeft, KeyCode::KeyX, KeyCode::KeyD] {
            assert_eq!(key(&mut app, false, code), (true, true), "{code:?}");
        }
        // Arrows move nothing with this tool and no selection.
        app.edit.tools.select(ToolId::Brush);
        assert_eq!(key(&mut app, false, KeyCode::ArrowLeft), (false, true));
        // Typed into a field, Ctrl+A and Ctrl+V are the field's.
        let field = egui::Id::new("a value being typed");
        app.win.egui_ctx.memory_mut(|m| m.request_focus(field));
        assert!(app.win.egui_ctx.egui_wants_keyboard_input());
        for code in [KeyCode::KeyA, KeyCode::KeyV] {
            assert_eq!(key(&mut app, true, code), (false, true), "{code:?}");
        }
        app.win.egui_ctx.memory_mut(|m| m.surrender_focus(field));
        // Ctrl+L, Ctrl+M, Ctrl+X, Ctrl+V, Delete, Ctrl+E: the work under
        // way gives way and the key goes on to its command.
        for (ctrl, code) in [
            (true, KeyCode::KeyL),
            (true, KeyCode::KeyM),
            (true, KeyCode::KeyX),
            (true, KeyCode::KeyV),
            (false, KeyCode::Delete),
            (true, KeyCode::KeyE),
        ] {
            assert_eq!(key(&mut app, ctrl, code), (true, false), "{code:?}");
            assert!(app.shell.ui.show_portrait_dialog);
        }
        app.edit.tools.select(ToolId::Move);
        assert_eq!(key(&mut app, false, KeyCode::ArrowLeft), (true, false));
        // Ctrl+Z gives the work up and is spent on that; redo does nothing.
        assert_eq!(key(&mut app, true, KeyCode::KeyZ), (false, false));
        app.edit.input.shift_held = true;
        assert_eq!(key(&mut app, true, KeyCode::KeyZ), (false, true));
        app.edit.input.shift_held = false;
        assert_eq!(undo_count(&app), 0);
        app.cancel_portrait();
    }

    #[test]
    fn a_frame_nobody_touches_asks_nothing_from_outside_the_dialog() {
        let mut app = app_with_blank(800, 600, 72.0);
        app.shell.ui.show_portrait_dialog = true;
        being_found(&mut app);
        let ctx = app.win.egui_ctx.clone();
        ctx.set_fonts(crate::ui::snapshot::fonts());
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
        let at_rest = |app: &mut App, rest: egui::Pos2, what: &str| {
            for _ in 0..3 {
                let data = app.collect_ui_data();
                let mut actions = UiActions::default();
                let input = egui::RawInput {
                    screen_rect: Some(screen),
                    events: vec![egui::Event::PointerMoved(rest)],
                    ..Default::default()
                };
                let _ = ctx.run_ui(input, |ui| crate::ui::frame(ui, &data, &mut actions));
                assert!(actions.dialogs.set_portrait_preview.is_some(), "drawn");
                assert!(
                    !actions.reaches_past_retouch() && actions.tool.select_tool.is_none(),
                    "a frame at rest on {rest:?} ({what}) reads as a command"
                );
                app.portrait_gives_way(&mut actions);
                assert!(app.shell.portrait.is_some());
            }
        };
        // The pointer resting on the menus, the toolbar, the canvas, the
        // panels on the right and the status bar; then with the AI panel and
        // every docked panel open.
        let rests = [
            egui::pos2(120.0, 12.0),
            egui::pos2(18.0, 300.0),
            egui::pos2(600.0, 450.0),
            egui::pos2(1300.0, 300.0),
            egui::pos2(1300.0, 700.0),
            egui::pos2(700.0, 890.0),
        ];
        for panels in [false, true] {
            if panels {
                let ui = &mut app.shell.ui;
                ui.show_ai_panel = true;
                ui.show_history_panel = true;
                ui.show_info_panel = true;
                ui.show_channels_panel = true;
                ui.show_color_panel = true;
                ui.show_rulers = true;
            }
            for rest in rests {
                at_rest(&mut app, rest, if panels { "panels" } else { "plain" });
            }
        }
        // Each tool in hand, the pointer on its options bar and on the
        // canvas: none is given up for another, none sets an option.
        for tool in [
            ToolId::Brush,
            ToolId::Eraser,
            ToolId::Pencil,
            ToolId::Move,
            ToolId::Crop,
            ToolId::Zoom,
            ToolId::Hand,
            ToolId::Fill,
            ToolId::Gradient,
            ToolId::Eyedropper,
            ToolId::SelectionRect,
            ToolId::SelectionEllipse,
            ToolId::Lasso,
            ToolId::PolygonLasso,
            ToolId::SmartSelect,
            ToolId::Clone,
            ToolId::Text,
            ToolId::Shape,
            ToolId::Repair,
            ToolId::PerspectiveCrop,
            ToolId::Pen,
            ToolId::Smudge,
            ToolId::Dodge,
            ToolId::Burn,
            ToolId::Patch,
            ToolId::Node,
            ToolId::VectorBrush,
            ToolId::Arrow,
        ] {
            app.edit.tools.select(tool);
            for rest in [egui::pos2(300.0, 42.0), egui::pos2(600.0, 450.0)] {
                at_rest(&mut app, rest, tool.name());
            }
        }
        app.cancel_portrait();
    }

    #[test]
    fn a_sheet_asked_with_no_retouch_under_way_lays_out_the_photo_as_it_is() {
        use crate::core::imposition::{Paper, PhotoKind};
        let (w, h) = PhotoKind::Id3x4.cell_px();
        let mut app = app_with_blank(w, h, 600.0);
        app.shell.ui.show_portrait_dialog = true;
        let sheet = Sheet::Grid(Paper::P10x15, PhotoKind::Id3x4);
        app.finish_portrait_dialog(
            PortraitSettings::default(),
            Vec::new(),
            Some((sheet, SheetOptions::default())),
        );
        app.finish_commands(Duration::from_secs(120));
        assert!(app.shell.ui.show_portrait_dialog, "the window stays open");
        assert_eq!(app.docs.documents.len(), 2);
        assert_eq!(app.docs.active().title, "Trang 10×15 — 10 tấm 3×4");
        // Without a sheet there is nothing to apply and the dialog stays.
        let mut app = app_with_blank(w, h, 600.0);
        app.shell.ui.show_portrait_dialog = true;
        app.finish_portrait_dialog(PortraitSettings::default(), Vec::new(), None);
        assert!(app.shell.ui.show_portrait_dialog);
        assert_eq!(app.docs.documents.len(), 1);
    }

    #[test]
    fn a_sheet_does_not_wait_for_an_analysis_that_would_add_nothing() {
        use crate::core::imposition::{Paper, PhotoKind};
        let (w, h) = PhotoKind::Id3x4.cell_px();
        let sheet = Some((
            Sheet::Grid(Paper::P10x15, PhotoKind::Id3x4),
            SheetOptions::default(),
        ));
        let shown = |app: &mut App| app.collect_ui_data().dialogs.portrait_adds_nothing;
        let laid_out = |app: &App| {
            app.shell.ui.show_portrait_dialog
                && app.shell.portrait.is_none()
                && app.docs.documents.len() == 2
                && app.docs.active().title == "Trang 10×15 — 10 tấm 3×4"
        };

        // A "Chân dung" layer worked on since, double-clicked: it is
        // retouched further from nothing, so the photo is laid out at once.
        let mut app = app_with_blank(w, h, 600.0);
        app.shell.ui.show_portrait_dialog = true;
        being_found(&mut app);
        app.shell.portrait.as_mut().unwrap().restore_settings = Some(PortraitSettings::NEUTRAL);
        assert!(shown(&mut app));
        app.finish_portrait_dialog(PortraitSettings::NEUTRAL, Vec::new(), sheet);
        app.finish_commands(Duration::from_secs(120));
        assert!(laid_out(&app), "{}", app.shell.status_msg);

        // A new retouch ("Tự động làm đẹp", or the one after "Làm ảnh thẻ")
        // is waited for: the sheet is to have it.
        let mut app = app_with_blank(w, h, 600.0);
        app.shell.ui.show_portrait_dialog = true;
        being_found(&mut app);
        let session = app.shell.portrait.as_mut().unwrap();
        session.restore_settings = Some(PortraitSettings::default());
        assert!(!shown(&mut app));
        app.finish_portrait_dialog(PortraitSettings::default(), Vec::new(), sheet);
        assert!(app.shell.ui.show_portrait_dialog && app.shell.portrait.is_some());
        assert_eq!(app.docs.documents.len(), 1);
        // Its sliders taken and set to 0, it would add nothing either.
        app.portrait_restored(true, false);
        app.set_portrait_preview(PortraitSettings::NEUTRAL, Vec::new(), true, false);
        assert!(shown(&mut app));
        // One that found no face cannot add anything.
        app.set_portrait_preview(PortraitSettings::default(), Vec::new(), true, false);
        assert!(!shown(&mut app));
        app.shell.portrait.as_mut().unwrap().error = Some("no face".to_string());
        assert!(shown(&mut app));
        app.finish_portrait_dialog(PortraitSettings::default(), Vec::new(), sheet);
        app.finish_commands(Duration::from_secs(120));
        assert!(laid_out(&app), "{}", app.shell.status_msg);

        // A "Chân dung" layer as it was made, reopened: it carries the
        // preview itself, the photo under it stays hidden. The sheet is of
        // the layer.
        let mut app = app_with_blank(w, h, 600.0);
        app.shell.ui.show_portrait_dialog = true;
        let made = PortraitSettings {
            smooth: 60.0,
            ..PortraitSettings::NEUTRAL
        };
        let stack = &mut app.docs.documents[0].canvas.layer_stack;
        stack.layers[0].visible = false;
        let at = stack.add_layer(w, h);
        let layer = &mut stack.layers[at];
        layer.name = RESULT_LAYER.to_string();
        layer.tiles = TileMap::from_rgba(&[200u8, 40, 40, 255].repeat((w * h) as usize), w, h);
        let recipe = Arc::new(PortraitRecipe {
            source: stack.layers[0].id,
            source_size: (w, h),
            settings: made,
            clip: None,
            faces: Vec::new(),
            made: None,
        });
        stack.layers[at].portrait = Some(Arc::clone(&recipe));
        let result = stack.layers[at].id;
        stack.active_idx = 0;
        being_found(&mut app);
        let stack = &mut app.docs.documents[0].canvas.layer_stack;
        let tiles = stack.layers[at].tiles.clone();
        let session = app.shell.portrait.as_mut().unwrap();
        session.reopened = Some(Reopened {
            layer_id: result,
            visible: true,
            tiles,
            recipe,
        });
        session.restore_settings = Some(made);
        assert!(shown(&mut app));
        app.portrait_restored(true, false);
        app.set_portrait_preview(PortraitSettings::default(), Vec::new(), true, false);
        assert!(!shown(&mut app), "sliders moved off the layer's own");
        app.set_portrait_preview(made, Vec::new(), true, false);
        assert!(shown(&mut app));
        app.finish_portrait_dialog(made, Vec::new(), sheet);
        app.finish_commands(Duration::from_secs(120));
        assert!(laid_out(&app), "{}", app.shell.status_msg);
        let photo = &app.docs.documents[0].canvas.layer_stack.layers;
        assert!(!photo[0].visible && photo[at].visible);
        let print = &app.docs.active().canvas.layer_stack.layers[1];
        let (px, py) = (print.width / 2, print.height / 2);
        assert_eq!(print.tiles.get_pixel(px, py), (200, 40, 40, 255));
    }

    #[test]
    fn a_studio_look_lands_in_the_one_portrait_layer() {
        let Some(mut app) = app_with_photo() else {
            return;
        };
        let original = photo_pixels(&app);
        let layers_before = app.docs.documents[0].canvas.layer_stack.layers.len();
        analysed(&mut app).unwrap();
        let settings = PortraitSettings {
            look: StudioLook::Warm.index(),
            look_strength: 50.0,
            ..PortraitSettings::NEUTRAL
        };
        let faces = vec![
            true;
            app.shell
                .portrait
                .as_ref()
                .unwrap()
                .model
                .as_ref()
                .unwrap()
                .faces
                .len()
        ];
        app.apply_portrait(settings, faces).unwrap();
        let layers = &app.docs.documents[0].canvas.layer_stack.layers;
        assert_eq!(
            layers.len(),
            layers_before + 1,
            "retouch and look in one layer"
        );
        let result = layers.last().unwrap();
        assert_eq!(result.name, RESULT_LAYER);
        assert_eq!(result.opacity, 1.0);
        // Far from the face, the layer holds the photo with half the look.
        let mut expected = original[..4].to_vec();
        LookLut::new(StudioLook::Warm)
            .unwrap()
            .apply(&mut expected, 0.5);
        assert_eq!(&result.tiles.flatten()[..4], &expected[..]);
        assert_ne!(&expected[..3], &original[..3]);
    }

    #[test]
    fn corrections_recolour_the_whole_layer_before_the_look() {
        let Some(mut app) = app_with_photo() else {
            return;
        };
        let original = photo_pixels(&app);
        let model = analysed(&mut app).unwrap();
        let faces = vec![true; model.faces.len()];
        assert!(model.light.skin.is_some(), "skin was measured");
        let settings = PortraitSettings {
            fix_cast: 100.0,
            fix_warmth: 40.0,
            fix_exposure: 100.0,
            fix_haze: 60.0,
            look: StudioLook::Warm.index(),
            look_strength: 50.0,
            ..PortraitSettings::NEUTRAL
        };

        // The preview shows them over the whole photo.
        app.set_portrait_preview(settings, faces.clone(), true, false);
        wait_for_preview(&mut app);
        let shown = photo_pixels(&app);
        assert_ne!(&shown[..3], &original[..3], "far from the face too");

        // Applied: one layer, the corrections in full under half the look.
        app.apply_portrait(settings, faces).unwrap();
        let layers = &app.docs.documents[0].canvas.layer_stack.layers;
        let result = layers.last().unwrap();
        assert_eq!(result.name, RESULT_LAYER);
        let fix = correct::fix_lut(&model.light, &settings.fixes().unwrap()).unwrap();
        let mut expected = original[..4].to_vec();
        fix.apply(&mut expected, 1.0);
        LookLut::new(StudioLook::Warm)
            .unwrap()
            .apply(&mut expected, 0.5);
        assert_eq!(&result.tiles.flatten()[..4], &expected[..]);
        assert_eq!(&shown[..4], &expected[..], "as the preview showed");
        let recipe = result.portrait.clone().expect("recipe kept");
        assert_eq!(recipe.settings.fixes(), settings.fixes());
    }

    #[test]
    fn a_selection_picks_the_faces_and_bounds_the_retouch() {
        let Some(mut app) = app_with_photo() else {
            return;
        };
        let original = photo_pixels(&app);
        let (w, h) = {
            let c = &app.docs.documents[0].canvas;
            (c.width, c.height)
        };
        let whole = analysed(&mut app).unwrap();
        let (centre, extent, _) = whole.faces[0].mesh.frame();
        app.cancel_portrait();

        // Nothing but a corner far from the face: no face to retouch.
        let corner = (extent * 0.3) as u32;
        let far_x = if centre[0] > w as f32 / 2.0 {
            0
        } else {
            w - corner
        };
        let far_y = if centre[1] > h as f32 / 2.0 {
            0
        } else {
            h - corner
        };
        app.docs.documents[0].canvas.selection.select_rect(
            far_x,
            far_y,
            far_x + corner,
            far_y + corner,
        );
        let error = analysed(&mut app).err().expect("no face in the corner");
        assert!(error.contains("vùng chọn"), "{error}");
        app.cancel_portrait();

        // A box around the head: the face is found, the retouch stays inside.
        let half = (extent * 0.8) as u32;
        let (cx, cy) = (centre[0] as u32, centre[1] as u32);
        let (x0, y0) = (cx.saturating_sub(half), cy.saturating_sub(half));
        let (x1, y1) = ((cx + half).min(w), (cy + half).min(h));
        app.docs.documents[0]
            .canvas
            .selection
            .select_rect(x0, y0, x1, y1);
        let model = analysed(&mut app).unwrap();
        assert_eq!(model.faces.len(), 1);
        assert!(model.clip.is_some());
        let (status, ..) = app.portrait_dialog_state();
        assert!(status.starts_with("Trong vùng chọn"), "{status}");
        let strong = PortraitSettings {
            brighten: 100.0,
            ..PortraitSettings::default()
        };
        app.apply_portrait(strong, vec![true]).unwrap();
        let mut inside = 0;
        for y in (0..h).step_by(4) {
            for x in (0..w).step_by(4) {
                let changed = changed_at(&app, x, y);
                if x >= x0 && x < x1 && y >= y0 && y < y1 {
                    inside += changed as u32;
                } else {
                    assert!(!changed, "changed outside the selection at {x},{y}");
                }
            }
        }
        assert!(inside > 0, "the face was retouched");
        assert_eq!(photo_pixels(&app), original);
    }

    #[test]
    fn reopening_the_portrait_layer_restores_and_updates_it() {
        use crate::core::portrait::brush::MaskTarget;
        use crate::core::refine::{MaskBrushEvent, StampOp};
        let Some(mut app) = app_with_photo() else {
            return;
        };
        app.shell.ui.show_portrait_dialog = true;
        let model = analysed(&mut app).unwrap();
        let face = &model.faces[0];
        if face.hair_region.is_empty() {
            return;
        }
        let (centre, extent, _) = face.mesh.frame();
        let at = (centre[0], centre[1]);
        let r = face.hair_region;
        let k = ((at.1 as u32 - r.y) * r.w + at.0 as u32 - r.x) as usize;
        app.set_portrait_brush_target(Some(MaskTarget::Hair));
        let queue = app.docs.documents[0].canvas.mask_brush.as_mut().unwrap();
        queue.push(MaskBrushEvent::Begin(StampOp::Add));
        queue.push(MaskBrushEvent::Dabs {
            points: vec![at],
            radius: extent * 0.05,
            hardness: 1.0,
        });
        queue.push(MaskBrushEvent::End);
        app.poll_portrait_brush();
        app.set_portrait_brush_target(None);
        let first = PortraitSettings {
            hair_hue: 200.0,
            hair_tint: 100.0,
            ..PortraitSettings::NEUTRAL
        };
        let faces = vec![true; model.faces.len()];
        assert_eq!(
            app.apply_portrait(first, faces.clone()).unwrap(),
            Applied::Added
        );
        let layers = |app: &App| app.docs.documents[0].canvas.layer_stack.layers.clone();
        let undo_after_first = app.docs.documents[0].canvas.undo_count();
        let recipe = layers(&app)[1].portrait.clone().expect("recipe kept");
        assert_eq!(recipe.settings, first);
        assert_eq!(recipe.faces[0].hair.as_ref().unwrap().mask[k], 255);
        assert!(recipe.faces[0].skin.is_none());
        let first_pixels = layers(&app)[1].tiles.flatten();

        assert!(!layers(&app)[0].visible, "the photo is hidden once applied");

        // Reopened from the "Chân dung" layer (active after OK): sliders,
        // faces and the painted hair come back; the layer carries the
        // preview itself, shown, and the photo stays hidden (31/10: the
        // layer hidden meanwhile looked switched off). The analysis is the
        // one already made: no model runs again.
        let photo_before = photo_pixels(&app);
        let reanalysed = analysed(&mut app).unwrap();
        assert!(Arc::ptr_eq(&reanalysed, &model), "the analysis is reused");
        let (status, ..) = app.portrait_dialog_state();
        assert!(status.contains("dùng lại"), "{status}");
        assert!(layers(&app)[1].visible, "shown while previewing");
        assert!(!layers(&app)[0].visible, "the photo stays hidden");
        let (reopened, settings, restored) = app.portrait_restore();
        assert!(reopened);
        assert_eq!(settings, Some(first));
        assert_eq!(restored, Some(faces.clone()));
        let session = app.shell.portrait.as_ref().unwrap();
        assert_eq!(session.edits[0].hair.as_ref().unwrap()[k], 255);
        app.portrait_restored(true, true);
        assert_eq!(app.portrait_restore(), (true, None, None));
        let (status, ..) = app.portrait_dialog_state();
        assert!(status.starts_with("Chỉnh tiếp"), "{status}");
        let reddened = PortraitSettings {
            hair_tint: 40.0,
            ..first
        };
        app.set_portrait_preview(reddened, faces.clone(), true, false);
        wait_for_preview(&mut app);
        assert_ne!(
            layers(&app)[1].tiles.flatten(),
            first_pixels,
            "the preview is on the layer"
        );
        assert_eq!(photo_pixels(&app), photo_before, "and not on the photo");
        app.cancel_portrait();
        assert!(layers(&app)[1].visible, "still shown on cancel");
        assert!(!layers(&app)[0].visible, "and the photo still hidden");
        assert_eq!(layers(&app)[1].tiles.flatten(), first_pixels);
        assert_eq!(app.docs.documents[0].canvas.undo_count(), undo_after_first);

        // Hidden by hand, it does not come live by itself; reopened all the
        // same, it shows while worked on and is hidden again after.
        assert!(app.portrait_resumable());
        app.docs.documents[0].canvas.layer_stack.layers[1].visible = false;
        assert!(!app.portrait_resumable(), "one hidden by hand stays hidden");
        analysed(&mut app).unwrap();
        assert!(layers(&app)[1].visible, "shown while worked on");
        app.cancel_portrait();
        assert!(!layers(&app)[1].visible, "hidden again");
        app.docs.documents[0].canvas.layer_stack.layers[1].visible = true;

        // A double-click on its row reopens it whichever layer is active; any
        // other layer is refused.
        app.docs.documents[0].canvas.layer_stack.active_idx = 0;
        app.reopen_portrait_layer(1).unwrap();
        assert_eq!(app.docs.documents[0].canvas.layer_stack.active_idx, 1);
        assert!(app.shell.portrait.as_ref().unwrap().reopened.is_some());
        app.cancel_portrait();
        assert!(app.reopen_portrait_layer(0).is_err());

        // Reopened from the photo beneath: OK updates the layer in place.
        app.docs.documents[0].canvas.layer_stack.active_idx = 0;
        analysed(&mut app).unwrap();
        let second = PortraitSettings {
            hair_tint: 40.0,
            ..first
        };
        assert_eq!(app.apply_portrait(second, faces).unwrap(), Applied::Updated);
        let after = layers(&app);
        assert_eq!(after.len(), 2);
        assert!(after[1].visible && !after[0].visible);
        let recipe = after[1].portrait.clone().unwrap();
        assert_eq!(recipe.settings, second);
        assert_eq!(recipe.faces[0].hair.as_ref().unwrap().mask[k], 255);
        assert_ne!(after[1].tiles.flatten(), first_pixels);
        assert_eq!(
            app.docs.documents[0].canvas.undo_count(),
            undo_after_first + 1
        );
        app.docs.documents[0].canvas.undo();
        let undone = layers(&app);
        assert_eq!(undone[1].tiles.flatten(), first_pixels);
        assert_eq!(undone[1].portrait.as_ref().unwrap().settings, first);
    }

    /// 27/10: the "Chân dung" layer shown again comes live by itself
    /// (`portrait_resumable`), from the face already found even with a spot
    /// painted on the photo since. Left as it is, it gives way to anything
    /// else with no step in the history; changed, closing the window keeps
    /// the change.
    #[test]
    fn a_reopened_layer_comes_live_and_leaves_no_step_unless_changed() {
        let Some(mut app) = app_with_photo() else {
            return;
        };
        app.shell.ui.show_portrait_dialog = true;
        let model = analysed(&mut app).unwrap();
        let faces = vec![true; model.faces.len()];
        let first = PortraitSettings {
            hair_tint: 60.0,
            ..PortraitSettings::NEUTRAL
        };
        assert_eq!(
            app.apply_portrait(first, faces.clone()).unwrap(),
            Applied::Added
        );
        let undos = |app: &App| app.docs.documents[0].canvas.undo_count();
        let applied = undos(&app);
        assert!(app.portrait_resumable(), "its layer is the one picked");

        // A spot painted out on the photo since: still the same face.
        {
            let photo = &mut app.docs.documents[0].canvas.layer_stack.layers[0];
            for y in 10..16 {
                for x in 10..16 {
                    photo.tiles.set_pixel(x, y, 250, 250, 250, 255);
                }
            }
        }
        let again = analysed(&mut app).unwrap();
        assert!(Arc::ptr_eq(&again, &model), "the analysis is kept");
        assert!(!app.portrait_resumable(), "under way");
        let (reopened, settings, restored) = app.portrait_restore();
        assert!(reopened);
        let (settings, restored) = (settings.unwrap(), restored.unwrap());
        app.portrait_restored(true, true);
        app.set_portrait_preview(settings, restored.clone(), true, false);
        wait_for_preview(&mut app);

        // Another tool, another command: it is put back as it was.
        assert_eq!(app.yield_portrait(), None);
        assert!(app.shell.portrait.is_none());
        assert_eq!(undos(&app), applied, "no step in the history");
        let layers = &app.docs.documents[0].canvas.layer_stack.layers;
        assert!(layers[1].visible && !layers[0].visible);
        assert!(app.portrait_resumable());

        // Changed, then the window closed: the change stays, one step.
        analysed(&mut app).unwrap();
        app.portrait_restored(true, true);
        let second = PortraitSettings {
            hair_tint: 20.0,
            ..settings
        };
        app.set_portrait_preview(second, restored, true, false);
        wait_for_preview(&mut app);
        app.settle_portrait();
        app.close_portrait_dialog();
        assert_eq!(undos(&app), applied + 1);
        let layers = &app.docs.documents[0].canvas.layer_stack.layers;
        assert_eq!(layers[1].portrait.as_ref().unwrap().settings, second);
        assert!(!app.portrait_resumable(), "the window is closed");
    }

    #[test]
    fn brush_paints_brows_moves_the_skin_and_reopens() {
        use crate::core::portrait::brush::MaskTarget;
        use crate::core::refine::{MaskBrushEvent, StampOp};
        let Some(mut app) = app_with_photo() else {
            return;
        };
        app.shell.ui.show_portrait_dialog = true;
        let model = analysed(&mut app).unwrap();
        let face = &model.faces[0];
        let (brows, skin) = (face.brow_layers(), &face.skin);
        let (br, sr) = (brows.region(), skin.region());
        // Plain forehead skin beside a brow, well inside the brow region.
        let spot = (0..br.len())
            .filter(|&k| {
                let (x, y) = (k as u32 % br.w, k as u32 / br.w);
                x >= 8 && y >= 8 && x + 8 < br.w && y + 8 < br.h
            })
            .find(|&k| brows.area()[k] == 0 && skin.mask()[sr.index_of(br, k)] > 230)
            .expect("skin beside the brows");
        let at = (
            (br.x + spot as u32 % br.w) as f32 + 0.5,
            (br.y + spot as u32 / br.w) as f32 + 0.5,
        );
        let s = sr.index_of(br, spot);
        let analysed_skin = skin.mask()[s];
        let stroke = |app: &mut App, op: StampOp| {
            let queue = app.docs.documents[0].canvas.mask_brush.as_mut().unwrap();
            queue.push(MaskBrushEvent::Begin(op));
            queue.push(MaskBrushEvent::Dabs {
                points: vec![at],
                radius: 3.0,
                hardness: 1.0,
            });
            queue.push(MaskBrushEvent::End);
            app.poll_portrait_brush();
        };
        let settle = |app: &mut App| {
            let started = Instant::now();
            while app.shell.portrait.as_ref().is_some_and(|s| s.brush.busy()) {
                assert!(
                    started.elapsed() < crate::core::ai::MODEL_TEST_PATIENCE,
                    "skin rebuild hung"
                );
                std::thread::sleep(Duration::from_millis(10));
                app.poll_portrait_brush();
            }
        };
        let now = |app: &App| {
            let edit = &app.shell.portrait.as_ref().unwrap().edits[0];
            (
                edit.brows.as_ref().map(|b| b.area()[spot]),
                edit.skin.as_ref().map(|l| l.mask()[s]),
            )
        };

        app.set_portrait_brush_target(Some(MaskTarget::Brows));
        stroke(&mut app, StampOp::Smart);
        settle(&mut app);
        assert_eq!(now(&app), (Some(255), Some(0)), "brow in, skin out");
        app.portrait_brush_step(false);
        settle(&mut app);
        assert_eq!(now(&app), (Some(0), Some(analysed_skin)), "undo");
        app.portrait_brush_step(true);
        settle(&mut app);
        assert_eq!(now(&app), (Some(255), Some(0)), "redo");

        app.set_portrait_brush_target(None);
        let faces = vec![true; model.faces.len()];
        let darker = PortraitSettings {
            brows: 100.0,
            ..PortraitSettings::NEUTRAL
        };
        assert_eq!(app.apply_portrait(darker, faces).unwrap(), Applied::Added);
        let layers = &app.docs.documents[0].canvas.layer_stack.layers;
        let recipe = layers[1].portrait.clone().expect("recipe kept");
        assert_eq!(recipe.faces[0].brows.as_ref().unwrap().mask[spot], 255);
        assert!(recipe.faces[0].skin.is_none(), "no skin was painted");
        assert!(
            changed_at(&app, at.0 as u32, at.1 as u32),
            "the painted brow was darkened"
        );

        // Reopened: the painted brow comes back and takes the skin again.
        analysed(&mut app).unwrap();
        settle(&mut app);
        assert_eq!(now(&app), (Some(255), Some(0)), "reopened");
        app.cancel_portrait();
    }

    #[test]
    fn body_shape_analyses_bodies_on_first_use_and_narrows_the_waist() {
        let path = std::path::Path::new("tmp/anh-thu-dang/doorway_man.jpg");
        if !path.is_file()
            || crate::core::ai::face_mesh::model_path().is_none()
            || crate::core::ai::pose::model_path().is_none()
            || crate::core::ai::body_parts::model_path().is_none()
        {
            return;
        }
        crate::core::ai::take_model_test_turn();
        let image =
            image::open(path)
                .unwrap()
                .resize(900, 1350, image::imageops::FilterType::Triangle);
        let image = image.to_rgba8();
        let (w, h) = image.dimensions();
        let mut app = App::new();
        app.shell.ui.show_welcome = false;
        app.docs.documents[0].canvas = Canvas::from_rgba(image.into_raw(), w, h);
        app.shell.ui.show_portrait_dialog = true;
        let model = analysed(&mut app).unwrap();
        let faces = vec![true; model.faces.len()];
        assert!(model.bodies.get().is_none(), "not before a body slider");

        // The first body slider starts the analysis; the preview follows.
        let waist = PortraitSettings {
            body_waist: 100.0,
            ..PortraitSettings::NEUTRAL
        };
        app.set_portrait_preview(waist, faces.clone(), true, false);
        assert_eq!(
            app.portrait_body_note(),
            Some(("Đang phân tích dáng người…".to_string(), false))
        );
        let started = Instant::now();
        while model.bodies.get().is_none() || app.portrait_body_note().is_some() {
            assert!(
                started.elapsed() < crate::core::ai::MODEL_TEST_PATIENCE,
                "body analysis hung"
            );
            std::thread::sleep(Duration::from_millis(50));
            app.poll_portrait();
        }
        wait_for_preview(&mut app);
        let bodies = model.bodies.get().unwrap().as_ref().unwrap();
        let body = bodies[0].as_ref().expect("the man's body");
        let edge = body.shape.waist.expect("his waist").start;

        assert_eq!(app.apply_portrait(waist, faces).unwrap(), Applied::Added);
        assert!(
            changed_at(&app, edge[0] as u32, edge[1] as u32),
            "the waist's edge moved"
        );
        assert!(!changed_at(&app, w / 2, 2), "above the head stays");
        let layer = &app.docs.documents[0].canvas.layer_stack.layers[1];
        let recipe = layer.portrait.clone().expect("recipe kept");
        assert_eq!(recipe.settings.body_shape(), waist.body_shape());
    }

    #[test]
    fn ai_detail_is_made_on_first_use_and_lands_in_the_layer() {
        let Some(mut app) = app_with_photo() else {
            return;
        };
        if !crate::core::ai::retouch::FaceRestorer::installed() {
            return;
        }
        app.shell.ui.show_portrait_dialog = true;
        let model = analysed(&mut app).unwrap();
        let faces = vec![true; model.faces.len()];
        let made = |model: &PortraitModel| model.faces.iter().all(|f| f.ai_detail.get().is_some());
        assert!(!made(&model), "not before the slider moves");
        assert_eq!(app.portrait_detail_note(), None);

        // Without the detail the slider shows nothing yet.
        app.set_portrait_preview(PortraitSettings::NEUTRAL, faces.clone(), true, false);
        wait_for_preview(&mut app);
        let plain = photo_pixels(&app);

        // The slider leaving 0 starts the model; the preview follows.
        let detail = PortraitSettings {
            ai_detail: 100.0,
            ..PortraitSettings::NEUTRAL
        };
        app.set_portrait_preview(detail, faces.clone(), true, false);
        assert_eq!(
            app.portrait_detail_note(),
            Some(("Đang tạo chi tiết bằng AI…".to_string(), false))
        );
        let started = Instant::now();
        let busy = |app: &App| {
            app.portrait_detail_note()
                .is_some_and(|(note, _)| note.starts_with("Đang"))
        };
        while !made(&model) || busy(&app) {
            assert!(
                started.elapsed() < crate::core::ai::MODEL_TEST_PATIENCE,
                "AI detail hung"
            );
            std::thread::sleep(Duration::from_millis(50));
            app.poll_portrait();
        }
        wait_for_preview(&mut app);
        assert!(model.faces[0].ai_detail.get().unwrap().is_ok());
        assert_ne!(photo_pixels(&app), plain, "the preview gained the detail");

        assert_eq!(app.apply_portrait(detail, faces).unwrap(), Applied::Added);
        let nose = model.faces[0].mesh.points[4];
        let near =
            (-6i32..=6).any(|d| changed_at(&app, (nose[0] as i32 + d) as u32, nose[1] as u32));
        assert!(near, "the skin by the nose took the detail");
        let layer = &app.docs.documents[0].canvas.layer_stack.layers[1];
        let recipe = layer.portrait.clone().expect("recipe kept");
        assert_eq!(recipe.settings.ai_detail, 100.0);
    }

    /// A customer's phone photo, in a polo shirt, with the dialog open;
    /// `None` without the photo or the models that find a face and clothes.
    fn app_with_customer() -> Option<App> {
        let path = std::path::Path::new("tmp/anh-the/am-mau/khach_1.jpg");
        if !path.is_file()
            || crate::core::ai::face_mesh::model_path().is_none()
            || crate::core::ai::body_parts::model_path().is_none()
        {
            return None;
        }
        crate::core::ai::take_model_test_turn();
        let image = image::open(path).ok()?.to_rgba8();
        let (w, h) = image.dimensions();
        let mut app = App::new();
        app.shell.ui.show_welcome = false;
        app.docs.documents[0].canvas = Canvas::from_rgba(image.into_raw(), w, h);
        app.shell.ui.show_portrait_dialog = true;
        Some(app)
    }

    #[test]
    fn the_brush_mends_the_clothes_and_their_light_moves_only_what_is_left() {
        use crate::core::portrait::brush::MaskTarget;
        use crate::core::refine::{MaskBrushEvent, StampOp};
        let Some(mut app) = app_with_customer() else {
            return;
        };
        let model = analysed(&mut app).unwrap();
        let faces = vec![true; model.faces.len()];
        let found = |model: &PortraitModel| model.faces[0].clothes_area.get().is_some();
        app.set_portrait_preview(PortraitSettings::NEUTRAL, faces.clone(), true, false);
        assert!(!found(&model), "not before they are asked for");

        // Picking the clothes for the brush has them found.
        app.set_portrait_brush_target(Some(MaskTarget::Clothes));
        assert_eq!(
            app.portrait_clothes_note(),
            Some(("Đang tìm áo…".to_string(), false))
        );
        let started = Instant::now();
        while !found(&model)
            || app
                .portrait_clothes_note()
                .is_some_and(|n| n.0.starts_with("Đang"))
        {
            assert!(
                started.elapsed() < crate::core::ai::MODEL_TEST_PATIENCE,
                "the clothes hung"
            );
            std::thread::sleep(Duration::from_millis(50));
            app.poll_portrait();
        }
        let clothes = model.faces[0].clothes_area.get().unwrap().as_ref().unwrap();
        assert!(model.faces[0].clothes.get().is_none(), "no model drew them");
        let (r, b) = (clothes.region, clothes.bounds());
        let solid = |x: u32, y: u32| clothes.mask()[r.index_at(x, y).unwrap()] == 255;
        // A point well inside the shirt to rub out, another to keep.
        let rubbed = (b.x + b.w / 2, b.y + b.h / 2);
        let kept = (b.x + b.w / 2, b.y + b.h * 4 / 5);
        assert!(solid(rubbed.0, rubbed.1) && solid(kept.0, kept.1));
        let k = r.index_at(rubbed.0, rubbed.1).unwrap();
        let radius = model.faces[0].extent * 0.2;
        assert!((kept.1 - rubbed.1) as f32 > 2.0 * radius);

        let queue = app.docs.documents[0].canvas.mask_brush.as_mut().unwrap();
        queue.push(MaskBrushEvent::Begin(StampOp::Subtract));
        queue.push(MaskBrushEvent::Dabs {
            points: vec![(rubbed.0 as f32, rubbed.1 as f32)],
            radius,
            hardness: 1.0,
        });
        queue.push(MaskBrushEvent::End);
        app.poll_portrait_brush();
        app.set_portrait_brush_target(None);
        let session = app.shell.portrait.as_ref().unwrap();
        assert_eq!(session.edits[0].clothes.as_ref().unwrap().mask()[k], 0);

        // Darker clothes: the shirt left in the mask, not the patch rubbed
        // out of it, and not the face.
        let darker = PortraitSettings {
            clothes_brightness: -100.0,
            ..PortraitSettings::NEUTRAL
        };
        assert_eq!(
            app.apply_portrait(darker, faces.clone()).unwrap(),
            Applied::Added
        );
        assert!(changed_at(&app, kept.0, kept.1), "the shirt went darker");
        assert!(
            !changed_at(&app, rubbed.0, rubbed.1),
            "the patch is as shot"
        );
        let nose = model.faces[0].mesh.points[4];
        assert!(!changed_at(&app, nose[0] as u32, nose[1] as u32));
        let layer = &app.docs.documents[0].canvas.layer_stack.layers[1];
        let recipe = layer.portrait.clone().expect("recipe kept");
        assert_eq!(recipe.settings, darker);
        assert_eq!(recipe.faces[0].clothes.as_ref().unwrap().mask[k], 0);

        // Reopened, the painted clothes come back with the sliders.
        let again = analysed(&mut app).unwrap();
        assert!(Arc::ptr_eq(&again, &model), "the analysis is reused");
        let session = app.shell.portrait.as_ref().unwrap();
        assert_eq!(session.edits[0].clothes.as_ref().unwrap().mask()[k], 0);
        assert_eq!(app.portrait_restore().1, Some(darker));
    }

    #[test]
    fn the_neck_takes_its_detail_on_first_use_where_the_brush_leaves_it() {
        use crate::core::portrait::brush::MaskTarget;
        use crate::core::refine::{MaskBrushEvent, StampOp};
        let Some(mut app) = app_with_customer() else {
            return;
        };
        if !crate::core::ai::retouch::FaceRestorer::installed() {
            return;
        }
        let model = analysed(&mut app).unwrap();
        let faces = vec![true; model.faces.len()];
        let found = |model: &PortraitModel| model.faces[0].neck.get().is_some();
        app.set_portrait_preview(PortraitSettings::NEUTRAL, faces.clone(), true, false);
        wait_for_preview(&mut app);
        assert!(!found(&model), "not before the slider moves");
        assert_eq!(app.portrait_neck_note(), None);
        let plain = photo_pixels(&app);

        // The slider leaving 0 starts the model; the preview follows.
        let neck = PortraitSettings {
            neck: 100.0,
            ..PortraitSettings::NEUTRAL
        };
        app.set_portrait_preview(neck, faces.clone(), true, false);
        assert_eq!(
            app.portrait_neck_note(),
            Some(("Đang tìm da cổ và tạo chi tiết bằng AI…".to_string(), false))
        );
        let started = Instant::now();
        while !found(&model) || app.portrait_neck_note().is_some() {
            assert!(
                started.elapsed() < crate::core::ai::MODEL_TEST_PATIENCE,
                "the neck hung"
            );
            std::thread::sleep(Duration::from_millis(50));
            app.poll_portrait();
        }
        wait_for_preview(&mut app);
        assert_ne!(photo_pixels(&app), plain, "the preview shows the neck");
        let face = &model.faces[0];
        assert!(
            face.ai_detail.get().is_none(),
            "the face's detail is not made"
        );
        let skin_region = face.skin.region();
        let mask = face.neck.get().unwrap().as_ref().unwrap().mask(&face.skin);
        // Two points well inside the neck: one to rub out, one to keep.
        let solid: Vec<(u32, u32)> = (0..mask.len())
            .filter(|&i| mask[i] == 255)
            .map(|i| {
                (
                    skin_region.x + (i % skin_region.w as usize) as u32,
                    skin_region.y + (i / skin_region.w as usize) as u32,
                )
            })
            .collect();
        assert!(solid.len() > 2000, "a neck was found: {}", solid.len());
        let (top, bottom) = (solid[0].1, solid[solid.len() - 1].1);
        let middle_of = |row: u32| {
            let columns: Vec<u32> = solid.iter().filter(|p| p.1 == row).map(|p| p.0).collect();
            (columns[columns.len() / 2], row)
        };
        let rubbed = middle_of(top + (bottom - top) / 3);
        let kept = middle_of(top + (bottom - top) * 3 / 4);
        let radius = face.extent * 0.05;
        assert!((kept.1 - rubbed.1) as f32 > 3.0 * radius);
        let k = skin_region.index_at(rubbed.0, rubbed.1).unwrap();
        let j = skin_region.index_at(kept.0, kept.1).unwrap();
        // And one below it that the skin mask does not hold: the shirt.
        let column = middle_of(bottom).0;
        let skin_at = |y: u32| skin_region.index_at(column, y).map(|i| face.skin.mask()[i]);
        let below = (bottom..skin_region.y + skin_region.h)
            .find(|&y| skin_at(y) == Some(0))
            .expect("the skin ends above its region's end");
        let added = (column, below + (2.0 * radius) as u32);
        let a = skin_region
            .index_at(added.0, added.1)
            .expect("inside the skin's region");
        assert_eq!((face.skin.mask()[a], mask[a]), (0, 0));

        // The brush shows the neck as found, takes a patch out of it and
        // adds one the skin mask never held.
        app.set_portrait_brush_target(Some(MaskTarget::Neck));
        let queue = app.docs.documents[0].canvas.mask_brush.as_mut().unwrap();
        for (op, at) in [(StampOp::Subtract, rubbed), (StampOp::Add, added)] {
            queue.push(MaskBrushEvent::Begin(op));
            queue.push(MaskBrushEvent::Dabs {
                points: vec![(at.0 as f32, at.1 as f32)],
                radius,
                hardness: 1.0,
            });
            queue.push(MaskBrushEvent::End);
        }
        app.poll_portrait_brush();
        app.set_portrait_brush_target(None);
        let session = app.shell.portrait.as_ref().unwrap();
        let painted = session.edits[0].neck.as_ref().expect("the neck as painted");
        assert_eq!((painted[k], painted[j], painted[a]), (0, 255, 255));

        assert_eq!(
            app.apply_portrait(neck, faces.clone()).unwrap(),
            Applied::Added
        );
        let around =
            |at: (u32, u32)| (-4i32..=4).any(|d| changed_at(&app, (at.0 as i32 + d) as u32, at.1));
        assert!(around(kept), "the neck took the detail");
        assert!(
            !changed_at(&app, rubbed.0, rubbed.1),
            "the patch is as shot"
        );
        assert!(around(added), "what the brush added is neck too");
        // Not a pixel of the face moved.
        let outline: Vec<[f32; 2]> = crate::core::portrait::geometry::FACE_OVAL
            .iter()
            .map(|&p| {
                let p = face.mesh.points[p as usize];
                [p[0], p[1]]
            })
            .collect();
        let inside = |x: u32, y: u32| {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let mut hit = false;
            let mut last = outline[outline.len() - 1];
            for &point in &outline {
                if (point[1] > py) != (last[1] > py)
                    && px < (last[0] - point[0]) * (py - point[1]) / (last[1] - point[1]) + point[0]
                {
                    hit = !hit;
                }
                last = point;
            }
            hit
        };
        let r = face.region;
        let moved = (r.y..r.y + r.h)
            .flat_map(|y| (r.x..r.x + r.w).map(move |x| (x, y)))
            .filter(|&(x, y)| inside(x, y) && changed_at(&app, x, y))
            .count();
        assert_eq!(moved, 0, "the face is as shot");
        let layer = &app.docs.documents[0].canvas.layer_stack.layers[1];
        let recipe = layer.portrait.clone().expect("recipe kept");
        assert_eq!(recipe.settings, neck);
        assert_eq!(recipe.faces[0].neck.as_ref().unwrap().mask[k], 0);

        // Reopened, the painted neck comes back with the slider.
        let again = analysed(&mut app).unwrap();
        assert!(Arc::ptr_eq(&again, &model), "the analysis is reused");
        let session = app.shell.portrait.as_ref().unwrap();
        let painted = session.edits[0].neck.as_ref().expect("the neck kept");
        assert_eq!((painted[k], painted[j], painted[a]), (0, 255, 255));
        assert_eq!(app.portrait_restore().1, Some(neck));
    }

    #[test]
    fn clothes_are_drawn_on_first_use_and_the_faces_stay_as_shot() {
        let Some(mut app) = app_with_customer() else {
            return;
        };
        if !crate::core::ai::retouch::Upscaler::installed() {
            return;
        }
        let model = analysed(&mut app).unwrap();
        let faces = vec![true; model.faces.len()];
        let made = |model: &PortraitModel| model.faces.iter().all(|f| f.clothes.get().is_some());
        assert!(!made(&model), "not before the slider moves");
        assert_eq!(
            app.portrait_clothes_note(),
            Some((
                "Lần đầu kéo thanh, app tìm áo rồi làm nét vài giây.".to_string(),
                false
            ))
        );

        // The slider leaving 0 starts the search and the model.
        let sharp = PortraitSettings {
            clothes_sharpen: 100.0,
            ..PortraitSettings::NEUTRAL
        };
        app.set_portrait_preview(sharp, faces.clone(), true, false);
        assert_eq!(
            app.portrait_clothes_note(),
            Some(("Đang tìm áo và làm nét bằng AI…".to_string(), false))
        );
        let started = Instant::now();
        let busy = |app: &App| {
            app.portrait_clothes_note()
                .is_some_and(|(note, _)| note.starts_with("Đang"))
        };
        while !made(&model) || busy(&app) {
            assert!(
                started.elapsed() < crate::core::ai::MODEL_TEST_PATIENCE,
                "the clothes hung"
            );
            std::thread::sleep(Duration::from_millis(50));
            app.poll_portrait();
        }
        wait_for_preview(&mut app);
        let worn: Vec<_> = model
            .faces
            .iter()
            .filter(|face| face.clothes.get().is_some_and(|drawn| drawn.is_ok()))
            .filter_map(|face| face.clothes_area.get()?.as_ref().ok())
            .collect();
        assert!(!worn.is_empty(), "no clothes found");

        assert_eq!(app.apply_portrait(sharp, faces).unwrap(), Applied::Added);
        let redrawn = worn.iter().any(|clothes| {
            let r = clothes.region;
            (0..r.len()).step_by(7).any(|i| {
                clothes.mask()[i] == 255
                    && changed_at(&app, r.x + i as u32 % r.w, r.y + i as u32 / r.w)
            })
        });
        assert!(redrawn, "the clothes took the model's picture");
        for face in &model.faces {
            let nose = face.mesh.points[4];
            assert!(
                !changed_at(&app, nose[0] as u32, nose[1] as u32),
                "a face is as shot"
            );
        }
        let layer = &app.docs.documents[0].canvas.layer_stack.layers[1];
        let recipe = layer.portrait.clone().expect("recipe kept");
        assert_eq!(recipe.settings.clothes_sharpen, 100.0);
    }

    #[test]
    fn face_shape_warps_the_face_only_and_is_kept_in_the_recipe() {
        let Some(mut app) = app_with_photo() else {
            return;
        };
        app.shell.ui.show_portrait_dialog = true;
        let model = analysed(&mut app).unwrap();
        let points = &model.faces[0].mesh.points;
        let (jaw, mouth) = (points[172], points[61]);
        let shape = PortraitSettings {
            face_slim: 100.0,
            smile: 60.0,
            lip_fullness: -40.0,
            eye_tilt: 50.0,
            face_squeeze: 30.0,
            ..PortraitSettings::NEUTRAL
        };
        let faces = vec![true; model.faces.len()];
        assert_eq!(app.apply_portrait(shape, faces).unwrap(), Applied::Added);
        for (p, what) in [(jaw, "the jaw"), (mouth, "the mouth corner")] {
            assert!(changed_at(&app, p[0] as u32, p[1] as u32), "{what} moved");
        }
        assert!(!changed_at(&app, 0, 0), "the corner stays");
        let layer = &app.docs.documents[0].canvas.layer_stack.layers[1];
        let recipe = layer.portrait.clone().expect("recipe kept");
        assert_eq!(recipe.settings.face_shape(), shape.face_shape());
    }

    #[test]
    fn cancel_while_analysing_restores_the_photo() {
        let Some(mut app) = app_with_photo() else {
            return;
        };
        let original = photo_pixels(&app);
        let undo_before = app.docs.documents[0].canvas.undo_count();
        app.begin_portrait().unwrap();
        app.cancel_portrait();
        assert!(app.shell.portrait.is_none());
        assert_eq!(photo_pixels(&app), original);
        assert_eq!(app.docs.documents[0].canvas.undo_count(), undo_before);
    }
}
