//! Cutting a card of a print sheet again from its photo (`print.card_fix`):
//! with other corners, or turned another way, in its place on the page.

use std::sync::Arc;

use iai_doc::cut_source::CutSource;
use iai_engine::{
    Apply, CmdError, Command, CommandMeta, Effect, ErrorCode, Job, Plan, Session, Validate,
};
use iai_history::command::LayerStructureCommand;
use iai_history::gateway::ChangeKind;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::card_sheet::{CARD_MM, DOUBTFUL, px, read, turned};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CardFixParams {
    pub doc: Option<u32>,
    /// The card's layer, on the page shown.
    pub layer: u32,
    /// The card's corners `[x, y]` in its photo: top-left, top-right,
    /// bottom-right, bottom-left of the card as it reads. Left out, they
    /// stay as they were.
    #[schemars(length(min = 4, max = 4))]
    pub corners: Option<Vec<[f32; 2]>>,
    /// Turn it clockwise from how it is now: 0, 90, 180 or 270. It is cut
    /// again from the photo with its corners taken round, so a card taken
    /// the wrong way round (its short side across, squeezed) comes out of
    /// its shape, lying down as a card on the page does.
    #[serde(default)]
    pub turn_by: u32,
}

impl Validate for CardFixParams {
    fn validate(&self) -> Result<(), CmdError> {
        if self.corners.as_ref().is_some_and(|c| c.len() != 4) {
            return Err(CmdError::bad_param("corners", "four [x, y] corners"));
        }
        if !self.turn_by.is_multiple_of(90) || self.turn_by >= 360 {
            return Err(CmdError::bad_param("turnBy", "0, 90, 180 or 270"));
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CardFixed {
    pub doc: u32,
    pub layer: u32,
    /// Top-left, top-right, bottom-right, bottom-left, in the photo.
    pub corners: Vec<[f32; 2]>,
    /// Turned clockwise after laying it flat.
    pub turn: u32,
}

static CARD_FIX: CommandMeta = CommandMeta {
    id: "print.card_fix",
    label_vi: "Sửa thẻ căn cước",
    label_en: "Fix ID Card",
    doc: "Cut a card of a `print.card_sheet` page again from the photo it was cut from: with \
          other corners (as they lie in the photo, the card's top-left first), or turned by \
          quarter turns (its corners taken round: a card cut sideways and squeezed comes out \
          right). It stays where it is on the page, lying down, no longer marked as worth a \
          look. One undo step.",
    effects: &[Effect::Edit, Effect::ReadFiles],
    featured: false,
};

pub struct CardFix;

/// The card's layer on the page shown, and what it was cut with.
fn source(s: &mut Session<'_>, doc: u32, layer: u32) -> Result<Arc<CutSource>, CmdError> {
    s.canvas(Some(doc))?
        .layer_stack
        .layers
        .iter()
        .find(|l| l.id == layer)
        .and_then(|l| l.cut.clone())
        .ok_or_else(|| {
            CmdError::new(
                ErrorCode::NotFound,
                format!("layer {layer} is no card cut from a photo on the page shown"),
            )
            .vi("Lớp này không phải thẻ cắt từ ảnh")
        })
}

impl Command for CardFix {
    type Params = CardFixParams;
    type Output = CardFixed;

    fn meta(&self) -> &'static CommandMeta {
        &CARD_FIX
    }

    fn plan(&self, s: &mut Session<'_>, p: CardFixParams) -> Result<Plan<CardFixed>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        let was = source(s, doc, p.layer)?;
        if was.kind == super::id_photo_batch::ID_PHOTO {
            return Err(CmdError::new(
                ErrorCode::NotEnabled,
                "an ID photo print is put back with `print.photo_put`",
            )
            .vi("Ảnh thẻ được sửa bằng «Sửa ảnh thẻ này…»"));
        }
        let mut corners = match &p.corners {
            Some(c) => [0, 1, 2, 3].map(|i| c.get(i).map_or((0.0, 0.0), |q| (q[0], q[1]))),
            None => was.corners,
        };
        // A quarter turn clockwise: the corner that was at the bottom-left
        // comes to the top-left.
        for _ in 0..p.turn_by / 90 {
            corners = [corners[3], corners[0], corners[1], corners[2]];
        }
        let cut = CutSource {
            corners,
            doubtful: false,
            ..(*was).clone()
        };
        let layer = p.layer;
        Ok(Plan::Job(Job {
            doc: Some(doc),
            label_vi: "Đang cắt lại thẻ".into(),
            work: Box::new(move |cx| {
                cx.progress(0.2, "Đang đọc ảnh gốc…");
                let mut photo = read(&cut.path)?;
                let (card_w, card_h) = (px(CARD_MM.0), px(CARD_MM.1));
                if !photo.crop_perspective(cut.corners, card_w, card_h, true) {
                    return Err(CmdError::new(
                        ErrorCode::NotEnabled,
                        "the corners make no card shape",
                    )
                    .vi("Bốn góc không tạo thành hình thẻ"));
                }
                let image = image::RgbaImage::from_raw(card_w, card_h, photo.flatten_for_export())
                    .ok_or_else(|| CmdError::internal("empty card"))?;
                let image = turned(image, cut.turn);
                Ok(
                    Box::new(move |s: &mut Session<'_>| put(s, doc, layer, image, cut))
                        as Apply<CardFixed>,
                )
            }),
        }))
    }
}

/// `image` in place of the card on layer `layer`, about the same middle,
/// as one undo step.
fn put(
    s: &mut Session<'_>,
    doc: u32,
    layer: u32,
    image: image::RgbaImage,
    cut: CutSource,
) -> Result<CardFixed, CmdError> {
    // The page shown may have changed while the photo was read.
    if source(s, doc, layer)?.path != cut.path {
        return Err(CmdError::new(
            ErrorCode::NotFound,
            "the page shown is not the card's any more",
        )
        .vi("Trang đang hiện không còn là trang của thẻ này"));
    }
    let canvas = s.canvas_mut(Some(doc))?;
    let (w, h) = (canvas.width, canvas.height);
    let mut step =
        LayerStructureCommand::capture_before("Sửa thẻ căn cước", &canvas.layer_stack, w, h);
    let Some(target) = canvas.layer_stack.layers.iter_mut().find(|l| l.id == layer) else {
        return Err(CmdError::internal("the card's layer went"));
    };
    let (iw, ih) = image.dimensions();
    let middle = (
        target.offset.0 + target.width as i32 / 2,
        target.offset.1 + target.height as i32 / 2,
    );
    target.tiles = iai_raster::tile::TileMap::from_rgba(image.as_raw(), iw, ih);
    target.width = iw;
    target.height = ih;
    target.offset = (middle.0 - iw as i32 / 2, middle.1 - ih as i32 / 2);
    if let Some(name) = target.name.strip_suffix(DOUBTFUL) {
        target.name = name.to_string();
    }
    let answer = CardFixed {
        doc,
        layer,
        corners: cut.corners.iter().map(|&(x, y)| [x, y]).collect(),
        turn: cut.turn,
    };
    target.cut = Some(Arc::new(cut));
    step.capture_after(&canvas.layer_stack, w, h);
    canvas.record_as(Box::new(step), ChangeKind::LayerStructure);
    canvas.layer_revision = canvas.layer_revision.saturating_add(1);
    canvas.flatten_full();
    s.notice("Đã sửa thẻ", "ID card fixed");
    Ok(answer)
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CardSourceParams {
    pub doc: Option<u32>,
    /// The card's layer, on the page shown.
    pub layer: u32,
}

impl Validate for CardSourceParams {}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CardSourceAnswer {
    pub doc: u32,
    /// The page it is on: 0 is the first.
    pub page: usize,
    pub layer: u32,
    /// The photo it was cut from.
    pub path: String,
    /// Top-left, top-right, bottom-right, bottom-left of the card as it
    /// reads, in the photo.
    pub corners: Vec<[f32; 2]>,
    pub turn: u32,
    /// `front-2021`, `back-2021`, `front-2024`, `back-2024`; empty when not
    /// recognised.
    pub kind: String,
    /// Marked as worth a look.
    pub doubtful: bool,
}

static CARD_SOURCE: CommandMeta = CommandMeta {
    id: "print.card_source",
    label_vi: "Ảnh gốc của thẻ",
    label_en: "ID Card Source",
    doc: "The photo a card of a `print.card_sheet` page was cut from, and its corners there: \
          what `print.card_fix` starts from.",
    effects: &[Effect::Query],
    featured: false,
};

pub struct CardSourceCmd;

impl Command for CardSourceCmd {
    type Params = CardSourceParams;
    type Output = CardSourceAnswer;

    fn meta(&self) -> &'static CommandMeta {
        &CARD_SOURCE
    }

    fn plan(
        &self,
        s: &mut Session<'_>,
        p: CardSourceParams,
    ) -> Result<Plan<CardSourceAnswer>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        let cut = source(s, doc, p.layer)?;
        let page = s.document(Some(doc))?.active_artboard;
        Ok(Plan::Done(CardSourceAnswer {
            doc,
            page,
            layer: p.layer,
            path: cut.path.clone(),
            corners: cut.corners.iter().map(|&(x, y)| [x, y]).collect(),
            turn: cut.turn,
            kind: cut.kind.clone(),
            doubtful: cut.doubtful,
        }))
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct NextDoubtfulParams {
    pub doc: Option<u32>,
}

impl Validate for NextDoubtfulParams {}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NextDoubtful {
    pub doc: u32,
    /// The page now shown, and the card on it picked; none when no card is
    /// marked as worth a look.
    pub page: Option<usize>,
    pub layer: Option<u32>,
    /// Cards marked as worth a look in the whole document.
    pub left: usize,
}

static CARD_NEXT: CommandMeta = CommandMeta {
    id: "print.card_next",
    label_vi: "Tới thẻ cần xem tiếp theo",
    label_en: "Next Card To Check",
    doc: "Show the next card of a `print.card_sheet` document marked as worth a look, after \
          the card picked, going on to the following pages and round to the first: its page \
          shown and its layer picked.",
    effects: &[Effect::Query],
    featured: false,
};

pub struct CardNext;

impl Command for CardNext {
    type Params = NextDoubtfulParams;
    type Output = NextDoubtful;

    fn meta(&self) -> &'static CommandMeta {
        &CARD_NEXT
    }

    fn plan(
        &self,
        s: &mut Session<'_>,
        p: NextDoubtfulParams,
    ) -> Result<Plan<NextDoubtful>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        let d = s.document_mut(Some(doc))?;
        let here = d.active_artboard;
        // The cards worth a look, page by page, in the order of their layers.
        let marked: Vec<(usize, usize, u32)> = d
            .all_page_canvases()
            .iter()
            .enumerate()
            .flat_map(|(page, c)| {
                c.layer_stack
                    .layers
                    .iter()
                    .enumerate()
                    .filter(|(_, l)| l.cut.as_ref().is_some_and(|c| c.doubtful))
                    .map(move |(i, l)| (page, i, l.id))
                    .collect::<Vec<_>>()
            })
            .collect();
        let picked = d.canvas.layer_stack.active_idx;
        let next = marked
            .iter()
            .find(|&&(page, i, _)| (page, i) > (here, picked))
            .or_else(|| marked.first())
            .copied();
        let left = marked.len();
        let Some((page, index, layer)) = next else {
            s.notice("Không còn thẻ nào cần xem", "No card left to check");
            return Ok(Plan::Done(NextDoubtful {
                doc,
                page: None,
                layer: None,
                left,
            }));
        };
        if page != here {
            d.switch_page(page);
        }
        let stack = &mut d.canvas.layer_stack;
        for (i, l) in stack.layers.iter_mut().enumerate() {
            l.selected = i == index;
        }
        stack.active_idx = index;
        d.canvas.layer_revision = d.canvas.layer_revision.saturating_add(1);
        s.emit(iai_engine::EngineEvent::PageShown { doc });
        s.notice(
            format!("Thẻ cần xem: trang {} — còn {left} thẻ", page + 1),
            format!("Card to check: page {}", page + 1),
        );
        Ok(Plan::Done(NextDoubtful {
            doc,
            page: Some(page),
            layer: Some(layer),
            left,
        }))
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PhotoPutParams {
    /// The ID photo sheet (`id_photo.batch`); the one shown when left out.
    pub doc: Option<u32>,
    /// A print of the person, on the page shown.
    pub layer: u32,
    /// The document holding the photo as it should now be (the person's
    /// photo, fixed): flattened, it goes into every print of them.
    pub from: u32,
}

impl Validate for PhotoPutParams {}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PhotoPut {
    pub doc: u32,
    /// Prints of the person changed, on every page.
    pub prints: usize,
}

static PHOTO_PUT: CommandMeta = CommandMeta {
    id: "print.photo_put",
    label_vi: "Thay ảnh thẻ vào tờ in",
    label_en: "Put ID Photo Back",
    doc: "Put a fixed ID photo back into an `id_photo.batch` sheet: the document `from`, \
          flattened, fitted to the photo of every print of the person `layer` is a print of, \
          on every page, cutting marks kept. One undo step a page.",
    effects: &[Effect::Edit],
    featured: false,
};

pub struct PhotoPutCmd;

impl Command for PhotoPutCmd {
    type Params = PhotoPutParams;
    type Output = PhotoPut;

    fn meta(&self) -> &'static CommandMeta {
        &PHOTO_PUT
    }

    fn plan(&self, s: &mut Session<'_>, p: PhotoPutParams) -> Result<Plan<PhotoPut>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        let person = source(s, doc, p.layer)?;
        if person.kind != super::id_photo_batch::ID_PHOTO {
            return Err(CmdError::new(
                ErrorCode::NotFound,
                format!("layer {} is no print of an ID photo sheet", p.layer),
            )
            .vi("Lớp này không phải ảnh thẻ trên tờ in"));
        }
        let from = s.canvas(Some(p.from))?;
        let photo = image::RgbaImage::from_raw(from.width, from.height, from.flatten_for_export())
            .ok_or_else(|| CmdError::internal("empty photo"))?;
        let d = s.document_mut(Some(doc))?;
        let mut prints = 0;
        for canvas in std::iter::once(&mut d.canvas).chain(d.pages.iter_mut().flatten()) {
            let theirs: Vec<usize> = canvas
                .layer_stack
                .layers
                .iter()
                .enumerate()
                .filter(|(_, l)| {
                    l.cut
                        .as_ref()
                        .is_some_and(|c| c.kind == person.kind && c.path == person.path)
                })
                .map(|(i, _)| i)
                .collect();
            if theirs.is_empty() {
                continue;
            }
            let (w, h) = (canvas.width, canvas.height);
            let mut step =
                LayerStructureCommand::capture_before("Thay ảnh thẻ", &canvas.layer_stack, w, h);
            for i in theirs {
                if let Some(layer) = canvas.layer_stack.layers.get_mut(i) {
                    put_photo(layer, &photo);
                    prints += 1;
                }
            }
            step.capture_after(&canvas.layer_stack, w, h);
            canvas.record_as(Box::new(step), ChangeKind::LayerStructure);
            canvas.layer_revision = canvas.layer_revision.saturating_add(1);
            canvas.flatten_full();
        }
        s.notice(
            format!("Đã thay ảnh thẻ vào {prints} tấm"),
            "ID photo put back",
        );
        Ok(Plan::Done(PhotoPut { doc, prints }))
    }
}

/// `photo` (upright) in place of the photo of `layer`, a print: scaled to
/// cover it and cut to its shape from the middle, turned as the print lies,
/// its cutting marks round it kept.
fn put_photo(layer: &mut iai_doc::layer::Layer, photo: &image::RgbaImage) {
    let Some(cut) = layer.cut.clone() else {
        return;
    };
    let [(x0, y0), _, (x1, y1), _] = cut
        .corners
        .map(|(x, y)| (x.max(0.0) as u32, y.max(0.0) as u32));
    let (rw, rh) = (
        x1.min(layer.width).saturating_sub(x0),
        y1.min(layer.height).saturating_sub(y0),
    );
    if rw == 0 || rh == 0 {
        return;
    }
    let sideways = cut.turn % 180 == 90;
    let (uw, uh) = if sideways { (rh, rw) } else { (rw, rh) };
    let (pw, ph) = photo.dimensions();
    let s = (uw as f32 / pw.max(1) as f32).max(uh as f32 / ph.max(1) as f32);
    let (fw, fh) = (
        ((pw as f32 * s).round() as u32).max(uw),
        ((ph as f32 * s).round() as u32).max(uh),
    );
    let scaled = image::imageops::resize(photo, fw, fh, image::imageops::FilterType::Lanczos3);
    let fitted =
        image::imageops::crop_imm(&scaled, (fw - uw) / 2, (fh - uh) / 2, uw, uh).to_image();
    let fitted = if sideways {
        image::imageops::rotate90(&fitted)
    } else {
        fitted
    };
    let mut rgba = layer.flatten_tiles();
    let lw = layer.width as usize;
    for (y, row) in fitted.as_raw().chunks_exact(rw as usize * 4).enumerate() {
        let at = ((y0 as usize + y) * lw + x0 as usize) * 4;
        if let Some(dst) = rgba.get_mut(at..at + row.len()) {
            dst.copy_from_slice(row);
        }
    }
    layer.tiles = iai_raster::tile::TileMap::from_rgba(&rgba, layer.width, layer.height);
}
