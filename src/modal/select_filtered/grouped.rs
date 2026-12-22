//! The items of the filterable picker under their headings: which headings
//! each stands under, and the rows drawn for the shown ones.

use ratatui::{
    style::Modifier,
    text::{Line, Span},
};

use super::{FILTER_LABEL, FilterState, Heading, HeadingLevel};
use crate::{modal::render::heading_style, theme::Skin};

/// Columns a row stands in per heading above it.
const INDENT_WIDTH: usize = 2;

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
pub(super) struct GroupedItems<'a> {
    pub(super) items: &'a [Line<'static>],
    headings: Vec<&'a Heading>,
    places: Vec<Place>,
}

/// The rows drawn for the shown items.
pub(super) struct Rows {
    pub(super) lines: Vec<Line<'static>>,
    /// The row of the cursor's item.
    pub(super) cursor: usize,
    /// The first of the headings directly above it, else its own row.
    pub(super) lead: usize,
}

impl<'a> GroupedItems<'a> {
    pub(super) fn new(
        items: &'a [Line<'static>],
        headings: &'a [Heading],
    ) -> Self {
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

    pub(super) fn is_grouped(&self) -> bool {
        !self.headings.is_empty()
    }

    /// The rows of the shown items under their headings, the hidden ones
    /// `Tab` brought back dimmed.
    pub(super) fn rows(&self, state: &FilterState, skin: &Skin) -> Rows {
        let FilterState {
            visible, cursor, ..
        } = state;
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
            if position == *cursor {
                rows.cursor = rows.lines.len();
                rows.lead = lead;
            }
            let mut line = indented(&self.items[index], place.depth());
            if state.is_hidden[index] {
                line = line.patch_style(Modifier::DIM);
            }
            rows.lines.push(line);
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
    pub(super) fn row_count(&self) -> usize {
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
    pub(super) fn width(&self) -> usize {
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
