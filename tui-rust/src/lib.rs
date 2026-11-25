//! A front-end for mkvtoolnix-core.
//!
//! Exposed as a library so the tests can `use mtx_tui::…` like any other
//! consumer. They previously pulled modules in with `#[path]` include
//! directives, which broke the moment one module referenced another through
//! `crate::` -- and broke silently, because the failure was a compile error in
//! a test binary rather than a failing assertion.

pub mod app;
pub mod command;
pub mod core;
pub mod cover_art;
pub mod cover_session;
pub mod document;
pub mod editor;
pub mod encoder;
pub mod hints;
pub mod keys;
pub mod layout;
pub mod model;
pub mod mouse;
pub mod pace;
pub mod paths;
pub mod preview;
pub mod runtime;
pub mod session;
pub mod theme;
pub mod ui;
pub mod viewer;
pub mod wire;
