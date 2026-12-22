# ratada

[![crates.io](https://img.shields.io/crates/v/ratada.svg)](https://crates.io/crates/ratada) [![docs.rs](https://img.shields.io/docsrs/ratada)](https://docs.rs/ratada) [![license](https://img.shields.io/crates/l/ratada.svg)](https://github.com/cgroening/rs-ratada/blob/main/LICENSE) ![MSRV](https://img.shields.io/badge/rustc-1.88+-blue.svg)

A reusable [ratatui](https://ratatui.rs) widget toolkit for Rust terminal apps.

`ratada` provides the generic building blocks for a TUI over `ratatui` and `crossterm`: a terminal guard and event loop, modals, forms, text editing, pickers, tables, trees, a fuzzy finder, a help overlay, a command palette, footers and status bars, plus a framework-agnostic theming layer (colors, palette and glyphs) that maps onto ratatui styles.

![ratada widget gallery](https://raw.githubusercontent.com/cgroening/rs-ratada/main/images/screenshot.png)

## Overview

- **Driver** – a `Tui` RAII terminal guard (raw mode + alternate screen, given back before a panic message prints) and a generic `run` loop over a `Screen` trait. The mouse wheel scrolls every list one row at a time and stops at its ends, while the arrow keys wrap; `terminal::set_mouse_wheel` gives the mouse back to the terminal for plain text selection.
- **Widgets** – modals (`confirm`, `confirm_default`, `confirm_styled`, `confirm_styled_views`, `message_styled_views`, `input`, `input_wide`, `select`, `select_styled`, `select_with` (per-item keys, a note above the entries), `select_filtered` (a live fuzzy filter, headings on two levels, hidden items `Tab` shows), `select_reorderable`, `multi_select`, `multi_select_styled`, `multi_select_with` (switchable modes, headings that group the items, action items that hand `Enter` back), `number_input`, `number_input_bounded`, `message`, `ask_save`), forms (`form::FormState`, the non-blocking core for a host's own event loop, and `form::Form::run`, the blocking loop over it for a `FormHost` that draws behind it and saves; plus the `form::field` row building blocks for an app's own layout), single- and multi-line text editing with a shared editor core, autocomplete, tables, trees, selectable lists, sectioned sidebars, tabs, pagers, gauges, chips and bands (`chips::band`, `chip_on`), spinners, toasts (timed, stacked, each box as tall as its wrapped message).
- **Pickers** – color, swatch, date, date-range, month, path (with an optional confinement root) and slider pickers. The three calendar pickers also take their value typed: `e` turns the header into a live-validating text field that takes ISO (`2026-02-01`, `2026-02`) as well as German dates (`1.2.2026`, `1.2.26`, `1.2.` without a year, `02/2026`). The date and date-range pickers show the ISO calendar week left of each row; `date_picker::set_week_column(WeekColumn::Hidden)` switches it off. `date_picker::date_picker_with` adds keys of the caller's own to the date picker (an `ExtraKey` such as `E` inbox), shown in its hints and returned as `DatePick::Extra`, a note above the calendar (`DatePickerOptions::note`, lines the caller styles for a width), for which the box widens, and a day filter (`DatePickerOptions::selectable`) whose days the cursor steps over, drawn dimmed and crossed out.
- **Overlays & chrome** – a fuzzy help overlay, a command palette, box framing, header and status bars, and wrapping shortcut-hint footers.
- **Key bindings** – `keymap`: a `KeyChord` grammar (`"ctrl+s"`, `"shift+left"`) and a user-remappable `Keymap<A>` over an app's own `Action` enum, with footer hints and conflict detection. `reload` gives every app the same `F5` configuration reload.
- **Images** (feature `images`, off by default) – `images::ImageCache` draws image files in the terminal over Kitty, iTerm2 or Sixel, with half blocks as the fallback that works everywhere.
- **Markdown** – a CommonMark renderer (headings, lists, task lists, code blocks, quotes, GFM tables/callouts, links) producing styled lines, plus a scrollable `MarkdownView` widget and a viewer modal.
- **Theming** – a `Skin` bundling a `Palette` (semantic colors) and `Glyphs` (Unicode/ASCII variants, one meaning per glyph: pointer, check, mark, fold, stepper, descend, link); framework-agnostic so a CLI can share it, with a single ratatui adapter in `style`. A theme names a few base colors and the rest is derived: `border_focus` follows `border` unless it is set, and an override on `border` alone drags it along, so a focused frame never sinks into its own border. Colours are `#rrggbb`, `rgb(r, g, b)`, a soft named colour or a terminal colour `ansi:<name>`. The terminal `DIM` attribute can be drawn in the palette colour `dim` instead (`dim::apply_palette`).
- **Diagnostics** – degraded conditions (a missing clipboard tool, an unreadable directory, an invalid color override, a failed terminal restore) are emitted through the [`log`](https://crates.io/crates/log) facade at `warn`/`error`; install a logger to surface them.

## Usage

```toml
[dependencies]
ratada = "0.8"
# or, to draw images in the terminal:
# ratada = { version = "0.8", features = ["images"] }
```

Requires Rust 1.88 or newer (the crate uses `let`-chains); the feature `images` needs Rust 1.90 (`ratatui-image` through `quantette`).

Implement the `Screen` trait and hand it to `run`, which owns the draw/input loop inside a raw-mode `Tui` guard. The `prelude` re-exports the driver essentials:

```rust,no_run
use ratada::prelude::*;
use ratatui::{Frame, text::Line};
use crossterm::event::{KeyCode, KeyEvent};

struct App {
    count: u32,
}

impl Screen for App {
    type Error = std::io::Error;

    fn render(&self, frame: &mut Frame) {
        frame.render_widget(
            Line::from(format!("count: {}  (space +1, q quit)", self.count)),
            frame.area(),
        );
    }

    fn handle_key(&mut self, key: KeyEvent, _tui: &mut Tui) -> std::io::Result<Flow> {
        match key.code {
            KeyCode::Char('q') => Ok(Flow::Quit),
            KeyCode::Char(' ') => {
                self.count += 1;
                Ok(Flow::Continue)
            }
            _ => Ok(Flow::Continue),
        }
    }
}

fn main() -> std::io::Result<()> {
    let mut tui = Tui::new()?;
    run(&mut tui, &mut App { count: 0 })
}
```

Widgets that support the opt-in boxed style take a `BoxDecor` (caption in the top border, an automatic or fixed badge bottom-right), e.g. `InputField::new("").max_len(40).boxed(BoxDecor::new().caption("Name"))`.

## Documentation

- [API reference on docs.rs](https://docs.rs/ratada) – the authoritative, complete rustdoc (or `cargo doc --open` locally).
- [`CHANGELOG.md`](https://github.com/cgroening/rs-ratada/blob/main/CHANGELOG.md) – release history (Keep a Changelog + SemVer).
- [`DEVELOPMENT.md`](https://github.com/cgroening/rs-ratada/blob/main/docs/DEVELOPMENT.md) – module layout, conventions and how to add a widget.
- [`CLAUDE.md`](https://github.com/cgroening/rs-ratada/blob/main/CLAUDE.md) – project conventions and TUI rules.

## License

Licensed under the MIT License. See [`LICENSE`](https://github.com/cgroening/rs-ratada/blob/main/LICENSE).
