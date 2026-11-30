//! Portrait retouch, ID photos and print sheets (`core`), and the engine
//! commands that run them, with those of the forms and the vector redraws
//! (`pro`). Once sold apart as "iAi Pro", hence the crate's name; now as free
//! as the rest. Their windows are in the app.

pub mod core;
pub mod pro;

pub(crate) use iai_diag as diag;
pub(crate) use iai_formats as formats;
