//! The single-select modal whose items can answer to a key: [`select_with`].
//!
//! A unique key picks its item at once; a key shared by several items walks
//! the cursor through them instead, so the user can still choose with `Enter`.
//!
//! A note ([`SelectOptions::note`]) stands above the entries: lines the caller
//! builds for a width and styles, for what the frame title cannot hold. The
//! box widens to the widest note line, up to [`NOTE_MAX_WIDTH`], as the date
//! picker's does.

use std::cell::Cell;
use std::fmt;
use std::io;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::Rect,
    style::Style,
    text::{Line, Span},
    widgets::{ListItem, Paragraph},
};

use super::ModalSignal;
use super::picker::{navigate_list, navigate_list_without_vim};
use super::render::{
    PICKER_ROW_CHROME, SELECT_HINTS, labels_width, picker_area,
    render_picker_badge, render_picker_hints, render_picker_list,
};
use crate::{
    chrome::MODAL_CHROME_WIDTH,
    date_picker::{NOTE_MAX_WIDTH, NoteFn},
    input,
    overlay::{self, PopupFlow, popup},
    style,
    terminal::Tui,
    theme::Skin,
};

/// Columns the `[K] ` key prefix takes, also for a row without a key.
const KEY_PREFIX_BLANK: &str = "    ";

/// Columns the check mark after the entry that applies takes (gap and glyph).
const CURRENT_MARK_WIDTH: usize = 2;

/// One entry of [`select_with`]: its label, its style and the key that picks
/// it.
///
/// # Examples
///
/// ```
/// use ratada::modal::SelectItem;
/// use ratatui::style::{Color, Style};
///
/// let item = SelectItem::new("Kinder")
///     .style(Style::default().fg(Color::Yellow))
///     .hotkey('K');
/// assert_eq!(item.hotkey, Some('K'));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectItem {
    /// The text shown for the entry.
    pub label: String,
    /// The style of the label; the default draws it plain.
    pub style: Style,
    /// The key that picks the entry, or `None` for none. Letters match
    /// regardless of case; a space or a control character counts as none.
    pub hotkey: Option<char>,
}

impl SelectItem {
    /// Creates a plain entry without a key.
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            style: Style::default(),
            hotkey: None,
        }
    }

    /// Returns the entry drawn in `style`.
    #[must_use]
    pub fn style(self, style: Style) -> Self {
        Self { style, ..self }
    }

    /// Returns the entry picked by `key`.
    #[must_use]
    pub fn hotkey(self, key: char) -> Self {
        Self {
            hotkey: Some(key),
            ..self
        }
    }

    /// The entry's key, unless it is one no keypress can match.
    fn usable_hotkey(&self) -> Option<char> {
        self.hotkey
            .filter(|key| !key.is_control() && !key.is_whitespace())
    }

    /// Whether `pressed` is this entry's key (letters case-insensitively).
    fn answers_to(&self, pressed: char) -> bool {
        self.usable_hotkey()
            .is_some_and(|key| key.to_lowercase().eq(pressed.to_lowercase()))
    }
}

/// Opt-in behaviour of [`select_with`].
#[derive(Clone, Copy)]
pub struct SelectOptions<'a> {
    /// `j`/`k` move the cursor, as in [`super::select`]. Turn this off when an
    /// item's key is `j` or `k`, which navigation would otherwise take first.
    pub vim_keys: bool,
    /// The entry that applies right now. The list opens on it (instead of
    /// `initial`) and it keeps the check glyph after its label while the
    /// cursor moves on, so the user always sees what is set. `None` marks
    /// nothing.
    pub current: Option<usize>,
    /// Lines above the entries that say what is chosen for (the item a
    /// question is about, in full), or `None`. A blank line separates them
    /// from the entries.
    pub note: Option<NoteFn<'a>>,
}

impl fmt::Debug for SelectOptions<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SelectOptions")
            .field("vim_keys", &self.vim_keys)
            .field("current", &self.current)
            .field("note", &self.note.map(|_| "<fn>"))
            .finish()
    }
}

impl Default for SelectOptions<'_> {
    /// The behaviour of [`super::select`]: `j`/`k` move the cursor, no entry
    /// is marked as current.
    fn default() -> Self {
        Self {
            vim_keys: true,
            current: None,
            note: None,
        }
    }
}

/// Lets the user pick one entry from `items`, each with its own style and an
/// optional key; `Esc` cancels.
///
/// A key that belongs to exactly one entry picks it at once, like `Enter` on
/// it. A key shared by several entries moves the cursor to the next of them
/// below the cursor, wrapping to the first, and leaves the list open. Ctrl and
/// Alt chords are never keys. When any entry has a key, every row starts with
/// a dimmed `[K] ` (letters shown in upper case), or blanks where an entry has
/// none, so the labels stay aligned. With no keys and default options this is
/// [`super::select_styled`].
///
/// # Errors
///
/// Returns an I/O error when drawing or reading input fails.
pub fn select_with(
    tui: &mut Tui,
    skin: &Skin,
    title: &str,
    items: &[SelectItem],
    initial: usize,
    options: &SelectOptions<'_>,
    render_bg: impl Fn(&mut Frame),
) -> io::Result<ModalSignal<usize>> {
    if items.is_empty() {
        return Ok(ModalSignal::Cancelled);
    }
    let current = options.current.filter(|index| *index < items.len());
    let mut cursor = current.unwrap_or(initial).min(items.len() - 1);
    let page_rows = Cell::new(1usize);
    popup(
        tui,
        &mut cursor,
        |area, _| {
            let width = keyed_width(items, current.is_some());
            noted_area(area, items.len(), width, options)
        },
        |frame, _| render_bg(frame),
        |frame, rect, cursor: &usize| {
            let list = KeyedList {
                title,
                items,
                current,
                note: options.note,
            };
            page_rows.set(list.render(frame, skin, *cursor, rect));
        },
        |cursor, key| {
            if navigate(cursor, key, items.len(), page_rows.get(), *options) {
                return PopupFlow::Continue;
            }
            match key.code {
                KeyCode::Enter => PopupFlow::Done(*cursor),
                KeyCode::Esc => PopupFlow::Cancelled,
                _ => apply_hotkey(cursor, key, items),
            }
        },
    )
}

/// Where a pressed key leads in a keyed list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HotkeyHit {
    /// The key belongs to this entry alone: pick it.
    Pick(usize),
    /// The key is shared: move the cursor to this entry.
    Move(usize),
    /// No entry has the key.
    Miss,
}

/// Resolves `pressed` against the keys of `items`, the cursor standing on
/// `cursor`: a unique key picks, a shared one steps to the next match below
/// the cursor (wrapping to the first).
pub(super) fn hotkey_hit(
    items: &[SelectItem],
    cursor: usize,
    pressed: char,
) -> HotkeyHit {
    let matches: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| item.answers_to(pressed))
        .map(|(index, _)| index)
        .collect();
    match matches.as_slice() {
        [] => HotkeyHit::Miss,
        [only] => HotkeyHit::Pick(*only),
        [first, ..] => {
            let next = matches.iter().find(|&&index| index > cursor);
            HotkeyHit::Move(*next.unwrap_or(first))
        }
    }
}

/// Applies the list-navigation keys, with or without `j`/`k` as `options`
/// say.
fn navigate(
    cursor: &mut usize,
    key: KeyEvent,
    len: usize,
    page: usize,
    options: SelectOptions<'_>,
) -> bool {
    if options.vim_keys {
        navigate_list(cursor, key, len, page)
    } else {
        navigate_list_without_vim(cursor, key, len, page)
    }
}

/// Turns a bare character into a pick or a cursor move; any other key leaves
/// the list as it is.
fn apply_hotkey(
    cursor: &mut usize,
    key: KeyEvent,
    items: &[SelectItem],
) -> PopupFlow<usize> {
    let KeyCode::Char(pressed) = key.code else {
        return PopupFlow::Continue;
    };
    if !input::is_bare_character(key) {
        return PopupFlow::Continue;
    }
    match hotkey_hit(items, *cursor, pressed) {
        HotkeyHit::Pick(index) => PopupFlow::Done(index),
        HotkeyHit::Move(index) => {
            *cursor = index;
            PopupFlow::Continue
        }
        HotkeyHit::Miss => PopupFlow::Continue,
    }
}

/// The columns the widest row of a keyed list needs: the key column (when
/// any entry has a key), the label and the check of the current entry.
fn keyed_width(items: &[SelectItem], has_current: bool) -> usize {
    let has_keys = items.iter().any(|item| item.usable_hotkey().is_some());
    let labels = labels_width(items.iter().map(|item| item.label.as_str()));
    let keys = if has_keys { KEY_PREFIX_BLANK.len() } else { 0 };
    let mark = if has_current { CURRENT_MARK_WIDTH } else { 0 };
    keys + labels + mark
}

/// The box of a list of `count` entries, `width` columns each, in `area`:
/// [`picker_area`], wider for a note's widest line and taller by its lines
/// and the blank line under it.
fn noted_area(
    area: Rect,
    count: usize,
    width: usize,
    options: &SelectOptions<'_>,
) -> Rect {
    let Some(note) = options.note else {
        return picker_area(area, count, width, &SELECT_HINTS);
    };
    let list = width.saturating_add(PICKER_ROW_CHROME);
    let room = usize::from(
        area.width
            .saturating_sub(MODAL_CHROME_WIDTH)
            .min(NOTE_MAX_WIDTH),
    )
    .max(list);
    let widest = note(columns(room)).iter().map(Line::width).max();
    let content = widest.unwrap_or(0).clamp(list, room);
    let width = content.saturating_sub(PICKER_ROW_CHROME);
    // The width decides how the note wraps, and so how many rows it takes
    let wide = picker_area(area, count, width, &SELECT_HINTS);
    let inner = wide.width.saturating_sub(MODAL_CHROME_WIDTH);
    let rows = note(inner).len() + 1;
    picker_area(area, count + rows, width, &SELECT_HINTS)
}

/// `width` as the columns a note is built for.
fn columns(width: usize) -> u16 {
    u16::try_from(width).unwrap_or(u16::MAX)
}

/// What the keyed picker draws: its frame title, the note above its
/// entries, its entries and the entry that applies.
struct KeyedList<'a> {
    title: &'a str,
    items: &'a [SelectItem],
    current: Option<usize>,
    note: Option<NoteFn<'a>>,
}

impl KeyedList<'_> {
    /// Draws the framed list with its key column and position badge, and
    /// returns the viewport height for page-wise navigation.
    fn render(
        &self,
        frame: &mut Frame,
        skin: &Skin,
        cursor: usize,
        rect: Rect,
    ) -> usize {
        let framed = overlay::framed(frame, rect, skin, self.title);
        let below = render_picker_hints(frame, framed, skin, &SELECT_HINTS);
        let inner = self.render_note(frame, below);
        let has_keys =
            self.items.iter().any(|item| item.usable_hotkey().is_some());
        let key_style = style::fg(skin.palette.foreground_dim);
        let check_style = style::accent(&skin.palette);
        let entries: Vec<ListItem> = self
            .items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let mut spans = Vec::with_capacity(3);
                if has_keys {
                    spans.push(Span::styled(key_prefix(item), key_style));
                }
                spans.push(Span::styled(item.label.clone(), item.style));
                if self.current == Some(index) {
                    let check = format!(" {}", skin.glyphs.check);
                    spans.push(Span::styled(check, check_style));
                }
                ListItem::new(Line::from(spans))
            })
            .collect();
        let total = self.items.len();
        let viewport =
            render_picker_list(frame, inner, entries, total, cursor, skin);
        render_picker_badge(frame, rect, skin, total, cursor);
        viewport
    }
}

impl KeyedList<'_> {
    /// Draws the note at the top of `inner` with the blank line under it,
    /// and returns the room left for the entries; all of `inner` without a
    /// note.
    fn render_note(&self, frame: &mut Frame, inner: Rect) -> Rect {
        let Some(note) = self.note else {
            return inner;
        };
        let lines = note(inner.width);
        let rows = u16::try_from(lines.len() + 1)
            .unwrap_or(u16::MAX)
            .min(inner.height.saturating_sub(1));
        let area = Rect {
            height: rows,
            ..inner
        };
        frame.render_widget(Paragraph::new(lines), area);
        Rect {
            y: inner.y + rows,
            height: inner.height - rows,
            ..inner
        }
    }
}

/// The `[K] ` column of one row: the key in upper case, or blanks.
pub(super) fn key_prefix(item: &SelectItem) -> String {
    match item.usable_hotkey() {
        Some(key) => format!("[{}] ", key.to_uppercase()),
        None => KEY_PREFIX_BLANK.to_string(),
    }
}

#[cfg(test)]
mod tests;
