//! Interactive terminal runtime: external editor handoff, action dispatch, and event loop.

pub mod dispatch;
pub mod external;
pub mod terminal;

pub use dispatch::{dispatch_actions, language_key};
pub use external::{externalize, hand_to_the_desktop};
pub use terminal::{interactive, report_keys};
