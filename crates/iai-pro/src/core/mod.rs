//! This crate's own work, beside the core crates it builds on (named here
//! as the app names them, `crate::core::…`).

pub use iai_ai::ai;
pub use iai_ai::select_subject;
pub use iai_canvas::canvas;
pub use iai_canvas::document;
pub use iai_color::color;
pub use iai_develop::develop;
pub use iai_develop::develop_scene;
pub use iai_doc::layer;
pub use iai_doc::portrait_recipe;
pub use iai_doc::selection;
pub use iai_history::command;
pub use iai_imaging::quick_select;
pub use iai_imaging::refine;
pub use iai_imaging::smart_brush;
pub use iai_platform::atomic_file;
pub use iai_raster::tile;

pub mod dxf;
pub mod eps;
pub mod id_photo;
pub mod imposition;
pub mod pdf_vectors;
pub mod portrait;
pub mod trace;
