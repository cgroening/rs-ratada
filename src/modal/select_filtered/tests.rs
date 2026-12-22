//! The filterable single-select: filtering, headings, keys and drawing.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend, style::Modifier};

use super::*;
use crate::terminal::{clear_scripted_input, script_keys, scripted_remaining};
use crate::theme::{
    ColorOverrides, GlyphVariant, Glyphs, Palette, ThemeRegistry,
};

const WIDTH: u16 = 60;
const HEIGHT: u16 = 24;

fn skin() -> Skin {
    let base = ThemeRegistry::builtin().resolve("default");
    Skin::new(
        Palette::resolve(base, &ColorOverrides::default()),
        Glyphs::new(GlyphVariant::Unicode),
    )
}

fn lines(items: &[&str]) -> Vec<Line<'static>> {
    items
        .iter()
        .map(|item| Line::raw((*item).to_string()))
        .collect()
}

/// "(none)" on its own, two customers, then two internal areas.
fn projects() -> Vec<Line<'static>> {
    lines(&[
        "(none)",
        "Tower check",
        "Rotor",
        "Archive",
        "Tour",
        "Training",
    ])
}

fn headings() -> Vec<Heading> {
    vec![
        Heading::group(1, "Customers"),
        Heading::group(3, "Internal"),
        Heading::subgroup(3, "Office"),
        Heading::subgroup(5, "People"),
    ]
}

/// The rows of the box for `query` typed on a screen `height` rows high,
/// the cursor moved down `steps` rows afterwards.
fn drawn(
    headings: &[Heading],
    query: &str,
    steps: usize,
    height: u16,
) -> Vec<String> {
    let items = projects();
    let list = GroupedItems::new(&items, headings);
    let mut state = FilterState::new(&list, &FilterOptions::default());
    state.paste(query, &list);
    let mut terminal =
        Terminal::new(TestBackend::new(WIDTH, height)).expect("a terminal");
    for step in 0..=steps {
        if step > 0 {
            let down = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
            state.handle_key(down, &list);
        }
        draw(&mut terminal, &list, &state);
    }
    screen(&terminal)
}

fn draw(
    terminal: &mut Terminal<TestBackend>,
    list: &GroupedItems<'_>,
    state: &FilterState,
) {
    terminal
        .draw(|frame| {
            let rect = box_area(frame.area(), list, &state.hidden);
            render(frame, rect, (&skin(), "Pick"), list, state);
        })
        .expect("the frame draws");
}

fn screen(terminal: &Terminal<TestBackend>) -> Vec<String> {
    let buffer = terminal.backend().buffer();
    let area = buffer.area;
    (0..area.height)
        .map(|y| (0..area.width).map(|x| buffer[(x, y)].symbol()).collect())
        .collect()
}

fn row_of(rows: &[String], text: &str) -> Option<usize> {
    rows.iter().position(|row| row.contains(text))
}

/// Runs the modal over the projects with `keys` scripted, all of them read.
fn run(options: &FilterOptions, keys: Vec<KeyCode>) -> Option<usize> {
    let mut tui = Tui::for_test(WIDTH, HEIGHT).expect("a test terminal");
    let keys = keys
        .into_iter()
        .map(|code| KeyEvent::new(code, KeyModifiers::NONE));
    script_keys(keys);
    let items = projects();
    let answer =
        select_filtered(&mut tui, &skin(), "Pick", &items, options, |_| {})
            .expect("the scripted modal runs");
    assert_eq!(scripted_remaining(), Some(0), "every key is read");
    clear_scripted_input();
    match answer {
        ModalSignal::Value(index) => Some(index),
        ModalSignal::Cancelled | ModalSignal::Quit => None,
    }
}

fn typed(text: &str) -> Vec<KeyCode> {
    text.chars().map(KeyCode::Char).collect()
}

fn grouped() -> FilterOptions {
    FilterOptions {
        headings: headings(),
        ..FilterOptions::default()
    }
}

#[test]
fn enter_picks_the_item_the_list_opens_on() {
    let options = FilterOptions {
        initial: 3,
        ..FilterOptions::default()
    };
    assert_eq!(run(&options, vec![KeyCode::Enter]), Some(3));
}

#[test]
fn an_initial_item_out_of_range_opens_on_the_first() {
    let options = FilterOptions {
        initial: 99,
        ..FilterOptions::default()
    };
    assert_eq!(run(&options, vec![KeyCode::Enter]), Some(0));
}

#[test]
fn esc_cancels_and_so_does_enter_without_a_match() {
    assert_eq!(run(&FilterOptions::default(), vec![KeyCode::Esc]), None);
    let mut keys = typed("zzz");
    keys.push(KeyCode::Enter);
    assert_eq!(run(&FilterOptions::default(), keys), None);
}

#[test]
fn a_flat_list_ranks_the_matches_best_first() {
    let items = lines(&["Tidy the outer rim", "Tour"]);
    let list = GroupedItems::new(&items, &[]);
    let mut state = FilterState::new(&list, &FilterOptions::default());
    state.paste("tour", &list);
    assert_eq!(state.visible, vec![1, 0]);
    assert_eq!(state.cursor, 0);
}

#[test]
fn groups_keep_their_order_and_the_cursor_goes_to_the_best_match() {
    let items = lines(&["Tidy the outer rim", "Tour"]);
    let headings = [Heading::group(0, "A"), Heading::group(1, "B")];
    let list = GroupedItems::new(&items, &headings);
    let mut state = FilterState::new(&list, &FilterOptions::default());
    state.paste("tour", &list);
    assert_eq!(state.visible, vec![0, 1]);
    assert_eq!(state.cursor, 1);
}

#[test]
fn the_cursor_skips_the_headings() {
    let mut keys = vec![KeyCode::Down; 3];
    keys.push(KeyCode::Enter);
    assert_eq!(run(&grouped(), keys), Some(3));
    // Up from the first item wraps to the last
    assert_eq!(run(&grouped(), vec![KeyCode::Up, KeyCode::Enter]), Some(5));
}

#[test]
fn page_keys_stop_at_the_ends() {
    let keys = vec![KeyCode::PageDown, KeyCode::PageDown, KeyCode::Enter];
    assert_eq!(run(&grouped(), keys), Some(5));
}

#[test]
fn a_caret_move_leaves_the_cursor_where_it_is() {
    let keys = vec![KeyCode::Down, KeyCode::Home, KeyCode::Enter];
    assert_eq!(run(&FilterOptions::default(), keys), Some(1));
}

#[test]
fn both_levels_are_drawn_and_move_their_items_in() {
    let rows = drawn(&headings(), "", 0, HEIGHT);
    let column = |text: &str| {
        let row = &rows[row_of(&rows, text).expect(text)];
        row.find(text)
            .map(|at| row[..at].chars().count())
            .expect(text)
    };
    let left = column("Customers");
    assert_eq!(column("(none)"), left);
    assert_eq!(column("Rotor"), left + 2);
    assert_eq!(column("Internal"), left);
    assert_eq!(column("Office"), left + 2);
    assert_eq!(column("Archive"), left + 4);
    assert_eq!(
        row_of(&rows, "Office"),
        row_of(&rows, "Internal").map(|r| r + 1)
    );
    assert!(row_of(&rows, "1/6").is_some(), "{rows:#?}");
}

#[test]
fn subgroups_alone_stand_at_the_edge() {
    let headings = [Heading::subgroup(0, "Office")];
    let rows = drawn(&headings, "", 0, HEIGHT);
    let heading = &rows[row_of(&rows, "Office").expect("the heading")];
    let item = &rows[row_of(&rows, "Rotor").expect("an item")];
    let at = |row: &str, text: &str| {
        row.find(text).map(|at| row[..at].chars().count())
    };
    assert_eq!(at(item, "Rotor"), at(heading, "Office").map(|c| c + 2));
}

#[test]
fn a_group_without_a_match_disappears() {
    let rows = drawn(&headings(), "rotor", 0, HEIGHT);
    assert!(row_of(&rows, "Customers").is_some());
    assert!(row_of(&rows, "Internal").is_none(), "{rows:#?}");
    assert!(row_of(&rows, "Office").is_none());
}

#[test]
fn the_query_does_not_search_the_headings() {
    let rows = drawn(&headings(), "customers", 0, HEIGHT);
    assert!(row_of(&rows, "Tower check").is_none(), "{rows:#?}");
}

#[test]
fn the_box_keeps_its_height_while_the_query_narrows_the_list() {
    let frame_rows = |query: &str| {
        let rows = drawn(&headings(), query, 0, HEIGHT);
        (row_of(&rows, "╭"), row_of(&rows, "╰"))
    };
    assert_eq!(frame_rows(""), frame_rows("rotor"));
    assert_eq!(frame_rows(""), frame_rows("zzz"));
}

/// The bug a plain offset has: back at the top, the first heading stays
/// scrolled out of view.
#[test]
fn the_headings_above_the_cursor_scroll_into_view_with_it() {
    let headings = [Heading::group(0, "Everything"), Heading::group(3, "Rest")];
    // Six steps wrap back to the first item, through the scrolled end
    let end = drawn(&headings, "", 5, 13);
    assert!(row_of(&end, "Everything").is_none(), "{end:#?}");
    let start = drawn(&headings, "", 6, 13);
    assert!(row_of(&start, "Everything").is_some(), "{start:#?}");
}

#[test]
fn headings_at_one_item_leave_the_last_of_a_level() {
    let headings = [Heading::group(1, "Empty"), Heading::group(1, "Used")];
    let rows = drawn(&headings, "", 0, HEIGHT);
    assert!(row_of(&rows, "Empty").is_none());
    assert!(row_of(&rows, "Used").is_some());
}

#[test]
fn the_hints_show_in_full_at_the_narrowest_box() {
    let items = lines(&["a"]);
    let list = GroupedItems::new(&items, &[]);
    let state = FilterState::new(&list, &FilterOptions::default());
    let mut terminal =
        Terminal::new(TestBackend::new(WIDTH, HEIGHT)).expect("a terminal");
    draw(&mut terminal, &list, &state);
    let rows = screen(&terminal);
    let hints = &rows[row_of(&rows, "Enter").expect("the hints")];
    for part in ["type filter", "Enter pick", "Esc cancel"] {
        assert!(hints.contains(part), "{hints}");
    }
}

/// The grouped projects without "Rotor" and "Tour" until `Tab`.
fn with_hidden() -> FilterOptions {
    FilterOptions {
        hidden: HiddenItems {
            items: vec![2, 4],
            note: "hidden".to_string(),
            revealed_note: "shown dimmed".to_string(),
        },
        ..grouped()
    }
}

/// The box over [`with_hidden`] after `keys`, and the texts drawn dimmed.
fn drawn_hidden(keys: &[KeyCode]) -> (Vec<String>, String) {
    let items = projects();
    let options = with_hidden();
    let list = GroupedItems::new(&items, &options.headings);
    let mut state = FilterState::new(&list, &options);
    for &code in keys {
        state.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &list);
    }
    let mut terminal =
        Terminal::new(TestBackend::new(WIDTH, HEIGHT)).expect("a terminal");
    draw(&mut terminal, &list, &state);
    let cells = &terminal.backend().buffer().content;
    let dimmed = cells
        .iter()
        .filter(|cell| cell.modifier.contains(Modifier::DIM))
        .map(ratatui::buffer::Cell::symbol)
        .collect();
    (screen(&terminal), dimmed)
}

#[test]
fn hidden_items_are_left_out_and_counted() {
    let (rows, _) = drawn_hidden(&[]);
    assert!(row_of(&rows, "2 hidden").is_some());
    assert!(row_of(&rows, "Tab show all").is_some());
    assert!(row_of(&rows, "Rotor").is_none());
    assert!(row_of(&rows, "Tower check").is_some());
}

#[test]
fn tab_shows_the_hidden_items_dimmed_in_their_place_and_hides_them_again() {
    let (rows, dimmed) = drawn_hidden(&[KeyCode::Tab]);
    assert!(row_of(&rows, "2 shown dimmed").is_some());
    assert!(row_of(&rows, "Tab hide").is_some());
    let rotor = row_of(&rows, "Rotor").expect("shown");
    assert_eq!(row_of(&rows, "Tower check"), Some(rotor - 1));
    assert!(
        dimmed.contains("Rotor") && dimmed.contains("Tour"),
        "{dimmed}"
    );
    assert!(!dimmed.contains("Tower"), "{dimmed}");

    let (again, _) = drawn_hidden(&[KeyCode::Tab, KeyCode::Tab]);
    assert_eq!(again, drawn_hidden(&[]).0);
}

#[test]
fn the_count_follows_the_query() {
    let (rows, _) = drawn_hidden(&typed("tour"));
    assert!(row_of(&rows, "1 hidden").is_some());
    let (rows, _) = drawn_hidden(&typed("training"));
    assert!(row_of(&rows, "hidden").is_none(), "no hidden one matches");
}

#[test]
fn the_box_keeps_its_size_over_tab() {
    let frame = |rows: &[String]| {
        let top = row_of(rows, "Pick").expect("the title");
        let height = rows.iter().filter(|row| !row.trim().is_empty()).count();
        (top, rows[top].trim().chars().count(), height)
    };
    let (closed, _) = drawn_hidden(&[]);
    let (open, _) = drawn_hidden(&[KeyCode::Tab]);
    assert_eq!(frame(&closed), frame(&open));
}

#[test]
fn the_cursor_stays_on_its_item_over_tab() {
    // "(none)", Tower check, Archive; Rotor comes in before it
    let down = [KeyCode::Down, KeyCode::Down];
    let mut keys = down.to_vec();
    keys.extend([KeyCode::Tab, KeyCode::Enter]);
    assert_eq!(run(&with_hidden(), keys), Some(3));
    // From a hidden item the cursor falls back to the best match
    let mut keys = vec![KeyCode::Tab];
    keys.extend(down);
    keys.extend([KeyCode::Tab, KeyCode::Enter]);
    assert_eq!(run(&with_hidden(), keys), Some(0));
}

#[test]
fn the_list_opens_on_the_initial_item_behind_hidden_ones() {
    let options = FilterOptions {
        initial: 5,
        ..with_hidden()
    };
    assert_eq!(run(&options, vec![KeyCode::Enter]), Some(5));
    let on_hidden = FilterOptions {
        initial: 2,
        ..with_hidden()
    };
    assert_eq!(run(&on_hidden, vec![KeyCode::Enter]), Some(0));
}

#[test]
fn tab_does_nothing_without_hidden_items() {
    let keys = vec![KeyCode::Down, KeyCode::Tab, KeyCode::Enter];
    assert_eq!(run(&grouped(), keys), Some(1));
}
