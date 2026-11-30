//! What a "Chân dung" layer was made with, kept on the layer so Chỉnh chân
//! dung can reopen it: the sliders, which faces were on, the masks painted
//! with "Tô vùng" (skin as painted, before an edited brow takes its share;
//! the neck's skin over the skin region) and the selection the analysis kept
//! to. The analysis itself
//! is not kept; reopening runs it again and lays the painted masks over it.

use super::analysis::PortraitModel;
use super::effects::{FaceEdits, PortraitSettings};

pub use crate::core::portrait_recipe::{PortraitRecipe, SavedFace, SavedMask};

/// A face of a new analysis with what the recipe kept for it: on or off,
/// and its painted masks over the new regions. The clothes are found only
/// when asked for, so their mask comes as it was saved, to lay over them
/// then.
pub struct RestoredFace {
    pub enabled: bool,
    pub skin: Option<Vec<u8>>,
    pub hair: Option<Vec<u8>>,
    pub brows: Option<Vec<u8>>,
    pub clothes: Option<SavedMask>,
    pub neck: Option<Vec<u8>>,
}

/// Faces further apart than this, in face sizes, are different faces.
const SAME_FACE: f32 = 0.35;

/// Making a recipe from an analysis, and laying one over a new analysis. The
/// recipe itself is plain data (`core::portrait_recipe`), kept on the layer.
pub trait RecipeRetouch {
    fn new(
        source: u32,
        source_size: (u32, u32),
        settings: PortraitSettings,
        model: &PortraitModel,
        enabled: &[bool],
        edits: &[FaceEdits],
    ) -> Self;
    /// Match the faces of a new analysis of the same photo to the saved ones
    /// (nearest centre) and lay their painted masks over the new regions.
    /// A face found only now starts on, as analysed.
    fn restore(&self, model: &PortraitModel) -> Vec<RestoredFace>;
}

impl RecipeRetouch for PortraitRecipe {
    fn new(
        source: u32,
        source_size: (u32, u32),
        settings: PortraitSettings,
        model: &PortraitModel,
        enabled: &[bool],
        edits: &[FaceEdits],
    ) -> Self {
        let faces = model
            .faces
            .iter()
            .enumerate()
            .map(|(i, face)| {
                let (centre, extent, _) = face.mesh.frame();
                let edit = edits.get(i);
                SavedFace {
                    centre,
                    extent,
                    enabled: enabled.get(i).copied().unwrap_or(true),
                    skin: edit.and_then(|e| e.skin_paint.as_ref()).map(|s| SavedMask {
                        region: face.skin.region(),
                        mask: s.to_vec(),
                    }),
                    hair: edit.and_then(|e| e.hair.as_ref()).map(|h| SavedMask {
                        region: face.hair_region,
                        mask: h.to_vec(),
                    }),
                    brows: edit.and_then(|e| e.brows.as_ref()).map(|b| SavedMask {
                        region: b.region(),
                        mask: b.area().to_vec(),
                    }),
                    clothes: edit.and_then(|e| e.clothes.as_ref()).map(|c| SavedMask {
                        region: c.region,
                        mask: c.mask().to_vec(),
                    }),
                    neck: edit.and_then(|e| e.neck.as_ref()).map(|n| SavedMask {
                        region: face.skin.region(),
                        mask: n.to_vec(),
                    }),
                }
            })
            .collect();
        Self {
            source,
            source_size,
            settings,
            clip: model.clip.clone(),
            faces,
            made: None,
        }
    }

    /// Match the faces of a new analysis of the same photo to the saved ones
    /// (nearest centre) and lay their painted masks over the new regions.
    /// A face found only now starts on, as analysed.
    fn restore(&self, model: &PortraitModel) -> Vec<RestoredFace> {
        let mut used = vec![false; self.faces.len()];
        model
            .faces
            .iter()
            .map(|face| {
                let (centre, extent, _) = face.mesh.frame();
                let nearest = self
                    .faces
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| !used[*j])
                    .map(|(j, saved)| {
                        let apart = (centre[0] - saved.centre[0])
                            .hypot(centre[1] - saved.centre[1])
                            / extent.max(1.0);
                        (j, apart)
                    })
                    .filter(|(_, apart)| *apart < SAME_FACE)
                    .min_by(|a, b| a.1.total_cmp(&b.1));
                let Some((j, _)) = nearest else {
                    return RestoredFace {
                        enabled: true,
                        skin: None,
                        hair: None,
                        brows: None,
                        clothes: None,
                        neck: None,
                    };
                };
                used[j] = true;
                let saved = &self.faces[j];
                RestoredFace {
                    enabled: saved.enabled,
                    skin: saved
                        .skin
                        .as_ref()
                        .map(|m| m.onto(face.skin.region(), face.skin.mask())),
                    hair: saved
                        .hair
                        .as_ref()
                        .filter(|_| !face.hair_region.is_empty())
                        .map(|m| m.onto(face.hair_region, face.hair_mask())),
                    brows: saved.brows.as_ref().map(|m| {
                        let analysed = face.brow_layers();
                        m.onto(analysed.region(), analysed.area())
                    }),
                    clothes: saved.clothes.clone(),
                    // Painted whole: none of it is the analysis's to fill in.
                    neck: saved.neck.as_ref().map(|m| {
                        let region = face.skin.region();
                        m.onto(region, &vec![0; region.len()])
                    }),
                }
            })
            .collect()
    }
}
