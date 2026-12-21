//! Kani proofs for the status display's pure rules.
//!
//! Kani cannot build the app crate, because GPUI's `backtrace` dependency
//! does not compile under Kani's standard library. Each module here includes
//! the app's own source file by path, so the proofs check the shipped code.
//! Run them with `cargo kani` in this directory.

mod camera_sleep;
mod feed_freshness;
mod glances_uptime;
mod slide_order;
mod wallpaper_cover;
