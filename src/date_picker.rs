//! Calendar date picker modal.
//!
//! A centred ISO date over a Monday-first month grid with today, the cursor day
//! and weekends coloured. Arrows / `hjkl` move by day/week, `PageUp`/`PageDown`
//! jump whole months, `Home`/`End` jump to the first/last day of the visible
//! month, `Enter` picks, `Del`/`Backspace` clears (when allowed) and `Esc`
//! cancels.
//!
//! `e` turns the header into a text field prefilled with the current date and
//! fully selected, for a date too far away to walk to. It takes `YYYY-MM-DD`,
//! `DD.MM.YYYY`, a two-digit year as `20YY`, and `DD.MM.` without a year, which
//! falls in the year the field opened over. The calendar follows the typed
//! value as soon as it parses; while it does not, the field is coloured as an
//! error and `Enter` does nothing. `Enter` returns the typed date, `Esc` leaves
//! the field and puts the cursor back.
//!
//! A column left of the grid shows the ISO calendar week of each row, the
//! cursor's week in the accent and today's a step brighter than the rest. It is
//! on by default; [`set_week_column`] hides it for this and the range picker.
//!
//! [`date_picker_with`] adds keys of the caller's own (an [`ExtraKey`], such as
//! "E inbox"): they appear in the hint footer and close the picker with
//! [`DatePick::Extra`]. It also takes a note above the calendar, lines the
//! caller styles that say what the date is for ("Recreate on", the task and
//! the dates taken already), for which the box widens, and a day filter that
//! keeps days out of reach (a host's blocked weekdays). [`date_picker`] offers
//! none of them, so it looks and behaves as it always did.

use std::io;

use chrono::{Datelike, Duration, Local, NaiveDate};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

use super::{
    chrome::MODAL_CHROME_HEIGHT,
    date_entry::{self, DateEntry, EntryAction, OPEN_KEY, Validity},
    date_text, input,
    layout::centered_rect,
    modal::ModalSignal,
    overlay::{self, PopupFlow, popup_with_paste},
    style,
    terminal::Tui,
};
use crate::{
    theme::{Palette, Skin},
    week_column::WeekGutter,
};

pub use crate::week_column::{WeekColumn, set_week_column, week_column};

mod extra;

pub use extra::{
    DatePick, DatePickerOptions, DayFilter, ExtraKey, NOTE_MAX_WIDTH, NoteFn,
    date_picker_with,
};

/// The columns of the calendar grid: seven three-column days and a lead.
const INNER_WIDTH: usize = 22;
/// The format the header prints and the typed entry opens with, shared with
/// the range picker so both spell a day the same way.
pub(super) const ISO_FORMAT: &str = "%Y-%m-%d";
/// The characters the longest typed date takes (`YYYY-MM-DD`, `DD.MM.YYYY`),
/// and with it the entry field's limit.
const ENTRY_MAX_LEN: usize = 10;
/// The Monday-first weekday headers, shared by the calendar pickers.
const WEEKDAY_NAMES: [&str; 7] = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];
/// The weekday index (Monday = 0) at which the weekend begins (Saturday).
const WEEKEND_START: u32 = 5;
/// How many days the cursor searches for one that may be picked before it
/// gives up: a year, so a filter that blocks every day cannot loop forever.
const SEARCH_DAYS: u32 = 366;

/// The picker state: the day under the cursor, the typed-entry field while it
/// is open, and the week-column setting the picker opened with.
struct Picker<'a> {
    cursor: NaiveDate,
    entry: Option<DateEntry<NaiveDate>>,
    week_column: WeekColumn,
    /// The caller's own keys, shown in the hints (none for `date_picker`).
    extra: Vec<ExtraKey>,
    /// The days that may be picked; every day when `None`.
    selectable: Option<DayFilter<'a>>,
}

impl Picker<'_> {
    /// Whether `day` may be picked.
    fn is_selectable(&self, day: NaiveDate) -> bool {
        self.selectable.is_none_or(|filter| filter(day))
    }

    /// The day the cursor lands on for a move to `target`: `target` when it
    /// may be picked, else the next day that may be, going `direction` (`1`
    /// or `-1`) from it, else `from` when none is found within
    /// [`SEARCH_DAYS`].
    fn settle(
        &self,
        target: NaiveDate,
        from: NaiveDate,
        direction: i64,
    ) -> NaiveDate {
        let mut day = target;
        for _ in 0..SEARCH_DAYS {
            if self.is_selectable(day) {
                return day;
            }
            day = shift(day, direction);
        }
        from
    }

    /// Moves the cursor by `days` and then on to the next day that may be
    /// picked in the direction of the move.
    fn move_by(&mut self, days: i64) {
        self.move_to(shift(self.cursor, days), days.signum());
    }

    /// Moves the cursor to `target`, or on from it `direction`, to a day that
    /// may be picked; it stays when there is none.
    fn move_to(&mut self, target: NaiveDate, direction: i64) {
        self.cursor = self.settle(target, self.cursor, direction);
    }
}

/// Opens the calendar at `current` (or today). `allow_clear` lets `Del` return
/// an empty date, and `e` opens a field for typing the date instead of walking
/// to it. Returns `Value(Some(date))` when picked, `Value(None)` when cleared,
/// `Cancelled` on `Esc`, `Quit` on the global quit chord.
pub fn date_picker(
    tui: &mut Tui,
    skin: &Skin,
    prompt: &str,
    current: Option<NaiveDate>,
    allow_clear: bool,
    render_bg: impl Fn(&mut Frame),
) -> io::Result<ModalSignal<Option<NaiveDate>>> {
    let options = DatePickerOptions {
        prompt,
        current,
        allow_clear,
        extra: &[],
        note: None,
        selectable: None,
    };
    Ok(match date_picker_with(tui, skin, &options, render_bg)? {
        ModalSignal::Value(DatePick::Date(date)) => ModalSignal::Value(date),
        // No extra key is offered, so none can close the picker; treat the
        // impossible case like Esc rather than panic.
        ModalSignal::Value(DatePick::Extra(_)) | ModalSignal::Cancelled => {
            ModalSignal::Cancelled
        }
        ModalSignal::Quit => ModalSignal::Quit,
    })
}

/// Applies one key in whichever mode the picker is in, or reports that it is
/// done.
///
/// A named function rather than a closure inside `popup_with_paste`, so the
/// guards below are reachable from a test: everything in the popup loop needs a
/// live terminal.
fn handle_key(
    state: &mut Picker<'_>,
    key: KeyEvent,
    allow_clear: bool,
) -> PopupFlow<Option<NaiveDate>> {
    match state.entry {
        Some(_) => handle_entry_key(state, key),
        None => handle_calendar_key(state, key, allow_clear),
    }
}

/// Applies one key while the entry field is open: `Enter` returns the typed
/// date once it parses, `Esc` closes the field and puts the cursor back, and
/// everything else edits the field - including the `Ctrl` chords the calendar
/// branch refuses.
fn handle_entry_key(
    state: &mut Picker<'_>,
    key: KeyEvent,
) -> PopupFlow<Option<NaiveDate>> {
    let selectable = state.selectable;
    let Some(entry) = state.entry.as_mut() else {
        return PopupFlow::Continue;
    };
    match entry.handle_key(key) {
        EntryAction::Committed => match typed_date(entry, selectable) {
            Some(date) => PopupFlow::Done(Some(date)),
            None => PopupFlow::Continue,
        },
        EntryAction::Aborted => {
            state.cursor = entry.snapshot();
            state.entry = None;
            PopupFlow::Continue
        }
        EntryAction::Edited => {
            preview(state);
            PopupFlow::Continue
        }
    }
}

/// Applies one key while the calendar has the keyboard.
fn handle_calendar_key(
    state: &mut Picker<'_>,
    key: KeyEvent,
    allow_clear: bool,
) -> PopupFlow<Option<NaiveDate>> {
    // The grid moves on bare keys only: in raw mode crossterm reports Ctrl+H as
    // `Char('h') + CONTROL`, so without this guard a chord would silently walk
    // the day cursor. The entry field needs those chords and is handled before
    // this branch, never behind the guard.
    if input::is_command(key) {
        return PopupFlow::Continue;
    }
    match key.code {
        KeyCode::Left | KeyCode::Char('h') => {
            state.move_by(-1);
            PopupFlow::Continue
        }
        KeyCode::Right | KeyCode::Char('l') => {
            state.move_by(1);
            PopupFlow::Continue
        }
        KeyCode::Up | KeyCode::Char('k') => {
            state.move_by(-7);
            PopupFlow::Continue
        }
        KeyCode::Down | KeyCode::Char('j') => {
            state.move_by(7);
            PopupFlow::Continue
        }
        KeyCode::PageUp => {
            state.move_to(add_months(state.cursor, -1), -1);
            PopupFlow::Continue
        }
        KeyCode::PageDown => {
            state.move_to(add_months(state.cursor, 1), 1);
            PopupFlow::Continue
        }
        KeyCode::Home => {
            state.move_to(first_of_month(state.cursor), 1);
            PopupFlow::Continue
        }
        KeyCode::End => {
            state.move_to(last_of_month(state.cursor), -1);
            PopupFlow::Continue
        }
        KeyCode::Char(OPEN_KEY) => {
            state.entry = Some(DateEntry::open(
                &state.cursor.format(ISO_FORMAT).to_string(),
                ENTRY_MAX_LEN,
                state.cursor,
            ));
            PopupFlow::Continue
        }
        KeyCode::Enter if state.is_selectable(state.cursor) => {
            PopupFlow::Done(Some(state.cursor))
        }
        KeyCode::Delete | KeyCode::Backspace if allow_clear => {
            PopupFlow::Done(None)
        }
        KeyCode::Esc => PopupFlow::Cancelled,
        _ => PopupFlow::Continue,
    }
}

/// Routes a bracketed paste into the entry field; the calendar has nothing to
/// paste into and ignores it.
fn handle_paste(
    state: &mut Picker<'_>,
    text: &str,
) -> PopupFlow<Option<NaiveDate>> {
    if let Some(entry) = state.entry.as_mut() {
        entry.paste(text);
        preview(state);
    }
    PopupFlow::Continue
}

/// Moves the calendar onto the typed date as soon as the text parses, so the
/// grid and the visible month follow the value being typed.
fn preview(state: &mut Picker<'_>) {
    let Some(entry) = state.entry.as_ref() else {
        return;
    };
    if let Some(date) = typed_date(entry, state.selectable) {
        state.cursor = date;
    }
}

/// The typed date when it parses and may be picked; `None` otherwise, so a
/// day the filter keeps out reads like a date that does not parse.
fn typed_date(
    entry: &DateEntry<NaiveDate>,
    selectable: Option<DayFilter<'_>>,
) -> Option<NaiveDate> {
    parse_entry(entry)
        .filter(|day| selectable.is_none_or(|filter| filter(*day)))
}

/// The parse behind the typed entry, yielding `None` while the text is not a
/// real date - an empty field included. The forms are those of
/// [`date_text`]; a day typed without a year falls in the year the field
/// opened over, not the one the live preview has moved to.
fn parse_entry(entry: &DateEntry<NaiveDate>) -> Option<NaiveDate> {
    date_text::parse_date(entry.text(), entry.snapshot().year())
}

/// The local date today.
pub(super) fn today() -> NaiveDate {
    Local::now().date_naive()
}

/// Moves `date` by `days` (may be negative).
pub(super) fn shift(date: NaiveDate, days: i64) -> NaiveDate {
    date + Duration::days(days)
}

/// Moves `date` by `months` (may be negative), clamping to a valid day.
pub(super) fn add_months(date: NaiveDate, months: i32) -> NaiveDate {
    let step = chrono::Months::new(months.unsigned_abs());
    let shifted = if months >= 0 {
        date.checked_add_months(step)
    } else {
        date.checked_sub_months(step)
    };
    shifted.unwrap_or(date)
}

/// The first day of the month containing `date`.
pub(super) fn first_of_month(date: NaiveDate) -> NaiveDate {
    date.with_day(1).unwrap_or(date)
}

/// The last day of the month containing `date`.
pub(super) fn last_of_month(date: NaiveDate) -> NaiveDate {
    // First of next month, stepped back one day.
    shift(add_months(first_of_month(date), 1), -1)
}

/// The Monday-first cells for the month containing `cursor`: leading `None`s for
/// the offset to the first weekday, one `Some(day)` per day, trailing `None`s to
/// fill the last week. Shared with the date-range picker.
pub(super) fn month_cells(cursor: NaiveDate) -> Vec<Option<NaiveDate>> {
    let first = first_of_month(cursor);
    let lead = first.weekday().num_days_from_monday() as usize;
    let mut cells: Vec<Option<NaiveDate>> = vec![None; lead];
    let mut day = first;
    while day.month() == cursor.month() {
        cells.push(Some(day));
        day = shift(day, 1);
    }
    while !cells.len().is_multiple_of(7) {
        cells.push(None);
    }
    cells
}

/// The picker's body without a note, at the calendar's own width.
#[cfg(test)]
fn body_lines(
    skin: &Skin,
    state: &Picker<'_>,
    allow_clear: bool,
) -> Vec<Line<'static>> {
    picker_lines(skin, state, allow_clear, Vec::new(), calendar_width(state))
}

/// The columns the calendar takes: the grid and, when shown, the week
/// column.
fn calendar_width(state: &Picker<'_>) -> usize {
    INNER_WIDTH + usize::from(state.week_column.extra_width())
}

/// The picker's body for a box `width` columns wide: the caller's `note`
/// and a blank line under it (when there is a note), the calendar centred
/// in the width, and the hints wrapped to it.
fn picker_lines(
    skin: &Skin,
    state: &Picker<'_>,
    allow_clear: bool,
    note: Vec<Line<'static>>,
    width: usize,
) -> Vec<Line<'static>> {
    let palette = &skin.palette;
    let today = today();
    let calendar = calendar_width(state);
    let width = width.max(calendar);
    let gutter = state.week_column.gutter(skin, today);
    let mut grid = vec![
        header_line(palette, state, calendar),
        weekday_header(palette, gutter.as_ref()),
    ];
    grid.extend(day_grid(state.cursor, gutter.as_ref(), |day| {
        let cell = DayCell {
            day,
            cursor: state.cursor,
            today,
            is_selectable: state.is_selectable(day),
        };
        day_style(palette, &cell)
    }));

    let mut lines = note;
    if !lines.is_empty() {
        lines.push(Line::default());
    }
    let pad = (width - calendar) / 2;
    lines.extend(grid.into_iter().map(|line| indented(line, pad)));
    lines.extend(hint_lines(palette, state, allow_clear, width));
    lines
}

/// `line` moved `pad` columns to the right.
fn indented(line: Line<'static>, pad: usize) -> Line<'static> {
    if pad == 0 {
        return line;
    }
    let mut spans = vec![Span::raw(" ".repeat(pad))];
    spans.extend(line.spans);
    Line::from(spans)
}

/// The ISO date centred in `width`, or the entry field drawn in its place.
fn header_line(
    palette: &Palette,
    state: &Picker<'_>,
    width: usize,
) -> Line<'static> {
    let Some(entry) = &state.entry else {
        let iso = state.cursor.format(ISO_FORMAT).to_string();
        let pad = width.saturating_sub(iso.len()) / 2;
        return Line::from(Span::styled(
            format!("{}{iso}", " ".repeat(pad)),
            style::fg(palette.accent).add_modifier(Modifier::BOLD),
        ));
    };
    let validity = Validity::of(typed_date(entry, state.selectable).is_some());
    entry.header_line(palette, width, validity)
}

/// The hint footer for the current mode, wrapped to `width`, at a height the
/// mode does not change.
fn hint_lines(
    palette: &Palette,
    state: &Picker<'_>,
    allow_clear: bool,
    width: usize,
) -> Vec<Line<'static>> {
    let calendar = calendar_hints(allow_clear, &state.extra);
    match state.entry {
        Some(_) => date_entry::hint_lines(
            &date_entry::ENTRY_HINTS,
            &calendar,
            palette,
            width,
        ),
        None => date_entry::hint_lines(
            &calendar,
            &date_entry::ENTRY_HINTS,
            palette,
            width,
        ),
    }
}

/// The calendar-mode hints; `del clear` only where clearing is allowed, then
/// the caller's extra keys.
///
/// The edit token sits second on purpose: it shares the first row with the
/// short `move` token there, which keeps the footer two rows tall.
fn calendar_hints(
    allow_clear: bool,
    extra: &[ExtraKey],
) -> Vec<(&'static str, &'static str)> {
    let mut hints = vec![
        ("\u{2190}\u{2192}\u{2191}\u{2193}", "move"),
        date_entry::EDIT_HINT,
        ("Enter", "pick"),
    ];
    if allow_clear {
        hints.push(("Del", "clear"));
    }
    hints.extend(extra.iter().map(|key| (key.key, key.label)));
    hints
}

/// The Monday-first weekday header row (`Mo Tu We Th Fr Sa Su`), shared by the
/// calendar pickers; with a `gutter`, the week column's label leads it.
pub(super) fn weekday_header(
    palette: &Palette,
    gutter: Option<&WeekGutter>,
) -> Line<'static> {
    let mut spans: Vec<Span> = vec![Span::raw(" ")];
    if let Some(gutter) = gutter {
        spans.extend(gutter.header());
        spans.push(Span::raw(" "));
    }
    for (index, name) in WEEKDAY_NAMES.into_iter().enumerate() {
        if index > 0 {
            spans.push(Span::raw(" "));
        }
        spans.push(Span::styled(name, style::secondary(palette)));
    }
    Line::from(spans)
}

/// The month around `cursor` as week rows, each day styled by `style_of`. Shared
/// by the calendar pickers, which differ only in how a day is styled. With a
/// `gutter`, each row is led by its ISO week number.
pub(super) fn day_grid(
    cursor: NaiveDate,
    gutter: Option<&WeekGutter>,
    style_of: impl Fn(NaiveDate) -> Style,
) -> Vec<Line<'static>> {
    month_cells(cursor)
        .chunks(7)
        .map(|week| {
            let mut spans: Vec<Span> = vec![Span::raw(" ")];
            if let Some(gutter) = gutter {
                spans.extend(week_cell(gutter, week, cursor));
                spans.push(Span::raw(" "));
            }
            for (index, cell) in week.iter().enumerate() {
                if index > 0 {
                    spans.push(Span::raw(" "));
                }
                match cell {
                    Some(day) => spans.push(Span::styled(
                        format!("{:>2}", day.day()),
                        style_of(*day),
                    )),
                    None => spans.push(Span::raw("  ")),
                }
            }
            Line::from(spans)
        })
        .collect()
}

/// The week column's cell for one grid row, taken from the row's first day:
/// every day of a Monday-first row shares one ISO week.
fn week_cell(
    gutter: &WeekGutter,
    week: &[Option<NaiveDate>],
    cursor: NaiveDate,
) -> [Span<'static>; 2] {
    match week.iter().flatten().next() {
        Some(day) => gutter.row(*day, cursor),
        None => gutter.blank(),
    }
}

/// Whether `day` falls on the weekend (Saturday or Sunday).
pub(super) fn is_weekend(day: NaiveDate) -> bool {
    day.weekday().num_days_from_monday() >= WEEKEND_START
}

/// The style of the calendar cell under the cursor (or a selected range end).
///
/// Shared by every calendar-style picker so the highlight looks the same in
/// all of them; the pickers differ in *when* they apply it, not in how it looks.
///
/// Filled with the accent rather than tinted: today is drawn in accent text and
/// the range between two ends in the `selection` tint, so only a full fill keeps
/// the cursor the most prominent cell. The text takes whichever of the
/// background tone or a near-black/near-white fallback reads on the accent, so
/// a light theme or an accent override stays legible.
pub(super) fn cursor_cell_style(palette: &Palette) -> Style {
    let text = palette.background.readable_on(palette.accent);
    style::bg(palette.accent)
        .fg(style::to_ratatui(text))
        .add_modifier(Modifier::BOLD)
}

/// The style marking today's cell, when it is not under the cursor.
pub(super) fn today_cell_style(palette: &Palette) -> Style {
    style::fg(palette.accent)
}

/// What decides how one calendar day is drawn.
struct DayCell {
    day: NaiveDate,
    cursor: NaiveDate,
    today: NaiveDate,
    /// Whether the day filter lets the day be picked.
    is_selectable: bool,
}

/// The style of one calendar day: the cursor, today, a day the filter keeps
/// out (dimmed and crossed out), the weekend, or a plain day.
fn day_style(palette: &Palette, cell: &DayCell) -> Style {
    let day = cell.day;
    if day == cell.cursor {
        cursor_cell_style(palette)
    } else if !cell.is_selectable {
        style::disabled(palette).add_modifier(Modifier::CROSSED_OUT)
    } else if day == cell.today {
        today_cell_style(palette)
    } else if is_weekend(day) {
        style::secondary(palette)
    } else {
        Style::default().fg(Color::Reset)
    }
}

#[cfg(test)]
mod tests;
