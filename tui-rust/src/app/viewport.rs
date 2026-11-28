use crate::model::State;

/// List cursor and scroll window offset kept consistent by construction.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Viewport {
    cursor: usize,
    offset: usize,
}

impl Viewport {
    pub fn cursor(self) -> usize {
        self.cursor
    }

    pub fn offset(self) -> usize {
        self.offset
    }

    pub fn move_to(&mut self, row: usize, len: usize, rows: usize) {
        self.cursor = row.min(len.saturating_sub(1));
        self.follow(len, rows);
    }

    /// Places the cursor without knowing the viewport height; `follow` settles the bottom bound on the next frame.
    pub fn place(&mut self, row: usize, len: usize) {
        if len == 0 {
            *self = Self::default();
            return;
        }

        self.cursor = row.min(len - 1);
        self.offset = self.offset.min(self.cursor);
    }

    /// Sets cursor and scroll offset before layout; `follow` clamps both on render.
    pub fn place_scrolled(&mut self, cursor: usize, offset: usize, len: usize) {
        if len == 0 {
            *self = Self::default();
            return;
        }
        self.cursor = cursor.min(len - 1);
        self.offset = offset.min(len - 1);
    }

    pub fn clamp_into(&mut self, len: usize) {
        self.place(self.cursor, len);
    }

    /// Scrolls the window to `offset` and pulls the cursor into the visible range.
    pub fn scroll_to(&mut self, offset: usize, len: usize, rows: usize) {
        if (len == 0) || (rows == 0) {
            return;
        }

        self.offset = offset.min(len.saturating_sub(rows));
        self.cursor = self
            .cursor
            .clamp(self.offset, (self.offset + rows - 1).min(len - 1));
    }

    pub fn follow(&mut self, len: usize, rows: usize) {
        if len == 0 {
            *self = Self::default();
            return;
        }

        self.cursor = self.cursor.min(len - 1);

        if rows == 0 {
            self.offset = 0;
            return;
        }

        self.offset = self.offset.min(len.saturating_sub(rows));

        if self.cursor < self.offset {
            self.offset = self.cursor;
        } else if self.cursor >= self.offset + rows {
            self.offset = self.cursor + 1 - rows;
        }
    }
}

/// Wrapped text pane scroll state and independent form-field cursor for Properties.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Extent {
    cursor: usize,
    scroll: usize,
    rows: usize,
    lines: usize,
}

impl Extent {
    pub fn cursor(self) -> usize {
        self.cursor
    }

    pub fn scroll(self) -> usize {
        self.scroll
    }

    pub fn limit(self) -> usize {
        self.lines.saturating_sub(self.rows)
    }

    pub fn page(self) -> usize {
        self.rows.max(1)
    }

    pub fn measured(&mut self, rows: usize, lines: usize) -> bool {
        let changed = rows != self.rows || lines != self.lines;
        self.rows = rows;
        self.lines = lines;
        self.cursor = self.cursor.min(lines.saturating_sub(1));
        self.scroll = self.scroll.min(self.limit());
        changed
    }

    pub fn scroll_by(&mut self, lines: isize) {
        let scrolled = self.scroll as isize + lines;
        self.scroll = scrolled.clamp(0, self.limit() as isize) as usize;
    }

    pub fn scroll_to(&mut self, line: usize) {
        self.scroll = line.min(self.limit());
    }

    pub fn place(&mut self, line: usize) {
        self.cursor = line.min(self.lines.saturating_sub(1));
        self.follow();
    }

    pub fn shows(self, line: usize) -> bool {
        self.rows > 0 && line >= self.scroll && line < self.scroll + self.rows
    }

    pub fn is_above(self, line: usize) -> bool {
        self.rows > 0 && line < self.scroll
    }

    pub fn is_below(self, line: usize) -> bool {
        self.rows > 0 && line >= self.scroll + self.rows
    }

    pub(super) fn follow(&mut self) {
        self.scroll = self.scroll.min(self.limit());
        if self.rows == 0 {
            self.scroll = 0;
        } else if self.cursor < self.scroll {
            self.scroll = self.cursor;
        } else if self.cursor >= self.scroll + self.rows {
            self.scroll = self.cursor + 1 - self.rows;
        }
    }
}

/// Selected editable column in the track table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell(pub(super) crate::layout::Column);

impl Cell {
    pub fn column(self) -> crate::layout::Column {
        self.0
    }
}

/// One logical row in the track table arrangement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Stream(crate::model::TrackIndex),
    AttachmentsRule,
    Tags(crate::model::TrackIndex),
    TagsCaptions,
}

/// Whether `Row::TagsCaptions` has scrolled above `offset` and sticks in the pane header.
pub fn tags_captions_stuck(rows: &[Row], offset: usize) -> bool {
    rows.iter()
        .position(|row| *row == Row::TagsCaptions)
        .is_some_and(|at| offset > at)
}

impl Row {
    pub fn track(self) -> Option<crate::model::TrackIndex> {
        match self {
            Self::Stream(index) | Self::Tags(index) => Some(index),
            Self::AttachmentsRule | Self::TagsCaptions => None,
        }
    }

    pub fn is_selectable(self) -> bool {
        !matches!(self, Self::AttachmentsRule)
    }
}

/// Pure facts derived once from [`State`] whenever it is constructed or adopted.
#[derive(Debug, Clone, PartialEq)]
pub struct Facts {
    open: bool,
    destination: Option<String>,
    overwrites: bool,
    copying: bool,
    projection: crate::model::Projection,
}

impl Facts {
    pub fn of(state: &State) -> Self {
        let open = !state.files.is_empty();
        Self {
            open,
            destination: open.then(|| state.global.destination.clone()),
            overwrites: open && state.global.destination_exists,
            copying: state.tracks.iter().any(|track| track.copy),
            projection: state.projection(),
        }
    }

    pub fn open(&self) -> bool {
        self.open
    }

    pub fn destination(&self) -> Option<&str> {
        self.destination.as_deref()
    }

    pub fn overwrites(&self) -> bool {
        self.overwrites
    }

    pub fn copying(&self) -> bool {
        self.copying
    }

    pub fn projection(&self) -> crate::model::Projection {
        self.projection
    }

    pub fn can_mux(&self) -> bool {
        self.copying && self.destination().is_some_and(|path| !path.is_empty())
    }
}

/// Ordered rows of the track table (streams/chapters, optional attachments divider, attachments, followed by stacked tags).
pub fn rows_of(state: &State) -> Vec<Row> {
    let is_tags = crate::model::Track::is_tags_row;
    let is_attachment = crate::model::Track::is_attachment;

    let streams_and_chapters: Vec<Row> = state
        .tracks
        .iter()
        .enumerate()
        .filter(|(_, track)| !is_tags(track) && !is_attachment(track))
        .map(|(index, _)| Row::Stream(crate::model::TrackIndex(index)))
        .collect();

    let attachments: Vec<Row> = state
        .tracks
        .iter()
        .enumerate()
        .filter(|(_, track)| is_attachment(track))
        .map(|(index, _)| Row::Stream(crate::model::TrackIndex(index)))
        .collect();

    let tags_rows: Vec<Row> = state
        .tracks
        .iter()
        .enumerate()
        .filter(|(_, track)| is_tags(track))
        .map(|(index, _)| Row::Tags(crate::model::TrackIndex(index)))
        .collect();

    let mut rows = streams_and_chapters;
    if !rows.is_empty() && !attachments.is_empty() {
        rows.push(Row::AttachmentsRule);
    }
    rows.extend(attachments);

    if !tags_rows.is_empty() {
        rows.push(Row::TagsCaptions);
        rows.extend(tags_rows);
    }
    rows
}
