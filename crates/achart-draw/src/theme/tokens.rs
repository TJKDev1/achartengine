//! The tokens a theme gives values to, with their names in theme files.

use super::{DashToken, FontToken, WeightToken};

/// A named colour of the theme.
///
/// Names start with `color.`. Both modes of the base, with or without the `color-blind` layer,
/// give each text token a contrast ratio of at least 4.5 with [`Background`](Self::Background)
/// and [`Surface1`](Self::Surface1), and each token that marks data or a control at least 3, as
/// WCAG AA asks of text and of graphics (DESIGN §9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ColorToken {
    /// Behind a chart, step 0 of the ladder of surfaces (ADR 0061).
    Background,
    /// Step 1 of the ladder: behind panels.
    Surface1,
    /// Step 2: behind menus and popovers.
    Surface2,
    /// Step 3: behind dialogs.
    Surface3,
    /// Step 4. No draw list is drawn on it: it is what `{surface+1}` gives on step 3, such as a
    /// control's fill in a dialog.
    Surface4,
    /// Text and labels.
    Text,
    /// Secondary text, such as axis labels and hints.
    TextMuted,
    /// Outlines of controls and dividers between panes.
    Border,
    /// Grid lines. They only guide the eye, so they may have less contrast than data.
    Grid,
    /// The crosshair's lines.
    Crosshair,
    /// Selection, focus and the active control.
    Accent,
    /// Text drawn on [`Accent`](Self::Accent).
    OnAccent,
    /// Rising values: up candles and bars, and values above a baseline.
    Up,
    /// Falling values: down candles and bars, and values below a baseline.
    Down,
    /// Areas filled above a baseline, a see-through [`Up`](Self::Up).
    UpFill,
    /// Areas filled below a baseline, a see-through [`Down`](Self::Down).
    DownFill,
    /// A series line, and the line of an area series.
    Line,
    /// The fill of an area series, a see-through [`Line`](Self::Line).
    AreaFill,
    /// Data that is neither up nor down, such as volume bars.
    Neutral,
    /// Areas of neutral data, such as a volume profile, a see-through
    /// [`Neutral`](Self::Neutral).
    NeutralFill,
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
}

impl ColorToken {
    /// Every colour token, in the order theme files list them.
    pub const ALL: [Self; 24] = [
        Self::Background,
        Self::Surface1,
        Self::Surface2,
        Self::Surface3,
        Self::Surface4,
        Self::Text,
        Self::TextMuted,
        Self::Border,
        Self::Grid,
        Self::Crosshair,
        Self::Accent,
        Self::OnAccent,
        Self::Up,
        Self::Down,
        Self::UpFill,
        Self::DownFill,
        Self::Line,
        Self::AreaFill,
        Self::Neutral,
        Self::NeutralFill,
        Self::Drawing,
        Self::DrawingSelected,
        Self::HandleFill,
        Self::HandleOutline,
    ];

    /// The token's name in theme files, such as `color.up`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Background => "color.background",
            Self::Surface1 => "color.surface-1",
            Self::Surface2 => "color.surface-2",
            Self::Surface3 => "color.surface-3",
            Self::Surface4 => "color.surface-4",
            Self::Text => "color.text",
            Self::TextMuted => "color.text-muted",
            Self::Border => "color.border",
            Self::Grid => "color.grid",
            Self::Crosshair => "color.crosshair",
            Self::Accent => "color.accent",
            Self::OnAccent => "color.on-accent",
            Self::Up => "color.up",
            Self::Down => "color.down",
            Self::UpFill => "color.up-fill",
            Self::DownFill => "color.down-fill",
            Self::Line => "color.line",
            Self::AreaFill => "color.area-fill",
            Self::Neutral => "color.neutral",
            Self::NeutralFill => "color.neutral-fill",
            Self::Drawing => "color.drawing",
            Self::DrawingSelected => "color.drawing-selected",
            Self::HandleFill => "color.handle-fill",
            Self::HandleOutline => "color.handle-outline",
        }
    }

    /// The token called `name`, if there is one.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|token| token.name() == name)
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

    /// Whether the token is one of the five steps of the ladder.
    #[must_use]
    pub const fn is_surface(self) -> bool {
        matches!(
            self,
            Self::Background | Self::Surface1 | Self::Surface2 | Self::Surface3 | Self::Surface4
        )
    }
}

/// A named length of the theme, in pixels: a line width, a font size, a gap or a corner radius.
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
    /// Body text and chart labels, 12 pixels.
    TextSize,
    /// Small print, such as axis labels, 10 pixels.
    SmallTextSize,
    /// Headings, 16 pixels.
    LargeTextSize,
    /// The gap between parts of one control, 4 pixels.
    SmallSpace,
    /// The gap between controls, 8 pixels.
    MediumSpace,
    /// The gap between groups of controls, 16 pixels.
    LargeSpace,
    /// The corners of small controls such as buttons, 2 pixels.
    SmallRadius,
    /// The corners of panels and popups, 4 pixels.
    MediumRadius,
}

impl LengthToken {
    /// Every length token, in the order theme files list them.
    pub const ALL: [Self; 12] = [
        Self::LineWidth,
        Self::ThinLineWidth,
        Self::FocusWidth,
        Self::DrawingWidth,
        Self::TextSize,
        Self::SmallTextSize,
        Self::LargeTextSize,
        Self::SmallSpace,
        Self::MediumSpace,
        Self::LargeSpace,
        Self::SmallRadius,
        Self::MediumRadius,
    ];

    /// The token's name in theme files, such as `width.line`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::LineWidth => "width.line",
            Self::ThinLineWidth => "width.thin",
            Self::FocusWidth => "width.focus",
            Self::DrawingWidth => "width.drawing",
            Self::TextSize => "size.text",
            Self::SmallTextSize => "size.text-small",
            Self::LargeTextSize => "size.text-large",
            Self::SmallSpace => "space.small",
            Self::MediumSpace => "space.medium",
            Self::LargeSpace => "space.large",
            Self::SmallRadius => "radius.small",
            Self::MediumRadius => "radius.medium",
        }
    }

    /// The token called `name`, if there is one.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|token| token.name() == name)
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
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|token| token.name() == name)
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
        let colors = ColorToken::ALL.into_iter().map(Self::Color);
        let lengths = LengthToken::ALL.into_iter().map(Self::Length);
        let motions = MotionToken::ALL.into_iter().map(Self::Motion);
        let knobs = Knob::ALL.into_iter().map(Self::Knob);
        let fonts = FontToken::ALL.into_iter().map(Self::Font);
        let weights = WeightToken::ALL.into_iter().map(Self::Weight);
        let dashes = DashToken::ALL.into_iter().map(Self::Dash);
        colors
            .chain(lengths)
            .chain(motions)
            .chain(knobs)
            .chain(fonts)
            .chain(weights)
            .chain(dashes)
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

/// Each renamed token's old name, and the token it names now.
const OLD_NAMES: [(&str, Token); 1] = [("color.surface", Token::Color(ColorToken::Surface1))];
