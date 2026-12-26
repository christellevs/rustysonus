//! What the iPhone and Android apps share. A screen sends an [`Ask`] and draws the [`View`] it reads back, both as JSON.

mod phone;
mod reach;

pub use phone::*;
