//! The keyed single-select: keys, the current entry and the note.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};

use super::*;
use crate::terminal::{clear_scripted_input, script_keys};
use crate::theme::{
    ColorOverrides, GlyphVariant, Glyphs, Palette, ThemeRegistry,
};

const WIDTH: u16 = 60;
const HEIGHT: u16 = 20;

fn skin() -> Skin {
    let base = ThemeRegistry::builtin().resolve("default");
    Skin::new(
        Palette::resolve(base, &ColorOverrides::default()),
        Glyphs::new(GlyphVariant::Unicode),
    )
}

/// "-", Code, Familie, Finanzen, Kinder, plus one entry without a key.
fn categories() -> Vec<SelectItem> {
    vec![
        SelectItem::new("-").hotkey('-'),
        SelectItem::new("Code").hotkey('C'),
        SelectItem::new("Familie").hotkey('F'),
        SelectItem::new("Finanzen").hotkey('F'),
        SelectItem::new("Kinder").hotkey('K'),
        SelectItem::new("Other"),
    ]
}

fn bare(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

/// Runs the picker over `items` with `keys` scripted and returns its
/// answer; every scripted key must have been read.
fn run(
    items: &[SelectItem],
    options: SelectOptions,
    keys: Vec<KeyEvent>,
) -> ModalSignal<usize> {
    let mut tui = Tui::for_test(WIDTH, HEIGHT).expect("a test terminal");
    script_keys(keys);
    let answer =
        select_with(&mut tui, &skin(), "Pick", items, 0, &options, |_| {})
            .expect("the scripted modal runs");
    clear_scripted_input();
    answer
}

fn picked(answer: &ModalSignal<usize>) -> Option<usize> {
    match answer {
        ModalSignal::Value(index) => Some(*index),
        _ => None,
    }
}

#[test]
fn a_unique_key_picks_its_entry() {
    assert_eq!(hotkey_hit(&categories(), 0, 'K'), HotkeyHit::Pick(4));
    assert_eq!(hotkey_hit(&categories(), 0, '-'), HotkeyHit::Pick(0));
}

#[test]
fn letters_match_regardless_of_case() {
    assert_eq!(hotkey_hit(&categories(), 0, 'k'), HotkeyHit::Pick(4));
    assert_eq!(hotkey_hit(&categories(), 0, 'c'), HotkeyHit::Pick(1));
}

#[test]
fn a_shared_key_steps_to_the_next_match_below_the_cursor_and_wraps() {
    let items = categories();
    assert_eq!(hotkey_hit(&items, 0, 'f'), HotkeyHit::Move(2));
    assert_eq!(hotkey_hit(&items, 2, 'f'), HotkeyHit::Move(3));
    assert_eq!(hotkey_hit(&items, 3, 'f'), HotkeyHit::Move(2));
    assert_eq!(hotkey_hit(&items, 5, 'f'), HotkeyHit::Move(2));
}

#[test]
fn a_key_no_entry_has_misses() {
    assert_eq!(hotkey_hit(&categories(), 0, 'x'), HotkeyHit::Miss);
}

#[test]
fn a_space_or_control_character_is_no_key() {
    let items = [
        SelectItem::new("space").hotkey(' '),
        SelectItem::new("tab").hotkey('\t'),
    ];
    assert_eq!(hotkey_hit(&items, 0, ' '), HotkeyHit::Miss);
    assert_eq!(hotkey_hit(&items, 0, '\t'), HotkeyHit::Miss);
    assert_eq!(key_prefix(&items[0]), KEY_PREFIX_BLANK);
}

#[test]
fn the_key_column_shows_the_key_in_upper_case_or_blanks() {
    assert_eq!(key_prefix(&SelectItem::new("x").hotkey('k')), "[K] ");
    assert_eq!(key_prefix(&SelectItem::new("x").hotkey('-')), "[-] ");
    assert_eq!(key_prefix(&SelectItem::new("x")), "    ");
}

#[test]
fn pressing_a_unique_key_closes_the_picker_on_its_entry() {
    let answer = run(
        &categories(),
        SelectOptions::default(),
        vec![bare(KeyCode::Char('K'))],
    );
    assert_eq!(picked(&answer), Some(4));
}

#[test]
fn pressing_a_shared_key_moves_and_enter_confirms() {
    let keys = vec![
        bare(KeyCode::Char('f')),
        bare(KeyCode::Char('f')),
        bare(KeyCode::Enter),
    ];
    let answer = run(&categories(), SelectOptions::default(), keys);
    assert_eq!(picked(&answer), Some(3));
}

#[test]
fn a_ctrl_chord_is_not_a_key() {
    let keys = vec![
        KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL),
        bare(KeyCode::Enter),
    ];
    let answer = run(&categories(), SelectOptions::default(), keys);
    assert_eq!(picked(&answer), Some(0));
}

/// With vim keys on, navigation takes `k` before the entry's key can.
#[test]
fn vim_keys_take_j_and_k_first() {
    let keys = vec![bare(KeyCode::Char('k')), bare(KeyCode::Enter)];
    let answer = run(&categories(), SelectOptions::default(), keys);
    assert_eq!(picked(&answer), Some(5));
}

#[test]
fn without_vim_keys_k_picks_its_entry_and_j_does_not_move() {
    let options = SelectOptions {
        vim_keys: false,
        ..SelectOptions::default()
    };
    let keys = vec![bare(KeyCode::Char('j')), bare(KeyCode::Char('k'))];
    assert_eq!(picked(&run(&categories(), options, keys)), Some(4));
    let keys = vec![bare(KeyCode::Down), bare(KeyCode::Enter)];
    assert_eq!(picked(&run(&categories(), options, keys)), Some(1));
}

#[test]
fn the_list_shows_its_keys_at_the_bottom() {
    let rows = rendered(&categories());
    assert!(rows.iter().any(|row| row.contains("Enter pick")));
    assert!(rows.iter().any(|row| row.contains("Esc cancel")));
}

#[test]
fn the_rows_carry_the_key_column_only_when_an_entry_has_a_key() {
    let keyed = rendered(&categories());
    assert!(keyed.iter().any(|row| row.contains("[K] Kinder")));
    assert!(keyed.iter().any(|row| row.contains("    Other")));
    let plain = rendered(&[SelectItem::new("Kinder")]);
    // The label starts right after the frame's side padding and the
    // pointer column, which marks the cursor row.
    assert!(plain.iter().any(|row| row.contains("│  \u{203a} Kinder")));
}

#[test]
fn the_current_entry_opens_under_the_cursor_and_keeps_its_check() {
    let options = SelectOptions {
        current: Some(2),
        ..SelectOptions::default()
    };
    let keys = vec![bare(KeyCode::Enter)];
    assert_eq!(picked(&run(&categories(), options, keys)), Some(2));

    let rows = rendered_with(&categories(), Some(2), 0, None);
    let familie = rows.iter().find(|row| row.contains("Familie")).unwrap();
    assert!(familie.contains("Familie \u{2713}"), "{familie:?}");
    let code = rows.iter().find(|row| row.contains("Code")).unwrap();
    assert!(!code.contains('\u{2713}'));
}

/// Draws the keyed list on a real frame and returns its rows as text.
fn rendered(items: &[SelectItem]) -> Vec<String> {
    rendered_with(items, None, 0, None)
}

/// Like [`rendered`], with an entry marked as current and the cursor on
/// `cursor`.
fn rendered_with(
    items: &[SelectItem],
    current: Option<usize>,
    cursor: usize,
    note: Option<NoteFn<'_>>,
) -> Vec<String> {
    let backend = TestBackend::new(WIDTH, HEIGHT);
    let mut terminal = Terminal::new(backend).expect("a test terminal");
    terminal
        .draw(|frame| {
            let options = SelectOptions {
                note,
                ..SelectOptions::default()
            };
            let rect = noted_area(frame.area(), items.len(), 10, &options);
            let list = KeyedList {
                title: "Pick",
                items,
                current,
                note,
            };
            list.render(frame, &skin(), cursor, rect);
        })
        .expect("the frame draws");
    let buffer = terminal.backend().buffer();
    (0..HEIGHT)
        .map(|y| (0..WIDTH).map(|x| buffer[(x, y)].symbol()).collect())
        .collect()
}

/// A note of a long title, wrapped to the width it is built for.
fn title_note(width: u16) -> Vec<Line<'static>> {
    let text = "Notebook ERC3.Steel - think the structure through again";
    crate::text::wrap(text, usize::from(width))
        .into_iter()
        .map(Line::from)
        .collect()
}

/// The row of the first line holding `text`.
fn row_of(rows: &[String], text: &str) -> usize {
    rows.iter()
        .position(|row| row.contains(text))
        .unwrap_or_else(|| panic!("no row with {text:?}: {rows:#?}"))
}

#[test]
fn the_note_stands_above_the_entries_after_a_blank_line() {
    let rows = rendered_with(&categories(), None, 0, Some(&title_note));
    let note = row_of(&rows, "Notebook ERC3.Steel");
    let last = row_of(&rows, "through again");
    assert_eq!(row_of(&rows, "Pick"), note - 2, "the padding row follows");
    assert!(
        rows[last + 1]
            .trim_matches(|c: char| !c.is_alphanumeric())
            .is_empty()
    );
    assert_eq!(row_of(&rows, "[-] -"), last + 2);
    assert!(rows.iter().any(|row| row.contains("Other")), "{rows:#?}");
}

#[test]
fn a_wide_note_widens_the_box_up_to_its_limit() {
    let area = Rect::new(0, 0, 120, 40);
    let plain = noted_area(area, 6, 10, &SelectOptions::default());
    let options = SelectOptions {
        note: Some(&title_note),
        ..SelectOptions::default()
    };
    let noted = noted_area(area, 6, 10, &options);
    assert!(noted.width > plain.width, "{noted:?} {plain:?}");
    let widest = title_note(NOTE_MAX_WIDTH)
        .iter()
        .map(Line::width)
        .max()
        .expect("a note line");
    let widest = u16::try_from(widest).expect("a narrow line");
    assert_eq!(noted.width, widest + MODAL_CHROME_WIDTH);
    assert!(widest <= NOTE_MAX_WIDTH);
    // Two note lines at that width and the blank line under them
    assert_eq!(noted.height, plain.height + 3);
}

#[test]
fn a_short_note_keeps_the_width_of_the_list() {
    let area = Rect::new(0, 0, 120, 40);
    let short = |_: u16| vec![Line::from("Hop")];
    let options = SelectOptions {
        note: Some(&short),
        ..SelectOptions::default()
    };
    let plain = noted_area(area, 6, 10, &SelectOptions::default());
    let noted = noted_area(area, 6, 10, &options);
    assert_eq!(noted.width, plain.width);
    assert_eq!(noted.height, plain.height + 2);
}
