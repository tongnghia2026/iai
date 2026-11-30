//! "Làm ảnh thẻ" as a command (`id_photo.make`): frame an ID photo from the
//! face's eye line and chin, levelled by the eyes, and cut the person out
//! onto white or blue (`core::id_photo` does the work: BiRefNet for the
//! backdrop, then the face mesh).
//!
//! What the models found is kept (in the engine) while the photo made is
//! the document's last change: asking again with another size, framing or
//! nudge undoes that photo and frames it anew from what was kept, without
//! running the models again; another backdrop under the same cut-out is a
//! fill.

use std::sync::Arc;
use std::time::Instant;

use iai_engine::{
    Apply, CmdError, Command, CommandMeta, Effect, Engine, EngineEvent, ErrorCode, Job, JobCtx,
    Plan, Session, Validate,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::impose::{BackdropColour, PhotoSize};
use crate::core::id_photo::{self, Analysis, IdPhotoOptions, IdPhotoPlan, Nudge};
use crate::core::imposition::{Backdrop, PhotoKind};
use crate::core::portrait::Clip;
use crate::core::select_subject::SelectSubjectModel;

const SEGMENT_MODEL: SelectSubjectModel = SelectSubjectModel::BiRefNetTiny;

/// The photo an ID photo is made from, as it was before.
#[derive(Clone)]
struct Source {
    pixels: Arc<Vec<u8>>,
    size: (u32, u32),
    clip: Option<Clip>,
}

/// The ID photo a document holds, kept to frame it again.
struct Kept {
    doc: u32,
    source: Source,
    found: Arc<Analysis>,
    options: IdPhotoOptions,
    nudge: Nudge,
    /// How many times the crop was enlarged to the print's pixels.
    enlarged: f32,
    /// History entries it took (the photo, then each change of backdrop),
    /// and the history's revision after the last of them.
    steps: usize,
    revision: u64,
    /// What the retouch made with the photo found of its face, when it made
    /// one.
    retouch_model: Option<Arc<crate::core::portrait::PortraitModel>>,
}

/// What the engine keeps between calls of this command: the photos made
/// lately, one a document, the newest first. Photos are made on several
/// tabs in turn; each can still be framed again without the models.
#[derive(Default)]
struct Stash(Vec<Kept>);

/// How many documents' photos are kept to frame again.
const KEPT_PHOTOS: usize = 8;

impl Stash {
    /// `doc`'s photo, out of the stash.
    fn take(&mut self, doc: u32) -> Option<Kept> {
        let at = self.0.iter().position(|k| k.doc == doc)?;
        Some(self.0.remove(at))
    }
}

/// Keep `k` as its document's photo, the newest.
fn keep(s: &mut Session<'_>, k: Kept) {
    let mut stash = s.stash_take::<Stash>().unwrap_or_default();
    stash.0.retain(|old| old.doc != k.doc);
    stash.0.insert(0, k);
    stash.0.truncate(KEPT_PHOTOS);
    s.stash_put(stash);
}

/// What the window may know of the ID photo document `doc` holds, when it
/// still is the photo made (its history has not moved since).
#[derive(Clone, Copy, Debug)]
pub struct KeptInfo {
    pub options: IdPhotoOptions,
    pub nudge: Nudge,
    /// The person was cut out (a mask was found), so another backdrop or
    /// framing needs no model.
    pub masked: bool,
    pub enlarged: f32,
}

pub fn kept(engine: &Engine, doc: u32, history_revision: u64) -> Option<KeptInfo> {
    let kept = engine.stash::<Stash>()?.0.iter().find(|k| k.doc == doc)?;
    (kept.revision == history_revision).then(|| KeptInfo {
        options: kept.options,
        nudge: kept.nudge,
        masked: kept.found.person.is_some(),
        enlarged: kept.enlarged,
    })
}

/// What the retouch made with the ID photo document `doc` holds found of
/// the face, while that photo is still its last change: the window's sliders
/// take it instead of analysing the photo again.
pub fn kept_retouch_model(
    engine: &Engine,
    doc: u32,
    history_revision: u64,
) -> Option<Arc<crate::core::portrait::PortraitModel>> {
    let kept = engine.stash::<Stash>()?.0.iter().find(|k| k.doc == doc)?;
    (kept.revision == history_revision)
        .then(|| kept.retouch_model.clone())
        .flatten()
}

/// Forget what was kept (the panel was closed).
pub fn forget(engine: &mut Engine) {
    engine.stash_clear::<Stash>();
}

/// The person's correction of the framing the app chose.
#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NudgeParams {
    /// How far the person moves right in the picture, as a share of its height.
    #[serde(default)]
    #[schemars(range(min = -0.5, max = 0.5))]
    pub right: f32,
    /// How far the person moves down, as a share of the picture's height.
    #[serde(default)]
    #[schemars(range(min = -0.5, max = 0.5))]
    pub down: f32,
    /// Turn clockwise, in degrees.
    #[serde(default)]
    #[schemars(range(min = -45.0, max = 45.0))]
    pub turn: f32,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct IdPhotoParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The print: "3x4" (cut 2.8×3.8 cm, as shops do), "2x3", "4x6",
    /// "33x48" (3.3×4.8 cm), "35x45" (3.5×4.5 cm) or "5x5".
    #[serde(default = "size_3x4")]
    pub size: PhotoSize,
    /// What the cut-out person is laid on.
    #[serde(default = "white")]
    pub backdrop: BackdropColour,
    /// Frame the face for the print (crop, levelled).
    #[serde(default = "yes")]
    pub crop: bool,
    /// Cut the person out and lay them on `backdrop`.
    #[serde(default = "yes")]
    pub cut_out: bool,
    /// How much wider than the reference framing, 0 to 0.4 (0.1 = 10 %).
    #[serde(default = "widen")]
    #[schemars(range(min = 0.0, max = 0.4))]
    pub widen: f32,
    /// Level the eyes.
    #[serde(default = "yes")]
    pub straighten: bool,
    #[serde(default)]
    pub nudge: NudgeParams,
    /// The portrait retouch laid on the photo made, as a "Chân dung" layer:
    /// smoothing, blemishes, light, sharpening (the sliders of the AI window,
    /// as they are saved). Agents and scripts get the usual retouch when it is
    /// left out; the window sends its own sliders.
    #[schemars(with = "Option<serde_json::Value>")]
    pub retouch: Option<crate::core::portrait::PortraitSettings>,
}

fn size_3x4() -> PhotoSize {
    PhotoSize::Id3x4
}

fn white() -> BackdropColour {
    BackdropColour::White
}

fn yes() -> bool {
    true
}

fn widen() -> f32 {
    id_photo::DEFAULT_WIDEN
}

impl Validate for IdPhotoParams {
    fn validate(&self) -> Result<(), CmdError> {
        if !self.crop && !self.cut_out {
            return Err(CmdError::bad_param("crop", "crop, cutOut or both"));
        }
        Ok(())
    }
}

impl IdPhotoParams {
    fn options(&self) -> IdPhotoOptions {
        IdPhotoOptions {
            crop: self.crop,
            size: self.size.core(),
            widen: self.widen,
            straighten: self.straighten,
            cut_out: self.cut_out,
            backdrop: self.backdrop.core(),
        }
    }

    fn nudge(&self) -> Nudge {
        Nudge {
            right: self.nudge.right,
            down: self.nudge.down,
            turn: self.nudge.turn,
        }
    }
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct IdPhotoMade {
    pub doc: u32,
    pub width_px: u32,
    pub height_px: u32,
    /// The resolution at which it prints at its size in centimetres.
    pub dpi: f32,
    pub cropped: bool,
    pub cut_out: bool,
    /// Remarks: several faces, too little room, no shoulders…
    pub notes: Vec<String>,
    /// How many times the crop was enlarged to the print's pixels (above 1:
    /// the photo was small for this print).
    pub enlarged: f32,
    /// The photo was framed again from what the models found before.
    pub again: bool,
    /// Only the backdrop was changed.
    pub recoloured: bool,
    /// What the status line says.
    pub message: String,
}

static MAKE: CommandMeta = CommandMeta {
    id: "id_photo.make",
    label_vi: "Làm ảnh thẻ",
    label_en: "Make ID Photo",
    doc: "Make an ID photo of a portrait: crop it for a 3x4 (2.8×3.8 cm), 2x3 or 4x6 cm print \
          from the eye line and chin, level the eyes, and cut the person out onto white or \
          ID-photo blue (#0090FF), with the local AI models (no network). Asked again with \
          another size, framing (`nudge`) or backdrop, it reframes from what it found without \
          running the models. Then lay it out with `print.impose_sheet`.",
    effects: &[Effect::Edit, Effect::LocalAi],
    featured: true,
};

pub struct MakeIdPhoto;

fn not_enabled(en: impl Into<String>, vi: impl Into<String>) -> CmdError {
    CmdError::new(ErrorCode::NotEnabled, en).vi(vi)
}

/// "2,8×3,8 cm".
pub fn centimetres(size: PhotoKind) -> String {
    let (w, h) = size.cell_cm();
    let side = |v: f32| format!("{v:.1}").replace(".0", "").replace('.', ",");
    format!("{}×{} cm", side(w), side(h))
}

pub(crate) fn backdrop_name(backdrop: Backdrop) -> &'static str {
    match backdrop {
        Backdrop::White => "trắng",
        Backdrop::Blue => "xanh",
    }
}

/// What the document shows, and its selection, as the photo's source.
fn source_of(canvas: &mut crate::core::canvas::Canvas) -> Result<Source, CmdError> {
    if canvas.is_cmyk() {
        return Err(not_enabled(
            "CMYK photos are not supported",
            "chưa hỗ trợ ảnh CMYK",
        ));
    }
    canvas.selection.refresh_bbox();
    let (w, h) = (canvas.width, canvas.height);
    let clip = if canvas.selection.active {
        Some(
            crate::core::portrait::selection_clip(&canvas.selection, (0, 0), w, h).ok_or_else(
                || {
                    not_enabled(
                        "the selection lies outside the photo",
                        "vùng chọn nằm ngoài ảnh",
                    )
                },
            )?,
        )
    } else {
        None
    };
    canvas.ensure_pixels();
    let pixels = canvas.pixels.clone();
    if pixels.len() != w as usize * h as usize * 4 {
        return Err(not_enabled("the photo is too large", "ảnh không hợp lệ"));
    }
    Ok(Source {
        pixels: Arc::new(pixels),
        size: (w, h),
        clip,
    })
}

fn current(s: &Session<'_>, doc: u32) -> Result<(u32, u32, f32), CmdError> {
    let c = s.canvas(Some(doc))?;
    Ok((c.width, c.height, c.metadata.resolution_ppi))
}

impl Command for MakeIdPhoto {
    type Params = IdPhotoParams;
    type Output = IdPhotoMade;

    fn meta(&self) -> &'static CommandMeta {
        &MAKE
    }

    fn plan(&self, s: &mut Session<'_>, p: IdPhotoParams) -> Result<Plan<IdPhotoMade>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        let (options, nudge) = (p.options(), p.nudge());
        let revision = s.canvas(Some(doc))?.history_revision();
        // This document's photo comes out of the stash; the others' stay.
        let mut stash = s.stash_take::<Stash>().unwrap_or_default();
        let kept = stash.take(doc).filter(|k| k.revision == revision);
        s.stash_put(stash);

        let mut again = None;
        if let Some(mut k) = kept {
            if (options, nudge) == (k.options, k.nudge) {
                let (width_px, height_px, dpi) = current(s, doc)?;
                let made = IdPhotoMade {
                    doc,
                    width_px,
                    height_px,
                    dpi,
                    cropped: k.options.crop,
                    cut_out: k.found.person.is_some(),
                    notes: Vec::new(),
                    enlarged: k.enlarged,
                    again: true,
                    recoloured: false,
                    message: "Ảnh thẻ đã như vậy".to_string(),
                };
                keep(s, k);
                return Ok(Plan::Done(made));
            }
            // Another backdrop under the same cut-out is only a fill.
            let recoloured = IdPhotoOptions {
                backdrop: options.backdrop,
                ..k.options
            };
            if k.options.cut_out && recoloured == options && nudge == k.nudge {
                let canvas = s.canvas_mut(Some(doc))?;
                let changed = id_photo::set_backdrop(canvas, options.backdrop);
                k.options.backdrop = options.backdrop;
                k.steps += changed as usize;
                k.revision = canvas.history_revision();
                let enlarged = k.enlarged;
                keep(s, k);
                let message = format!("Đã đổi sang nền {}", backdrop_name(options.backdrop));
                if changed {
                    s.emit(EngineEvent::Structure { doc });
                    s.notice(message.clone(), "Backdrop changed");
                }
                let (width_px, height_px, dpi) = current(s, doc)?;
                return Ok(Plan::Done(IdPhotoMade {
                    doc,
                    width_px,
                    height_px,
                    dpi,
                    cropped: options.crop,
                    cut_out: true,
                    notes: Vec::new(),
                    enlarged,
                    again: true,
                    recoloured: true,
                    message,
                }));
            }
            again = Some(k);
        }

        let kept = again;
        let masked = kept.as_ref().is_some_and(|k| k.found.person.is_some());
        if options.cut_out && !masked && !SEGMENT_MODEL.is_installed() {
            return Err(iai_engine::cmds::ai::model_missing(SEGMENT_MODEL));
        }
        let (source, found, again) = match kept {
            Some(k) => (k.source.clone(), Some(Arc::clone(&k.found)), Some(k)),
            None => (source_of(s.canvas_mut(Some(doc))?)?, None, None),
        };
        // A photo that kept its background was analysed without a mask.
        let found = found.filter(|f| f.person.is_some() || !options.cut_out);
        let retouch = p.retouch.or_else(|| {
            matches!(
                s.source(),
                iai_engine::Source::Agent | iai_engine::Source::Cli
            )
            .then(crate::core::portrait::PortraitSettings::default)
        });
        Ok(Plan::Job(Job {
            doc: Some(doc),
            label_vi: "Đang làm ảnh thẻ".into(),
            work: Box::new(move |cx: &JobCtx| {
                let made = work(cx, &source, found, options, nudge, retouch)?;
                cx.check_cancelled()?;
                Ok(Box::new(move |s: &mut Session<'_>| {
                    apply(s, doc, source, again, options, nudge, made)
                }) as Apply<IdPhotoMade>)
            }),
        }))
    }
}

/// Run the models (unless what they found is given) and frame the photo.
fn work(
    cx: &JobCtx,
    source: &Source,
    found: Option<Arc<Analysis>>,
    options: IdPhotoOptions,
    nudge: Nudge,
    retouch: Option<crate::core::portrait::PortraitSettings>,
) -> Result<
    (
        IdPhotoPlan,
        Arc<Analysis>,
        Option<id_photo::PreparedRetouch>,
    ),
    CmdError,
> {
    let report = |line: String| cx.progress(0.5, line);
    let mut segment = |px: &[u8], sw: u32, sh: u32| {
        crate::core::select_subject::segment_kept(SEGMENT_MODEL, px, sw, sh, &|| {})
            .map(|(mask, _)| mask)
    };
    let (w, h) = source.size;
    let fail = |e: String| CmdError::new(ErrorCode::NotEnabled, e.clone()).vi(e);
    let found = match found {
        Some(found) => found,
        None => Arc::new(
            id_photo::analyse(
                &source.pixels,
                w,
                h,
                source.clip.as_ref(),
                options.cut_out,
                &mut segment,
                &report,
            )
            .map_err(fail)?,
        ),
    };
    let plan = id_photo::plan(&source.pixels, &found, &options, nudge, &report).map_err(fail)?;
    let retouched = if let Some(settings) = retouch {
        let enlarged = plan.frame.as_ref().map_or(1.0, |frame| {
            id_photo::print_px(plan.size).0 as f32 / frame.width.max(1.0)
        });
        let mut temp = crate::core::canvas::Canvas::from_rgba((*source.pixels).clone(), w, h);
        if id_photo::apply(&mut temp, plan.clone()).is_ok() {
            let active = temp.layer_stack.active_idx;
            temp.layer_stack.layers.get(active).and_then(|layer| {
                let (lw, lh) = (layer.width, layer.height);
                let rgba = layer.flatten_tiles();
                id_photo::prepare_retouch(&rgba, lw, lh, &settings, enlarged, &report)
            })
        } else {
            None
        }
    } else {
        None
    };
    Ok((plan, found, retouched))
}

fn apply(
    s: &mut Session<'_>,
    doc: u32,
    source: Source,
    again: Option<Kept>,
    options: IdPhotoOptions,
    nudge: Nudge,
    (plan, found, retouched): (
        IdPhotoPlan,
        Arc<Analysis>,
        Option<id_photo::PreparedRetouch>,
    ),
) -> Result<IdPhotoMade, CmdError> {
    let canvas = s
        .canvas_mut(Some(doc))
        .map_err(|_| not_enabled("the photo's tab was closed", "tab ảnh đã đóng"))?;
    let was_again = again.is_some();
    if let Some(k) = again {
        if k.revision != canvas.history_revision() {
            return Err(not_enabled(
                "the photo changed since the ID photo was made; make it again",
                "ảnh đã đổi từ lúc làm ảnh thẻ — bấm Làm ảnh thẻ tự động lại",
            ));
        }
        for _ in 0..k.steps {
            canvas.undo();
        }
    }
    if (canvas.width, canvas.height) != source.size {
        return Err(not_enabled(
            "the photo changed size while it was being made; run it again",
            "kích thước ảnh đã đổi trong lúc chạy — bấm chạy lại",
        ));
    }
    let cropped = plan.frame.is_some();
    let cut_out = plan.cutout.is_some();
    let notes = plan.notes.clone();
    let enlarged = plan.frame.as_ref().map_or(1.0, |frame| {
        id_photo::print_px(plan.size).0 as f32 / frame.width.max(1.0)
    });
    let began = Instant::now();
    id_photo::apply(canvas, plan).map_err(|e| not_enabled(e.clone(), e))?;
    // What the retouch found of the face is kept for the window: its sliders
    // come live on this photo without analysing it again.
    let retouch_model = retouched
        .as_ref()
        .map(|prepared| Arc::clone(&prepared.model));
    let retouch_applied =
        retouched.is_some_and(|prepared| id_photo::apply_retouch(canvas, prepared));
    let retouch_model = retouch_model.filter(|_| retouch_applied);
    let took = began.elapsed();
    if took.as_millis() >= 30 {
        crate::diag::note(
            "perf",
            &format!("id photo applied in {} ms", took.as_millis()),
        );
    }
    let revision = canvas.history_revision();
    let (width_px, height_px, dpi) = (canvas.width, canvas.height, canvas.metadata.resolution_ppi);
    keep(
        s,
        Kept {
            doc,
            source,
            found,
            options,
            nudge,
            enlarged,
            steps: 1 + usize::from(retouch_applied),
            revision,
            retouch_model,
        },
    );
    // As after a Crop commit: everything is drawn again.
    s.emit(EngineEvent::Structure { doc });
    s.emit(EngineEvent::Selection { doc });

    let mut message = if cropped {
        let (w, h) = id_photo::print_px(options.size);
        format!(
            "Làm ảnh thẻ xong: {}, {w}×{h} px",
            centimetres(options.size)
        )
    } else {
        "Làm ảnh thẻ xong".to_string()
    };
    if cut_out {
        message.push_str(&format!(", nền {}", backdrop_name(options.backdrop)));
    }
    if !notes.is_empty() {
        message.push_str(" — ");
        message.push_str(&notes.join("; "));
    }
    s.notice(message.clone(), "ID photo made");
    Ok(IdPhotoMade {
        doc,
        width_px,
        height_px,
        dpi,
        cropped,
        cut_out,
        notes,
        enlarged,
        again: was_again,
        recoloured: false,
        message,
    })
}
