//! The single-select modal with a live fuzzy filter: [`select_filtered`].
//!
//! For lists too long to walk: typing narrows them, the arrows move through
//! what is left. Headings on two levels ([`Heading`]) can group the items; the
//! groups then keep their order while the query narrows them, and the cursor
//! goes to the best match instead of the best match coming to the top.

use std::cell::Cell;
use std::io;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::Rect,
    style::Modifier,
    text::{Line, Span},
    widgets::{ListItem, Paragraph},
};

use super::ModalSignal;
use super::render::{
    heading_style, picker_area, render_picker_badge, render_picker_hints,
    render_scrolled_picker_list,
};
use crate::{
    fuzzy::Fuzzy,
    input::{self, EditMode, TextCursor},
    nav::{self, ScrollView},
    overlay::{self, PopupFlow, popup_with_paste},
    style,
    terminal::Tui,
    theme::Skin,
};

/// The label in front of the live query.
const FILTER_LABEL: &str = "Filter: ";

/// The keys of the modal.
const FILTER_HINTS: [(&str, &str); 3] =
    [("type", "filter"), ("Enter", "pick"), ("Esc", "cancel")];

/// Columns a row stands in per heading above it.
const INDENT_WIDTH: usize = 2;

/// The level of a [`Heading`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadingLevel {
    /// The outer level; it ends the group and the subgroup before it.
    Group,
    /// The level inside a group (or on its own, without groups); it ends the
    /// subgroup before it.
    Subgroup,
}

/// A title above the items it groups: from `index` up to the next heading of
/// its own level or an outer one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heading {
    /// The item the heading stands above.
    pub index: usize,
    /// The level.
    pub level: HeadingLevel,
    /// The text shown.
    pub text: String,
}

impl Heading {
    /// A heading of the outer level above the item at `index`.
    #[must_use]
    pub fn group(index: usize, text: impl Into<String>) -> Self {
        Self {
            index,
            level: HeadingLevel::Group,
            text: text.into(),
        }
    }

    /// A heading of the inner level above the item at `index`.
    #[must_use]
    pub fn subgroup(index: usize, text: impl Into<String>) -> Self {
        Self {
            index,
            level: HeadingLevel::Subgroup,
            text: text.into(),
        }
    }
}

/// Opt-in behaviour of [`select_filtered`]; the default is a flat list opened
/// on its first item.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FilterOptions {
    /// The item the cursor opens on (the first one when out of range).
    pub initial: usize,
    /// Headings that group the items, at one index in their order here. The
    /// cursor skips them, the query does not search them, and the returned
    /// index and the position badge count the items alone. A heading without
    /// a shown item is not drawn.
    pub headings: Vec<Heading>,
}

/// Lets the user pick one of `items` with a live fuzzy filter; returns its
/// index into `items`.
///
/// Typing edits the query (with the caret keys, selection and clipboard of
/// every text field), `↑`/`↓` and `PgUp`/`PgDn` move the cursor, `Enter` picks
/// and `Esc` cancels. `Enter` with no match cancels too, and so do empty
/// `items`. The box keeps its size while the query narrows the list.
///
/// Without [`FilterOptions::headings`] the matches are ranked, best first.
/// With headings the items keep their order under them, a group without a
/// match disappears, and the cursor goes to the best match.
///
/// # Errors
///
/// Returns an I/O error when drawing or reading input fails.
pub fn select_filtered(
    tui: &mut Tui,
    skin: &Skin,
    title: &str,
    items: &[Line<'static>],
    options: &FilterOptions,
    render_bg: impl Fn(&mut Frame),
) -> io::Result<ModalSignal<usize>> {
    if items.is_empty() {
        return Ok(ModalSignal::Cancelled);
    }
    let list = GroupedItems::new(items, &options.headings);
    let mut state = FilterState::new(items, &list, options.initial);
    popup_with_paste(
        tui,
        &mut state,
        |area, _| {
            // The query line, then every row, matched or not
            let rows = list.row_count() + 1;
            picker_area(area, rows, list.width(), &FILTER_HINTS)
        },
        |frame, _| render_bg(frame),
        |frame, rect, state: &FilterState| {
            render(frame, rect, skin, title, &list, state);
        },
        |state, key| state.handle_key(key, &list),
        |state, text| {
            state.paste(&text, &list);
            PopupFlow::Continue
        },
    )
}

/// The headings above one item, by their index into the headings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Place {
    group: Option<usize>,
    subgroup: Option<usize>,
}

impl Place {
    /// The headings the item stands under.
    fn depth(self) -> usize {
        usize::from(self.group.is_some()) + usize::from(self.subgroup.is_some())
    }
}

/// The items with the headings each stands under.
struct GroupedItems<'a> {
    items: &'a [Line<'static>],
    headings: Vec<&'a Heading>,
    places: Vec<Place>,
}

/// The rows drawn for the shown items.
struct Rows {
    lines: Vec<Line<'static>>,
    /// The row of the cursor's item.
    cursor: usize,
    /// The first of the headings directly above it, else its own row.
    lead: usize,
}

impl<'a> GroupedItems<'a> {
    fn new(items: &'a [Line<'static>], headings: &'a [Heading]) -> Self {
        let mut headings: Vec<&Heading> = headings.iter().collect();
        headings.sort_by_key(|heading| heading.index);
        let mut place = Place::default();
        let mut next = 0;
        let mut places = Vec::with_capacity(items.len());
        for index in 0..items.len() {
            while let Some(heading) =
                headings.get(next).filter(|found| found.index <= index)
            {
                place = match heading.level {
                    HeadingLevel::Group => Place {
                        group: Some(next),
                        subgroup: None,
                    },
                    HeadingLevel::Subgroup => Place {
                        subgroup: Some(next),
                        ..place
                    },
                };
                next += 1;
            }
            places.push(place);
        }
        Self {
            items,
            headings,
            places,
        }
    }

    fn is_grouped(&self) -> bool {
        !self.headings.is_empty()
    }

    /// The rows of the `visible` items under their headings, the cursor on
    /// the item at `cursor` of them.
    fn rows(&self, visible: &[usize], cursor: usize, skin: &Skin) -> Rows {
        let mut rows = Rows {
            lines: Vec::new(),
            cursor: 0,
            lead: 0,
        };
        let mut above = Place::default();
        for (position, &index) in visible.iter().enumerate() {
            let place = self.places[index];
            let lead = rows.lines.len();
            rows.lines.extend(self.new_headings(above, place, skin));
            if position == cursor {
                rows.cursor = rows.lines.len();
                rows.lead = lead;
            }
            rows.lines.push(indented(&self.items[index], place.depth()));
            above = place;
        }
        rows
    }

    /// The heading lines between an item at `above` and the next at `place`.
    fn new_headings(
        &self,
        above: Place,
        place: Place,
        skin: &Skin,
    ) -> Vec<Line<'static>> {
        let style = heading_style(skin);
        let mut lines = Vec::new();
        if let Some(index) = place.group.filter(|_| place.group != above.group)
        {
            let text = self.headings[index].text.clone();
            lines.push(Line::from(Span::styled(text, style)));
        }
        let is_new = place.subgroup != above.subgroup;
        if let Some(index) = place.subgroup.filter(|_| is_new) {
            let text = self.headings[index].text.clone();
            let style = style.remove_modifier(Modifier::BOLD);
            let line = Line::from(Span::styled(text, style));
            lines.push(indented(&line, place.depth() - 1));
        }
        lines
    }

    /// The rows with every item shown.
    fn row_count(&self) -> usize {
        let mut above = Place::default();
        let mut count = self.items.len();
        for &place in &self.places {
            count += usize::from(
                place.group.is_some() && place.group != above.group,
            );
            count += usize::from(
                place.subgroup.is_some() && place.subgroup != above.subgroup,
            );
            above = place;
        }
        count
    }

    /// The widest row in display columns, the query label included.
    fn width(&self) -> usize {
        let items =
            self.items.iter().zip(&self.places).map(|(item, place)| {
                item.width() + place.depth() * INDENT_WIDTH
            });
        // A subgroup's title stands in by at most one level
        let titles = self.headings.iter().map(|heading| {
            let indent = match heading.level {
                HeadingLevel::Group => 0,
                HeadingLevel::Subgroup => INDENT_WIDTH,
            };
            Line::raw(heading.text.as_str()).width() + indent
        });
        let widest = items.chain(titles).max().unwrap_or(0);
        widest.max(FILTER_LABEL.len() + 1)
    }
}

/// `line` moved in by `depth` levels.
fn indented(line: &Line<'static>, depth: usize) -> Line<'static> {
    let mut line = line.clone();
    if depth > 0 {
        line.spans
            .insert(0, Span::raw(" ".repeat(depth * INDENT_WIDTH)));
    }
    line
}

/// The query, the items it leaves and the cursor among them.
struct FilterState {
    query: String,
    caret: TextCursor,
    haystacks: Vec<String>,
    fuzzy: Fuzzy,
    /// The shown items, in the order they are drawn.
    visible: Vec<usize>,
    /// The cursor's position in `visible`.
    cursor: usize,
    offset: Cell<usize>,
    viewport: Cell<usize>,
}

impl FilterState {
    fn new(
        items: &[Line<'static>],
        list: &GroupedItems<'_>,
        initial: usize,
    ) -> Self {
        let mut state = Self {
            query: String::new(),
            caret: TextCursor::at(0),
            haystacks: items.iter().map(ToString::to_string).collect(),
            fuzzy: Fuzzy::new(),
            visible: Vec::new(),
            cursor: 0,
            offset: Cell::new(0),
            viewport: Cell::new(1),
        };
        state.refilter(list);
        if initial < items.len() {
            state.cursor = initial;
        }
        state
    }

    /// Applies one key: list navigation, the pick, or an edit of the query.
    fn handle_key(
        &mut self,
        key: KeyEvent,
        list: &GroupedItems<'_>,
    ) -> PopupFlow<usize> {
        let count = self.visible.len();
        let page = self.viewport.get().max(1).cast_signed();
        match key.code {
            KeyCode::Up => self.cursor = nav::step(self.cursor, count, -1),
            KeyCode::Down => self.cursor = nav::step(self.cursor, count, 1),
            KeyCode::PageUp => {
                self.cursor = nav::step_clamped(self.cursor, count, -page);
            }
            KeyCode::PageDown => {
                self.cursor = nav::step_clamped(self.cursor, count, page);
            }
            KeyCode::Enter => {
                return match self.visible.get(self.cursor) {
                    Some(&index) => PopupFlow::Done(index),
                    None => PopupFlow::Cancelled,
                };
            }
            KeyCode::Esc => return PopupFlow::Cancelled,
            _ => self.edit(list, |query, caret| {
                input::apply_edit_key(
                    query,
                    caret,
                    key,
                    EditMode::SingleLine,
                    None,
                );
            }),
        }
        PopupFlow::Continue
    }

    /// Inserts pasted `text` into the query.
    fn paste(&mut self, text: &str, list: &GroupedItems<'_>) {
        self.edit(list, |query, caret| {
            input::paste_text(query, caret, EditMode::SingleLine, None, text);
        });
    }

    /// Runs `change` on the query and filters again when the text changed
    /// (a caret move leaves the list and its cursor alone).
    fn edit(
        &mut self,
        list: &GroupedItems<'_>,
        change: impl FnOnce(&mut String, &mut TextCursor),
    ) {
        let before = self.query.clone();
        change(&mut self.query, &mut self.caret);
        if self.query != before {
            self.refilter(list);
        }
    }

    /// Derives the shown items from the query and puts the cursor on the best
    /// match: the top one of a ranked list, the first of the highest score
    /// among groups that keep their order.
    fn refilter(&mut self, list: &GroupedItems<'_>) {
        let mut scored: Vec<(usize, u32)> = Vec::new();
        for (index, haystack) in self.haystacks.iter().enumerate() {
            if let Some(score) = self.fuzzy.score(haystack, &self.query) {
                scored.push((index, score));
            }
        }
        if !list.is_grouped() {
            // Stable, so equal scores keep the order of the items
            scored.sort_by_key(|&(_, score)| std::cmp::Reverse(score));
        }
        let best = scored.iter().map(|&(_, score)| score).max();
        self.cursor = scored
            .iter()
            .position(|&(_, score)| Some(score) == best)
            .unwrap_or(0);
        self.visible = scored.into_iter().map(|(index, _)| index).collect();
    }
}

/// Draws the box: the query line, the shown rows and the hints.
fn render(
    frame: &mut Frame,
    rect: Rect,
    skin: &Skin,
    title: &str,
    list: &GroupedItems<'_>,
    state: &FilterState,
) {
    let inner = overlay::framed(frame, rect, skin, title);
    let body = render_picker_hints(frame, inner, skin, &FILTER_HINTS);
    let query_area = Rect {
        height: body.height.min(1),
        ..body
    };
    frame.render_widget(
        Paragraph::new(query_line(state, skin, usize::from(body.width))),
        query_area,
    );
    let list_area = Rect {
        y: body.y + query_area.height,
        height: body.height - query_area.height,
        ..body
    };
    let viewport = usize::from(list_area.height);
    state.viewport.set(viewport);
    if state.visible.is_empty() {
        return;
    }
    let rows = list.rows(&state.visible, state.cursor, skin);
    let view = ScrollView {
        total: rows.lines.len(),
        offset: state.offset.get(),
        viewport,
    };
    // The headings above the cursor come along, the cursor itself wins
    let offset = nav::keep_visible(view, rows.lead);
    let offset = nav::keep_visible(ScrollView { offset, ..view }, rows.cursor);
    state.offset.set(offset);
    let entries = rows.lines.into_iter().map(ListItem::new).collect();
    let view = ScrollView { offset, ..view };
    render_scrolled_picker_list(
        frame,
        list_area,
        entries,
        view,
        rows.cursor,
        skin,
    );
    render_picker_badge(frame, rect, skin, state.visible.len(), state.cursor);
}

/// The label and the query with its caret, windowed to `width` columns.
fn query_line(state: &FilterState, skin: &Skin, width: usize) -> Line<'static> {
    let label = Span::styled(FILTER_LABEL, style::fg(skin.palette.accent));
    let mut spans = vec![label];
    spans.extend(input::query_spans_at(
        &state.query,
        state.caret,
        &skin.palette,
        width.saturating_sub(FILTER_LABEL.len()).max(1),
    ));
    Line::from(spans)
}

#[cfg(test)]
mod tests;
