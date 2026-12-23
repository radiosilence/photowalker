//! Where a photo was taken, worked out from recorded walks.
//!
//! Bytes and values go in and come out: this crate opens no file and makes no
//! request, so each front end brings its own walks and photos, and all of it
//! can be tested on made-up ones.

pub mod clock;
pub mod matching;
pub mod photo;
pub mod track;
pub mod trackfile;
