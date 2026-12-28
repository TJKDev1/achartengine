//! The permission prompt: what a plugin asks for, and the user's answer (DESIGN §8, ADR 0059).

use core::time::Duration;

use achart_draw::Point;
use achart_draw::input::{Button, Input, Key, KeyState, NamedKey, PointerAction};
use achart_draw::text::Measure;
use achart_draw::theme::Theme;
use achart_host::manifest::{Orders, Permission};
use achart_view::ControlId;

use super::describe::{PermissionText, describe, describe_host, explanations};
use super::layout::{ButtonKind, Panel, Screen, Tone, scroll_by};
use super::mark::TrustMark;
use crate::LogicalSize;
use crate::grants_file::{Approval, beyond, valid_host};
use crate::install::{InstalledPlugin, PluginFile, Replaces};

mod requester;

pub use requester::{DEVELOPER_TOOL_CLICK_DELAY, Requester, ToolName};

/// The screen that asks the user which of a plugin's permissions to approve, when they install
/// it, after an upgrade asks for more, or when they review it in the plugin manager.
///
/// The prompt lists each permission the manifest asks for in words, with the user's choice for
/// it. The user toggles choices, then approves or refuses the plugin. Approving with live orders
/// allowed asks again on a second screen, where the user confirms live orders or allows paper
/// orders only (DESIGN §8). The prompt then holds a [`Decision`] for the app to
/// act on, such as [`PluginFolder::install`](crate::PluginFolder::install) with its approval.
///
/// The model is plain state, which an app may draw with its own widgets; [`draw`](Self::draw)
/// draws it with the theme's tokens and any [`TrustMark`] set with
/// [`with_trust_mark`](Self::with_trust_mark) (for example from
/// [`Host::trust_mark`](crate::Host::trust_mark)), and [`input`](Self::input) acts on a click
/// on what it drew.
///
/// A prompt a developer tool opened ([`for_developer_tool`](Self::for_developer_tool)) says so
/// under its heading, with the name the tool gave. It never offers live orders. Its controls
/// ignore clicks, and it can't be approved, until the app has told it with
/// [`set_on_screen_for`](Self::set_on_screen_for) that it has been on screen for
/// [`DEVELOPER_TOOL_CLICK_DELAY`] (ADR 0074).
#[derive(Clone, Debug, PartialEq)]
pub struct PermissionPrompt {
    plugin: String,
    version: String,
    purpose: Purpose,
    requester: Requester,
    /// How long the prompt has been on screen, as the app last reported.
    on_screen_for: Duration,
    items: Vec<PromptItem>,
    user_hosts: Vec<String>,
    stage: PromptStage,
    /// How far the list has scrolled, in pixels.
    scroll: f32,
    /// The user's trust mark, shown on both the review and live-order confirmation headings.
    trust_mark: Option<TrustMark>,
    /// The number of a prompt that a developer tool opened, by which its answer finds it.
    ticket: Option<u64>,
}

/// A permission the plugin asks for, with the user's choice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptItem {
    /// The permission, as the manifest asks for it.
    pub permission: Permission,
    /// The permission in words.
    pub text: PermissionText,
    /// What the user chose.
    pub choice: Choice,
    /// Whether the plugin asks for this beyond what the user decided on before.
    pub new: bool,
}

/// What the user chose for one permission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    /// Granted as the plugin asks.
    Allow,
    /// Paper orders, for a plugin that asks for live ones. The app then labels the plugin
    /// "paper only" (ADR 0020).
    PaperOnly,
    /// Not granted. The plugin still runs, and the host refuses each call that needs it
    /// (ADR 0020).
    Refuse,
}

/// Why the prompt is shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// The user is installing the plugin over whatever [`Replaces`] says is installed.
    Install(Replaces),
    /// The user is reviewing an installed plugin's permissions from the plugin manager.
    /// Refusing keeps what they approved before.
    Review,
}

/// Where the user is in the prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PromptStage {
    /// Reviewing the permissions.
    Review,
    /// Approved a plugin with live orders allowed, and asked to confirm them.
    ConfirmLive,
    /// Done: the app acts on the decision and closes the prompt.
    Decided(Decision),
}

/// The user's answer to a prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// The user approved the plugin with this approval, which may hold fewer permissions than
    /// the plugin asked for.
    Approved(Approval),
    /// The user refused the plugin: an install stops, and a review keeps what the user approved
    /// before.
    Refused,
}

// The prompt's controls. A toggle's id is its item's index after `FIRST_TOGGLE`.
const APPROVE: ControlId = ControlId(0);
const REFUSE: ControlId = ControlId(1);
const CONFIRM_LIVE: ControlId = ControlId(2);
const PAPER_ONLY: ControlId = ControlId(3);
const BACK: ControlId = ControlId(4);
const FIRST_TOGGLE: u64 = 100;

impl PermissionPrompt {
    /// A prompt for installing `file` in place of what `replaces` says.
    ///
    /// Without a `previous` approval each permission starts allowed, except live orders, which
    /// start as paper only. With one, each permission starts as the user chose before, and one
    /// that asks for more than it did then starts allowed and is marked
    /// [`new`](PromptItem::new).
    #[must_use]
    pub fn install(file: &PluginFile, replaces: Replaces, previous: Option<&Approval>) -> Self {
        Self::new(file, Purpose::Install(replaces), previous, Requester::User)
    }

    /// A prompt for an install a developer tool asked for over the control channel, of `file` in
    /// place of what `replaces` says. `tool` is the name from the tool's hello.
    ///
    /// It starts as [`install`](Self::install) does, but live orders can only be paper only or
    /// refused: a linked plugin may be granted at most `orders: paper` (ADR 0074).
    #[must_use]
    pub fn for_developer_tool(
        file: &PluginFile,
        replaces: Replaces,
        previous: Option<&Approval>,
        tool: &str,
    ) -> Self {
        let requester = Requester::DeveloperTool(ToolName::new(tool));
        Self::new(file, Purpose::Install(replaces), previous, requester)
    }

    /// A prompt for reviewing the installed `plugin`'s permissions, which starts from what the
    /// user approved before.
    #[must_use]
    pub fn review(plugin: &InstalledPlugin) -> Self {
        Self::review_from(&plugin.file, plugin.approval.as_ref())
    }

    pub(crate) fn review_from(file: &PluginFile, previous: Option<&Approval>) -> Self {
        Self::new(file, Purpose::Review, previous, Requester::User)
    }

    fn new(
        file: &PluginFile,
        purpose: Purpose,
        previous: Option<&Approval>,
        requester: Requester,
    ) -> Self {
        let manifest = file.manifest();
        let items = manifest
            .permissions
            .iter()
            .map(|permission| {
                let new =
                    previous.is_some_and(|previous| beyond(permission, &previous.asked).is_some());
                let choice = match previous {
                    Some(previous) if !new => previous_choice(permission, &previous.approved),
                    Some(_) | None => first_choice(permission),
                };
                // An earlier approval may hold live orders, which a developer tool's prompt
                // starts as paper only.
                let choice = if choice == Choice::Allow
                    && is_live(permission)
                    && !requester.may_allow_live()
                {
                    Choice::PaperOnly
                } else {
                    choice
                };
                PromptItem {
                    permission: permission.clone(),
                    text: describe(permission),
                    choice,
                    new,
                }
            })
            .collect();
        Self {
            plugin: manifest.id.clone(),
            version: manifest.version.clone(),
            purpose,
            requester,
            on_screen_for: Duration::ZERO,
            items,
            user_hosts: previous.map(previous_user_hosts).unwrap_or_default(),
            stage: PromptStage::Review,
            scroll: 0.0,
            trust_mark: None,
            ticket: None,
        }
    }

    /// Gives this prompt the number `ticket`.
    pub(crate) fn with_ticket(self, ticket: u64) -> Self {
        Self {
            ticket: Some(ticket),
            ..self
        }
    }

    /// The number of a prompt that a developer tool opened.
    pub(crate) const fn ticket(&self) -> Option<u64> {
        self.ticket
    }

    /// Sets the user's [`TrustMark`] on this prompt, such as from
    /// [`Host::trust_mark`](crate::Host::trust_mark).
    #[must_use]
    pub fn with_trust_mark(mut self, mark: Option<TrustMark>) -> Self {
        self.trust_mark = mark;
        self
    }

    /// Replaces or clears the [`TrustMark`] shown on this prompt.
    pub fn set_trust_mark(&mut self, mark: Option<TrustMark>) {
        self.trust_mark = mark;
    }

    /// The [`TrustMark`] shown on this prompt, if set.
    #[must_use]
    pub fn trust_mark(&self) -> Option<&TrustMark> {
        self.trust_mark.as_ref()
    }

    /// The plugin's id.
    #[must_use]
    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    /// The plugin's version.
    #[must_use]
    pub fn version(&self) -> &str {
        &self.version
    }

    /// Why the prompt is shown.
    #[must_use]
    pub fn purpose(&self) -> &Purpose {
        &self.purpose
    }

    /// Who asked for the install.
    #[must_use]
    pub fn requester(&self) -> &Requester {
        &self.requester
    }

    /// Tells the prompt how long it has been on screen. A prompt a developer tool opened
    /// ignores clicks until this reaches [`DEVELOPER_TOOL_CLICK_DELAY`].
    pub fn set_on_screen_for(&mut self, on_screen_for: Duration) {
        self.on_screen_for = on_screen_for;
    }

    /// Whether a click on the prompt's controls counts yet, and the prompt can be approved.
    #[must_use]
    pub fn takes_clicks(&self) -> bool {
        match self.requester {
            Requester::User => true,
            Requester::DeveloperTool(_) => self.on_screen_for >= DEVELOPER_TOOL_CLICK_DELAY,
        }
    }

    /// Each permission the plugin asks for, in the manifest's order, with the user's choice.
    #[must_use]
    pub fn items(&self) -> &[PromptItem] {
        &self.items
    }

    /// The hosts the user named for `user-hosts`.
    #[must_use]
    pub fn user_hosts(&self) -> &[String] {
        &self.user_hosts
    }

    /// Where the user is in the prompt.
    #[must_use]
    pub fn stage(&self) -> &PromptStage {
        &self.stage
    }

    /// The user's decision, once they have made it.
    #[must_use]
    pub fn decision(&self) -> Option<&Decision> {
        match &self.stage {
            PromptStage::Decided(decision) => Some(decision),
            PromptStage::Review | PromptStage::ConfirmLive => None,
        }
    }

    /// Sets the choice for item `index`, and says whether it changed. Paper only is a choice
    /// only for live orders. A prompt a developer tool opened never allows live orders. Nothing
    /// changes once the user approved.
    pub fn choose(&mut self, index: usize, choice: Choice) -> bool {
        if self.stage != PromptStage::Review {
            return false;
        }
        let Some(item) = self.items.get_mut(index) else {
            return false;
        };
        let live = is_live(&item.permission);
        if item.choice == choice
            || (choice == Choice::PaperOnly && !live)
            || (choice == Choice::Allow && live && !self.requester.may_allow_live())
        {
            return false;
        }
        item.choice = choice;
        true
    }

    /// Moves item `index` to its next choice: allow, then paper only for live orders, then
    /// refuse, then allow again. For a prompt a developer tool opened, live orders go from paper
    /// only to refuse and back.
    pub fn toggle(&mut self, index: usize) -> bool {
        let Some(item) = self.items.get(index) else {
            return false;
        };
        let live = is_live(&item.permission);
        let next = match item.choice {
            Choice::Allow if live => Choice::PaperOnly,
            Choice::Allow | Choice::PaperOnly => Choice::Refuse,
            Choice::Refuse if live && !self.requester.may_allow_live() => Choice::PaperOnly,
            Choice::Refuse => Choice::Allow,
        };
        self.choose(index, next)
    }

    /// Sets the hosts the user names for a plugin that asks for `user-hosts`, which the app
    /// asks for with its own text field.
    ///
    /// Nothing changes once the user has approved, since the second screen doesn't show the
    /// hosts.
    ///
    /// # Errors
    ///
    /// The first host that [`valid_host`] refuses, and nothing changes.
    pub fn set_user_hosts(&mut self, hosts: Vec<String>) -> Result<(), String> {
        if let Some(host) = hosts.iter().find(|host| !valid_host(host)) {
            return Err(host.clone());
        }
        if self.stage != PromptStage::Review {
            return Ok(());
        }
        self.user_hosts = hosts;
        Ok(())
    }

    /// Approves the plugin with the current choices. With live orders allowed, the prompt asks
    /// the user to confirm them first. Nothing happens while
    /// [`takes_clicks`](Self::takes_clicks) is false.
    pub fn approve(&mut self) {
        if self.stage != PromptStage::Review || !self.takes_clicks() {
            return;
        }
        let live = self
            .items
            .iter()
            .any(|item| is_live(&item.permission) && item.choice == Choice::Allow);
        self.stage = if live {
            PromptStage::ConfirmLive
        } else {
            PromptStage::Decided(Decision::Approved(self.approval()))
        };
    }

    /// Confirms live orders after [`approve`](Self::approve) asked.
    pub fn confirm_live(&mut self) {
        if self.stage == PromptStage::ConfirmLive {
            self.stage = PromptStage::Decided(Decision::Approved(self.approval()));
        }
    }

    /// Allows paper orders only, after [`approve`](Self::approve) asked to confirm live ones,
    /// and approves the plugin with that.
    pub fn paper_only(&mut self) {
        if self.stage != PromptStage::ConfirmLive {
            return;
        }
        for item in &mut self.items {
            if is_live(&item.permission) && item.choice == Choice::Allow {
                item.choice = Choice::PaperOnly;
            }
        }
        self.stage = PromptStage::Decided(Decision::Approved(self.approval()));
    }

    /// Goes back from confirming live orders to the list.
    pub fn back(&mut self) {
        if self.stage == PromptStage::ConfirmLive {
            self.stage = PromptStage::Review;
        }
    }

    /// Refuses the plugin.
    pub fn refuse(&mut self) {
        if self.decision().is_none() {
            self.stage = PromptStage::Decided(Decision::Refused);
        }
    }

    /// The approval the current choices make: `asked` is every permission the manifest asks
    /// for, and `approved` holds each one the user allowed, with paper orders where they chose
    /// paper only. The hosts the user named for `user-hosts` join the `net` approval, as
    /// [`Grants::new`] expects.
    ///
    /// [`Grants::new`]: achart_host::Grants::new
    #[must_use]
    pub fn approval(&self) -> Approval {
        let mut approved = Vec::new();
        let mut hosts: Vec<String> = Vec::new();
        for item in &self.items {
            match item.choice {
                Choice::Refuse => {}
                Choice::PaperOnly => approved.push(Permission::Orders(Orders::Paper)),
                Choice::Allow => {
                    if let Permission::Net(asked) = &item.permission {
                        hosts.extend(asked.iter().cloned());
                        continue;
                    }
                    if item.permission == Permission::UserHosts {
                        hosts.extend(self.user_hosts.iter().cloned());
                    }
                    approved.push(item.permission.clone());
                }
            }
        }
        if !hosts.is_empty() {
            let mut unique: Vec<String> = Vec::with_capacity(hosts.len());
            for host in hosts {
                if !unique.contains(&host) {
                    unique.push(host);
                }
            }
            approved.insert(0, Permission::Net(unique));
        }
        Approval {
            asked: self
                .items
                .iter()
                .map(|item| item.permission.clone())
                .collect(),
            approved,
        }
    }

    /// Applies `input` to the prompt drawn by [`draw`](Self::draw) with `theme` in a window of
    /// `size` and its text measured by `measure`, and says whether the prompt changed: a click
    /// on a control, a wheel that scrolls the list, or Escape, which refuses, or goes back from
    /// confirming live orders. A click does nothing while [`takes_clicks`](Self::takes_clicks)
    /// is false.
    ///
    /// Enter doesn't approve: a key the user may press for another window mustn't grant
    /// anything.
    pub fn input(
        &mut self,
        input: &Input,
        theme: &Theme,
        size: LogicalSize<u32>,
        measure: &dyn Measure,
    ) -> bool {
        match input {
            Input::Pointer(event) => match event.action {
                PointerAction::Pressed(Button::Primary) => {
                    self.click(theme, size, measure, event.point)
                }
                PointerAction::Pressed(_)
                | PointerAction::Released(_)
                | PointerAction::Moved
                | PointerAction::Left => false,
            },
            // Only the list scrolls; the second screen fits without it.
            Input::Wheel(event) => match self.stage {
                PromptStage::Review => {
                    let max = self.draw(theme, size, measure).max_scroll;
                    scroll_by(&mut self.scroll, event.delta, max)
                }
                PromptStage::ConfirmLive | PromptStage::Decided(_) => false,
            },
            Input::Key(event) => {
                let escape =
                    event.key == Key::Named(NamedKey::Escape) && event.state == KeyState::Pressed;
                if !escape {
                    return false;
                }
                match self.stage {
                    PromptStage::Review => self.refuse(),
                    PromptStage::ConfirmLive => self.back(),
                    PromptStage::Decided(_) => return false,
                }
                true
            }
            Input::Touch(_) => false,
        }
    }

    /// The prompt in a window of `size`, with the colours and sizes of `theme`'s tokens, laid out
    /// with `achart-ui` and its text measured by `measure`, such as [`Host::measurer`]. A
    /// decided prompt draws nothing. While [`takes_clicks`](Self::takes_clicks) is false its
    /// toggles and buttons are drawn disabled and leave no controls to hit, so the app draws it
    /// again once [`set_on_screen_for`](Self::set_on_screen_for) passes the delay.
    ///
    /// [`Host::measurer`]: crate::Host::measurer
    #[must_use]
    pub fn draw(&self, theme: &Theme, size: LogicalSize<u32>, measure: &dyn Measure) -> Screen {
        match self.stage {
            PromptStage::Review => self.draw_review(theme, size, measure),
            PromptStage::ConfirmLive => self.draw_confirm_live(theme, size, measure),
            PromptStage::Decided(_) => Screen::default(),
        }
    }

    fn draw_review(&self, theme: &Theme, size: LogicalSize<u32>, measure: &dyn Measure) -> Screen {
        let mut panel = Panel::new(theme, measure, size, self.scroll, self.trust_mark.as_ref());
        if !self.takes_clicks() {
            panel.disable_controls();
        }
        let (heading, (refuse, approve)) = match &self.purpose {
            Purpose::Install(_) => (
                format!("Install {} {}?", self.plugin, self.version),
                ("Don't install", "Install"),
            ),
            Purpose::Review => (
                format!("Permissions of {} {}", self.plugin, self.version),
                ("Cancel", "Save"),
            ),
        };
        panel.heading(&heading);
        self.draw_requester(&mut panel);
        self.draw_purpose(&mut panel);
        panel.gap();
        if self.items.is_empty() {
            panel.text("It asks for no permissions.", Tone::Normal);
        } else {
            panel.text(
                "It asks to do these things. Click one to change your answer.",
                Tone::Normal,
            );
        }
        for (index, item) in self.items.iter().enumerate() {
            panel.gap();
            let label = if item.new {
                format!("New: {}", item.text.summary)
            } else {
                item.text.summary.clone()
            };
            panel.toggle(
                toggle_id(index),
                item.choice != Choice::Refuse,
                &label,
                choice_words(item.choice),
            );
            let explained = explanations(&item.permission);
            for (index, detail) in item.text.details.iter().enumerate() {
                if index < explained {
                    panel.detail(detail);
                } else {
                    panel.name_detail(detail);
                }
            }
            if item.permission == Permission::UserHosts {
                self.draw_user_hosts(&mut panel);
            }
        }
        panel.finish(&[
            (REFUSE, refuse, ButtonKind::Secondary),
            (APPROVE, approve, ButtonKind::Primary),
        ])
    }

    /// Who asked for the install, under the heading, when it wasn't the user.
    fn draw_requester(&self, panel: &mut Panel<'_>) {
        match &self.requester {
            Requester::User => {}
            Requester::DeveloperTool(tool) => {
                panel.text("Asked for by a developer tool", Tone::Warning);
                panel.text(
                    &format!("Calls itself \u{201C}{}\u{201D}", tool.as_str()),
                    Tone::Muted,
                );
            }
        }
    }

    /// What the install replaces, under the heading.
    fn draw_purpose(&self, panel: &mut Panel<'_>) {
        match &self.purpose {
            Purpose::Install(Replaces::Nothing) | Purpose::Review => {}
            Purpose::Install(Replaces::SameVersion) => {
                panel.text("This installs the same version again.", Tone::Muted);
            }
            Purpose::Install(Replaces::OtherVersion { previous, older }) => {
                let text = format!("This replaces version {previous}.");
                panel.text(&text, Tone::Muted);
                if *older {
                    panel.text(
                        "The new version is older than the installed one.",
                        Tone::Warning,
                    );
                }
            }
            Purpose::Install(Replaces::Unreadable) => panel.text(
                "This replaces an installed copy that no longer loads.",
                Tone::Muted,
            ),
        }
    }

    fn draw_user_hosts(&self, panel: &mut Panel<'_>) {
        if self.user_hosts.is_empty() {
            panel.detail("You haven't named any servers yet.");
        }
        for host in &self.user_hosts {
            panel.name_detail(&describe_host(host));
        }
    }

    fn draw_confirm_live(
        &self,
        theme: &Theme,
        size: LogicalSize<u32>,
        measure: &dyn Measure,
    ) -> Screen {
        let mut panel = Panel::new(theme, measure, size, 0.0, self.trust_mark.as_ref());
        if !self.takes_clicks() {
            panel.disable_controls();
        }
        panel.heading(&format!("Allow {} to trade with real money?", self.plugin));
        panel.gap();
        panel.text(
            "Live orders go to your broker or exchange and spend real money. A mistake in the \
             plugin can lose money.",
            Tone::Warning,
        );
        panel.text(
            "Each broker still passes orders on only while you have armed it.",
            Tone::Normal,
        );
        panel.text(
            "With paper orders only, the plugin runs and its orders are simulated.",
            Tone::Normal,
        );
        // Paper orders only takes the corner where Install was, and is wider than it, so a
        // second click of a double-click on Install never allows live orders.
        panel.finish_unscrolled(&[
            (CONFIRM_LIVE, "Allow live orders", ButtonKind::Secondary),
            (BACK, "Back", ButtonKind::Secondary),
            (PAPER_ONLY, "Paper orders only", ButtonKind::Primary),
        ])
    }

    fn click(
        &mut self,
        theme: &Theme,
        size: LogicalSize<u32>,
        measure: &dyn Measure,
        point: Point,
    ) -> bool {
        if !self.takes_clicks() {
            return false;
        }
        let Some(control) = self.draw(theme, size, measure).control_at(point) else {
            return false;
        };
        let before = self.clone();
        match control {
            APPROVE => self.approve(),
            REFUSE => self.refuse(),
            CONFIRM_LIVE => self.confirm_live(),
            PAPER_ONLY => self.paper_only(),
            BACK => self.back(),
            ControlId(id) => {
                if let Some(index) = id
                    .checked_sub(FIRST_TOGGLE)
                    .and_then(|index| usize::try_from(index).ok())
                {
                    self.toggle(index);
                }
            }
        }
        *self != before
    }
}

fn toggle_id(index: usize) -> ControlId {
    ControlId(FIRST_TOGGLE.saturating_add(u64::try_from(index).unwrap_or(u64::MAX)))
}

fn choice_words(choice: Choice) -> &'static str {
    match choice {
        Choice::Allow => "allowed",
        Choice::PaperOnly => "paper only",
        Choice::Refuse => "refused",
    }
}

fn is_live(permission: &Permission) -> bool {
    *permission == Permission::Orders(Orders::Live)
}

/// The choice a first prompt starts with: allowed, but live orders as paper only.
fn first_choice(permission: &Permission) -> Choice {
    if *permission == Permission::Orders(Orders::Live) {
        Choice::PaperOnly
    } else {
        Choice::Allow
    }
}

/// The choice the user made before for `permission`, from what they `approved`.
fn previous_choice(permission: &Permission, approved: &[Permission]) -> Choice {
    if *permission == Permission::Orders(Orders::Live)
        && approved.contains(&Permission::Orders(Orders::Paper))
    {
        Choice::PaperOnly
    } else if beyond(permission, approved).is_some() {
        // A switch covers the whole list. A grant for one topic can't check them all.
        Choice::Refuse
    } else {
        Choice::Allow
    }
}

/// Whether every host in `asked` is in `approved`.
///
/// The `net` approval holds the manifest's hosts when the user allowed `net`, and the hosts the
/// user named for `user-hosts`, which may include some of the manifest's. So `net` was allowed
/// only if all of the manifest's hosts are there. A user who named every one of them gets the
/// same grants either way.
fn all_in(asked: &[String], approved: &[String]) -> bool {
    asked.iter().all(|host| approved.contains(host))
}

/// The hosts the user named before, for a plugin that asked for `user-hosts`: every host in the
/// `net` approval if they refused `net`, and otherwise those the manifest's `net` didn't ask for.
fn previous_user_hosts(previous: &Approval) -> Vec<String> {
    if !previous.asked.contains(&Permission::UserHosts) {
        return Vec::new();
    }
    let asked: &[String] = previous
        .asked
        .iter()
        .find_map(|permission| {
            if let Permission::Net(hosts) = permission {
                Some(hosts.as_slice())
            } else {
                None
            }
        })
        .unwrap_or_default();
    previous
        .approved
        .iter()
        .find_map(|permission| {
            if let Permission::Net(hosts) = permission {
                Some(hosts)
            } else {
                None
            }
        })
        .map(|hosts| {
            let net_allowed = all_in(asked, hosts);
            hosts
                .iter()
                .filter(|host| !(net_allowed && asked.contains(host)))
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
