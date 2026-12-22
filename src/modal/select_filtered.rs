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
    text::{Line, Span},
    widgets::{ListItem, Paragraph},
};

use super::ModalSignal;
use super::render::{
    picker_area, render_picker_badge, render_picker_hints,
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

mod grouped;

use grouped::GroupedItems;

/// The label in front of the live query.
const FILTER_LABEL: &str = "Filter: ";

/// The keys of the modal.
const FILTER_HINTS: [(&str, &str); 3] =
    [("type", "filter"), ("Enter", "pick"), ("Esc", "cancel")];

/// The keys of the modal with hidden items, by whether they are shown.
const fn hints(is_revealed: bool) -> [(&'static str, &'static str); 4] {
    let toggle = if is_revealed { "hide" } else { "show all" };
    let [filter, pick, cancel] = FILTER_HINTS;
    [filter, ("Tab", toggle), pick, cancel]
}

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

/// Items [`select_filtered`] leaves out until `Tab` shows them, so a host can
/// apply a filter of its own without items going missing unnoticed.
///
/// A line under the query counts those of them that match it, followed by
/// `note` while they are left out and by `revealed_note` while they are shown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HiddenItems {
    /// The indices of the items.
    pub items: Vec<usize>,
    /// The text after the count while they are left out ("hidden by a
    /// filter").
    pub note: String,
    /// The text after the count while `Tab` shows them, dimmed.
    pub revealed_note: String,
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
    /// Items left out until `Tab` shows them. Without any, `Tab` does nothing
    /// and there is no line about them.
    pub hidden: HiddenItems,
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
/// [`FilterOptions::hidden`] leaves items out, with a line that counts them;
/// `Tab` shows and hides them, the cursor staying on its item where it can.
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
    let mut state = FilterState::new(&list, options);
    popup_with_paste(
        tui,
        &mut state,
        |area, _| box_area(area, &list, &options.hidden),
        |frame, _| render_bg(frame),
        |frame, rect, state: &FilterState| {
            render(frame, rect, (skin, title), &list, state);
        },
        |state, key| state.handle_key(key, &list),
        |state, text| {
            state.paste(&text, &list);
            PopupFlow::Continue
        },
    )
}

/// The box for every row, matched or not, so it keeps its size: the query
/// line, the line about the `hidden` items if any, and the rows.
fn box_area(area: Rect, list: &GroupedItems<'_>, hidden: &HiddenItems) -> Rect {
    if hidden.items.is_empty() {
        let rows = list.row_count() + 1;
        return picker_area(area, rows, list.width(), &FILTER_HINTS);
    }
    let count = hidden.items.len();
    let width = [&hidden.note, &hidden.revealed_note]
        .map(|note| hidden_line(count, note).width())
        .into_iter()
        .fold(list.width(), usize::max);
    // The wider hints of the two, so the box keeps its size over `Tab`
    picker_area(area, list.row_count() + 2, width, &hints(false))
}

/// The line about `count` items that are hidden, or shown on request.
fn hidden_line(count: usize, note: &str) -> Line<'static> {
    Line::raw(format!("{count} {note}"))
}

/// The query, the items it leaves and the cursor among them.
struct FilterState {
    query: String,
    caret: TextCursor,
    haystacks: Vec<String>,
    /// Per item: whether it is left out until `is_revealed`.
    is_hidden: Vec<bool>,
    /// Whether `Tab` shows the hidden items.
    is_revealed: bool,
    /// How many hidden items match the query, shown or not.
    hidden_matches: usize,
    /// The texts about them.
    hidden: HiddenItems,
    fuzzy: Fuzzy,
    /// The shown items, in the order they are drawn.
    visible: Vec<usize>,
    /// The cursor's position in `visible`.
    cursor: usize,
    offset: Cell<usize>,
    viewport: Cell<usize>,
}

impl FilterState {
    fn new(list: &GroupedItems<'_>, options: &FilterOptions) -> Self {
        let mut is_hidden = vec![false; list.items.len()];
        for &index in &options.hidden.items {
            if let Some(flag) = is_hidden.get_mut(index) {
                *flag = true;
            }
        }
        let mut state = Self {
            query: String::new(),
            caret: TextCursor::at(0),
            haystacks: list.items.iter().map(ToString::to_string).collect(),
            is_hidden,
            is_revealed: false,
            hidden_matches: 0,
            hidden: options.hidden.clone(),
            fuzzy: Fuzzy::new(),
            visible: Vec::new(),
            cursor: 0,
            offset: Cell::new(0),
            viewport: Cell::new(1),
        };
        state.refilter(list);
        state.move_to(options.initial);
        state
    }

    /// Whether any item is left out until `Tab` shows it.
    fn has_hidden(&self) -> bool {
        self.is_hidden.contains(&true)
    }

    /// Puts the cursor on the item at `index`; leaves it when that is not
    /// shown.
    fn move_to(&mut self, index: usize) {
        let shown = self.visible.iter().position(|&shown| shown == index);
        self.cursor = shown.unwrap_or(self.cursor);
    }

    /// Shows the hidden items or leaves them out again. The cursor stays on
    /// its item, else goes to the best match.
    fn toggle_hidden(&mut self, list: &GroupedItems<'_>) {
        let item = self.visible.get(self.cursor).copied();
        self.is_revealed = !self.is_revealed;
        self.refilter(list);
        if let Some(index) = item {
            self.move_to(index);
        }
    }

    /// The line about the hidden items that match the query, blank for none.
    fn hidden_note(&self) -> Line<'static> {
        if self.hidden_matches == 0 {
            return Line::default();
        }
        let note = if self.is_revealed {
            &self.hidden.revealed_note
        } else {
            &self.hidden.note
        };
        hidden_line(self.hidden_matches, note)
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
            KeyCode::Tab if self.has_hidden() => self.toggle_hidden(list),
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
        self.hidden_matches = 0;
        for (index, haystack) in self.haystacks.iter().enumerate() {
            let Some(score) = self.fuzzy.score(haystack, &self.query) else {
                continue;
            };
            let is_hidden = self.is_hidden[index];
            self.hidden_matches += usize::from(is_hidden);
            if !is_hidden || self.is_revealed {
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

/// Draws the box: the query line, the line about hidden items, the shown rows
/// and the hints.
fn render(
    frame: &mut Frame,
    rect: Rect,
    (skin, title): (&Skin, &str),
    list: &GroupedItems<'_>,
    state: &FilterState,
) {
    let inner = overlay::framed(frame, rect, skin, title);
    let hints = hints(state.is_revealed);
    let mut head = vec![query_line(state, skin, usize::from(inner.width))];
    let body = if state.has_hidden() {
        head.push(state.hidden_note().style(style::muted(&skin.palette)));
        render_picker_hints(frame, inner, skin, &hints)
    } else {
        render_picker_hints(frame, inner, skin, &FILTER_HINTS)
    };
    let head_rows = u16::try_from(head.len()).unwrap_or(1);
    let head_area = Rect {
        height: body.height.min(head_rows),
        ..body
    };
    frame.render_widget(Paragraph::new(head), head_area);
    let list_area = Rect {
        y: body.y + head_area.height,
        height: body.height - head_area.height,
        ..body
    };
    let viewport = usize::from(list_area.height);
    state.viewport.set(viewport);
    if state.visible.is_empty() {
        return;
    }
    let rows = list.rows(state, skin);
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
