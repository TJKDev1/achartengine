//! The tokens a theme gives values to, with their names in theme files.

/// A named colour of the theme.
///
/// Names start with `color.`. The built-in palettes give each text token a contrast ratio of at
/// least 4.5 with [`Background`](Self::Background) and [`Surface`](Self::Surface), and each
/// token that marks data or a control at least 3, as WCAG AA asks of text and of graphics
/// (DESIGN §9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ColorToken {
    /// Behind a chart or panel.
    Background,
    /// Behind raised parts of a panel, such as a toolbar or a popup.
    Surface,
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
    /// built-in palettes use their background colour, so a theme that changes
    /// [`Background`](Self::Background) should change this too.
    HandleFill,
    /// The edge of a selected drawing's handles.
    HandleOutline,
}

impl ColorToken {
    /// Every colour token, in the order theme files list them.
    pub const ALL: [Self; 21] = [
        Self::Background,
        Self::Surface,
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
            Self::Surface => "color.surface",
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
}

/// A named length of the theme, in pixels: a line width, a font size, a gap or a corner radius.
///
/// Every palette has the same lengths; a theme file or the host can change them.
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

    /// The length in pixels when the theme doesn't override it.
    #[must_use]
    pub const fn default_pixels(self) -> f32 {
        match self {
            Self::ThinLineWidth => 1.0,
            Self::LineWidth | Self::FocusWidth | Self::DrawingWidth | Self::SmallRadius => 2.0,
            Self::SmallSpace | Self::MediumRadius => 4.0,
            Self::MediumSpace => 8.0,
            Self::SmallTextSize => 10.0,
            Self::TextSize => 12.0,
            Self::LargeTextSize | Self::LargeSpace => 16.0,
        }
    }
}

/// A named duration of the theme, in milliseconds, for animations such as a panel sliding open.
///
/// A host that honours the operating system's "reduce motion" setting sets them all to 0.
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

    /// The duration in milliseconds when the theme doesn't override it.
    #[must_use]
    pub const fn default_millis(self) -> u32 {
        match self {
            Self::Fast => 100,
            Self::Normal => 200,
            Self::Slow => 300,
        }
    }
}
