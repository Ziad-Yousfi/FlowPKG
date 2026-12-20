//! FlowPKG (AeroPKG) — PS4 Package Viewer.
//!
//! Point d'entrée : interface Win32 native sous Windows, interface portable
//! (minifb + fontdue) sous Linux et macOS (ou avec la feature `portable`).

#![cfg_attr(
    all(windows, not(feature = "portable"), not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod pkg_parser;
mod render;
mod sfo_parser;

#[cfg(all(windows, not(feature = "portable")))]
mod updater;
#[cfg(all(windows, not(feature = "portable")))]
mod win_app;
#[cfg(any(not(windows), feature = "portable"))]
mod portable;
#[cfg(any(not(windows), feature = "portable"))]
mod updater_unix;

fn main() {
    #[cfg(all(windows, not(feature = "portable")))]
    win_app::run();
    #[cfg(any(not(windows), feature = "portable"))]
    portable::run();
}
