use super::viewport::rows_of;
use super::{App, Cell, Direction, Focus, Pane, Row, Side};

/// Resolved cursor or scroll movement within or across panes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Movement {
    /// Scroll the Properties text window without moving its field cursor.
    Scroll(Direction, usize),
    /// Focus a control without a row cursor.
    Focus(Focus),
    /// Enter the Properties form at the edge adjacent to the pane being left.
    PropertiesEdge(Direction),
    /// Place a pane's cursor on `index`, optionally transferring focus.
    To {
        focus: Focus,
        index: usize,
        take_focus: bool,
    },
}


impl App {
    pub fn focus(&self) -> Focus {
        self.focus
    }

    pub fn cell(&self) -> Option<Cell> {
        self.cell
    }

    /// Requests `column` as the preferred track cell without altering pane focus;
    /// the next `set_editable_columns` pass validates it against the active row.
    pub fn select_cell(&mut self, column: crate::layout::Column) {
        self.preferred = Some(column);
        self.cell = Some(Cell(column));
    }

    /// Updates editable columns for the current row and falls back to the nearest leftwards editable stop.
    pub fn set_editable_columns(&mut self, columns: Vec<crate::layout::Column>) {
        let here = self.current_track();
        let all_tags = matches!(
            self.rows().get(self.tracks.cursor()),
            Some(Row::TagsCaptions)
        );

        let shown = columns;
        self.editable = shown
            .iter()
            .copied()
            .filter(|column| match column {
                crate::layout::Column::Copy if all_tags => true,
                column => here.is_some_and(|track| column.is_editable_for(track)),
            })
            .collect();

        self.cell = match self.cell {
            _ if self
                .preferred
                .is_some_and(|column| self.editable.contains(&column)) =>
            {
                self.preferred.map(Cell)
            }
            Some(cell) if self.editable.contains(&cell.column()) => Some(cell),
            _ => self
                .preferred
                .or_else(|| self.cell.map(Cell::column))
                .and_then(|column| shown.iter().position(|seen| *seen == column))
                .and_then(|at| {
                    shown[..=at]
                        .iter()
                        .rev()
                        .find(|column| self.editable.contains(column))
                        .copied()
                })
                .or_else(|| self.editable.first().copied())
                .map(Cell),
        };
    }

    /// Adjacent editable cell in `side`, or `None` at the row edge.
    pub(super) fn next_cell(&self, side: Side) -> Option<crate::layout::Column> {
        let cell = self.cell?;
        let at = self
            .editable
            .iter()
            .position(|column| *column == cell.column())?;

        let next = match side {
            Side::Right => at.checked_add(1).filter(|&next| next < self.editable.len())?,
            Side::Left => at.checked_sub(1)?,
        };
        Some(self.editable[next])
    }

    fn set_focus(&mut self, focus: Focus) {
        if self.focus_has_content(focus) {
            if focus == Focus::Properties && self.focus != Focus::Properties {
                let still_a_field = self
                    .property_lines
                    .get(self.properties.cursor())
                    .is_some_and(Option::is_some);
                if !still_a_field
                    && let Some(first) = self.property_lines.iter().position(Option::is_some)
                {
                    self.properties.place(first);
                }
            }
            self.focus = focus;
            match focus {
                Focus::Tracks => self.column = Side::Left,
                Focus::Properties => self.column = Side::Right,
                Focus::Files | Focus::Destination => {}
            }
        }
    }

    fn should_follow_source_after_focus(&self, was: Focus) -> bool {
        was != self.focus
            && (was == Focus::Files || matches!(self.focus, Focus::Tracks | Focus::Properties))
    }

    pub(super) fn look_at(&mut self, focus: Focus) {
        let was = self.focus;
        self.set_focus(focus);
        if self.should_follow_source_after_focus(was) {
            self.follow_source_file();
        }
    }

    /// Updates whether the optional `Files` and `Properties` panes are currently visible on screen.
    pub fn set_pane_visibility(&mut self, files: bool, properties: bool) {
        self.files_visible = files;
        self.properties_visible = properties;
        self.settle_focus();
    }

    pub(super) fn settle_focus(&mut self) {
        let rows = self.rows();
        if let Some(row) = rows.get(self.tracks.cursor())
            && !row.is_selectable()
        {
            let cursor = self.tracks.cursor();
            let target = if cursor + 1 < rows.len() && rows[cursor + 1].is_selectable() {
                cursor + 1
            } else if cursor > 0 && rows[cursor - 1].is_selectable() {
                cursor - 1
            } else {
                rows.iter().position(|r| r.is_selectable()).unwrap_or(0)
            };
            let len = rows.len();
            self.tracks.place(target, len);
        }

        self.focus = match self.focus {
            Focus::Files if !self.has_content(Pane::Files) => Focus::Tracks,
            Focus::Tracks if self.rows().is_empty() && self.has_content(Pane::Files) => {
                Focus::Files
            }
            Focus::Properties if !self.has_content(Pane::Properties) => {
                if self.rows().is_empty() && self.has_content(Pane::Files) {
                    Focus::Files
                } else {
                    Focus::Tracks
                }
            }
            Focus::Destination if self.facts.destination().is_none() => {
                if self.rows().is_empty() && self.has_content(Pane::Files) {
                    Focus::Files
                } else {
                    Focus::Tracks
                }
            }
            focus => focus,
        };

        match self.focus {
            Focus::Tracks => self.column = Side::Left,
            Focus::Properties => self.column = Side::Right,
            Focus::Files | Focus::Destination => {}
        }
    }

    pub fn rows(&self) -> Vec<Row> {
        rows_of(&self.state)
    }

    pub fn track_at_row(&self, row: usize) -> Option<&crate::model::Track> {
        self.track_at(row)
    }

    pub(super) fn has_content(&self, pane: Pane) -> bool {
        match pane {
            Pane::Files => self.files_visible && self.facts.open(),
            Pane::Tracks => !self.rows().is_empty(),
            Pane::Properties => self.properties_visible && self.current_track().is_some(),
        }
    }

    pub(super) fn focus_has_content(&self, focus: Focus) -> bool {
        match focus {
            Focus::Destination => self.facts.destination().is_some(),
            _ => self.has_content(Pane::of(focus)),
        }
    }

    pub(super) fn next_focus(&self, direction: Direction) -> Option<Focus> {
        let ring = [
            Focus::Files,
            Focus::Tracks,
            Focus::Properties,
            Focus::Destination,
        ];
        let here = ring.iter().position(|&focus| focus == self.focus)?;

        (1..ring.len())
            .map(|step| match direction {
                Direction::Down => ring[(here + step) % ring.len()],
                Direction::Up => ring[(here + ring.len() - step) % ring.len()],
            })
            .find(|&focus| self.focus_has_content(focus))
    }

    pub(super) fn properties_limit(&self) -> usize {
        self.properties.limit()
    }

    /// Resolves vertical arrow movement within the focused pane or across pane edges.
    pub(super) fn movement(&self, direction: Direction) -> Option<Movement> {
        match (self.focus, direction) {
            (Focus::Properties, Direction::Up)
                if self.property_lines.iter().any(Option::is_some) =>
            {
                if self.properties.is_above(self.properties.cursor()) {
                    return Some(Movement::Scroll(direction, 1));
                }
                self.property_lines[..self.properties.cursor()]
                    .iter()
                    .rposition(Option::is_some)
                    .map(|index| Movement::To {
                        focus: Focus::Properties,
                        index,
                        take_focus: true,
                    })
                    .or_else(|| {
                        (self.properties.scroll() > 0).then_some(Movement::Scroll(direction, 1))
                    })
                    .or_else(|| {
                        self.has_content(Pane::Files).then(|| Movement::To {
                            focus: Focus::Files,
                            index: self.state.files.len() - 1,
                            take_focus: true,
                        })
                    })
            }
            (Focus::Properties, Direction::Down)
                if self.property_lines.iter().any(Option::is_some) =>
            {
                if self.properties.is_below(self.properties.cursor()) {
                    return Some(Movement::Scroll(direction, 1));
                }
                self.property_lines
                    .iter()
                    .enumerate()
                    .skip(self.properties.cursor() + 1)
                    .find(|(_, property)| property.is_some())
                    .map(|(index, _)| Movement::To {
                        focus: Focus::Properties,
                        index,
                        take_focus: true,
                    })
                    .or_else(|| {
                        (self.properties.scroll() < self.properties_limit())
                            .then_some(Movement::Scroll(direction, 1))
                    })
                    .or_else(|| {
                        self.focus_has_content(Focus::Destination)
                            .then_some(Movement::Focus(Focus::Destination))
                    })
            }

            (Focus::Properties, Direction::Up) if self.properties.scroll() > 0 => {
                Some(Movement::Scroll(direction, 1))
            }
            (Focus::Properties, Direction::Up) => {
                self.has_content(Pane::Files).then(|| Movement::To {
                    focus: Focus::Files,
                    index: self.state.files.len() - 1,
                    take_focus: true,
                })
            }
            (Focus::Properties, Direction::Down) => (self.properties.scroll()
                < self.properties_limit())
            .then_some(Movement::Scroll(direction, 1))
            .or_else(|| {
                self.focus_has_content(Focus::Destination)
                    .then_some(Movement::Focus(Focus::Destination))
            }),

            (Focus::Tracks, Direction::Up) => {
                let rows = self.rows();
                (0..self.tracks.cursor())
                    .rev()
                    .find(|&i| rows[i].is_selectable())
                    .map(|index| Movement::To {
                        focus: Focus::Tracks,
                        index,
                        take_focus: true,
                    })
                    .or_else(|| {
                        self.has_content(Pane::Files).then(|| Movement::To {
                            focus: Focus::Files,
                            index: self.state.files.len() - 1,
                            take_focus: true,
                        })
                    })
            }

            (Focus::Tracks, Direction::Down) => {
                let rows = self.rows();
                (self.tracks.cursor() + 1..rows.len())
                    .find(|&i| rows[i].is_selectable())
                    .map(|index| Movement::To {
                        focus: Focus::Tracks,
                        index,
                        take_focus: true,
                    })
                    .or_else(|| {
                        self.focus_has_content(Focus::Destination)
                            .then_some(Movement::Focus(Focus::Destination))
                    })
            }

            (Focus::Files, Direction::Down)
                if self.files.cursor() + 1 >= self.state.files.len() =>
            {
                match self.column {
                    Side::Left => (!self.rows().is_empty())
                        .then_some(Movement::To {
                            focus: Focus::Tracks,
                            index: 0,
                            take_focus: true,
                        })
                        .or_else(|| {
                            self.focus_has_content(Focus::Destination)
                                .then_some(Movement::Focus(Focus::Destination))
                        }),
                    Side::Right => self
                        .has_content(Pane::Properties)
                        .then_some(Movement::PropertiesEdge(Direction::Up))
                        .or_else(|| {
                            (!self.rows().is_empty()).then_some(Movement::To {
                                focus: Focus::Tracks,
                                index: 0,
                                take_focus: true,
                            })
                        })
                        .or_else(|| {
                            self.focus_has_content(Focus::Destination)
                                .then_some(Movement::Focus(Focus::Destination))
                        }),
                }
            }
            (Focus::Files, Direction::Down) => Some(Movement::To {
                focus: Focus::Files,
                index: self.files.cursor() + 1,
                take_focus: true,
            }),

            (Focus::Files, Direction::Up) => (self.files.cursor() > 0).then(|| Movement::To {
                focus: Focus::Files,
                index: self.files.cursor() - 1,
                take_focus: true,
            }),

            (Focus::Destination, Direction::Up) => match self.column {
                Side::Left => (!self.rows().is_empty())
                    .then(|| Movement::To {
                        focus: Focus::Tracks,
                        index: self.rows().len() - 1,
                        take_focus: true,
                    })
                    .or_else(|| {
                        self.has_content(Pane::Files).then(|| Movement::To {
                            focus: Focus::Files,
                            index: self.state.files.len() - 1,
                            take_focus: true,
                        })
                    }),
                Side::Right => self
                    .has_content(Pane::Properties)
                    .then_some(Movement::PropertiesEdge(Direction::Down))
                    .or_else(|| {
                        (!self.rows().is_empty()).then(|| Movement::To {
                            focus: Focus::Tracks,
                            index: self.rows().len() - 1,
                            take_focus: true,
                        })
                    })
                    .or_else(|| {
                        self.has_content(Pane::Files).then(|| Movement::To {
                            focus: Focus::Files,
                            index: self.state.files.len() - 1,
                            take_focus: true,
                        })
                    }),
            },
            (Focus::Destination, Direction::Down) => None,
        }
    }

    const WHEEL: usize = 3;

    pub(super) fn pointing(&self, pane: Pane, row: Option<usize>) -> Option<Movement> {
        if !self.has_content(pane) {
            return None;
        }

        let index = match pane {
            Pane::Files => row
                .filter(|&row| row < self.state.files.len())
                .unwrap_or(self.files.cursor()),
            Pane::Tracks => {
                if let Some(r) = row {
                    if r < self.rows().len() {
                        if !self.rows()[r].is_selectable() {
                            return None;
                        }
                        r
                    } else {
                        self.tracks.cursor()
                    }
                } else {
                    self.tracks.cursor()
                }
            }
            Pane::Properties => row
                .filter(|&row| self.property_lines.get(row).is_some_and(Option::is_some))
                .or_else(|| {
                    self.property_lines
                        .get(self.properties.cursor())
                        .is_some_and(Option::is_some)
                        .then(|| self.properties.cursor())
                })
                .or_else(|| self.property_lines.iter().position(Option::is_some))
                .unwrap_or(self.properties.scroll()),
        };

        let unmoved = self.focus == pane.focus()
            && match pane {
                Pane::Files => index == self.files.cursor(),
                Pane::Tracks => index == self.tracks.cursor(),
                Pane::Properties => index == self.properties.cursor(),
            };

        (!unmoved).then_some(Movement::To {
            focus: pane.focus(),
            index,
            take_focus: true,
        })
    }

    pub(super) fn can_point_cell(&self, row: usize, column: crate::layout::Column) -> bool {
        self.can_activate_cell(row, column)
            && (self.focus != Focus::Tracks
                || self.tracks.cursor() != row
                || self.cell.map(Cell::column) != Some(column))
    }

    pub(super) fn can_activate_cell(&self, row: usize, column: crate::layout::Column) -> bool {
        match self.rows().get(row).copied() {
            Some(Row::TagsCaptions) => column == crate::layout::Column::Copy,
            Some(Row::Stream(_) | Row::Tags(_)) => self
                .track_at_row(row)
                .is_some_and(|track| column.is_editable_for(track)),
            Some(Row::AttachmentsRule) | None => false,
        }
    }

    pub(super) fn point_cell(&mut self, row: usize, column: crate::layout::Column) {
        if let Some(movement) = self.pointing(Pane::Tracks, Some(row)) {
            self.apply(movement);
        }
        self.cell = Some(Cell(column));
        self.preferred = Some(column);
    }

    pub(super) fn scrolling(&self, pane: Pane, offset: usize) -> bool {
        let (track_rows, file_rows) = self.showing;

        match pane {
            Pane::Files => {
                (file_rows > 0)
                    && (offset.min(self.state.files.len().saturating_sub(file_rows))
                        != self.files.offset())
            }
            Pane::Tracks => {
                (track_rows > 0)
                    && (offset.min(self.rows().len().saturating_sub(track_rows))
                        != self.tracks.offset())
            }
            Pane::Properties => offset.min(self.properties_limit()) != self.properties.scroll(),
        }
    }

    pub(super) fn wheeling(&self, pane: Pane, direction: Direction) -> Option<Movement> {
        let step = |cursor: usize, len: usize| -> Option<usize> {
            let target = match direction {
                Direction::Up => cursor.saturating_sub(Self::WHEEL),
                Direction::Down => (cursor + Self::WHEEL).min(len.saturating_sub(1)),
            };
            (target != cursor).then_some(target)
        };

        match pane {
            Pane::Files => {
                step(self.files.cursor(), self.state.files.len()).map(|index| Movement::To {
                    focus: Focus::Files,
                    index,
                    take_focus: false,
                })
            }
            Pane::Tracks => {
                step(self.tracks.cursor(), self.rows().len()).map(|index| Movement::To {
                    focus: Focus::Tracks,
                    index,
                    take_focus: false,
                })
            }
            Pane::Properties => {
                let room = match direction {
                    Direction::Up => self.properties.scroll() > 0,
                    Direction::Down => self.properties.scroll() < self.properties_limit(),
                };
                room.then_some(Movement::Scroll(direction, Self::WHEEL))
            }
        }
    }

    pub(super) fn apply(&mut self, movement: Movement) {
        match movement {
            Movement::Scroll(Direction::Up, lines) => self.properties.scroll_by(-(lines as isize)),
            Movement::Scroll(Direction::Down, lines) => self.properties.scroll_by(lines as isize),
            Movement::Focus(focus) => self.look_at(focus),
            Movement::PropertiesEdge(Direction::Up) => {
                self.properties.scroll_to(0);
                let top = self
                    .property_lines
                    .iter()
                    .position(Option::is_some)
                    .unwrap_or(0);
                self.properties.place(top);
                self.look_at(Focus::Properties);
            }
            Movement::PropertiesEdge(Direction::Down) => {
                self.properties.scroll_to(self.properties_limit());
                let bottom = self
                    .property_lines
                    .iter()
                    .rposition(Option::is_some)
                    .unwrap_or_else(|| self.properties.scroll());
                self.properties.place(bottom);
                self.look_at(Focus::Properties);
            }
            Movement::To {
                focus,
                index,
                take_focus,
            } => {
                let was_focus = self.focus;
                if take_focus {
                    self.set_focus(focus);
                }
                let track_moved = focus == Focus::Tracks && index != self.tracks.cursor();
                if track_moved {
                    self.properties.scroll_to(0);
                    self.properties.place(0);
                    self.property_lines.clear();
                }

                match focus {
                    Focus::Tracks => self.tracks.place(index, self.rows().len()),
                    Focus::Files => self.files.place(index, self.state.files.len()),
                    Focus::Properties => self.properties.place(index),
                    Focus::Destination => unreachable!("the output has no row cursor"),
                }

                self.settle_focus();
                if track_moved || self.should_follow_source_after_focus(was_focus) {
                    self.follow_source_file();
                }
            }
        }
    }

    pub fn set_viewport(
        &mut self,
        track_rows: usize,
        file_rows: usize,
        properties_rows: usize,
        properties_lines: usize,
    ) {
        self.showing = (track_rows, file_rows);
        let properties_changed = self.properties.measured(properties_rows, properties_lines);
        if properties_changed && self.property_lines.iter().any(Option::is_some) {
            self.properties.follow();
        }
        self.follow_cursors(track_rows, file_rows);
    }

    pub fn set_property_lines(&mut self, lines: Vec<Option<String>>) {
        let was = self
            .property_lines
            .get(self.properties.cursor())
            .and_then(Clone::clone);

        self.property_lines = lines;
        let line = was
            .as_ref()
            .and_then(|key| {
                self.property_lines
                    .iter()
                    .position(|property| property.as_ref() == Some(key))
            })
            .or_else(|| {
                (was.is_some() || self.focus == Focus::Properties)
                    .then(|| self.property_lines.iter().position(Option::is_some))
                    .flatten()
            })
            .unwrap_or_else(|| self.properties.cursor());
        if line != self.properties.cursor() {
            self.properties.place(line);
        }
    }

    pub fn property_cursor(&self) -> usize {
        self.properties.cursor()
    }

    pub fn property_here(&self) -> Option<&crate::wire::Property> {
        if !self.properties.shows(self.properties.cursor()) {
            return None;
        }
        let key = self
            .property_lines
            .get(self.properties.cursor())?
            .as_ref()?;
        self.schema.iter().find(|property| &property.key == key)
    }

    pub fn follow_cursors(&mut self, track_rows: usize, file_rows: usize) {
        let rows = self.rows().len();
        self.tracks.follow(rows, track_rows);
        self.files.follow(self.state.files.len(), file_rows);
    }

    /// Scrolls the unfocused `Files` viewport just enough to keep the active
    /// track's source file (`▸`) visible when it sits outside the scroll window.
    pub(super) fn follow_source_file(&mut self) {
        if self.focus == Focus::Files {
            return;
        }
        let rows = self.showing.1;
        if rows == 0 {
            return;
        }
        let Some(source_id) = self.source_file() else {
            return;
        };
        let Some(index) = self
            .state
            .files
            .iter()
            .position(|file| file.id == source_id)
        else {
            return;
        };
        let len = self.state.files.len();
        self.files.follow(len, rows);
        let offset = self.files.offset();
        if index < offset {
            self.files.scroll_to(index, len, rows);
        } else if index >= offset + rows {
            self.files.scroll_to(index + 1 - rows, len, rows);
        }
    }

    /// Track ID to move when another valid reorder position exists in `direction`.
    ///
    /// Top-level regular tracks move among top-level regular tracks; appended tracks
    /// move among siblings under their parent or migrate to another top-level track of
    /// the same kind.
    pub(super) fn track_step(&self, direction: Direction) -> Option<String> {
        let track = self.current_track()?;
        if !track.has_a_place_in_the_order() {
            return None;
        }
        let appended = track.stream().is_some_and(|s| s.appended());
        if !appended {
            let top_level: Vec<&crate::model::Track> = self
                .state
                .tracks
                .iter()
                .filter(|other| {
                    other.has_a_place_in_the_order()
                        && !other.stream().is_some_and(|s| s.appended())
                })
                .collect();
            let at = top_level.iter().position(|other| other.id == track.id)?;
            let room = match direction {
                Direction::Up => at > 0,
                Direction::Down => at + 1 < top_level.len(),
            };
            return room.then(|| track.id.clone());
        }

        // Appended track: can move in `direction` iff there is a sibling appended track
        // of the same kind or another same-kind top-level parent in that direction.
        let ordered: Vec<&crate::model::Track> = self
            .state
            .tracks
            .iter()
            .filter(|other| other.has_a_place_in_the_order())
            .collect();
        let at = ordered.iter().position(|other| other.id == track.id)?;
        let parent_at = ordered[..at]
            .iter()
            .rposition(|other| !other.stream().is_some_and(|s| s.appended()))?;

        let room = match direction {
            Direction::Up => {
                // Earlier sibling under same parent, or an earlier same-kind top-level parent.
                ordered[parent_at + 1..at]
                    .iter()
                    .any(|other| other.kind == track.kind)
                    || ordered[..parent_at].iter().any(|other| {
                        !other.stream().is_some_and(|s| s.appended()) && other.kind == track.kind
                    })
            }
            Direction::Down => {
                let next_top = ordered[at + 1..]
                    .iter()
                    .position(|other| !other.stream().is_some_and(|s| s.appended()))
                    .map_or(ordered.len(), |offset| at + 1 + offset);
                // Later sibling under same parent, or a later same-kind top-level parent.
                ordered[at + 1..next_top]
                    .iter()
                    .any(|other| other.kind == track.kind)
                    || ordered[next_top..].iter().any(|other| {
                        !other.stream().is_some_and(|s| s.appended()) && other.kind == track.kind
                    })
            }
        };
        room.then(|| track.id.clone())
    }

    /// Reorder step rank of screen `row` within the current track's drag band,
    /// skipping non-ordered rows (`chapters`, tags) and unrelated hierarchy levels.
    pub fn track_drag_position(&self, row: usize) -> Option<usize> {
        let track = self.current_track()?;
        if !track.has_a_place_in_the_order() {
            return None;
        }
        let appended = track.stream().is_some_and(|s| s.appended());
        let rows = self.rows();

        if !appended {
            let count = rows
                .iter()
                .enumerate()
                .take_while(|(at, _)| *at <= row)
                .filter(|(_, entry)| {
                    entry
                        .track()
                        .and_then(|idx| self.state.track(idx))
                        .is_some_and(|other| {
                            other.has_a_place_in_the_order()
                                && !other.stream().is_some_and(|s| s.appended())
                        })
                })
                .count();
            return Some(count.saturating_sub(1));
        }

        // For an appended track of kind K, each single step swaps with an appended track
        // of kind K or crosses a non-first top-level parent of kind K.
        let mut seen_first_parent = false;
        let mut ranks: Vec<usize> = Vec::new();
        for (at, entry) in rows.iter().enumerate() {
            let Some(other) = entry.track().and_then(|idx| self.state.track(idx)) else {
                continue;
            };
            if !other.has_a_place_in_the_order() || other.kind != track.kind {
                continue;
            }
            if other.stream().is_some_and(|s| s.appended()) {
                ranks.push(at);
            } else if !seen_first_parent {
                seen_first_parent = true;
            } else {
                ranks.push(at);
            }
        }
        Some(
            ranks
                .into_iter()
                .take_while(|at| *at <= row)
                .count()
                .saturating_sub(1),
        )
    }

    /// File ID to move when a step in `direction` stays within the file's sibling band.
    pub(super) fn file_step(&self, direction: Direction) -> Option<String> {
        let file = self.state.files.get(self.files.cursor())?;

        let band: Vec<&crate::model::File> = self
            .state
            .files
            .iter()
            .filter(|other| other.appended_to == file.appended_to)
            .collect();
        let at = band.iter().position(|other| other.id == file.id)?;

        let room = match direction {
            Direction::Up => at > 0,
            Direction::Down => at + 1 < band.len(),
        };

        room.then(|| file.id.clone())
    }

    /// Index within the current file's sibling band corresponding to screen `row`.
    pub fn band_position(&self, row: usize) -> Option<usize> {
        let file = self.state.files.get(self.files.cursor())?;
        let members = self
            .state
            .files
            .iter()
            .enumerate()
            .filter(|(_, other)| other.appended_to == file.appended_to)
            .map(|(at, _)| at);

        Some(
            members
                .take_while(|at| *at <= row)
                .count()
                .saturating_sub(1),
        )
    }

    pub fn file_under_cursor(&self) -> Option<&crate::model::File> {
        match self.focus == Focus::Files {
            true => self.state.files.get(self.files.cursor()),
            false => None,
        }
    }
}
