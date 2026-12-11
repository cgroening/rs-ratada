//! The day filter: the cursor steps over the days it keeps out, they are drawn
//! apart, and a typed one cannot be picked.

use super::*;

/// Lets only Monday to Friday be picked.
fn is_work_day(day: NaiveDate) -> bool {
    !is_weekend(day)
}

/// Lets no day be picked.
fn is_never(_day: NaiveDate) -> bool {
    false
}

fn day(month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, month, day).expect("a real date")
}

/// A picker on `cursor` that keeps the weekend out.
fn work_days_on(cursor: NaiveDate) -> Picker<'static> {
    Picker {
        cursor,
        selectable: Some(&is_work_day),
        ..picker()
    }
}

#[test]
fn arrows_step_over_the_days_the_filter_keeps_out() {
    let mut state = work_days_on(day(6, 19)); // Friday
    handle_key(&mut state, press(KeyCode::Right), true);
    assert_eq!(state.cursor, day(6, 22), "Friday right lands on Monday");
    handle_key(&mut state, press(KeyCode::Left), true);
    assert_eq!(state.cursor, day(6, 19), "Monday left lands on Friday");
}

#[test]
fn a_week_or_month_jump_moves_on_in_its_direction() {
    let mut state = work_days_on(day(6, 13)); // Saturday, set by hand
    handle_key(&mut state, press(KeyCode::Down), true);
    assert_eq!(state.cursor, day(6, 22), "a Saturday a week on: Monday");
    handle_key(&mut state, press(KeyCode::End), true);
    assert_eq!(state.cursor, day(6, 30), "June ends on a Tuesday");
    let mut state = work_days_on(day(8, 3)); // Monday
    handle_key(&mut state, press(KeyCode::Home), true);
    assert_eq!(state.cursor, day(8, 3), "August starts on a Saturday");
    let mut state = work_days_on(day(8, 31)); // Monday
    handle_key(&mut state, press(KeyCode::End), true);
    assert_eq!(state.cursor, day(8, 31));
    let mut state = work_days_on(day(7, 31)); // Friday
    handle_key(&mut state, press(KeyCode::PageUp), true);
    assert_eq!(state.cursor, day(6, 30), "June 30 is a Tuesday");
}

#[test]
fn a_start_day_the_filter_keeps_out_moves_forward() {
    let state = work_days_on(day(6, 20)); // Saturday
    assert_eq!(state.settle(state.cursor, state.cursor, 1), day(6, 22));
}

#[test]
fn the_cursor_stays_when_no_day_can_be_reached() {
    let mut state = Picker {
        selectable: Some(&is_never),
        ..picker()
    };
    handle_key(&mut state, press(KeyCode::Right), true);
    assert_eq!(state.cursor, start());
    assert!(matches!(
        handle_key(&mut state, press(KeyCode::Enter), true),
        PopupFlow::Continue
    ));
}

#[test]
fn a_typed_day_the_filter_keeps_out_cannot_be_picked() {
    let mut state = work_days_on(day(6, 19));
    handle_key(&mut state, press(KeyCode::Char('e')), true);
    handle_key(&mut state, ctrl(KeyCode::Char('a')), true);
    handle_key(&mut state, press(KeyCode::Delete), true);
    type_text(&mut state, "2026-06-20");
    assert_ne!(state.cursor, day(6, 20), "the preview does not follow");
    assert!(matches!(
        handle_key(&mut state, press(KeyCode::Enter), true),
        PopupFlow::Continue
    ));
    assert!(state.entry.is_some());
}

#[test]
fn a_day_the_filter_keeps_out_is_dimmed_and_crossed_out() {
    let skin = skin();
    let cell = DayCell {
        day: day(6, 20),
        cursor: day(6, 19),
        today: day(6, 1),
        is_selectable: false,
    };
    let look = day_style(&skin.palette, &cell);
    assert_eq!(look.fg, style::disabled(&skin.palette).fg);
    assert!(look.add_modifier.contains(Modifier::CROSSED_OUT));
}
