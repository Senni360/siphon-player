//! Every integration test in one binary, so `cargo test` links the library
//! into one test program instead of one per file. Add a new file here as a
//! module rather than as another file directly under `tests/`.

mod branding;
mod localization;
mod omarchy;
mod packaging_icons;
mod startup_diagnostics;
mod tray;
mod update_launch;
