//! The card: a panel as tall as what it holds, with rounded corners, a shadow, and lines that part
//! its title and footer from the rows. The plugin manager is one.

use achart_draw::shadow;
use achart_draw::text::{Measure, Metrics, Run};
use achart_draw::theme::{ColorToken, FontToken, LengthToken, Theme, WeightToken};
use achart_draw::{Command, Dash, Length, Paint, Point, Rect, Stroke};
use achart_ui::{Gap, Icon, TextStyle, Widget};
use achart_view::ControlId;

use super::decor::{Band, Toast};
use super::{
    ButtonSpec, CardFooter, Edges, Footer, Laid, MAX_CARD_WIDTH, Panel, Span, Tree, button_row,
    moved, row, translated,
};
use crate::LogicalSize;
use crate::trust::mark::TrustMark;

#[cfg(test)]
mod tests;

/// How wide a card's text column must be, in body text sizes, to keep a field and the buttons
/// after it on one line.
const ONE_LINE_EMS: f32 = 26.0;
/// The space above and below a row, in small spaces: with the buttons of the base theme, rows are
/// 30 pixels apart.
const ROW_PAD: f32 = 0.75;
/// How much wider than a selected row's mark the bar beside a block is, so the warning stands out
/// more than the row above it.
const BLOCK_BAR: f32 = 1.5;
/// The narrowest a bar gets that has to be there in every theme, in thin lines. A theme may give its
/// selected rows no mark, and the bar beside a block still has to show what is a plugin's own words,
/// and the one beside a row where the keyboard is.
const LEAST_BAR: f32 = 3.0;
/// What a card's footer says while there is more of the column below, short enough to fit beside
/// the buttons of a narrow card.
pub(super) const MORE_BELOW: &str = "More below";

/// How a card's rows lie: a button and its text on one line, or on several in a narrow card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RowLines {
    /// All on one line.
    One,
    /// The parts under one another.
    Wrapped,
}

impl<'t> Panel<'t> {
    /// A panel drawn as a card, with compact controls.
    pub(crate) fn card(
        theme: &'t Theme,
        measure: &'t dyn Measure,
        size: LogicalSize<u32>,
        scroll: f32,
        trust_mark: Option<&'t TrustMark>,
    ) -> Self {
        let mut panel = Self::new(theme, measure, size, scroll, trust_mark);
        let (small, medium) = (
            theme.length(LengthToken::SmallSpace),
            theme.length(LengthToken::MediumSpace),
        );
        let width = panel.frame.width.min(MAX_CARD_WIDTH);
        // On a whole pixel, or the card's icons would blur.
        panel.frame.x += ((panel.frame.width - width) / 2.0).floor();
        panel.frame.width = width;
        panel.left = panel.frame.x + medium + small;
        panel.width = (width - 2.0 * medium - small).max(0.0);
        panel.is_card = true;
        panel.ui.set_compact(true);
        panel
    }

    /// Makes the card at least `height` tall, the height of the card it replaces.
    ///
    /// The user's second click of a double click then can't land on a button of this card's
    /// footer: there was a footer there before, and no row.
    pub(crate) fn at_least_as_tall_as(&mut self, height: f32) {
        self.least_height = height;
    }

    /// A small gap inside a group of rows.
    pub(crate) fn small_gap(&mut self) {
        self.next += self.theme.length(LengthToken::SmallSpace);
    }

    /// Draws the control `hovered` as the one under the pointer.
    pub(crate) fn set_hovered(&mut self, hovered: Option<ControlId>) {
        self.hovered = hovered;
    }

    /// Keeps the card where it was at the last press, `held`, and at least as tall.
    ///
    /// A press can add or remove rows and the toast. If the card moved or shrank with them, the
    /// second click of a double click would land on another row's button, or on the footer's.
    pub(crate) fn hold(&mut self, held: Option<Span>) {
        self.held = held;
    }

    /// The style of secondary text.
    pub(super) fn secondary_style(&self) -> TextStyle {
        if self.is_card {
            TextStyle::Small
        } else {
            TextStyle::Muted
        }
    }

    /// Leaves room for an icon at the start of the rows that follow, so the names of rows with and
    /// without one line up.
    pub(crate) fn make_room_for_icons(&mut self) {
        self.icon_room =
            self.theme.length(LengthToken::IconSize) + self.theme.length(LengthToken::MediumSpace);
    }

    /// Whether a row with a field or several parts fits on one line.
    pub(crate) fn row_lines(&self) -> RowLines {
        let least = ONE_LINE_EMS * self.theme.length(LengthToken::TextMd);
        if self.width - self.row_left() < least {
            RowLines::Wrapped
        } else {
            RowLines::One
        }
    }

    /// The width of the bar beside an indented block.
    pub(super) fn block_bar(&self) -> f32 {
        let mark = self.theme.length(LengthToken::SelectedRowMarkWidth);
        (BLOCK_BAR * mark).max(self.least_bar())
    }

    /// The narrowest a bar gets that has to be there in every theme.
    pub(super) fn least_bar(&self) -> f32 {
        LEAST_BAR * self.theme.length(LengthToken::ThinLineWidth)
    }

    /// Indents the rows that follow behind a block's bar, until [`end_block`](Self::end_block).
    pub(crate) fn start_block(&mut self) {
        let medium = self.theme.length(LengthToken::MediumSpace);
        let small = self.theme.length(LengthToken::SmallSpace);
        self.inset = self.block_bar() + medium + small / 2.0;
    }

    /// Puts the rows that follow back at the column's left edge.
    pub(crate) fn end_block(&mut self) {
        self.inset = 0.0;
    }

    /// How far a band reaches above and below its rows.
    pub(super) fn band_pad(&self, band: &Band) -> f32 {
        if band.indented {
            self.theme.length(LengthToken::MediumSpace)
        } else if self.is_card {
            self.row_pad()
        } else {
            self.theme.length(LengthToken::SmallSpace) / 2.0
        }
    }

    /// Adds `tree` as a card's row, at least as tall as a button so a list's rows match. In an
    /// indented block it is only as tall as its text. `icon` goes in the room
    /// [`make_room_for_icons`](Self::make_room_for_icons) left before it, beside the row's
    /// name.
    pub(crate) fn card_row(&mut self, icon: Option<Icon>, tree: &Tree, ids: &[ControlId]) {
        let left = self.row_left();
        let laid = self.lay(tree, (self.width - left).max(0.0), ids);
        if self.inset > 0.0 {
            self.push_row(laid, left);
            return;
        }
        let mut laid = self.as_tall_as_a_button(laid);
        if let Some(icon) = icon {
            let drawn = self.lay(&Widget::icon(icon, TextStyle::Muted), left, &[]);
            let top = self.icon_top(&laid.commands);
            laid.commands.extend(translated(drawn.commands, -left, top));
        }
        self.push_list_row(laid, left);
    }

    /// Adds `tree` as [`card_row`](Self::card_row) does, for a row with words that a plugin wrote,
    /// which each stay in their line as in [`clipped_row`](Self::clipped_row).
    pub(crate) fn clipped_card_row(&mut self, tree: &Tree, ids: &[ControlId]) {
        let left = self.row_left();
        let laid = self.lay(tree, (self.width - left).max(0.0), ids);
        let laid = self.as_tall_as_a_button(self.with_texts_clipped(laid));
        self.push_list_row(laid, left);
    }

    /// `laid` at least as tall as a button, with what it draws centred.
    fn as_tall_as_a_button(&self, laid: Laid) -> Laid {
        let missing = (self.button_height() - laid.height).max(0.0);
        let mut laid = moved(laid, 0.0, missing / 2.0);
        laid.height += missing;
        laid
    }

    /// Adds `laid` as a list's row, with the space above and below it.
    fn push_list_row(&mut self, laid: Laid, left: f32) {
        let pad = self.row_pad();
        self.next += pad;
        self.push_row(laid, left);
        self.next += pad;
    }

    /// Where an icon starts so it is centred on the line of the name that `commands` draw first.
    fn icon_top(&self, commands: &[Command]) -> f32 {
        let body = self.body_line();
        let baseline = commands.iter().find_map(|command| match command {
            Command::Text { origin, .. } => Some(origin.y),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        });
        let line_top = baseline.unwrap_or(body.ascent) - body.ascent;
        line_top + (body.height() - self.theme.length(LengthToken::IconSize)) / 2.0
    }

    /// The metrics of a line of bold body text, as names are.
    fn body_line(&self) -> Metrics {
        self.measure.measure(&Run {
            content: "",
            size: self.theme.length(LengthToken::TextMd),
            font: FontToken::Ui.into(),
            weight: WeightToken::Strong.into(),
        })
    }

    /// A section's title, and `count` at the right if given.
    pub(crate) fn section(&mut self, title: &str, count: Option<usize>) {
        let count = count.map(|count| Widget::styled(count.to_string(), TextStyle::SmallStrong));
        self.section_with(title, count, &[]);
        self.next += self.theme.length(LengthToken::SmallSpace);
    }

    /// A section's title, and `button` at the right if given. The title is as far from the rows
    /// around it either way.
    pub(crate) fn section_with_button(&mut self, title: &str, button: Option<ButtonSpec<'_>>) {
        let (actions, ids) = match button {
            Some(button) => {
                let (tree, ids) = button_row(&[button], true);
                (Some(tree), ids)
            }
            None => (None, Vec::new()),
        };
        self.section_with(title, actions, &ids);
        self.make_button_tall();
    }

    fn section_with(&mut self, title: &str, right: Option<Tree>, ids: &[ControlId]) {
        let mut children = vec![Widget::styled(title.to_owned(), TextStyle::SmallStrong)];
        if let Some(right) = right {
            children.push(Widget::Fill);
            children.push(right);
        }
        self.gap();
        self.row_with(&row(Gap::Medium, children), 0.0, ids);
    }

    /// Makes the last row at least as tall as a button, with its text centred.
    fn make_button_tall(&mut self) {
        let Some(mut title) = self.rows.pop() else {
            return;
        };
        let before = title.laid.height;
        title.laid = self.as_tall_as_a_button(title.laid);
        self.next += title.laid.height - before;
        self.rows.push(title);
    }

    /// Leaves out the footer while all of the column fits the card.
    pub(crate) fn drop_idle_footer(&mut self) {
        self.card_footer = CardFooter::Hidden;
    }

    /// The fill and the outline of a box in the card.
    pub(super) fn box_behind(&self, rect: Rect) -> Vec<Command> {
        let radius = self.theme.length(LengthToken::SmallRadius);
        let (fill, edge) = (ColorToken::Surface1.into(), ColorToken::Divider.into());
        rounded(rect, radius, fill, edge)
    }

    /// Pins `title` and `buttons` as the card's header, as
    /// [`heading_with_buttons`](Self::heading_with_buttons) does, with `back` before the trust
    /// mark.
    pub(crate) fn heading_after_back(
        &mut self,
        back: ButtonSpec<'_>,
        title: &str,
        buttons: &[ButtonSpec<'_>],
    ) {
        let (tree, ids) = button_row(&[back], true);
        let arrow = self.lay(&tree, self.width, &ids);
        // The rows' text starts this much further in than the buttons at the right end. Without
        // it the arrow is as far from its edge as the cross is from the other.
        let mut arrow = moved(arrow, -self.theme.length(LengthToken::SmallSpace), 0.0);
        let indent = arrow
            .controls
            .iter()
            .map(|(_, rect)| rect.x + rect.width)
            .fold(0.0, f32::max)
            + self.theme.length(LengthToken::SmallSpace);
        let whole = self.width;
        self.width = (whole - indent).max(0.0);
        let header = self.card_header(title, buttons);
        self.width = whole;
        let height = header.height;
        let header = moved(header, indent, 0.0);
        // The badge's line and the arrow are both as tall as a button.
        arrow.commands.extend(header.commands);
        arrow.controls.extend(header.controls);
        arrow.height = arrow.height.max(height);
        arrow.overflows |= header.overflows;
        self.header = Some(arrow);
    }

    /// The title and `buttons` on one line, with the trust mark before them, all centred.
    pub(super) fn card_header(&mut self, title: &str, buttons: &[ButtonSpec<'_>]) -> Laid {
        let title = Widget::styled(title.to_owned(), TextStyle::Strong);
        let (tree, ids) = if buttons.is_empty() {
            (title, Vec::new())
        } else {
            let (actions, ids) = button_row(buttons, true);
            (row(Gap::Medium, vec![title, Widget::Fill, actions]), ids)
        };
        match self.trust_mark {
            Some(mark) => self.beside_mark(mark, &tree, &ids),
            None => self.lay(&tree, self.width, &ids),
        }
    }

    /// The title's line `tree`, whose controls are `ids`, with `mark`'s badge before it. A title
    /// of several lines has the badge beside its first.
    fn beside_mark(&mut self, mark: &TrustMark, tree: &Tree, ids: &[ControlId]) -> Laid {
        let (badge, badge_size) = self.card_badge(mark);
        let indent = badge_size.width + self.theme.length(LengthToken::MediumSpace);
        let width = (self.width - indent).max(0.0);
        let heading = self.lay(tree, width, ids);
        // A badge that leaves no room leaves it for no text either, so this covers the badge.
        let overflows = heading.overflows || self.text_overflows(&heading.commands, width);
        let line = self.button_height().max(badge_size.height);
        let first_line = if ids.is_empty() {
            self.body_line().height()
        } else {
            heading.height
        };
        let heading_top = ((line - first_line) / 2.0).max(0.0);
        let heading = moved(heading, indent, heading_top);
        let mut commands = translated(badge, 0.0, (line - badge_size.height) / 2.0);
        commands.extend(heading.commands);
        Laid {
            commands,
            controls: heading.controls,
            height: line.max(heading_top + heading.height),
            overflows,
        }
    }

    /// The trust mark's badge at a card's size, a rounded square a little taller than a line, and
    /// the rectangle it fills from `(0, 0)`.
    fn card_badge(&self, mark: &TrustMark) -> (Vec<Command>, Rect) {
        let size = self.theme.length(LengthToken::TextXs);
        let metrics = self.measure.measure(&Run {
            content: mark.symbol(),
            size,
            font: FontToken::Ui.into(),
            weight: WeightToken::Strong.into(),
        });
        let height = size + self.theme.length(LengthToken::MediumSpace) - self.line_width();
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            width: (metrics.advance + self.theme.length(LengthToken::SmallSpace)).max(height),
            height,
        };
        let radius = self.theme.length(LengthToken::MediumRadius);
        let mut commands = rounded(
            rect,
            radius,
            Paint::Color(mark.color()),
            ColorToken::Border.into(),
        );
        commands.push(Command::Text {
            origin: Point::new(
                (rect.width - metrics.advance) / 2.0,
                (height - metrics.height()) / 2.0 + metrics.ascent,
            ),
            content: mark.symbol().to_owned(),
            size: Length::Pixels(size),
            color: Paint::Color(mark.ink(self.theme)),
            font: FontToken::Ui.into(),
            weight: WeightToken::Strong.into(),
        });
        (commands, rect)
    }

    /// The height of the title and the line under it.
    fn title_height(&self) -> f32 {
        self.header
            .as_ref()
            .map_or(0.0, |header| header.height + 2.0 * self.title_pad())
    }

    /// The height of `footer` and the line above it.
    fn foot_height(&self, footer: &Footer) -> f32 {
        if self.card_footer == CardFooter::Shown {
            footer.height + 2.0 * self.row_pad() + self.line_width()
        } else {
            0.0
        }
    }

    /// The height the toast takes, with a small space above it and the two below it that
    /// [`card_edges`](Self::card_edges) leaves.
    fn toast_room(&self) -> f32 {
        let small = self.theme.length(LengthToken::SmallSpace);
        self.toast.as_ref().map_or(0.0, |toast| {
            toast.laid.height + 2.0 * self.row_pad() + 3.0 * small
        })
    }

    /// Makes `footer` as tall as one with buttons, so every card's is the same height.
    pub(super) fn even_footer(&self, footer: &mut Footer) {
        footer.buttons.height = footer.buttons.height.max(self.button_height());
        footer.height = footer.height.max(footer.buttons.height);
    }

    /// Shrinks the card to its content, and stands it an eighth of the window down, or higher
    /// when it needs the room. A held card stays where it is, unless it doesn't scroll and lacks
    /// the room there.
    pub(super) fn fit_card(&mut self, footer: &Footer, scrolls: bool) {
        let (highest, room) = (self.frame.y, self.frame.height);
        let above = self.title_height()
            + self.next
            + self.theme.length(LengthToken::SmallSpace)
            + self.toast_room();
        let available = self.held.map_or(room, |held| highest + room - held.top);
        if above > available {
            self.card_footer = CardFooter::Shown;
        }
        let content = above + self.foot_height(footer);
        let height = content.max(self.least_height);
        let held = self.held.and_then(|held| {
            let below = highest + room - held.top;
            let height = height.max(held.height).min(below);
            (scrolls || content <= height).then_some((held.top, height))
        });
        let (top, height) = held.unwrap_or_else(|| {
            let height = height.min(room);
            let window = room + 2.0 * highest;
            let lower = (window / 8.0 - highest).min(room - height).max(0.0);
            (highest + lower.floor(), height)
        });
        self.frame.y = top;
        self.frame.height = height;
        self.top = top + self.title_pad();
    }

    /// Where the parts of a card with `footer` start and end.
    pub(super) fn card_edges(&self, footer: &Footer) -> Edges {
        let small = self.theme.length(LengthToken::SmallSpace);
        let foot_top = self.frame.y + self.frame.height - self.foot_height(footer);
        let toast_top = self
            .toast
            .as_ref()
            .map(|toast| foot_top - 2.0 * small - self.row_pad() - toast.laid.height);
        let body_top = self.frame.y + self.title_height();
        let bottom = foot_top - self.toast_room();
        Edges {
            body_top,
            bottom,
            toast_top,
            footer_top: foot_top + self.line_width() + self.row_pad(),
            header_fits: body_top <= bottom
                && self.header.as_ref().is_none_or(|header| !header.overflows),
        }
    }

    /// The lines under the title and above `footer`.
    pub(super) fn card_lines(&self, footer: &Footer) -> Vec<Command> {
        let line = self.line_width();
        let across = |y| Rect {
            x: self.frame.x,
            y,
            width: self.frame.width,
            height: line,
        };
        let title = self.frame.y + self.title_height() - line;
        let foot = self.frame.y + self.frame.height - self.foot_height(footer);
        let mut rects = vec![across(title)];
        if self.card_footer == CardFooter::Shown {
            rects.push(across(foot));
        }
        vec![Command::FillRects {
            color: ColorToken::Divider.into(),
            rects,
        }]
    }

    /// How wide a toast's words and button may be: the toast is as wide as the rows, with a space
    /// before its words and a smaller one after its button.
    pub(super) fn toast_width(&self) -> f32 {
        let medium = self.theme.length(LengthToken::MediumSpace);
        let small = self.theme.length(LengthToken::SmallSpace);
        (self.width - medium - small).max(0.0)
    }

    /// How far in from the column's left edge a toast's words start.
    pub(super) fn toast_indent(&self) -> f32 {
        self.theme.length(LengthToken::MediumSpace)
    }

    /// The fill of a toast whose words start at `at`, as wide as the rows.
    pub(super) fn toast_fill(&self, toast: &Toast, at: Point) -> Command {
        let rect = Rect {
            x: self.left,
            y: at.y - self.row_pad(),
            width: self.width,
            height: toast.laid.height + 2.0 * self.row_pad(),
        };
        let radius = self.theme.length(LengthToken::SmallRadius);
        rounded_fill(rect, radius, Paint::Token(toast.fill))
    }

    /// Adds `tree`, a row with words that a plugin wrote. Marks can stack on a letter past the
    /// line's top and bottom, so each text draws nothing outside its own line, where it could cover
    /// the app's words.
    pub(crate) fn clipped_row(&mut self, tree: &Tree, ids: &[ControlId]) {
        let left = self.row_left();
        let width = (self.width - left).max(0.0);
        let laid = self.lay(tree, width, ids);
        let laid = self.with_texts_clipped(laid);
        self.push_row(moved(laid, left, 0.0), 0.0);
    }

    /// `laid` with each text clipped to its line, as wide as the text and a small space at its
    /// sides for a letter that leans out.
    fn with_texts_clipped(&self, mut laid: Laid) -> Laid {
        let side = self.theme.length(LengthToken::SmallSpace) / 2.0;
        for command in &mut laid.commands {
            let Command::Text {
                origin,
                content,
                size,
                font,
                weight,
                ..
            } = &*command
            else {
                continue;
            };
            let metrics = self.measure.measure(&Run {
                content,
                size: self.theme.pixels(*size),
                font: font.clone(),
                weight: *weight,
            });
            let rect = Rect {
                x: origin.x - side,
                y: origin.y - metrics.ascent,
                width: metrics.advance + 2.0 * side,
                height: metrics.height(),
            };
            *command = Command::Clip {
                offset: Point::new(0.0, 0.0),
                rect,
                commands: vec![command.clone()],
            };
        }
        laid
    }

    /// How tall `tree`, whose controls are `ids`, is as a row, or `None` if it is too wide for the
    /// card.
    pub(crate) fn height_if_it_fits(&mut self, tree: &Tree, ids: &[ControlId]) -> Option<f32> {
        let width = (self.width - self.row_left()).max(0.0);
        let laid = self.lay(tree, width, ids);
        (!laid.overflows).then_some(laid.height)
    }

    /// How far in from the column's left edge the next row starts.
    pub(super) fn row_left(&self) -> f32 {
        if self.inset > 0.0 {
            self.inset
        } else {
            self.icon_room
        }
    }

    /// The space above and below a card's row.
    pub(super) fn row_pad(&self) -> f32 {
        ROW_PAD * self.theme.length(LengthToken::SmallSpace)
    }

    /// The space above and below a card's title, whose lower one holds the line under it. The
    /// line's width comes off both, so the title stays centred.
    fn title_pad(&self) -> f32 {
        self.theme.length(LengthToken::MediumSpace) - self.line_width()
    }

    fn line_width(&self) -> f32 {
        self.theme.length(LengthToken::ThinLineWidth)
    }

    /// How tall a compact button is.
    fn button_height(&self) -> f32 {
        self.theme.length(LengthToken::ControlHeight) - self.theme.length(LengthToken::SmallSpace)
    }
}

/// What a panel that floats over the window draws under everything else: its shadow, its surface and
/// its edge.
pub(crate) fn raised_panel(theme: &Theme, rect: Rect) -> Vec<Command> {
    let radius = theme.length(LengthToken::LargeRadius);
    let mut commands = vec![Command::Shadow {
        rect,
        radius: Length::Pixels(radius),
        color: ColorToken::Shadow.into(),
        offset: Length::Token(LengthToken::ShadowOffset),
        blur: Length::Token(LengthToken::ShadowBlur),
    }];
    commands.extend(rounded(
        rect,
        radius,
        Paint::Surface(0),
        ColorToken::Divider.into(),
    ));
    commands
}

/// `rect` filled with `color`, its corners rounded by `radius` pixels.
fn rounded_fill(rect: Rect, radius: f32, color: Paint) -> Command {
    if radius <= 0.0 {
        return Command::FillRects {
            color,
            rects: vec![rect],
        };
    }
    let centre = Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
    Command::FillTriangles {
        color,
        triangles: shadow::fan(centre, &shadow::rounded_outline(rect, radius)),
    }
}

/// `rect` filled with `color` and outlined in `edge`, its corners rounded by `radius` pixels.
fn rounded(rect: Rect, radius: f32, color: Paint, edge: Paint) -> Vec<Command> {
    let outline = outline(rect, radius, (edge, LengthToken::ThinLineWidth));
    vec![rounded_fill(rect, radius, color), outline]
}

/// The outline of `rect` in `color`, a line of `width`, its corners rounded by `radius` pixels.
pub(super) fn outline(rect: Rect, radius: f32, (color, width): (Paint, LengthToken)) -> Command {
    let stroke = Stroke {
        color,
        width: Length::Token(width),
        dash: Dash::SOLID,
    };
    if radius > 0.0 {
        let mut points = shadow::rounded_outline(rect, radius);
        points.extend(points.first().copied());
        Command::Polyline { stroke, points }
    } else {
        Command::StrokeRects {
            stroke,
            rects: vec![rect],
        }
    }
}
