use super::{App, Direction};

/// Visibility state of the diagnostic message log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Log {
    #[default]
    Hidden,
    Line,
    Viewer {
        position: Option<LogPosition>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogPosition {
    pub through: usize,
    pub offset: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Refused,
    Warning,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub text: String,
    pub severity: Severity,
    pub at: u128,
}

impl Message {
    pub fn now() -> u128 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_millis())
    }
}

impl App {
    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    pub fn log(&self) -> Log {
        self.log
    }

    // Keep details available through the log without leaving a stale error
    // in the status bar after a successful retry in Open.
    pub(crate) fn record(&mut self, severity: Severity, text: impl Into<String>, at: u128) {
        self.messages.push(Message {
            text: text.into(),
            severity,
            at,
        });
    }

    pub fn post(&mut self, severity: Severity, text: impl Into<String>, at: u128) {
        self.record(severity, text, at);
        if !matches!(self.log, Log::Viewer { .. }) {
            self.log = Log::Line;
        }
    }

    pub(super) fn cycle_log(&mut self) {
        self.log = match self.log {
            Log::Viewer { .. } => Log::Hidden,
            Log::Hidden | Log::Line if !self.messages.is_empty() => Log::Viewer { position: None },
            _ => Log::Hidden,
        };
    }

    pub fn scroll_log(&mut self, direction: Direction, through: usize, rows: usize) {
        if let Log::Viewer { position } = &mut self.log {
            let offset = position.map_or(0, |position| position.offset);
            let offset = match direction {
                Direction::Up => offset.saturating_add(rows),
                Direction::Down => offset.saturating_sub(rows),
            };
            *position = (offset != 0).then_some(LogPosition { through, offset });
        }
    }
}
