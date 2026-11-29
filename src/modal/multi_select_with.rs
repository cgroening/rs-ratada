//! The multi-select modal with two switchable, complementary modes:
//! [`multi_select_with`].
//!
//! A mode pair such as `hide`/`show` reads the same checks two ways. `Tab`
//! switches the mode and inverts every check, so what the checks select stays
//! the same; the user then edits the set in whichever reading is shorter.
//! Headings can group the items under titles of their own, and action items
//! hand `Enter` back to the caller (a sub-dialog it opens before it shows the
//! modal again).

use std::collections::HashSet;
use std::io;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{Frame, style::Style};

use super::ModalSignal;
use super::SelectItem;
use super::multi_state::{CONFIRM_HINTS, MultiSelect};
use super::render::{
    CHECK_PREFIX_WIDTH, PickerChrome, labels_width, picker_area,
    render_sectioned_picker,
};
use crate::{
    input,
    overlay::{PopupFlow, popup},
    terminal::Tui,
    theme::Skin,
};

/// Opt-in behaviour of [`multi_select_with`]; the default is the plain
/// [`super::multi_select_styled`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MultiSelectOptions {
    /// Two complementary modes, e.g. `["hide", "show"]`. `Tab` switches
    /// between them and inverts every check. `None` binds no `Tab`.
    pub modes: Option<[String; 2]>,
    /// The mode the modal opens in (`0` or `1`; anything else reads as `1`).
    pub initial_mode: usize,
    /// `Space` ticks the row and moves to the next one, so several rows are
    /// ticked one after another; on the last row the cursor stays. `false`
    /// keeps the cursor where it is.
    pub advance_on_tick: bool,
    /// The row the cursor opens on (clamped to the last row).
    pub initial_cursor: usize,
    /// Headings that group the items: `(index, text)` draws `text` above
    /// `items[index]`, several at one index in their order here. The cursor
    /// skips them, and the checks, [`MultiChoice::checked`],
    /// [`Self::initial_cursor`] and the position badge count the items
    /// alone. A heading at an index past the last item is not drawn.
    pub headings: Vec<(usize, String)>,
    /// Items that open something of the caller's instead of being ticked:
    /// `Enter` on one ends the modal with [`MultiChoice::action`] set to it
    /// and the checks as they stand, `Space` passes over it, and it shows
    /// the descend glyph where the others show their check. The caller opens
    /// its dialog and shows the modal again with the checks it got back.
    pub actions: Vec<usize>,
    /// The checks count as the user's from the start: `Enter` with nothing
    /// checked confirms the empty set instead of taking the cursor row. For
    /// a modal shown again after an action, whose checks the user set.
    pub edited: bool,
}

/// What [`multi_select_with`] returns: the checked indices (ascending) and the
/// mode they were confirmed in (`0` without modes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiChoice {
    /// The checked item indices, in ascending order.
    pub checked: Vec<usize>,
    /// The index of the active mode in [`MultiSelectOptions::modes`].
    pub mode: usize,
    /// The action item `Enter` was pressed on ([`MultiSelectOptions::
    /// actions`]); `None` when the checks were confirmed.
    pub action: Option<usize>,
}

/// Lets the user check several of `items`, each drawn in its own style.
/// `Space` toggles, `Enter` confirms, `Esc` cancels; with nothing checked,
/// `Enter` takes the cursor row as in [`super::multi_select`].
///
/// With [`MultiSelectOptions::modes`], `Tab` switches to the other mode and
/// inverts every check, and the frame title reads `title: mode (Tab: other)`.
/// The inversion counts as an edit, so an empty set it leaves is confirmed as
/// such. With [`MultiSelectOptions::advance_on_tick`], `Space` also moves to
/// the next row. With [`MultiSelectOptions::headings`], titles group the
/// items. With [`MultiSelectOptions::actions`], `Enter` on an action item
/// returns it in [`MultiChoice::action`]. The items' keys
/// ([`SelectItem::hotkey`]) are not used here.
///
/// # Errors
///
/// Returns an I/O error when drawing or reading input fails.
pub fn multi_select_with(
    tui: &mut Tui,
    skin: &Skin,
    title: &str,
    items: &[SelectItem],
    checked: &[usize],
    options: &MultiSelectOptions,
    render_bg: impl Fn(&mut Frame),
) -> io::Result<ModalSignal<MultiChoice>> {
    if items.is_empty() {
        return Ok(ModalSignal::Cancelled);
    }
    let rows: Vec<(String, Style)> = items
        .iter()
        .map(|item| (item.label.clone(), item.style))
        .collect();
    let list = MultiSelect::new(checked)
        .starting_at(options.initial_cursor, items.len());
    let list = if options.advance_on_tick {
        list.advancing_on_tick()
    } else {
        list
    };
    let list = if options.edited { list.edited() } else { list };
    let mut state = Moded {
        list,
        mode: options.initial_mode.min(1),
        actions: options.actions.iter().copied().collect(),
    };
    let modes = options.modes.as_ref();
    let headings = drawn_headings(&options.headings, items.len());
    popup(
        tui,
        &mut state,
        |area, _| {
            let labels = items.iter().map(|item| item.label.as_str());
            let titles = headings.iter().map(|(_, title)| title.as_str());
            let width = (labels_width(labels) + CHECK_PREFIX_WIDTH)
                .max(labels_width(titles));
            let rows = items.len() + headings.len();
            picker_area(area, rows, width, &CONFIRM_HINTS)
        },
        |frame, _| render_bg(frame),
        |frame, rect, state: &Moded| {
            let shown = moded_title(title, modes, state.mode);
            let hints = state.list.hints();
            let chrome = PickerChrome {
                title: &shown,
                cursor: state.list.cursor,
                checked: Some((&state.list.checked, skin.glyphs.mark)),
                actions: Some((&state.actions, skin.glyphs.descend)),
                hints: &hints,
            };
            let viewport = render_sectioned_picker(
                frame, skin, &rows, &headings, &chrome, rect,
            );
            state.list.viewport.set(viewport);
        },
        |state, key| state.handle_key(key, items.len(), modes.is_some()),
    )
}

/// The multi-select state plus the active mode and the action items.
struct Moded {
    list: MultiSelect,
    mode: usize,
    actions: HashSet<usize>,
}

impl Moded {
    /// Switches the mode on `Tab` (when there are modes) and hands every other
    /// key to the plain multi-select.
    fn handle_key(
        &mut self,
        key: KeyEvent,
        len: usize,
        has_modes: bool,
    ) -> PopupFlow<MultiChoice> {
        if has_modes && key.code == KeyCode::Tab && !input::is_command(key) {
            self.mode = 1 - self.mode;
            self.list.replace_checks(inverted(&self.list.checked, len));
            return PopupFlow::Continue;
        }
        let is_on_action = self.actions.contains(&self.list.cursor);
        if is_on_action && !input::is_command(key) {
            match key.code {
                KeyCode::Enter => return PopupFlow::Done(self.action_choice()),
                KeyCode::Char(' ') => return PopupFlow::Continue,
                _ => {}
            }
        }
        match self.list.handle_key(key, len) {
            PopupFlow::Done(checked) => PopupFlow::Done(MultiChoice {
                checked: self.without_actions(checked),
                mode: self.mode,
                action: None,
            }),
            PopupFlow::Cancelled => PopupFlow::Cancelled,
            PopupFlow::Continue => PopupFlow::Continue,
        }
    }
}

impl Moded {
    /// What `Enter` on the action item under the cursor returns: the checks
    /// as they stand (an action item never among them) and the action.
    fn action_choice(&self) -> MultiChoice {
        let mut checked: Vec<usize> =
            self.list.checked.iter().copied().collect();
        checked.sort_unstable();
        MultiChoice {
            checked: self.without_actions(checked),
            mode: self.mode,
            action: Some(self.list.cursor),
        }
    }

    /// `checked` without the action items (`Enter` on an empty set takes
    /// the cursor row, which an action item never is).
    fn without_actions(&self, checked: Vec<usize>) -> Vec<usize> {
        checked
            .into_iter()
            .filter(|index| !self.actions.contains(index))
            .collect()
    }
}

/// The headings of `headings` that stand above one of `len` items, ordered
/// by that item (stable, so several at one index keep their order).
fn drawn_headings(
    headings: &[(usize, String)],
    len: usize,
) -> Vec<(usize, String)> {
    let mut drawn: Vec<(usize, String)> = headings
        .iter()
        .filter(|(index, _)| *index < len)
        .cloned()
        .collect();
    drawn.sort_by_key(|(index, _)| *index);
    drawn
}

/// The indices below `len` that `checked` does not hold.
pub(super) fn inverted(checked: &HashSet<usize>, len: usize) -> HashSet<usize> {
    (0..len).filter(|index| !checked.contains(index)).collect()
}

/// The frame title: `title` alone without modes, else `title: mode (Tab:
/// other)`.
pub(super) fn moded_title(
    title: &str,
    modes: Option<&[String; 2]>,
    mode: usize,
) -> String {
    match modes {
        Some(names) => {
            let current = &names[mode.min(1)];
            let other = &names[1 - mode.min(1)];
            format!("{title}: {current} (Tab: {other})")
        }
        None => title.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::{Terminal, backend::TestBackend};

    use super::*;
    use crate::terminal::{clear_scripted_input, script_keys};
    use crate::theme::{
        ColorOverrides, GlyphVariant, Glyphs, Palette, ThemeRegistry,
    };

    fn skin() -> Skin {
        let base = ThemeRegistry::builtin().resolve("default");
        Skin::new(
            Palette::resolve(base, &ColorOverrides::default()),
            Glyphs::new(GlyphVariant::Unicode),
        )
    }

    fn statuses() -> Vec<SelectItem> {
        ["open", "in progress", "paused", "done"]
            .into_iter()
            .map(SelectItem::new)
            .collect()
    }

    fn hide_show() -> MultiSelectOptions {
        MultiSelectOptions {
            modes: Some(["hide".to_string(), "show".to_string()]),
            ..MultiSelectOptions::default()
        }
    }

    fn bare(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    /// Runs the modal with `keys` scripted, `checked` preset, and returns the
    /// confirmed choice (`None` when cancelled).
    fn run(
        options: &MultiSelectOptions,
        checked: &[usize],
        keys: Vec<KeyEvent>,
    ) -> Option<MultiChoice> {
        let mut tui = Tui::for_test(60, 16).expect("a test terminal");
        script_keys(keys);
        let items = statuses();
        let answer = multi_select_with(
            &mut tui,
            &skin(),
            "Status",
            &items,
            checked,
            options,
            |_| {},
        )
        .expect("the scripted modal runs");
        clear_scripted_input();
        match answer {
            ModalSignal::Value(choice) => Some(choice),
            _ => None,
        }
    }

    #[test]
    fn inverting_checks_every_unchecked_index_and_nothing_else() {
        let checked: HashSet<usize> = [1, 3].into_iter().collect();
        let expected: HashSet<usize> = [0, 2].into_iter().collect();
        assert_eq!(inverted(&checked, 4), expected);
        assert!(inverted(&(0..4).collect(), 4).is_empty());
    }

    #[test]
    fn the_title_names_the_mode_and_the_tab_target() {
        let modes = ["hide".to_string(), "show".to_string()];
        assert_eq!(
            moded_title("Status", Some(&modes), 0),
            "Status: hide (Tab: show)",
        );
        assert_eq!(
            moded_title("Status", Some(&modes), 1),
            "Status: show (Tab: hide)",
        );
        assert_eq!(moded_title("Status", None, 0), "Status");
    }

    #[test]
    fn enter_returns_the_checks_and_the_mode() {
        let keys = vec![bare(KeyCode::Char(' ')), bare(KeyCode::Enter)];
        let choice = run(&hide_show(), &[3], keys).expect("confirmed");
        assert_eq!(choice.checked, [0, 3]);
        assert_eq!(choice.mode, 0);
    }

    /// Hiding "done" and showing everything else select the same projects, so
    /// `Tab` turns the one into the other.
    #[test]
    fn tab_switches_the_mode_and_inverts_the_checks() {
        let keys = vec![bare(KeyCode::Tab), bare(KeyCode::Enter)];
        let choice = run(&hide_show(), &[3], keys).expect("confirmed");
        assert_eq!(choice.checked, [0, 1, 2]);
        assert_eq!(choice.mode, 1);
    }

    #[test]
    fn without_modes_tab_does_nothing() {
        let keys = vec![bare(KeyCode::Tab), bare(KeyCode::Enter)];
        let options = MultiSelectOptions::default();
        let choice = run(&options, &[3], keys).expect("confirmed");
        assert_eq!(choice.checked, [3]);
        assert_eq!(choice.mode, 0);
    }

    #[test]
    fn enter_with_nothing_checked_takes_the_cursor_row() {
        let keys = vec![bare(KeyCode::Down), bare(KeyCode::Enter)];
        let options = MultiSelectOptions::default();
        let choice = run(&options, &[], keys).expect("confirmed");
        assert_eq!(choice.checked, [1]);
    }

    /// Showing every status leaves nothing checked; that is the user's choice,
    /// not an empty pick, so the cursor row is not taken.
    #[test]
    fn a_tab_that_unchecks_everything_confirms_nothing() {
        let keys = vec![bare(KeyCode::Tab), bare(KeyCode::Enter)];
        let choice = run(&hide_show(), &[0, 1, 2, 3], keys).expect("confirmed");
        assert!(choice.checked.is_empty());
        assert_eq!(choice.mode, 1);
    }

    #[test]
    fn the_cursor_opens_on_the_initial_row() {
        let options = MultiSelectOptions {
            initial_cursor: 2,
            ..MultiSelectOptions::default()
        };
        let choice = run(&options, &[], vec![bare(KeyCode::Enter)]);
        assert_eq!(choice.expect("confirmed").checked, [2]);
        // Past the last row it opens on the last row.
        let options = MultiSelectOptions {
            initial_cursor: 99,
            ..MultiSelectOptions::default()
        };
        let choice = run(&options, &[], vec![bare(KeyCode::Enter)]);
        assert_eq!(choice.expect("confirmed").checked, [3]);
    }

    #[test]
    fn esc_cancels() {
        assert!(run(&hide_show(), &[3], vec![bare(KeyCode::Esc)]).is_none());
    }

    fn grouped() -> MultiSelectOptions {
        MultiSelectOptions {
            headings: vec![(2, "Closed".to_string()), (0, "Open".to_string())],
            ..MultiSelectOptions::default()
        }
    }

    /// The cursor steps from item to item past the heading between them, and
    /// the checks count the items alone.
    #[test]
    fn the_cursor_skips_the_headings_and_the_checks_count_items() {
        let keys = vec![
            bare(KeyCode::Down),
            bare(KeyCode::Down),
            bare(KeyCode::Char(' ')),
            bare(KeyCode::Enter),
        ];
        let choice = run(&grouped(), &[], keys).expect("confirmed");
        assert_eq!(choice.checked, [2]);
    }

    #[test]
    fn the_headings_are_ordered_by_item_and_past_the_last_item_dropped() {
        let headings = vec![
            (2, "Closed".to_string()),
            (9, "Gone".to_string()),
            (0, "Open".to_string()),
            (0, "Also open".to_string()),
        ];
        let drawn = drawn_headings(&headings, 4);
        let titles: Vec<&str> =
            drawn.iter().map(|(_, title)| title.as_str()).collect();
        assert_eq!(titles, ["Open", "Also open", "Closed"]);
    }

    /// Draws the picker over the items with [`grouped`] headings, the cursor
    /// on the first item, and returns the text of every screen row.
    fn rendered_grouped() -> Vec<String> {
        let (width, height) = (60, 16);
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).expect("a test terminal");
        let rows: Vec<(String, Style)> = statuses()
            .into_iter()
            .map(|item| (item.label, Style::default()))
            .collect();
        let headings = drawn_headings(&grouped().headings, rows.len());
        let checked: HashSet<usize> = HashSet::new();
        let actions: HashSet<usize> = [3].into_iter().collect();
        let chrome = PickerChrome {
            title: "Status",
            cursor: 0,
            checked: Some((&checked, "x")),
            actions: Some((&actions, "\u{bb}")),
            hints: &CONFIRM_HINTS,
        };
        terminal
            .draw(|frame| {
                let count = rows.len() + headings.len();
                let rect = picker_area(frame.area(), count, 20, &CONFIRM_HINTS);
                render_sectioned_picker(
                    frame,
                    &skin(),
                    &rows,
                    &headings,
                    &chrome,
                    rect,
                );
            })
            .expect("the frame draws");
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect())
            .collect()
    }

    #[test]
    fn each_heading_stands_above_its_first_item() {
        let rows = rendered_grouped();
        let row_of = |text: &str| {
            rows.iter()
                .position(|row| row.contains(text))
                .unwrap_or_else(|| panic!("{text} is drawn"))
        };
        assert_eq!(row_of("Open") + 1, row_of("open"));
        assert_eq!(row_of("Closed") + 1, row_of("done") - 1);
        assert!(row_of("in progress") < row_of("Closed"));
    }

    #[test]
    fn the_badge_counts_the_items_without_the_headings() {
        let rows = rendered_grouped();
        assert!(rows.iter().any(|row| row.contains("1/4")), "{rows:#?}");
    }

    /// The last item ("done") opens something of the caller's.
    fn with_action() -> MultiSelectOptions {
        MultiSelectOptions {
            actions: vec![3],
            ..MultiSelectOptions::default()
        }
    }

    #[test]
    fn enter_on_an_action_returns_it_with_the_checks_as_they_stand() {
        let keys = vec![bare(KeyCode::End), bare(KeyCode::Enter)];
        let choice = run(&with_action(), &[1], keys).expect("ended");
        assert_eq!(choice.action, Some(3));
        assert_eq!(choice.checked, [1]);
    }

    #[test]
    fn space_passes_over_an_action_and_confirming_leaves_it_out() {
        let keys = vec![
            bare(KeyCode::End),
            bare(KeyCode::Char(' ')),
            bare(KeyCode::Home),
            bare(KeyCode::Char(' ')),
            bare(KeyCode::Enter),
        ];
        let choice = run(&with_action(), &[3], keys).expect("confirmed");
        assert_eq!(choice.action, None);
        assert_eq!(choice.checked, [0], "a preset action is no check");
    }

    #[test]
    fn enter_with_nothing_checked_confirms_the_empty_set_when_edited() {
        let options = MultiSelectOptions {
            edited: true,
            ..with_action()
        };
        let choice =
            run(&options, &[], vec![bare(KeyCode::Enter)]).expect("ended");
        assert_eq!(choice.checked, Vec::<usize>::new());
        let fresh = run(&with_action(), &[], vec![bare(KeyCode::Enter)])
            .expect("ended");
        assert_eq!(fresh.checked, [0], "unedited, Enter takes the cursor row");
    }

    #[test]
    fn an_action_shows_the_descend_glyph_in_place_of_its_check() {
        let rows = rendered_grouped();
        let done = rows
            .iter()
            .find(|row| row.contains("done"))
            .expect("the action is drawn");
        assert!(done.contains("\u{bb} done"), "{done}");
    }
}
