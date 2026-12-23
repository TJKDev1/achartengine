//! The tokens a theme gives values to, with their names in theme files.

use super::{DashToken, FontToken, WeightToken};

/// A named colour of the theme.
///
/// Names start with `color.`. Both modes of the base, with or without the `color-blind` layer,
/// meet WCAG AA (DESIGN §9): text has a contrast ratio of at least 4.5 on the surfaces it's
/// drawn on, and the colours of data and controls at least 3. Each surface-relative colour
/// ([`Theme::paint`](super::Theme::paint)) is measured on every step of the ladder it's drawn on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ColorToken {
    /// Behind a chart, step 0 of the ladder of surfaces (ADR 0061).
    Background,
    /// Step 1 of the ladder: behind docked panels.
    Surface1,
    /// Step 2: behind every floating panel, such as a menu, a dialog or the command palette (ADR
    /// 0103).
    Surface2,
    /// Step 3: what stands out on a floating panel, such as a selected row in dark mode.
    Surface3,
    /// Step 4. No draw list is drawn on it: it is what `{surface+1}` gives on step 3, such as a
    /// control's fill in a dialog.
    Surface4,
    /// The window's title bar, whose content is drawn on step 1.
    Chrome,
    /// Over everything behind a dialog, see-through.
    Scrim,
    /// The shadow a raised surface, such as a popover or the command palette, casts at full
    /// strength, see-through (#677).
    Shadow,
    /// The mark of real-money trading. Host-only: only the host draws it, outside every plugin's
    /// area, and only trusted layers set it (ADR 0061).
    Live,
    /// The mark of paper trading. Host-only, as [`Live`](Self::Live) is.
    Paper,
    /// Text and labels.
    Text,
    /// Secondary text, such as hints.
    TextMuted,
    /// The text of disabled controls. WCAG exempts it from text contrast, so it reaches only 3
    /// to 1.
    TextFaint,
    /// The labels of a chart's axes.
    AxisText,
    /// Outlines of controls and dividers between panes, at 3 to 1 on the surface under them.
    Border,
    /// Lines between the parts of a panel, faint against the surface they're drawn on.
    Divider,
    /// Grid lines. They only guide the eye, so they may have less contrast than data.
    Grid,
    /// The crosshair's lines.
    Crosshair,
    /// The ring around the control that has keyboard focus.
    Focus,
    /// The main action of a view, and the active control.
    Accent,
    /// [`Accent`](Self::Accent) under the pointer.
    AccentHover,
    /// Text drawn on [`Accent`](Self::Accent) and [`AccentHover`](Self::AccentHover).
    OnAccent,
    /// The fill under the pointer, see-through so it shows on any surface.
    Hover,
    /// Behind a segmented control's options.
    Track,
    /// A selected row's fill, in a list or a table.
    SelectedRow,
    /// A selected row's text.
    SelectedRowText,
    /// Rising prices on a selected row.
    SelectedRowUp,
    /// Falling prices on a selected row.
    SelectedRowDown,
    /// The bar at the start of a selected row.
    SelectedRowMark,
    /// A selected option's fill, in a segmented control or a group of toggles.
    SelectedOption,
    /// A selected option's outline.
    SelectedOptionEdge,
    /// A selected option's text.
    SelectedOptionText,
    /// The line under a selected option's label, if
    /// [`LengthToken::SelectedOptionUnderlineWidth`] is above 0.
    SelectedOptionUnderline,
    /// Lines between the rows of a list. The base draws none.
    ListRule,
    /// The line under a heading, if [`LengthToken::HeadingRuleWidth`] is above 0.
    HeadingRule,
    /// The symbol written large behind a chart, see-through.
    Watermark,
    /// Rising values: up candles and bars, and values above a baseline.
    Up,
    /// Falling values: down candles and bars, and values below a baseline.
    Down,
    /// Rising prices and changes written as text.
    UpText,
    /// Falling prices and changes written as text.
    DownText,
    /// The body of a rising candle. A see-through body draws a hollow candle.
    CandleUpBody,
    /// The outline of a rising candle's body.
    CandleUpBorder,
    /// The wick of a rising candle, above and below its body.
    CandleUpWick,
    /// The body of a falling candle.
    CandleDownBody,
    /// The outline of a falling candle's body.
    CandleDownBorder,
    /// The wick of a falling candle.
    CandleDownWick,
    /// Areas filled above a baseline, a see-through [`Up`](Self::Up).
    UpFill,
    /// Areas filled below a baseline, a see-through [`Down`](Self::Down).
    DownFill,
    /// A series line, and the line of an area series: [`Series1`](Self::Series1) in the base.
    Line,
    /// The fill of an area series, a see-through [`Line`](Self::Line).
    AreaFill,
    /// The first line of a chart or an indicator, blue in the base.
    Series1,
    /// The second line, orange in the base.
    Series2,
    /// The third line, teal in the base.
    Series3,
    /// The fourth line, violet in the base.
    Series4,
    /// The fifth line, olive in the base.
    Series5,
    /// The sixth line, pink in the base.
    Series6,
    /// The seventh line, green in the base.
    Series7,
    /// The eighth line, cyan in the base.
    Series8,
    /// Data that is neither up nor down.
    Neutral,
    /// Areas of neutral data, such as a volume profile, a see-through [`Neutral`](Self::Neutral).
    NeutralFill,
    /// Volume bars of rising bars: [`Neutral`](Self::Neutral) in the base.
    VolumeUp,
    /// Volume bars of falling bars: [`Neutral`](Self::Neutral) in the base.
    VolumeDown,
    /// The line and the tag at the last price.
    LastPrice,
    /// The same when the last bar closed at or above its open: [`LastPrice`](Self::LastPrice) in the base.
    LastPriceUp,
    /// The same when the last bar closed below its open: [`LastPrice`](Self::LastPrice) in the base.
    LastPriceDown,
    /// Warnings, amber.
    Warning,
    /// Errors and destructive actions, red.
    Danger,
    /// Notes and tips, cyan.
    Info,
    /// Drawings such as trendlines, unless the user gave one a colour of its own.
    Drawing,
    /// The selected drawing, whatever its colour.
    DrawingSelected,
    /// The inside of a selected drawing's handles. It needs contrast with
    /// [`HandleOutline`](Self::HandleOutline), which marks the handle against the chart. The
    /// base writes it as the background colour.
    HandleFill,
    /// The edge of a selected drawing's handles.
    HandleOutline,
    /// The command palette's background: [`Surface2`](Self::Surface2) in the base (ADR 0075, ADR
    /// 0103).
    PaletteSurface,
    /// The command palette's selected row fill: [`SelectedRow`](Self::SelectedRow) in the base
    /// (ADR 0075).
    PaletteSelectedRow,
    /// The command palette's text: [`Text`](Self::Text) in the base (ADR 0075).
    PaletteText,
}

impl ColorToken {
    /// Every colour token, in the order theme files list them.
    pub const ALL: [Self; 75] = [
        Self::Background,
        Self::Surface1,
        Self::Surface2,
        Self::Surface3,
        Self::Surface4,
        Self::Chrome,
        Self::Scrim,
        Self::Shadow,
        Self::Live,
        Self::Paper,
        Self::Text,
        Self::TextMuted,
        Self::TextFaint,
        Self::AxisText,
        Self::Border,
        Self::Divider,
        Self::Grid,
        Self::Crosshair,
        Self::Focus,
        Self::Accent,
        Self::AccentHover,
        Self::OnAccent,
        Self::Hover,
        Self::Track,
        Self::SelectedRow,
        Self::SelectedRowText,
        Self::SelectedRowUp,
        Self::SelectedRowDown,
        Self::SelectedRowMark,
        Self::SelectedOption,
        Self::SelectedOptionEdge,
        Self::SelectedOptionText,
        Self::SelectedOptionUnderline,
        Self::ListRule,
        Self::HeadingRule,
        Self::Watermark,
        Self::Up,
        Self::Down,
        Self::UpText,
        Self::DownText,
        Self::CandleUpBody,
        Self::CandleUpBorder,
        Self::CandleUpWick,
        Self::CandleDownBody,
        Self::CandleDownBorder,
        Self::CandleDownWick,
        Self::UpFill,
        Self::DownFill,
        Self::Line,
        Self::AreaFill,
        Self::Series1,
        Self::Series2,
        Self::Series3,
        Self::Series4,
        Self::Series5,
        Self::Series6,
        Self::Series7,
        Self::Series8,
        Self::Neutral,
        Self::NeutralFill,
        Self::VolumeUp,
        Self::VolumeDown,
        Self::LastPrice,
        Self::LastPriceUp,
        Self::LastPriceDown,
        Self::Warning,
        Self::Danger,
        Self::Info,
        Self::Drawing,
        Self::DrawingSelected,
        Self::HandleFill,
        Self::HandleOutline,
        Self::PaletteSurface,
        Self::PaletteSelectedRow,
        Self::PaletteText,
    ];

    /// The token's name in theme files, such as `color.up`.
    #[must_use]
    #[expect(clippy::too_many_lines, reason = "one arm for each colour")]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Background => "color.background",
            Self::Surface1 => "color.surface-1",
            Self::Surface2 => "color.surface-2",
            Self::Surface3 => "color.surface-3",
            Self::Surface4 => "color.surface-4",
            Self::Chrome => "color.chrome",
            Self::Scrim => "color.scrim",
            Self::Shadow => "color.shadow",
            Self::Live => "color.live",
            Self::Paper => "color.paper",
            Self::Text => "color.text",
            Self::TextMuted => "color.text-muted",
            Self::TextFaint => "color.text-faint",
            Self::AxisText => "color.axis-text",
            Self::Border => "color.border",
            Self::Divider => "color.divider",
            Self::Grid => "color.grid",
            Self::Crosshair => "color.crosshair",
            Self::Focus => "color.focus",
            Self::Accent => "color.accent",
            Self::AccentHover => "color.accent-hover",
            Self::OnAccent => "color.on-accent",
            Self::Hover => "color.hover",
            Self::Track => "color.track",
            Self::SelectedRow => "color.selected-row",
            Self::SelectedRowText => "color.selected-row-text",
            Self::SelectedRowUp => "color.selected-row-up",
            Self::SelectedRowDown => "color.selected-row-down",
            Self::SelectedRowMark => "color.selected-row-mark",
            Self::SelectedOption => "color.selected-option",
            Self::SelectedOptionEdge => "color.selected-option-edge",
            Self::SelectedOptionText => "color.selected-option-text",
            Self::SelectedOptionUnderline => "color.selected-option-underline",
            Self::ListRule => "color.list-rule",
            Self::HeadingRule => "color.heading-rule",
            Self::Watermark => "color.watermark",
            Self::Up => "color.up",
            Self::Down => "color.down",
            Self::UpText => "color.up-text",
            Self::DownText => "color.down-text",
            Self::CandleUpBody => "color.candle-up-body",
            Self::CandleUpBorder => "color.candle-up-border",
            Self::CandleUpWick => "color.candle-up-wick",
            Self::CandleDownBody => "color.candle-down-body",
            Self::CandleDownBorder => "color.candle-down-border",
            Self::CandleDownWick => "color.candle-down-wick",
            Self::UpFill => "color.up-fill",
            Self::DownFill => "color.down-fill",
            Self::Line => "color.line",
            Self::AreaFill => "color.area-fill",
            Self::Series1 => "color.series-1",
            Self::Series2 => "color.series-2",
            Self::Series3 => "color.series-3",
            Self::Series4 => "color.series-4",
            Self::Series5 => "color.series-5",
            Self::Series6 => "color.series-6",
            Self::Series7 => "color.series-7",
            Self::Series8 => "color.series-8",
            Self::Neutral => "color.neutral",
            Self::NeutralFill => "color.neutral-fill",
            Self::VolumeUp => "color.volume-up",
            Self::VolumeDown => "color.volume-down",
            Self::LastPrice => "color.last-price",
            Self::LastPriceUp => "color.last-price-up",
            Self::LastPriceDown => "color.last-price-down",
            Self::Warning => "color.warning",
            Self::Danger => "color.danger",
            Self::Info => "color.info",
            Self::Drawing => "color.drawing",
            Self::DrawingSelected => "color.drawing-selected",
            Self::HandleFill => "color.handle-fill",
            Self::HandleOutline => "color.handle-outline",
            Self::PaletteSurface => "color.palette-surface",
            Self::PaletteSelectedRow => "color.palette-selected-row",
            Self::PaletteText => "color.palette-text",
        }
    }

    /// The token called `name`, if there is one.
    #[must_use]
    pub const fn from_name(name: &str) -> Option<Self> {
        let mut tokens: &[Self] = &Self::ALL;
        while let [token, rest @ ..] = tokens {
            if same_bytes(token.name().as_bytes(), name.as_bytes()) {
                return Some(*token);
            }
            tokens = rest;
        }
        None
    }

    /// The surface on step `step` of the ladder: the background on step 0, then
    /// [`Surface1`](Self::Surface1) to [`Surface4`](Self::Surface4). Past step 4 it is step 4.
    #[must_use]
    pub const fn surface(step: u8) -> Self {
        match step {
            0 => Self::Background,
            1 => Self::Surface1,
            2 => Self::Surface2,
            3 => Self::Surface3,
            _ => Self::Surface4,
        }
    }

    /// Whether only the host may draw the token and only trusted layers set it:
    /// [`Live`](Self::Live) and [`Paper`](Self::Paper). A plugin's draw command that names one
    /// is refused, and a value of another token that refers to one is dropped (ADR 0061).
    #[must_use]
    pub const fn is_host_only(self) -> bool {
        matches!(self, Self::Live | Self::Paper)
    }

    /// Whether the token is one of the five steps of the ladder.
    #[must_use]
    pub const fn is_surface(self) -> bool {
        matches!(
            self,
            Self::Background | Self::Surface1 | Self::Surface2 | Self::Surface3 | Self::Surface4
        )
    }
}

/// A named length of the theme, in pixels: a line width, a font size, a gap, a corner radius, or
/// a palette dimension.
///
/// The base gives both modes the same lengths, the ones below when every knob is 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LengthToken {
    /// Series lines, 2 pixels.
    LineWidth,
    /// Thin lines, such as candle wicks, OHLC ticks and grid lines, 1 pixel.
    ThinLineWidth,
    /// The ring around the control that has keyboard focus, 2 pixels.
    FocusWidth,
    /// Lines of drawings such as trendlines, 2 pixels.
    DrawingWidth,
    /// The bar at the start of a selected row, 2 pixels; 0 hides it.
    SelectedRowMarkWidth,
    /// The line under a selected option's label, 0 pixels in the base, so none is drawn.
    SelectedOptionUnderlineWidth,
    /// The line under a heading, 0 pixels in the base, so none is drawn.
    HeadingRuleWidth,
    /// The lines of icons, 1 pixel.
    IconLineWidth,
    /// The smallest text, such as axis labels, 10 pixels.
    TextXs,
    /// Small text, 11 pixels.
    TextSm,
    /// Body text and chart labels, 12 pixels.
    TextMd,
    /// Subheadings, 14 pixels.
    TextLg,
    /// Headings, 16 pixels.
    TextXl,
    /// The side of the square an icon is drawn in, 16 pixels.
    IconSize,
    /// The height of buttons, text fields, dropdowns, switches and segmented controls, 28 pixels.
    /// A control whose text needs more takes more.
    ControlHeight,
    /// The gap between parts of one control, 4 pixels.
    SmallSpace,
    /// The gap between controls, 8 pixels.
    MediumSpace,
    /// The gap between groups of controls, 16 pixels.
    LargeSpace,
    /// The corners of small controls such as buttons, 2 pixels.
    SmallRadius,
    /// The corners of panels, 4 pixels.
    MediumRadius,
    /// The corners of popovers and dialogs, 8 pixels.
    LargeRadius,
    /// The command palette's corner radius: [`LargeRadius`](Self::LargeRadius) in the base
    /// (ADR 0075).
    PaletteRadius,
    /// The command palette's preferred width, 560 pixels in the base (ADR 0075).
    PaletteWidth,
    /// The command palette's row height, twice [`TextMd`](Self::TextMd) (24 pixels) in the base
    /// (ADR 0075).
    PaletteRowHeight,
    /// How far down a raised surface's shadow falls, 12 pixels (#677).
    ShadowOffset,
    /// How far a raised surface's shadow fades out, 32 pixels (#677).
    ShadowBlur,
}

impl LengthToken {
    /// Every length token, in the order theme files list them.
    pub const ALL: [Self; 26] = [
        Self::LineWidth,
        Self::ThinLineWidth,
        Self::FocusWidth,
        Self::DrawingWidth,
        Self::SelectedRowMarkWidth,
        Self::SelectedOptionUnderlineWidth,
        Self::HeadingRuleWidth,
        Self::IconLineWidth,
        Self::TextXs,
        Self::TextSm,
        Self::TextMd,
        Self::TextLg,
        Self::TextXl,
        Self::IconSize,
        Self::ControlHeight,
        Self::SmallSpace,
        Self::MediumSpace,
        Self::LargeSpace,
        Self::SmallRadius,
        Self::MediumRadius,
        Self::LargeRadius,
        Self::PaletteRadius,
        Self::PaletteWidth,
        Self::PaletteRowHeight,
        Self::ShadowOffset,
        Self::ShadowBlur,
    ];

    /// The token's name in theme files, such as `width.line`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::LineWidth => "width.line",
            Self::ThinLineWidth => "width.thin",
            Self::FocusWidth => "width.focus",
            Self::DrawingWidth => "width.drawing",
            Self::SelectedRowMarkWidth => "width.selected-row-mark",
            Self::SelectedOptionUnderlineWidth => "width.selected-option-underline",
            Self::HeadingRuleWidth => "width.heading-rule",
            Self::IconLineWidth => "width.icon",
            Self::TextXs => "size.text-xs",
            Self::TextSm => "size.text-sm",
            Self::TextMd => "size.text-md",
            Self::TextLg => "size.text-lg",
            Self::TextXl => "size.text-xl",
            Self::IconSize => "size.icon",
            Self::ControlHeight => "size.control",
            Self::SmallSpace => "space.small",
            Self::MediumSpace => "space.medium",
            Self::LargeSpace => "space.large",
            Self::SmallRadius => "radius.small",
            Self::MediumRadius => "radius.medium",
            Self::LargeRadius => "radius.large",
            Self::PaletteRadius => "radius.palette",
            Self::PaletteWidth => "width.palette",
            Self::PaletteRowHeight => "height.palette-row",
            Self::ShadowOffset => "shadow.offset",
            Self::ShadowBlur => "shadow.blur",
        }
    }

    /// The token called `name`, if there is one.
    #[must_use]
    pub const fn from_name(name: &str) -> Option<Self> {
        let mut tokens: &[Self] = &Self::ALL;
        while let [token, rest @ ..] = tokens {
            if same_bytes(token.name().as_bytes(), name.as_bytes()) {
                return Some(*token);
            }
            tokens = rest;
        }
        None
    }
}

/// A named duration of the theme, in milliseconds, for animations such as a panel sliding open.
///
/// The base gives the durations below when `knob.motion` is 1. A host that honours the operating
/// system's "reduce motion" setting sets them all to 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MotionToken {
    /// Small changes such as a hover highlight, 100 ms.
    Fast,
    /// Most transitions, 200 ms.
    Normal,
    /// Large movements such as a panel opening, 300 ms.
    Slow,
}

impl MotionToken {
    /// Every motion token, in the order theme files list them.
    pub const ALL: [Self; 3] = [Self::Fast, Self::Normal, Self::Slow];

    /// The token's name in theme files, such as `motion.fast`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Fast => "motion.fast",
            Self::Normal => "motion.normal",
            Self::Slow => "motion.slow",
        }
    }

    /// The token called `name`, if there is one.
    #[must_use]
    pub const fn from_name(name: &str) -> Option<Self> {
        let mut tokens: &[Self] = &Self::ALL;
        while let [token, rest @ ..] = tokens {
            if same_bytes(token.name().as_bytes(), name.as_bytes()) {
                return Some(*token);
            }
            tokens = rest;
        }
        None
    }
}

/// A broad control that other tokens are written in terms of, such as how round the corners are
/// (ADR 0060).
///
/// The base writes many tokens from each knob, so setting one knob moves all of them, unless a
/// layer sets such a token itself. Names start with `knob.`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Knob {
    /// The colour behind everything, a colour per mode: `color.background`, and one end of every
    /// grey.
    Canvas,
    /// The colour of text, a colour per mode: `color.text`, and the other end of every grey.
    Ink,
    /// How far the greys, `color.surface-*`, `color.border`, `color.grid` and `color.text-muted`,
    /// step from the canvas toward the ink, 1 by default.
    Contrast,
    /// The corner radii, `radius.*`, 1 by default.
    Roundness,
    /// The gaps, `space.*`, 1 by default.
    Density,
    /// The line widths `width.line`, `width.thin` and `width.drawing`, 1 by default. The focus
    /// ring keeps its width, so a theme with hairlines doesn't thin it.
    Weight,
    /// The text sizes, `size.text*`, 1 by default.
    TextScale,
    /// The durations, `motion.*`, 1 by default.
    Motion,
    /// The opacity of `color.up-fill`, `color.down-fill` and `color.area-fill`, 0.25 by default.
    /// `color.neutral-fill` has twice the knob.
    FillOpacity,
}

impl Knob {
    /// Every knob, in the order theme files list them.
    pub const ALL: [Self; 9] = [
        Self::Canvas,
        Self::Ink,
        Self::Contrast,
        Self::Roundness,
        Self::Density,
        Self::Weight,
        Self::TextScale,
        Self::Motion,
        Self::FillOpacity,
    ];

    /// The knob's name in theme files, such as `knob.roundness`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Canvas => "knob.canvas",
            Self::Ink => "knob.ink",
            Self::Contrast => "knob.contrast",
            Self::Roundness => "knob.roundness",
            Self::Density => "knob.density",
            Self::Weight => "knob.weight",
            Self::TextScale => "knob.text-scale",
            Self::Motion => "knob.motion",
            Self::FillOpacity => "knob.fill-opacity",
        }
    }

    /// The knob called `name`, if there is one.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|knob| knob.name() == name)
    }

    /// What the knob holds: a colour for the canvas and the ink, a number for the rest.
    #[must_use]
    pub const fn kind(self) -> Kind {
        match self {
            Self::Canvas | Self::Ink => Kind::Color,
            Self::Contrast
            | Self::Roundness
            | Self::Density
            | Self::Weight
            | Self::TextScale
            | Self::Motion
            | Self::FillOpacity => Kind::Number,
        }
    }
}

/// What a token holds. A value has to give a result of its token's kind, except that a number
/// counts as pixels for a length, as milliseconds for a duration and as itself for a weight. A
/// theme file reads a font's or a dash's value in its own form
/// ([`Value::parse_for`](super::Value::parse_for)).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    /// A colour.
    Color,
    /// A length in pixels, at least 0.
    Length,
    /// A whole number of milliseconds.
    Duration,
    /// A plain number.
    Number,
    /// A list of font families, ending in a generic one.
    Font,
    /// A text weight, from 100 to 900 in steps of 100.
    Weight,
    /// A dash pattern.
    Dash,
}

/// Any token of the theme: a colour, a length, a duration, a knob, a font, a weight or a dash.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Token {
    /// A colour token.
    Color(ColorToken),
    /// A length token.
    Length(LengthToken),
    /// A duration token.
    Motion(MotionToken),
    /// A knob.
    Knob(Knob),
    /// A font token.
    Font(FontToken),
    /// A weight token.
    Weight(WeightToken),
    /// A dash token.
    Dash(DashToken),
}

impl Token {
    /// Every token, in the order theme files list them: colours, lengths, durations, knobs,
    /// fonts, weights, dashes.
    pub fn all() -> impl Iterator<Item = Self> {
        ALL.into_iter()
    }

    /// The token's name in theme files, such as `color.up` or `knob.density`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Color(token) => token.name(),
            Self::Length(token) => token.name(),
            Self::Motion(token) => token.name(),
            Self::Knob(knob) => knob.name(),
            Self::Font(token) => token.name(),
            Self::Weight(token) => token.name(),
            Self::Dash(token) => token.name(),
        }
    }

    /// The token called `name`, if there is one.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::all().find(|token| token.name() == name)
    }

    /// The token's place in [`Token::all`], from 0. Each kind's array lists its tokens in the
    /// order the enum declares them, which the tests check, so a token's place in its kind is
    /// its discriminant.
    pub(super) const fn index(self) -> usize {
        const LENGTHS: usize = ColorToken::ALL.len();
        const MOTIONS: usize = LENGTHS + LengthToken::ALL.len();
        const KNOBS: usize = MOTIONS + MotionToken::ALL.len();
        const FONTS: usize = KNOBS + Knob::ALL.len();
        const WEIGHTS: usize = FONTS + FontToken::ALL.len();
        const DASHES: usize = WEIGHTS + WeightToken::ALL.len();
        match self {
            Self::Color(token) => token as usize,
            Self::Length(token) => LENGTHS + token as usize,
            Self::Motion(token) => MOTIONS + token as usize,
            Self::Knob(knob) => KNOBS + knob as usize,
            Self::Font(token) => FONTS + token as usize,
            Self::Weight(token) => WEIGHTS + token as usize,
            Self::Dash(token) => DASHES + token as usize,
        }
    }

    /// The token whose old name is `name`, if there is one. Theme files still read the old names
    /// for two releases after a rename, with a warning (ADR 0061).
    #[must_use]
    pub fn from_old_name(name: &str) -> Option<Self> {
        OLD_NAMES
            .iter()
            .find(|(old, _)| *old == name)
            .map(|&(_, token)| token)
    }

    /// What the token holds.
    #[must_use]
    pub const fn kind(self) -> Kind {
        match self {
            Self::Color(_) => Kind::Color,
            Self::Length(_) => Kind::Length,
            Self::Motion(_) => Kind::Duration,
            Self::Knob(knob) => knob.kind(),
            Self::Font(_) => Kind::Font,
            Self::Weight(_) => Kind::Weight,
            Self::Dash(_) => Kind::Dash,
        }
    }
}

impl From<ColorToken> for Token {
    fn from(token: ColorToken) -> Self {
        Self::Color(token)
    }
}

impl From<LengthToken> for Token {
    fn from(token: LengthToken) -> Self {
        Self::Length(token)
    }
}

impl From<MotionToken> for Token {
    fn from(token: MotionToken) -> Self {
        Self::Motion(token)
    }
}

impl From<Knob> for Token {
    fn from(knob: Knob) -> Self {
        Self::Knob(knob)
    }
}

impl From<FontToken> for Token {
    fn from(token: FontToken) -> Self {
        Self::Font(token)
    }
}

impl From<WeightToken> for Token {
    fn from(token: WeightToken) -> Self {
        Self::Weight(token)
    }
}

impl From<DashToken> for Token {
    fn from(token: DashToken) -> Self {
        Self::Dash(token)
    }
}

/// How many tokens there are.
pub(super) const COUNT: usize = ColorToken::ALL.len()
    + LengthToken::ALL.len()
    + MotionToken::ALL.len()
    + Knob::ALL.len()
    + FontToken::ALL.len()
    + WeightToken::ALL.len()
    + DashToken::ALL.len();

/// Every token, in the order of [`Token::all`]. It's one array, not a chain of the kinds' arrays,
/// because each place that walks a seven-link chain gets its own copy of the chain's code, which
/// the web build downloads (#527).
#[expect(
    clippy::indexing_slicing,
    reason = "evaluated at compile time, where an index out of bounds fails the build"
)]
pub(super) const ALL: [Token; COUNT] = {
    let mut all = [Token::Knob(Knob::Canvas); COUNT];
    let mut next = 0;
    // Appends every token of one kind. A `const` can't call a closure, so this is a macro.
    macro_rules! append {
        ($kind:ident, $variant:ident) => {
            let mut index = 0;
            while index < $kind::ALL.len() {
                all[next] = Token::$variant($kind::ALL[index]);
                next += 1;
                index += 1;
            }
        };
    }
    append!(ColorToken, Color);
    append!(LengthToken, Length);
    append!(MotionToken, Motion);
    append!(Knob, Knob);
    append!(FontToken, Font);
    append!(WeightToken, Weight);
    append!(DashToken, Dash);
    all
};

/// Each renamed token's old name, and the token it names now.
const OLD_NAMES: [(&str, Token); 4] = [
    ("color.surface", Token::Color(ColorToken::Surface1)),
    ("size.text", Token::Length(LengthToken::TextMd)),
    ("size.text-small", Token::Length(LengthToken::TextXs)),
    ("size.text-large", Token::Length(LengthToken::TextXl)),
];

/// Whether two byte slices hold the same bytes, in `const`.
pub(super) const fn same_bytes(mut left: &[u8], mut right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    while let ([a, rest_left @ ..], [b, rest_right @ ..]) = (left, right) {
        if *a != *b {
            return false;
        }
        left = rest_left;
        right = rest_right;
    }
    true
}
