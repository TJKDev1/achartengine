//! Builds the `achart-ui` widget tree for each [`PaletteLevel`].

use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::palette::PlanStep;
use achart_draw::theme::Theme;
use achart_ui::{
    Axis, Button, ButtonIcon, ButtonKind, CheckLook, Checkbox, Choices, FieldLook, Gap, Handler,
    Icon, Key, List, RowEnd, RowParts, Rows, Scroll, Stack, TextField, TextStyle, Widget,
};

use crate::form::{FormMessage, form_tree};
use crate::plan::{CheckedPlan, CheckedStep};
use crate::rows::{
    PaletteAction, PaletteRow, QuoteTrend, RowGroup, RowIcon, RowKind, RowOrigin, RowValue,
};
use crate::scope::{Scope, scope_label, scope_placeholder};

use super::{AskSession, FOLLOWUP_FIELD, PALETTE_LIST, PaletteLevel, PaletteState, QUERY_FIELD};

const CLEAR_SCOPE: Key = Key::named("palette.scope.clear");
const RESULTS_SCROLL: Key = Key::named("palette.results.scroll");
const ASK_SCROLL: Key = Key::named("palette.ask.scroll");
const ASK_BACK: Key = Key::named("palette.ask.back");
const ASK_RUN_PLAN: Key = Key::named("palette.ask.run_plan");
pub(crate) const SYMBOL_TABS: Key = Key::named("palette.symbols.tabs");
pub(crate) const SYMBOL_BACK: Key = Key::named("palette.symbol.back");
pub(crate) const PIN_SOURCE: Key = Key::named("palette.symbols.pin");
/// The Ask follow-up field's placeholder and name.
const FOLLOW_UP: &str = "Follow-up";

/// Contiguous rows sharing one [`RowGroup`], pre-formatted for `achart-ui`'s [`List`].
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GroupRows {
    pub(crate) group: RowGroup,
    pub(crate) start: usize,
    pub(crate) items: Vec<RowView>,
}

/// One row as the list draws it: its key, title and the parts around the title. The parts are
/// built once, with the groups, since the list asks for them on every draw.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RowView {
    pub(crate) key: Key,
    pub(crate) title: String,
    pub(crate) parts: RowParts<'static>,
}

impl RowView {
    fn from_row(row: &PaletteRow, scope: Option<Scope>) -> Self {
        Self {
            key: Key::named(row.id.as_str()),
            title: row.title.clone(),
            parts: row_parts(row, scope),
        }
    }
}

impl GroupRows {
    pub(crate) fn local_selected(&self, global: Option<usize>) -> Option<usize> {
        let local = global?.checked_sub(self.start)?;
        (local < self.items.len()).then_some(local)
    }
}

impl Rows for GroupRows {
    fn len(&self) -> usize {
        self.items.len()
    }

    fn row(&self, index: usize) -> Cow<'_, str> {
        self.items
            .get(index)
            .map_or(Cow::Borrowed(""), |item| Cow::Borrowed(item.title.as_str()))
    }

    fn key(&self, index: usize) -> Option<Key> {
        self.items.get(index).map(|item| item.key)
    }

    fn parts(&self, index: usize) -> RowParts<'_> {
        self.items
            .get(index)
            .map(|item| item.parts.clone())
            .unwrap_or_default()
    }
}

pub(crate) fn build_groups(rows: &[PaletteRow], scope: Option<Scope>) -> Vec<GroupRows> {
    let mut groups: Vec<GroupRows> = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let entry = RowView::from_row(row, scope);
        if let Some(last) = groups.last_mut().filter(|g| g.group == row.group) {
            last.items.push(entry);
        } else {
            groups.push(GroupRows {
                group: row.group.clone(),
                start: index,
                items: vec![entry],
            });
        }
    }
    groups
}

/// The icon, hint, end parts and chevron that draw `row` on the list's grid. The end holds, in
/// order, the dot of a toggle that is on, the row's keys and the plugin it came from.
fn row_parts(row: &PaletteRow, scope: Option<Scope>) -> RowParts<'static> {
    let mut end = Vec::new();
    if let Some(quote) = &row.quote {
        end.push(RowEnd::Text(Cow::Owned(quote.price.clone())));
        end.push(RowEnd::Change {
            text: Cow::Owned(quote.change.clone()),
            rising: match quote.trend {
                QuoteTrend::Up => Some(true),
                QuoteTrend::Down => Some(false),
                QuoteTrend::Flat => None,
            },
        });
    }
    if let Some(on) = row.toggled_on {
        end.push(RowEnd::Dot(on));
    }
    let keys = row.shortcut.as_deref().map(chord_keys).unwrap_or_default();
    if !keys.is_empty() {
        end.push(RowEnd::Keys(keys.into_iter().map(Cow::Owned).collect()));
    }
    if let RowOrigin::Plugin { name, .. } = &row.origin
        && let Some(owner) = owner_end(row.kind, name)
    {
        end.push(owner);
    }
    match &row.value {
        Some(RowValue::Text(text)) => end.push(RowEnd::Text(Cow::Owned(text.clone()))),
        Some(RowValue::Switch(on)) => end.push(RowEnd::Switch(*on)),
        None => {}
    }
    RowParts {
        icon: Some(row_icon(row.icon)),
        hint: Cow::Owned(row.hint.clone()),
        why: row.why.clone().map(Cow::Owned).unwrap_or_default(),
        end,
        // Nothing opens below a symbol's level, so its rows (told apart by their ids) get no
        // chevron, though a timeframe row's `OpenCatalogEntry` would draw one elsewhere.
        chevron: !row.id.is_symbol_level()
            && (opens_a_level(&row.action) || drill_label(row).is_some()),
        muted: takes_the_query_elsewhere(row.kind, scope),
    }
}

/// Whether a row of `kind` offers the query to someone else below the results, instead of being a
/// result: "All sources", and an Ask row outside the Ask scope. The palette mock mutes both.
fn takes_the_query_elsewhere(kind: RowKind, scope: Option<Scope>) -> bool {
    kind == RowKind::AllSources || kind == RowKind::Ask && scope != Some(Scope::Ask)
}

/// How a row of `kind` names the plugin `name` it came from. An Ask or provider row's plugin is
/// the source of what it says, so it always shows; a trust row's title is already the plugin's
/// name; other rows show it only while active.
pub(crate) fn owner_end(kind: RowKind, name: &str) -> Option<RowEnd<'static>> {
    let name = Cow::Owned(String::from(name));
    match kind {
        RowKind::Ask | RowKind::Provider | RowKind::ProviderSearch => Some(RowEnd::Text(name)),
        RowKind::Trust | RowKind::AllSources | RowKind::Scope => None,
        RowKind::Intent
        | RowKind::Command
        | RowKind::Symbol
        | RowKind::Add
        | RowKind::Setting
        | RowKind::Workspace
        | RowKind::ProviderProblem => Some(RowEnd::Selected(name)),
    }
}

const fn row_icon(icon: RowIcon) -> Icon {
    match icon {
        RowIcon::Intent | RowIcon::Command => Icon::RUN,
        RowIcon::Symbol | RowIcon::Metric => Icon::SYMBOL,
        RowIcon::File => Icon::FILE,
        RowIcon::Add => Icon::PANE,
        RowIcon::Setting => Icon::SETTING,
        RowIcon::Workspace => Icon::LAYERS,
        // A search provider's row, such as "Search News", and "All sources": the magnifier.
        RowIcon::Plugin | RowIcon::Search => Icon::SEARCH,
        RowIcon::Ask => Icon::CHAT,
        RowIcon::Trust => Icon::SHIELD,
        RowIcon::Warning => Icon::WARNING,
    }
}

/// Whether Enter on a row with `action` opens one of the palette's levels: a form or an Ask
/// answer.
const fn opens_a_level(action: &PaletteAction) -> bool {
    match action {
        PaletteAction::OpenCommandForm { .. }
        | PaletteAction::OpenAddForm { .. }
        | PaletteAction::SubmitAsk { .. } => true,
        PaletteAction::RunAppCommand { .. }
        | PaletteAction::RunPluginCommand { .. }
        | PaletteAction::OpenCatalogEntry { .. }
        | PaletteAction::OpenSymbol { .. }
        | PaletteAction::AddPlugin { .. }
        | PaletteAction::SetAppSetting { .. }
        | PaletteAction::SetNodeSetting { .. }
        | PaletteAction::SetSeriesSetting { .. }
        | PaletteAction::SetDefaultSetting { .. }
        | PaletteAction::OpenSettingInForm { .. }
        | PaletteAction::OpenWorkspace { .. }
        | PaletteAction::SearchAllSources
        | PaletteAction::SearchProviderOnce { .. }
        | PaletteAction::RetryProvider { .. }
        | PaletteAction::ReviewPlugin { .. }
        | PaletteAction::UseScope { .. }
        | PaletteAction::NoOp => false,
    }
}

/// What → opens, as the footer names it. A provider or intent that runs a command
/// has no Keys level of its own.
pub(crate) fn drill_label(row: &PaletteRow) -> Option<&'static str> {
    if row.kind == RowKind::Command && row.action != PaletteAction::NoOp {
        return Some("Keys");
    }
    match &row.action {
        PaletteAction::OpenCommandForm { .. }
        | PaletteAction::OpenAddForm { .. }
        | PaletteAction::AddPlugin { .. } => Some("Inputs"),
        PaletteAction::OpenCatalogEntry { .. } => Some("Timeframes"),
        PaletteAction::RunAppCommand { .. }
        | PaletteAction::RunPluginCommand { .. }
        | PaletteAction::OpenSymbol { .. }
        | PaletteAction::SetAppSetting { .. }
        | PaletteAction::SetNodeSetting { .. }
        | PaletteAction::OpenSettingInForm { .. }
        | PaletteAction::OpenWorkspace { .. }
        | PaletteAction::SearchProviderOnce { .. }
        | PaletteAction::RetryProvider { .. }
        | PaletteAction::SubmitAsk { .. }
        | PaletteAction::ReviewPlugin { .. }
        | PaletteAction::UseScope { .. }
        | PaletteAction::SetSeriesSetting { .. }
        | PaletteAction::SetDefaultSetting { .. }
        | PaletteAction::SearchAllSources
        | PaletteAction::NoOp => None,
    }
}

/// Whether Mod+Enter runs `row` and keeps the box open: a command, a symbol or an Add, which a
/// user may run several of in a row, and never a sensitive command, which asks first. Rows
/// that open a level, change a setting, switch workspace or open a screen close the box as
/// Enter does (the palette mock's SPEC §5).
pub(crate) const fn keeps_open(row: &PaletteRow) -> bool {
    if row.sensitive {
        return false;
    }
    match row.action {
        PaletteAction::RunAppCommand { .. }
        | PaletteAction::RunPluginCommand { .. }
        | PaletteAction::OpenCatalogEntry { .. }
        | PaletteAction::OpenSymbol { .. }
        | PaletteAction::AddPlugin { .. } => true,
        PaletteAction::OpenCommandForm { .. }
        | PaletteAction::OpenAddForm { .. }
        | PaletteAction::SetAppSetting { .. }
        | PaletteAction::SetNodeSetting { .. }
        | PaletteAction::OpenSettingInForm { .. }
        | PaletteAction::OpenWorkspace { .. }
        | PaletteAction::SearchProviderOnce { .. }
        | PaletteAction::RetryProvider { .. }
        | PaletteAction::SubmitAsk { .. }
        | PaletteAction::ReviewPlugin { .. }
        | PaletteAction::UseScope { .. }
        | PaletteAction::SetSeriesSetting { .. }
        | PaletteAction::SetDefaultSetting { .. }
        | PaletteAction::SearchAllSources
        | PaletteAction::NoOp => false,
    }
}

/// What Esc does next in the search level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EscapeStep {
    /// Clears the typed query.
    Clear,
    /// Drops the scope.
    Back,
    /// Closes the box.
    Close,
}

impl EscapeStep {
    /// The footer's word for it.
    const fn label(self) -> &'static str {
        match self {
            Self::Clear => "Clear",
            Self::Back => "Back",
            Self::Close => "Close",
        }
    }
}

/// What Esc does with `query` typed in `scope`: clear the text, then drop the scope, then close.
pub(crate) fn escape_step(query: &str, scope: Option<Scope>) -> EscapeStep {
    if !query.is_empty() {
        EscapeStep::Clear
    } else if scope.is_some() {
        EscapeStep::Back
    } else {
        EscapeStep::Close
    }
}

/// The keys of a keymap chord, each in its own box. A chord written with separators
/// (`Ctrl+Shift+P`, `Mod K`) splits at them; one written in macOS glyphs (`⌘⇧D`, `⌥2`) has none,
/// so each modifier glyph comes apart from the key.
pub(crate) fn chord_keys(chord: &str) -> Vec<String> {
    let chord = chord.trim();
    // A lone `+`, or one after a separator or a modifier glyph (`Ctrl++`, `⌘+`), is the key.
    if let Some(before) = chord.strip_suffix('+')
        && (before.is_empty() || before.ends_with(['+', ' ']) || before.ends_with(MODIFIER_GLYPHS))
    {
        let mut keys = chord_keys(before.trim_end_matches(['+', ' ']));
        keys.push(String::from("+"));
        return keys;
    }
    if chord.contains(['+', ' ']) {
        return chord
            .split(['+', ' '])
            .filter(|key| !key.is_empty())
            .map(String::from)
            .collect();
    }
    glyph_keys(chord)
}

/// The keys of a chord in macOS glyphs: each leading modifier glyph, then the rest as the key.
fn glyph_keys(chord: &str) -> Vec<String> {
    let mut keys = Vec::new();
    let mut rest = chord;
    while let Some(glyph) = rest.chars().next().filter(|c| MODIFIER_GLYPHS.contains(c)) {
        keys.push(String::from(glyph));
        rest = rest.get(glyph.len_utf8()..).unwrap_or("");
    }
    if !rest.is_empty() {
        keys.push(String::from(rest));
    }
    keys
}

/// The modifier glyphs macOS writes before a key: Command, Option, Shift and Control.
const MODIFIER_GLYPHS: [char; 4] = ['⌘', '⌥', '⇧', '⌃'];

pub(crate) fn group_list_key(group_index: usize) -> Key {
    Key::named("palette.group").child(group_index as u64)
}

/// Unified `achart-ui` message across Search, Form and Ask levels.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum UiMessage {
    QueryEdited(String),
    QuerySubmitted,
    ClearScope,
    ListRowSelected(usize),
    DisableSearchAsYouType(String),
    Form(FormMessage),
    AskBack,
    AskFollowUpEdited(String),
    AskFollowUpSubmitted,
    TogglePlanStep(u32),
    EditPlanAddStep(u32),
    RunPlan,
    SymbolTab(usize),
    SymbolBack,
    TogglePin,
}

/// A reckoning of the height the head, dividers, gaps and footer take around a level's scroll
/// area. The palette lays the tree out again with a shorter area if the reckoning falls short.
const CHROME_HEIGHT: f32 = 96.0;
/// The same for the Ask level, whose follow-up field sits under its scroll area.
const ASK_CHROME: f32 = 104.0;
/// The shortest a scroll area gets, so a short window still shows a few rows.
const MIN_LIST_HEIGHT: f32 = 80.0;

/// The greatest height of a level's scroll area in a tree laid out `height` high.
fn list_room(height: f32) -> f32 {
    (height - CHROME_HEIGHT).max(MIN_LIST_HEIGHT)
}

/// Builds the `achart-ui` tree for `palette`'s current level inside `height` pixels.
/// Only a form reads `theme`, which decides the style a line-style token shows as chosen.
pub(crate) fn build_tree<'a>(
    palette: &'a PaletteState,
    height: f32,
    theme: &Theme,
) -> Widget<'a, UiMessage> {
    match &palette.level {
        PaletteLevel::Search => search_tree(palette, height),
        PaletteLevel::Form { state, .. } => {
            form_tree(state, list_room(height), theme, UiMessage::Form)
        }
        PaletteLevel::Ask(session) => ask_tree(session, height),
        PaletteLevel::Command(level) => level_tree(palette, &level.original.title, height),
        PaletteLevel::Symbol { title } => level_tree(palette, title, height),
    }
}

fn search_tree(palette: &PaletteState, height: f32) -> Widget<'_, UiMessage> {
    let mut column = Vec::new();
    column.push(search_header(palette));
    if let Some(tabs) = source_tabs(palette) {
        column.push(tabs);
    }
    append_sent_to_bars(palette, &mut column);
    column.push(Widget::Divider);
    let list_height = list_room(height);
    column.push(results_area(palette, list_height));
    column.push(Widget::Divider);
    column.push(search_footer(palette));
    Widget::Stack(Stack {
        axis: Axis::Column,
        gap: Gap::Small,
        padding: Gap::None,
        children: column,
    })
}

fn search_header(palette: &PaletteState) -> Widget<'_, UiMessage> {
    let mut row = Vec::new();
    if let Some(scope) = palette.scope {
        let badge = format!("{} {}", scope.prefix(), scope_label(scope));
        row.push(Widget::Button(Button {
            key: CLEAR_SCOPE,
            label: Cow::Owned(badge),
            icon: ButtonIcon::None,
            kind: ButtonKind::Secondary,
            on_press: Some(UiMessage::ClearScope),
        }));
    }
    let placeholder = scope_placeholder(palette.scope);
    // The scope badge isn't part of the field's accessible name, so a scoped field is named by
    // its scope (`Add`) rather than by the placeholder (`Search`).
    let label = palette.scope.map_or(placeholder, scope_label);
    row.push(Widget::TextField(TextField {
        key: QUERY_FIELD,
        text: Cow::Borrowed(palette.query.as_str()),
        label: Cow::Borrowed(label),
        placeholder: Cow::Borrowed(placeholder),
        look: FieldLook::Search,
        on_change: Some(Handler::new(UiMessage::QueryEdited)),
        on_submit: Some(UiMessage::QuerySubmitted),
    }));
    Widget::Stack(Stack {
        axis: Axis::Row,
        gap: Gap::Small,
        padding: Gap::None,
        children: row,
    })
}

/// The `@` scope's tabs: Pinned, then each source by name, and the pin control on a source's
/// tab. `None` outside `@` or when the host lists no sources.
fn source_tabs(palette: &PaletteState) -> Option<Widget<'_, UiMessage>> {
    if palette.tabs.is_empty() {
        return None;
    }
    let options = core::iter::once(Cow::Borrowed("Pinned"))
        .chain(
            palette
                .tabs
                .iter()
                .map(|tab| Cow::Borrowed(tab.name.as_str())),
        )
        .collect();
    let mut row = vec![Widget::Segmented(Choices {
        key: SYMBOL_TABS,
        options,
        // One past the last chooses none: All sources shows every source.
        selected: palette.tab_index().unwrap_or(palette.tabs.len() + 1),
        sends_shown: false,
        label: Cow::Borrowed("Sources"),
        on_select: Some(Handler::new(UiMessage::SymbolTab)),
    })];
    // The Pinned tab is the 0th, so a source's tab is the one before it in `tabs`.
    let source_tab = palette
        .tab_index()
        .and_then(|index| index.checked_sub(1))
        .and_then(|index| palette.tabs.get(index));
    if let Some(tab) = source_tab {
        row.push(Widget::Fill);
        row.push(Widget::Button(Button {
            key: PIN_SOURCE,
            // The pin icon alone; a screen reader reads the label. The label stays the same,
            // and whether the source is pinned is the toggle's state: pressed or not.
            label: Cow::Owned(format!("Pin {}", tab.name)),
            icon: ButtonIcon::Only(Icon::PIN),
            // A pinned source's pin is drawn on, as a selected option; an unpinned one plain,
            // and both read as a toggle.
            kind: if tab.pinned {
                ButtonKind::On
            } else {
                ButtonKind::Off
            },
            on_press: Some(UiMessage::TogglePin),
        }));
    }
    Some(Widget::Stack(Stack {
        axis: Axis::Row,
        gap: Gap::Small,
        padding: Gap::None,
        children: row,
    }))
}

fn append_sent_to_bars<'a>(palette: &'a PaletteState, column: &mut Vec<Widget<'a, UiMessage>>) {
    for (plugin_id, plugin_name) in &palette.rows.sent_to {
        let notice = format!("Sent to {plugin_name}");
        let key = Key::named("palette.sent_to").child(Key::named(plugin_id).0);
        column.push(Widget::Stack(Stack {
            axis: Axis::Row,
            gap: Gap::Small,
            padding: Gap::None,
            children: vec![
                Widget::styled(notice, TextStyle::Muted),
                Widget::Fill,
                Widget::Button(Button {
                    key,
                    label: Cow::Borrowed("Turn off"),
                    icon: ButtonIcon::None,
                    kind: ButtonKind::Quiet,
                    on_press: Some(UiMessage::DisableSearchAsYouType(plugin_id.clone())),
                }),
            ],
        }));
    }
}

/// The rows under the head, or a muted line when there are none: "Waiting for sources...",
/// "Type to search" (an unscoped empty query with no history, so only on the first run), or
/// "No matches".
fn results_area(palette: &PaletteState, height: f32) -> Widget<'_, UiMessage> {
    if palette.rows.rows.is_empty() {
        let message = if palette.wait.is_waiting() {
            "Waiting for sources..."
        } else if palette.scope.is_none() && palette.query.trim().is_empty() {
            "Type to search"
        } else {
            "No matches"
        };
        return Widget::styled(message, TextStyle::Muted);
    }
    let selected = palette.selected_index();
    if let [single] = palette.groups.as_slice() {
        let heading = single.group.heading(palette.show_plugin_ids);
        return Widget::Stack(Stack {
            axis: Axis::Column,
            gap: Gap::Small,
            padding: Gap::None,
            children: vec![
                Widget::styled(heading, TextStyle::GroupLabel),
                Widget::List(List {
                    key: PALETTE_LIST,
                    rows: single,
                    selected,
                    // At least one row, even with a limit of 0, and no blank rows past the last.
                    shown: single
                        .items
                        .len()
                        .clamp(1, palette.style.max_group_rows.max(1)),
                    label: Cow::Borrowed("Palette results"),
                    on_select: Some(Handler::new(UiMessage::ListRowSelected)),
                }),
            ],
        });
    }
    grouped_scroll_area(palette, selected, height, &|group| {
        group.heading(palette.show_plugin_ids)
    })
}

/// The groups of rows in a scroll area, each under the heading `heading` gives its group.
fn grouped_scroll_area<'a>(
    palette: &'a PaletteState,
    selected: Option<usize>,
    height: f32,
    heading: &dyn Fn(&RowGroup) -> String,
) -> Widget<'a, UiMessage> {
    let mut items = Vec::new();
    for (group_index, group) in palette.groups.iter().enumerate() {
        let start = group.start;
        let heading = heading(&group.group);
        let list_label = format!("{heading} results");
        let local_selected = group.local_selected(selected);
        // A line sets the fixed tail (providers, Ask, trust) apart from the main groups.
        let tail_starts = group.group.is_tail()
            && group_index
                .checked_sub(1)
                .and_then(|before| palette.groups.get(before))
                .is_some_and(|before| !before.group.is_tail());
        if tail_starts {
            items.push(Widget::Divider);
        }
        items.push(Widget::styled(heading, TextStyle::GroupLabel));
        items.push(Widget::List(List {
            key: group_list_key(group_index),
            rows: group,
            selected: local_selected,
            shown: group.items.len().max(1),
            label: Cow::Owned(list_label),
            on_select: Some(Handler::new(move |local| {
                UiMessage::ListRowSelected(start + local)
            })),
        }));
    }
    Widget::Scroll(Scroll {
        key: RESULTS_SCROLL,
        height,
        child: Box::new(Widget::Stack(Stack {
            axis: Axis::Column,
            gap: Gap::Small,
            padding: Gap::None,
            children: items,
        })),
    })
}

impl Rows for crate::rows::BuiltRows {
    fn len(&self) -> usize {
        self.rows.len()
    }

    fn row(&self, index: usize) -> Cow<'_, str> {
        self.rows
            .get(index)
            .map_or(Cow::Borrowed(""), |row| Cow::Borrowed(row.title.as_str()))
    }

    fn key(&self, index: usize) -> Option<Key> {
        self.rows.get(index).map(|row| Key::named(row.id.as_str()))
    }

    fn parts(&self, index: usize) -> RowParts<'_> {
        self.rows
            .get(index)
            .map(|row| row_parts(row, None))
            .unwrap_or_default()
    }
}

/// The footer under the list: a waiting or sensitive-command notice, otherwise up to three
/// hints for the selected row (`↵ <verb>`, `→ Inputs`, `<Mod> ↵ Keep open`), each shown only
/// when its key does something, then `? Help` on an empty unscoped query and Esc with what it
/// does next (the palette mock's SPEC §1 and §5).
fn search_footer(palette: &PaletteState) -> Widget<'_, UiMessage> {
    if palette.wait.is_waiting() {
        return Widget::styled("Waiting for sources...", TextStyle::Muted);
    }
    let selected = palette.selected_row();
    if selected.is_some_and(|row| row.sensitive) {
        return Widget::styled(
            "Sensitive command: press Enter to confirm",
            TextStyle::Warning,
        );
    }
    let mut keys = Vec::new();
    if let Some(row) = selected {
        if let Some(verb) = enter_verb(row) {
            keys.push(Widget::key_hint(["↵"], verb));
        }
        if let Some(level) = drill_label(row) {
            keys.push(Widget::key_hint(["→"], level));
        }
        if keeps_open(row) {
            keys.push(Widget::key_hint(
                [palette.primary.glyph(), "↵"],
                "Keep open",
            ));
        }
    }
    keys.truncate(MAX_ROW_HINTS);
    keys.push(Widget::Fill);
    if palette.scope.is_none() && palette.query.is_empty() {
        keys.push(Widget::key_hint(["?"], "Help"));
    }
    let escape = escape_step(&palette.query, palette.scope);
    keys.push(Widget::key_hint(["Esc"], escape.label()));
    footer_row(keys)
}

/// A symbol's level heads its timeframes "Timeframes" and the app's commands "Actions".
fn level_heading(group: &RowGroup) -> String {
    String::from(match group {
        RowGroup::Symbols => "Timeframes",
        RowGroup::Commands => "Actions",
        RowGroup::BestMatch
        | RowGroup::Recent
        | RowGroup::Add
        | RowGroup::Settings
        | RowGroup::Workspaces
        | RowGroup::Provider { .. }
        | RowGroup::Ask
        | RowGroup::Trust
        | RowGroup::Scopes => "",
    })
}

/// A footer's key hints in a row.
fn footer_row(keys: Vec<Widget<'_, UiMessage>>) -> Widget<'_, UiMessage> {
    Widget::Stack(Stack {
        axis: Axis::Row,
        gap: Gap::Large,
        padding: Gap::None,
        children: keys,
    })
}

/// The most hints the footer shows for the selected row, before `?` and Esc.
const MAX_ROW_HINTS: usize = 3;

/// The word for what Enter does to `row`, or `None` when it does nothing.
pub(crate) fn enter_verb(row: &PaletteRow) -> Option<&'static str> {
    if row.action == PaletteAction::NoOp {
        return None;
    }
    Some(match row.kind {
        RowKind::Intent | RowKind::Command => "Run",
        RowKind::Symbol | RowKind::Workspace | RowKind::Provider => "Open",
        RowKind::Add => "Add",
        RowKind::Setting => "Set",
        RowKind::ProviderSearch | RowKind::AllSources => "Search",
        RowKind::ProviderProblem => "Retry",
        RowKind::Ask => "Ask",
        RowKind::Trust => "Review",
        RowKind::Scope => "Use",
    })
}

fn ask_tree(session: &AskSession, height: f32) -> Widget<'_, UiMessage> {
    let header = Widget::Stack(Stack {
        axis: Axis::Row,
        gap: Gap::Small,
        padding: Gap::None,
        children: vec![
            Widget::styled(session.provider_name.as_str(), TextStyle::Heading),
            Widget::Fill,
            Widget::Button(Button {
                key: ASK_BACK,
                label: Cow::Borrowed("Back"),
                icon: ButtonIcon::None,
                kind: ButtonKind::Quiet,
                on_press: Some(UiMessage::AskBack),
            }),
        ],
    });
    let mut body = vec![Widget::styled(session.question.as_str(), TextStyle::Muted)];
    if session.loading {
        body.push(Widget::styled("Waiting for answer...", TextStyle::Muted));
    }
    if let Some(problem) = &session.problem {
        body.push(Widget::styled(problem.as_str(), TextStyle::Warning));
    }
    if let Some(text) = &session.answer_text {
        // Plain text card: no links, markup or embedded buttons (ADR 0075).
        body.push(Widget::text(text.as_str()));
    }
    if let Some(plan) = &session.plan {
        append_plan_widgets(plan, &mut body);
    }
    let follow_up = Widget::TextField(TextField {
        key: FOLLOWUP_FIELD,
        text: Cow::Borrowed(session.follow_up.as_str()),
        label: Cow::Borrowed(FOLLOW_UP),
        placeholder: Cow::Borrowed(FOLLOW_UP),
        look: FieldLook::Box,
        on_change: Some(Handler::new(UiMessage::AskFollowUpEdited)),
        on_submit: Some(UiMessage::AskFollowUpSubmitted),
    });
    Widget::Stack(Stack {
        axis: Axis::Column,
        gap: Gap::Medium,
        padding: Gap::None,
        children: vec![
            header,
            Widget::Scroll(Scroll {
                key: ASK_SCROLL,
                height: (height - ASK_CHROME).max(MIN_LIST_HEIGHT),
                child: Box::new(Widget::Stack(Stack {
                    axis: Axis::Column,
                    gap: Gap::Small,
                    padding: Gap::None,
                    children: body,
                })),
            }),
            follow_up,
        ],
    })
}

/// A list level: the head, its rows, and a footer of the selected row's Enter and Esc
/// Back. The head has Back before the title, where SPEC §1 of the palette mock puts a level's
/// Back. The level opens only with rows, so its list is never empty.
fn level_tree<'a>(palette: &'a PaletteState, title: &'a str, height: f32) -> Widget<'a, UiMessage> {
    let head = Widget::Stack(Stack {
        axis: Axis::Row,
        gap: Gap::Small,
        padding: Gap::None,
        children: vec![
            Widget::Button(Button {
                key: SYMBOL_BACK,
                label: Cow::Borrowed("Back"),
                icon: ButtonIcon::None,
                kind: ButtonKind::Quiet,
                on_press: Some(UiMessage::SymbolBack),
            }),
            Widget::styled(title, TextStyle::Heading),
        ],
    });
    let mut keys = Vec::new();
    if let PaletteLevel::Command(level) = &palette.level {
        if level.capture {
            keys.push(Widget::key_hint(["⌫"], "Remove"));
            keys.push(Widget::Fill);
            keys.push(Widget::key_hint(["Esc"], "Cancel"));
        } else {
            keys.push(Widget::key_hint(["↵"], "Select"));
        }
    } else if let Some(verb) = palette.selected_row().and_then(enter_verb) {
        keys.push(Widget::key_hint(["↵"], verb));
    }
    if !matches!(&palette.level, PaletteLevel::Command(level) if level.capture) {
        keys.push(Widget::Fill);
        keys.push(Widget::key_hint(["Esc"], "Back"));
    }
    Widget::Stack(Stack {
        axis: Axis::Column,
        gap: Gap::Small,
        padding: Gap::None,
        children: vec![
            head,
            Widget::Divider,
            grouped_scroll_area(
                palette,
                palette.selected_index(),
                list_room(height),
                &level_heading,
            ),
            Widget::Divider,
            footer_row(keys),
        ],
    })
}

fn append_plan_widgets<'a>(plan: &'a CheckedPlan, out: &mut Vec<Widget<'a, UiMessage>>) {
    if plan.steps.is_empty() {
        return;
    }
    out.push(Widget::Divider);
    out.push(Widget::styled("Proposed plan", TextStyle::GroupLabel));
    for step in &plan.steps {
        out.push(plan_step_row(step));
    }
    if let Some(label) = plan.run_label() {
        out.push(Widget::Button(Button {
            key: ASK_RUN_PLAN,
            label: Cow::Owned(label),
            icon: ButtonIcon::None,
            kind: ButtonKind::Primary,
            on_press: Some(UiMessage::RunPlan),
        }));
    }
}

fn plan_step_row(step: &CheckedStep) -> Widget<'_, UiMessage> {
    let step_id = step.id;
    let check_key = Key::named("palette.plan.step").child(u64::from(step_id));
    if let Some(reason) = step.rejection_reason() {
        let label = format!("{} ({reason})", step.title);
        return Widget::Checkbox(Checkbox {
            key: check_key,
            label: Cow::Owned(label),
            checked: false,
            look: CheckLook::Switch,
            on_toggle: None,
        });
    }
    let mut row = vec![Widget::Checkbox(Checkbox {
        key: check_key,
        label: Cow::Borrowed(step.title.as_str()),
        checked: step.enabled,
        look: CheckLook::Switch,
        on_toggle: Some(Handler::new(move |_| UiMessage::TogglePlanStep(step_id))),
    })];
    if matches!(step.step, PlanStep::Add { .. }) {
        row.push(Widget::Fill);
        row.push(Widget::Button(Button {
            key: Key::named("palette.plan.edit").child(u64::from(step_id)),
            label: Cow::Borrowed("Edit"),
            icon: ButtonIcon::None,
            kind: ButtonKind::Quiet,
            on_press: Some(UiMessage::EditPlanAddStep(step_id)),
        }));
    }
    Widget::Stack(Stack {
        axis: Axis::Row,
        gap: Gap::Small,
        padding: Gap::None,
        children: row,
    })
}
