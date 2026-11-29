//! The rendering engine: a CommonMark event stream turned into styled
//! `ratatui` lines and spans.
//!
//! This module is deliberately free of any mdtask types - it speaks only
//! `ratatui` styles plus the local [`StyleSheet`]. The block walk buffers the
//! inline events of each leaf block, converts them to styled character cells
//! (so emphasis, inline code and `==highlight==` compose), word-wraps them to
//! the available width and decorates each line for its container (heading
//! style, list marker, quote bar, code band).

mod block_code;
mod block_list;
mod block_quote;
mod block_table;
mod decor;
mod inline;
mod overlay;
mod source;
mod wrap;

pub(super) use overlay::style_overlay;

use block_list::ListLevel;
use block_table::TableState;
use inline::{inline_to_cells, literal_cells, single_paragraph_cells};
use wrap::{cells_to_spans, clip_cells, wrap_indices};

use pulldown_cmark::BlockQuoteKind;
use pulldown_cmark::CodeBlockKind;
use pulldown_cmark::Event;
use pulldown_cmark::HeadingLevel;
use pulldown_cmark::Options;
use pulldown_cmark::Parser;
use pulldown_cmark::Tag;
use pulldown_cmark::TagEnd;
use ratatui::style::Color;
use ratatui::style::Style;
use ratatui::text::Line;
use ratatui::text::Span;
use unicode_width::UnicodeWidthChar;

use super::Link;
use super::MappedLine;
use super::StyleSheet;

/// A single character paired with the style it renders in.
type Cell = (char, Style);

/// A block's cells with the byte offset in the source each came from.
struct Sourced {
    cells: Vec<Cell>,
    /// One offset per cell.
    sources: Vec<usize>,
    /// Where the block starts, for a block without cells.
    from: usize,
}

/// The enabled CommonMark extensions: strikethrough (`~~`), GFM task lists
/// (`- [ ]`), GFM callouts (`> [!NOTE]`) and tables; smart punctuation
/// (`--`→`-`, …) is added only when `smart` (display rendering opts in).
pub(super) fn options(smart: bool) -> Options {
    let mut options = Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM
        | Options::ENABLE_TABLES;
    if smart {
        options |= Options::ENABLE_SMART_PUNCTUATION;
    }
    options
}

/// Display width of a single character (wide glyphs count as two cells).
pub(super) fn ch_width(ch: char) -> usize {
    ch.width().unwrap_or(0)
}

/// Display width of a cell slice.
pub(super) fn cells_width(cells: &[Cell]) -> usize {
    cells.iter().map(|&(ch, _)| ch_width(ch)).sum()
}

/// Renders a Markdown source string into wrapped, decorated lines for a
/// multi-line display box of the given `width`.
pub(super) fn render_block(
    src: &str,
    width: usize,
    sheet: &StyleSheet,
) -> Vec<Line<'static>> {
    render_block_mapped(src, width, sheet)
        .into_iter()
        .map(|mapped| mapped.line)
        .collect()
}

/// [`render_block`] with the source position of each line: the char index
/// in `src` where the line's text starts, `None` for a line the renderer
/// adds (a block separator, a callout title, a code label, a table rule).
pub(super) fn render_block_mapped(
    src: &str,
    width: usize,
    sheet: &StyleSheet,
) -> Vec<MappedLine> {
    let parser = Parser::new_ext(src, options(sheet.smart_punctuation));
    let mut state = BlockState::new(src, width, sheet);
    for (event, range) in parser.into_offset_iter() {
        state.at = range.start;
        state.end = range.end;
        state.handle(&event);
    }
    state.into_mapped()
}

/// Renders a Markdown source string as inline-only spans for a single-line
/// context (titles, single-line fields), clipped to `width` with an ellipsis.
///
/// Only a value that parses to a single paragraph is treated as inline
/// Markdown; anything whose top-level structure is a block (a heading, quote,
/// list, ...) is shown verbatim, so block syntax such as a leading `# ` stays
/// literal in single-line contexts.
pub(super) fn render_inline(
    src: &str,
    width: usize,
    sheet: &StyleSheet,
) -> Vec<Span<'static>> {
    let cells = single_paragraph_cells(src, sheet)
        .unwrap_or_else(|| literal_cells(src, sheet.base));
    clip_cells(&cells, width, sheet.ellipsis)
}

/// The collected hyperlinks of a Markdown source, in document order.
pub(super) fn links(src: &str) -> Vec<Link> {
    let mut out = Vec::new();
    let mut current: Option<(String, String)> = None;
    for event in Parser::new_ext(src, options(false)) {
        match event {
            // Both links and images carry an openable destination URL.
            Event::Start(
                Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. },
            ) => {
                current = Some((dest_url.into_string(), String::new()));
            }
            Event::Text(text) | Event::Code(text) => {
                if let Some((_, label)) = current.as_mut() {
                    label.push_str(&text);
                }
            }
            Event::End(TagEnd::Link | TagEnd::Image) => {
                if let Some((url, text)) = current.take() {
                    out.push(Link { text, url });
                }
            }
            _ => {}
        }
    }
    out
}

/// Clips a span list to `max` display columns, appending the `ellipsis`-styled
/// `…` when it overflows.
pub(super) fn clip_spans(
    spans: Vec<Span<'static>>,
    max: usize,
    ellipsis: Style,
) -> Vec<Span<'static>> {
    let total: usize = spans.iter().map(|s| span_width(s)).sum();
    if total <= max {
        return spans;
    }
    if max == 0 {
        return Vec::new();
    }
    let budget = max.saturating_sub(1);
    let mut out: Vec<Span<'static>> = Vec::new();
    let mut used = 0usize;
    for span in spans {
        if used >= budget {
            break;
        }
        let text = crate::text::fitting_prefix(&span.content, budget - used);
        let is_cut = text.len() < span.content.len();
        if !text.is_empty() {
            used += unicode_width::UnicodeWidthStr::width(text.as_str());
            out.push(Span::styled(text, span.style));
        }
        // A span cut short ends the line: the ellipsis follows it.
        if is_cut {
            break;
        }
    }
    out.push(Span::styled("\u{2026}".to_string(), ellipsis));
    out
}

/// Display width of a span's content, as the terminal draws it.
fn span_width(span: &Span) -> usize {
    unicode_width::UnicodeWidthStr::width(span.content.as_ref())
}

// --- edit-mode style overlay --------------------------------------------

// --- inline conversion --------------------------------------------------

// --- block walk ---------------------------------------------------------

/// Mutable state threaded through the block walk.
struct BlockState<'s> {
    sheet: &'s StyleSheet,
    /// The Markdown source, for the lines' source positions.
    src: &'s str,
    /// The byte offset where the event being handled starts.
    at: usize,
    width: usize,
    out: Vec<Line<'static>>,
    /// The byte offset in `src` each line of `out` starts at, if any.
    sources: Vec<Option<usize>>,
    /// Where the buffered inline events start in `src`.
    inline_from: Option<usize>,
    /// Where the buffered inline events end in `src`: the search for a shown
    /// character stays before it.
    inline_end: usize,
    /// The byte offset where the event being handled ends.
    end: usize,
    /// Where the open code block's text starts in `src`.
    code_from: Option<usize>,
    /// Buffered inline events of the current leaf block.
    inline: Vec<Event<'static>>,
    heading: Option<HeadingLevel>,
    /// Open blockquote stack; each entry is its callout kind (`None` = plain
    /// quote). The length is the quote nesting depth.
    quotes: Vec<Option<BlockQuoteKind>>,
    lists: Vec<ListLevel>,
    /// Marker cells for the next item's first line (bullet/number/checkbox).
    pending_marker: Option<Vec<Cell>>,
    /// Raw text of the code block currently being collected.
    code: Option<String>,
    /// The fenced code block's language label (empty/none = no label).
    code_lang: Option<String>,
    /// The GFM table currently being accumulated, if any.
    table: Option<TableState>,
    /// Whether a top-level block has already been emitted (drives separators).
    produced: bool,
}

impl<'s> BlockState<'s> {
    fn new(src: &'s str, width: usize, sheet: &'s StyleSheet) -> Self {
        BlockState {
            sheet,
            src,
            at: 0,
            width: width.max(1),
            out: Vec::new(),
            sources: Vec::new(),
            inline_from: None,
            inline_end: 0,
            end: 0,
            code_from: None,
            inline: Vec::new(),
            heading: None,
            quotes: Vec::new(),
            lists: Vec::new(),
            pending_marker: None,
            code: None,
            code_lang: None,
            table: None,
            produced: false,
        }
    }

    fn into_mapped(self) -> Vec<MappedLine> {
        let sources = source::char_indices_of(self.src, &self.sources);
        self.out
            .into_iter()
            .zip(sources)
            .map(|(line, source)| MappedLine { line, source })
            .collect()
    }

    /// Adds a line that starts at byte `source` of the source, if any.
    fn push_line(&mut self, line: Line<'static>, source: Option<usize>) {
        self.out.push(line);
        self.sources.push(source);
    }

    fn at_top_level(&self) -> bool {
        self.quotes.is_empty() && self.lists.is_empty()
    }

    /// The innermost open callout kind, if the current quote is a callout.
    fn callout_kind(&self) -> Option<BlockQuoteKind> {
        self.quotes.last().copied().flatten()
    }

    /// Inserts a blank separator before a new top-level block.
    fn separate(&mut self) {
        if self.at_top_level() && self.produced {
            self.push_line(Line::from(String::new()), None);
        }
    }

    fn handle(&mut self, event: &Event) {
        if is_block_start(event) {
            self.flush_item_text();
        }
        match event {
            Event::Start(Tag::Paragraph) => self.separate(),
            Event::End(TagEnd::Paragraph) => self.flush_inline(),
            Event::Start(Tag::Heading { level, .. }) => {
                self.separate();
                self.heading = Some(*level);
            }
            Event::End(TagEnd::Heading(_)) => {
                if self.inline.is_empty() && self.pending_marker.is_none() {
                    self.emit_empty_heading();
                } else {
                    self.flush_inline();
                }
                self.heading = None;
            }
            Event::Start(Tag::BlockQuote(kind)) => {
                self.separate();
                self.quotes.push(*kind);
                // A callout opens with a coloured title line (NOTE/TIP/…).
                if let Some(kind) = kind {
                    self.emit_callout_title(*kind);
                }
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                self.quotes.pop();
                if self.at_top_level() {
                    self.produced = true;
                }
            }
            Event::Start(Tag::List(start)) => {
                self.separate();
                self.lists.push(ListLevel { ordered: *start });
            }
            Event::End(TagEnd::List(_)) => {
                self.lists.pop();
                if self.at_top_level() {
                    self.produced = true;
                }
            }
            Event::Start(Tag::Item) => self.begin_item(),
            Event::End(TagEnd::Item) => self.flush_inline(),
            Event::TaskListMarker(checked) => self.set_task_marker(*checked),
            Event::Start(Tag::CodeBlock(kind)) => {
                self.separate();
                self.code = Some(String::new());
                self.code_from = None;
                self.code_lang = match kind {
                    CodeBlockKind::Fenced(lang) if !lang.is_empty() => {
                        Some(lang.to_string())
                    }
                    _ => None,
                };
            }
            Event::End(TagEnd::CodeBlock) => self.flush_code(),
            // GFM table: accumulate cells, then lay it out on close.
            Event::Start(Tag::Table(aligns)) => {
                self.separate();
                self.table = Some(TableState {
                    aligns: aligns.clone(),
                    rows: Vec::new(),
                    row_sources: Vec::new(),
                    head_rows: 0,
                    in_head: false,
                });
            }
            Event::End(TagEnd::Table) => self.flush_table(),
            Event::Start(Tag::TableHead) => self.table_begin_row(true),
            Event::End(TagEnd::TableHead) => {}
            Event::Start(Tag::TableRow) => self.table_begin_row(false),
            Event::End(TagEnd::TableRow) => {}
            Event::Start(Tag::TableCell) => self.inline.clear(),
            Event::End(TagEnd::TableCell) => self.table_push_cell(),
            // HTML blocks are paragraph-like; render their text literally.
            Event::Start(Tag::HtmlBlock) => self.separate(),
            Event::End(TagEnd::HtmlBlock) => self.flush_inline(),
            Event::Rule => self.emit_rule(),
            Event::Text(_)
            | Event::Code(_)
            | Event::Html(_)
            | Event::InlineHtml(_)
            | Event::SoftBreak
            | Event::HardBreak
            | Event::Start(
                Tag::Emphasis
                | Tag::Strong
                | Tag::Strikethrough
                | Tag::Link { .. }
                | Tag::Image { .. },
            )
            | Event::End(
                TagEnd::Emphasis
                | TagEnd::Strong
                | TagEnd::Strikethrough
                | TagEnd::Link
                | TagEnd::Image,
            ) => self.inline_event(event),
            _ => {}
        }
    }

    /// Draws a tight list item's text before a block that follows it inside
    /// the item (a nested list, code, a quote, a heading, a table, HTML, a
    /// rule): the text is the item's own first line, above that block. An
    /// item holding nothing but the block keeps its marker for the block's
    /// first line.
    fn flush_item_text(&mut self) {
        if !self.lists.is_empty() && !self.inline.is_empty() {
            self.flush_inline();
        }
    }

    /// Draws a heading without text as an empty line in the heading's look,
    /// so it keeps its place.
    fn emit_empty_heading(&mut self) {
        let (prefix, _) = self.prefixes();
        let fill_bg = self.fill_bg();
        let source = Some(self.at);
        self.push_decorated(&prefix, &[], fill_bg, source);
        if self.at_top_level() {
            self.produced = true;
        }
    }

    /// Buffers an inline event, or appends to the open code block's raw text.
    fn inline_event(&mut self, event: &Event) {
        if let Some(code) = self.code.as_mut() {
            if let Event::Text(text) = event {
                code.push_str(text);
                self.code_from.get_or_insert(self.at);
                self.inline_end = self.inline_end.max(self.end);
            }
            return;
        }
        if self.inline.is_empty() {
            self.inline_from = Some(self.at);
        }
        self.inline_end = self.inline_end.max(self.end);
        self.inline.push(event.clone().into_static());
    }

    /// Flushes the buffered inline events as one wrapped, decorated block.
    fn flush_inline(&mut self) {
        if self.inline.is_empty() && self.pending_marker.is_none() {
            return;
        }
        let events: Vec<&Event> = self.inline.iter().collect();
        let base = self.text_base();
        let cells = inline_to_cells(&events, self.sheet, base);
        self.inline.clear();
        let from = self.inline_from.take().unwrap_or(self.at);
        let to = std::mem::take(&mut self.inline_end).max(from);
        let sources = source::byte_offsets(
            cells.iter().map(|&(ch, _)| ch),
            self.src,
            from,
            to,
        );
        let content = Sourced {
            cells,
            sources,
            from,
        };

        let (first_prefix, cont_prefix) = self.prefixes();
        let fill_bg = self.fill_bg();
        self.emit_wrapped(content, first_prefix, cont_prefix, fill_bg);
        if self.at_top_level() {
            self.produced = true;
        }
    }

    /// Wraps `content` to the available width and pushes the decorated lines.
    fn emit_wrapped(
        &mut self,
        content: Sourced,
        first_prefix: Vec<Cell>,
        cont_prefix: Vec<Cell>,
        fill_bg: Option<Color>,
    ) {
        let prefix_w = cells_width(&first_prefix);
        let avail = self.width.saturating_sub(prefix_w).max(1);
        let wrapped = wrap_indices(&content.cells, avail);
        let lines = if wrapped.is_empty() {
            vec![Vec::new()]
        } else {
            wrapped
        };
        // A line without cells (an empty item, a blank hard break) starts
        // where the line before it did.
        let mut source = content.from;
        for (index, line) in lines.into_iter().enumerate() {
            let prefix = if index == 0 {
                &first_prefix
            } else {
                &cont_prefix
            };
            if let Some(&first) = line.first() {
                source = content.sources[first];
            }
            let cells: Vec<Cell> =
                line.iter().map(|&at| content.cells[at]).collect();
            self.push_decorated(prefix, &cells, fill_bg, Some(source));
        }
    }

    /// Assembles prefix + content (+ optional full-width band) into one line.
    fn push_decorated(
        &mut self,
        prefix: &[Cell],
        content: &[Cell],
        fill_bg: Option<Color>,
        source: Option<usize>,
    ) {
        let mut cells: Vec<Cell> = prefix.to_vec();
        cells.extend_from_slice(content);
        if let Some(bg) = fill_bg {
            for cell in &mut cells {
                cell.1 = cell.1.bg(bg);
            }
            let pad = Style::default().bg(bg);
            let mut filled = cells_width(&cells);
            while filled < self.width {
                cells.push((' ', pad));
                filled += 1;
            }
        }
        self.push_line(Line::from(cells_to_spans(&cells)), source);
    }

    /// Emits a full-width horizontal rule.
    fn emit_rule(&mut self) {
        self.separate();
        let mut style = Style::default();
        if let Some(fg) = self.sheet.rule.fg {
            style = style.fg(fg);
        }
        let glyph = if self.sheet.rule.glyph.is_empty() {
            "\u{2500}"
        } else {
            self.sheet.rule.glyph.as_str()
        };
        let line: Vec<Cell> = glyph
            .chars()
            .cycle()
            .take(self.width)
            .map(|glyph| (glyph, style))
            .collect();
        self.push_line(Line::from(cells_to_spans(&line)), Some(self.at));
        if self.at_top_level() {
            self.produced = true;
        }
    }
}

/// Whether `event` opens a block that a tight list item's text must stand
/// above.
fn is_block_start(event: &Event) -> bool {
    matches!(
        event,
        Event::Start(
            Tag::List(_)
                | Tag::CodeBlock(_)
                | Tag::BlockQuote(_)
                | Tag::Heading { .. }
                | Tag::Table(_)
                | Tag::HtmlBlock
        ) | Event::Rule
    )
}

// --- cell helpers -------------------------------------------------------
