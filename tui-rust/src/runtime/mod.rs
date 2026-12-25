//! Interactive terminal runtime: external editor handoff, action dispatch, and event loop.

pub mod dispatch;
pub mod external;
pub mod stage;
pub mod terminal;
pub mod vt_input;

pub use dispatch::{Host, dispatch_actions_with, language_key_with};
pub use external::{externalize, hand_to_the_desktop};
pub use stage::{CoreHost, FrameInfo, Stage};
pub use terminal::{PollOutcome, SignalGuard, TerminalPoller, interactive, report_keys};
