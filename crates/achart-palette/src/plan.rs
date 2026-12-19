//! Validation, host-generated titles, step toggles and undo titles for Ask plans (ADR 0075).
//!
//! Every [`PlanStep`] proposed by a `palette.ask` provider is checked against the host's app
//! commands, installed contained plugins with their commands, and chart nodes. No provider text
//! ever names a step: the host builds every step title from command titles, plugin names, field
//! labels and validated values. Steps that fail stay visible greyed with a one-to-three-word
//! reason and never run.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::commands::Command;
use achart_abi::manifest::{Manifest, Role};
use achart_abi::palette::{AskAnswer, MAX_ARGUMENTS_BYTES, MAX_PLAN_STEPS, PanePlace, PlanStep};
use achart_abi::settings_schema::{Field, GroupRole, SettingsSchema};
use achart_abi::{Setting, Settings, SettingsCodec};

use crate::policy::{ContainmentReason, containment_rejection};
use crate::query::format_setting_value;

#[cfg(test)]
mod tests;

/// An installed plugin known to the plan checker.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanPlugin {
    /// Plugin id.
    pub id: String,
    /// Human-readable plugin display name.
    pub name: String,
    /// Plugin manifest, used to enforce [`is_contained`](crate::is_contained).
    pub manifest: Manifest,
    /// Plugin settings schema, used to validate Add inputs and Set fields.
    pub schema: SettingsSchema,
    /// The commands of the plugin's `achart.commands` section, whose flags say which may be a
    /// step (#512).
    pub commands: Vec<Command>,
}

/// A node currently on the chart the palette opened over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanNode {
    /// Node graph id.
    pub node: u64,
    /// Owning plugin id.
    pub plugin_id: String,
    /// Node display name used in host-generated step titles.
    pub name: String,
}

/// Host state against which [`check_plan`] validates every [`PlanStep`].
#[derive(Clone, Copy, Debug, Default)]
pub struct PlanEnvironment<'a> {
    /// App commands (only app commands marked plannable and undoable may be in a plan).
    pub app_commands: &'a [Command],
    /// Installed plugins.
    pub plugins: &'a [PlanPlugin],
    /// Nodes on the chart the palette opened over.
    pub chart_nodes: &'a [PlanNode],
}

/// Why a [`PlanStep`] failed validation and is shown greyed out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepRejection {
    /// Command id is not an app command, or not a command of the plugin a plugin command step
    /// names.
    UnknownCommand,
    /// Command is marked sensitive.
    SensitiveCommand,
    /// Command is not marked both `plannable` and `undoable`, or a plugin's command is not a
    /// toggle.
    NotPlannable,
    /// Command arguments do not fit the command's parameters schema.
    InvalidArguments,
    /// Encoded command arguments exceed 1 KiB.
    ArgumentsTooLarge,
    /// Target plugin is not installed.
    PluginNotInstalled,
    /// Plugin manifest asks for `orders`.
    NoOrders,
    /// Plugin manifest asks for `secrets`.
    NoSecrets,
    /// Plugin manifest asks for `net` or `user-hosts`.
    NoNetwork,
    /// Plugin manifest asks for another non-contained permission.
    NotContained,
    /// Add step inputs do not fit the plugin's input fields.
    InvalidInputs,
    /// Encoded Add step inputs exceed 1 KiB.
    InputsTooLarge,
    /// Set step targets a node that is not on the chart the palette opened over.
    NodeNotOnChart,
    /// Plugin command step names a plugin with no node on the chart the palette opened over,
    /// and no earlier step adds one.
    PluginNotOnChart,
    /// Set step names a field not in the node's plugin schema.
    UnknownField,
    /// Set step names a style field rather than an input field.
    NotAnInputField,
    /// Set step value does not fit the field's type or range.
    InvalidValue,
    /// Encoded Set step value exceeds 64 bytes.
    ValueTooLarge,
}

impl StepRejection {
    /// A short reason of one to three words shown beside a greyed step (ADR 0075).
    #[must_use]
    pub const fn reason(self) -> &'static str {
        match self {
            Self::UnknownCommand => "Unknown command",
            Self::SensitiveCommand => "Sensitive command",
            Self::NotPlannable => "Not plannable",
            Self::InvalidArguments => "Invalid arguments",
            Self::ArgumentsTooLarge | Self::InputsTooLarge | Self::ValueTooLarge => "Too large",
            Self::PluginNotInstalled => "Not installed",
            Self::NoOrders => "No orders",
            Self::NoSecrets => "No secrets",
            Self::NoNetwork => "No network",
            Self::NotContained => "Not contained",
            Self::InvalidInputs => "Invalid inputs",
            Self::NodeNotOnChart => "Node missing",
            Self::PluginNotOnChart => "Not on chart",
            Self::UnknownField => "Unknown field",
            Self::NotAnInputField => "Not an input",
            Self::InvalidValue => "Invalid value",
        }
    }
}

/// Validation status of one [`CheckedStep`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepStatus {
    /// Step passed every check and may run if enabled.
    Allowed,
    /// Step failed validation and is shown greyed out with the reason.
    Rejected(StepRejection),
}

/// One validated plan step with a host-assigned id and host-generated title.
#[derive(Clone, Debug, PartialEq)]
pub struct CheckedStep {
    /// Sequential id assigned by the host (`0`, `1`, ...).
    pub id: u32,
    /// The plan step (with validated default-filled inputs/arguments when allowed).
    pub step: PlanStep,
    /// Title generated purely from host names, labels and validated values.
    pub title: String,
    /// Validation outcome.
    pub status: StepStatus,
    /// Whether the user has this step switched on (`false` for every rejected step).
    pub enabled: bool,
    /// The id of the earlier Add step that puts a plugin command step's node on the chart, when
    /// no node of its plugin is there yet (#512). [`CheckedPlan::toggle_step`] keeps the two
    /// switched together, so a plan never runs the command without its node.
    pub needs: Option<u32>,
}

impl CheckedStep {
    /// Whether this step will run when the user activates `"Run N steps"`.
    #[must_use]
    pub const fn will_run(&self) -> bool {
        matches!(self.status, StepStatus::Allowed) && self.enabled
    }

    /// Short greyed reason if rejected, or `None` when allowed.
    #[must_use]
    pub const fn rejection_reason(&self) -> Option<&'static str> {
        match self.status {
            StepStatus::Allowed => None,
            StepStatus::Rejected(rejection) => Some(rejection.reason()),
        }
    }
}

/// A validated plan ready for preview, per-step toggling, editing and execution.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CheckedPlan {
    /// Every step of the plan, capped at [`MAX_PLAN_STEPS`], in order.
    pub steps: Vec<CheckedStep>,
}

impl CheckedPlan {
    /// How many steps passed validation and remain switched on.
    #[must_use]
    pub fn runnable_count(&self) -> usize {
        self.steps.iter().filter(|step| step.will_run()).count()
    }

    /// Label for the plan's action row (`"Run 1 step"` or `"Run N steps"`), or `None` when zero
    /// steps are runnable (ADR 0075).
    #[must_use]
    pub fn run_label(&self) -> Option<String> {
        match self.runnable_count() {
            0 => None,
            1 => Some(String::from("Run 1 step")),
            count => Some(format!("Run {count} steps")),
        }
    }

    /// Deterministic undo title generated from the enabled runnable steps' host titles, or `None`
    /// when no steps will run.
    #[must_use]
    pub fn undo_title(&self) -> Option<String> {
        let runnable = self.runnable_steps();
        let first = runnable.first()?;
        match runnable.len() {
            1 => Some(first.title.clone()),
            count => Some(format!("{} + {} more", first.title, count - 1)),
        }
    }

    /// Ordered list of steps that passed checks and remain switched on.
    #[must_use]
    pub fn runnable_steps(&self) -> Vec<&CheckedStep> {
        self.steps.iter().filter(|step| step.will_run()).collect()
    }

    /// Switches step `id` on or off if it passed validation. Returns whether its state changed.
    ///
    /// Switching an Add off also switches off the plugin command steps that [`need`] it, and
    /// switching such a step on also switches its Add on.
    ///
    /// [`need`]: CheckedStep::needs
    pub fn toggle_step(&mut self, id: u32) -> bool {
        let Some(step) = self.steps.iter_mut().find(|step| step.id == id) else {
            return false;
        };
        if step.status != StepStatus::Allowed {
            return false;
        }
        step.enabled = !step.enabled;
        let (enabled, needs) = (step.enabled, step.needs);
        for other in &mut self.steps {
            let switched_with = if enabled {
                needs == Some(other.id)
            } else {
                other.needs == Some(id)
            };
            if switched_with {
                other.enabled = enabled;
            }
        }
        true
    }

    /// Updates an `Add` step's inputs and pane placement after the user edited it in the form
    /// level, re-running validation and regenerating its host title (ADR 0075).
    ///
    /// # Errors
    ///
    /// Returns the [`StepRejection`] if the edited step fails validation or is not an `Add` step.
    pub fn update_add_step(
        &mut self,
        id: u32,
        inputs: Settings,
        place: PanePlace,
        env: &PlanEnvironment<'_>,
    ) -> Result<(), StepRejection> {
        let Some(slot) = self.steps.iter_mut().find(|step| step.id == id) else {
            return Err(StepRejection::PluginNotInstalled);
        };
        let PlanStep::Add { plugin, .. } = &slot.step else {
            return Err(StepRejection::InvalidInputs);
        };
        let edited = PlanStep::Add {
            plugin: plugin.clone(),
            inputs,
            place,
        };
        let checked = check_step(id, &edited, env, &[]);
        match checked.status {
            StepStatus::Allowed => {
                let keep_enabled = slot.enabled || slot.status != StepStatus::Allowed;
                *slot = CheckedStep {
                    enabled: keep_enabled,
                    ..checked
                };
                Ok(())
            }
            StepStatus::Rejected(rejection) => Err(rejection),
        }
    }
}

/// Validates every step in `steps` (at most [`MAX_PLAN_STEPS`]) against `env` and assigns
/// host-generated ids and titles (ADR 0075).
#[must_use]
pub fn check_plan(steps: &[PlanStep], env: &PlanEnvironment<'_>) -> CheckedPlan {
    let mut checked: Vec<CheckedStep> = Vec::new();
    for (index, step) in steps.iter().take(MAX_PLAN_STEPS).enumerate() {
        let id = u32::try_from(index).unwrap_or(u32::MAX);
        let step = check_step(id, step, env, &checked);
        checked.push(step);
    }
    CheckedPlan { steps: checked }
}

/// Formats the notice shown when a plan step fails AND abandoning the undo group also fails,
/// listing the steps that remained applied (ADR 0075).
#[must_use]
pub fn format_partial_stop(
    completed_titles: &[String],
    failed_title: &str,
    reason: &str,
) -> String {
    let mut out = format!("Plan stopped partway at \"{failed_title}\": {reason}.");
    if !completed_titles.is_empty() {
        out.push_str(" Still applied: ");
        out.push_str(&completed_titles.join(", "));
        out.push('.');
    }
    out
}

/// The title of a Command step whose command the host doesn't know. The step's id is the
/// provider's text, so it names no step (ADR 0075).
const UNKNOWN_COMMAND_TITLE: &str = "Run a command";
/// The title of an Add step whose plugin isn't installed.
const UNKNOWN_PLUGIN_TITLE: &str = "Add a plugin";
/// The title of a Set step whose node isn't on the chart.
const UNKNOWN_NODE_TITLE: &str = "Set an input";
/// The title of a plugin command step whose plugin isn't installed or has no such command.
const UNKNOWN_PLUGIN_COMMAND_TITLE: &str = "Run a plugin's command";

/// Checks `step`, the step after `earlier`, which a plugin command step may need to add its
/// plugin's node.
fn check_step(
    id: u32,
    step: &PlanStep,
    env: &PlanEnvironment<'_>,
    earlier: &[CheckedStep],
) -> CheckedStep {
    match step {
        PlanStep::Command { command, arguments } => {
            check_command_step(id, command, arguments.as_ref(), env)
        }
        PlanStep::Add {
            plugin,
            inputs,
            place,
        } => check_add_step(id, plugin, inputs, *place, env),
        PlanStep::Set { node, field, value } => check_set_step(id, *node, field, value, env),
        PlanStep::PluginCommand {
            plugin,
            command,
            arguments,
        } => {
            let target = PluginCommandTarget {
                plugin,
                command,
                arguments: arguments.as_ref(),
            };
            check_plugin_command_step(id, &target, env, earlier)
        }
    }
}

fn check_command_step(
    id: u32,
    command_id: &str,
    arguments: Option<&Settings>,
    env: &PlanEnvironment<'_>,
) -> CheckedStep {
    let original = PlanStep::Command {
        command: String::from(command_id),
        arguments: arguments.cloned(),
    };
    let Some(cmd) = env.app_commands.iter().find(|cmd| cmd.id == command_id) else {
        return rejected(
            id,
            original,
            String::from(UNKNOWN_COMMAND_TITLE),
            StepRejection::UnknownCommand,
        );
    };
    if cmd.flags.sensitive {
        return rejected(
            id,
            original,
            cmd.title.clone(),
            StepRejection::SensitiveCommand,
        );
    }
    if !(cmd.flags.plannable && cmd.flags.undoable) {
        return rejected(id, original, cmd.title.clone(), StepRejection::NotPlannable);
    }
    let validated_args = match validate_plan_command_args(cmd, arguments) {
        Ok(args) => args,
        Err(rejection) => return rejected(id, original, cmd.title.clone(), rejection),
    };
    let title = command_step_title(cmd, validated_args.as_ref());
    CheckedStep {
        id,
        step: PlanStep::Command {
            command: cmd.id.clone(),
            arguments: validated_args,
        },
        title,
        status: StepStatus::Allowed,
        enabled: true,
        needs: None,
    }
}

/// What a [`PlanStep::PluginCommand`] names, borrowed from the step, so the checks take one
/// argument for it.
struct PluginCommandTarget<'a> {
    plugin: &'a str,
    command: &'a str,
    arguments: Option<&'a Settings>,
}

/// Checks a step that runs a plugin's command (#512): a toggle the plugin marks plannable, of an
/// installed contained compute plugin with a node on the chart or added by an allowed step in
/// `earlier`. Its title is the plugin's name and the command's title from the plugin's sections,
/// which are host text, never the provider's.
fn check_plugin_command_step(
    id: u32,
    target: &PluginCommandTarget<'_>,
    env: &PlanEnvironment<'_>,
    earlier: &[CheckedStep],
) -> CheckedStep {
    let original = PlanStep::PluginCommand {
        plugin: String::from(target.plugin),
        command: String::from(target.command),
        arguments: target.arguments.cloned(),
    };
    let unknown = || String::from(UNKNOWN_PLUGIN_COMMAND_TITLE);
    let Some(plugin) = env.plugins.iter().find(|p| p.id == target.plugin) else {
        return rejected(id, original, unknown(), StepRejection::PluginNotInstalled);
    };
    let Some(declared) = plugin.commands.iter().find(|c| c.id == target.command) else {
        return rejected(id, original, unknown(), StepRejection::UnknownCommand);
    };
    let titled = |text: &str| format!("{}: {text}", plugin.name);
    let needs = match plugin_command_allowed(plugin, declared, env, earlier) {
        Ok(needs) => needs,
        Err(rejection) => return rejected(id, original, titled(&declared.title), rejection),
    };
    let arguments = match validate_plan_command_args(declared, target.arguments) {
        Ok(arguments) => arguments,
        Err(rejection) => return rejected(id, original, titled(&declared.title), rejection),
    };
    CheckedStep {
        id,
        title: titled(&command_step_title(declared, arguments.as_ref())),
        step: PlanStep::PluginCommand {
            plugin: plugin.id.clone(),
            command: declared.id.clone(),
            arguments,
        },
        status: StepStatus::Allowed,
        enabled: true,
        needs,
    }
}

/// Whether `declared` of `plugin` may be a step, apart from its arguments. Returns the id of the
/// Add in `earlier` that puts the plugin's node on the chart, or `None` when one is there.
fn plugin_command_allowed(
    plugin: &PlanPlugin,
    declared: &Command,
    env: &PlanEnvironment<'_>,
    earlier: &[CheckedStep],
) -> Result<Option<u32>, StepRejection> {
    if declared.flags.sensitive {
        return Err(StepRejection::SensitiveCommand);
    }
    if let Some(reason) = containment_rejection(&plugin.manifest) {
        return Err(from_containment(reason));
    }
    if plugin.manifest.roles.contains(&Role::Shell) {
        return Err(StepRejection::NotContained);
    }
    // Undo takes the step back by running the toggle again. The decoder refuses a plugin's
    // plannable command that isn't a toggle, and this guards a hand-built `PlanPlugin` too.
    if !(declared.flags.plannable && declared.flags.undoable && declared.flags.toggle) {
        return Err(StepRejection::NotPlannable);
    }
    if env.chart_nodes.iter().any(|n| n.plugin_id == plugin.id) {
        return Ok(None);
    }
    earlier
        .iter()
        .rev()
        .find(|step| {
            step.status == StepStatus::Allowed
                && matches!(&step.step, PlanStep::Add { plugin: added, .. } if *added == plugin.id)
        })
        .map(|add| Some(add.id))
        .ok_or(StepRejection::PluginNotOnChart)
}

fn validate_plan_command_args(
    cmd: &Command,
    arguments: Option<&Settings>,
) -> Result<Option<Settings>, StepRejection> {
    match (&cmd.parameters, arguments) {
        (None, None) => Ok(None),
        (None, Some(args)) if args.is_empty() => Ok(None),
        (None, Some(_)) => Err(StepRejection::InvalidArguments),
        (Some(schema), supplied) => {
            let filled = match supplied {
                Some(args) => schema.fill_defaults(args.clone()),
                None => schema.defaults(),
            };
            schema
                .check(&filled)
                .ok()
                .ok_or(StepRejection::InvalidArguments)?;
            let encoded = filled
                .encode()
                .ok()
                .ok_or(StepRejection::ArgumentsTooLarge)?;
            if encoded.len() > MAX_ARGUMENTS_BYTES {
                return Err(StepRejection::ArgumentsTooLarge);
            }
            Ok(Some(filled))
        }
    }
}

fn check_add_step(
    id: u32,
    plugin_id: &str,
    inputs: &Settings,
    place: PanePlace,
    env: &PlanEnvironment<'_>,
) -> CheckedStep {
    let original = PlanStep::Add {
        plugin: String::from(plugin_id),
        inputs: inputs.clone(),
        place,
    };
    let Some(plugin) = env.plugins.iter().find(|p| p.id == plugin_id) else {
        return rejected(
            id,
            original,
            String::from(UNKNOWN_PLUGIN_TITLE),
            StepRejection::PluginNotInstalled,
        );
    };
    if let Some(reason) = containment_rejection(&plugin.manifest) {
        return rejected(
            id,
            original,
            format!("Add {}", plugin.name),
            from_containment(reason),
        );
    }
    if plugin.manifest.roles.contains(&Role::Shell) {
        return rejected(
            id,
            original,
            format!("Add {}", plugin.name),
            StepRejection::NotContained,
        );
    }
    let validated = match validate_add_inputs(&plugin.schema, inputs, &plugin.id) {
        Ok(filled) => filled,
        Err(rejection) => return rejected(id, original, format!("Add {}", plugin.name), rejection),
    };
    let title = add_step_title(&plugin.name, &plugin.schema, inputs, place);
    CheckedStep {
        id,
        step: PlanStep::Add {
            plugin: plugin.id.clone(),
            inputs: validated,
            place,
        },
        title,
        status: StepStatus::Allowed,
        enabled: true,
        needs: None,
    }
}

fn validate_add_inputs(
    schema: &SettingsSchema,
    inputs: &Settings,
    plugin_id: &str,
) -> Result<Settings, StepRejection> {
    let input_fields: Vec<&Field> = schema
        .groups
        .iter()
        .filter(|group| group.role == GroupRole::Inputs)
        .flat_map(|group| &group.fields)
        .collect();
    for (name, _) in inputs.iter() {
        if !input_fields.iter().any(|field| field.name == name) {
            return Err(StepRejection::InvalidInputs);
        }
    }
    let mut filled = inputs.clone();
    for field in &input_fields {
        if filled.get(&field.name).is_none() {
            filled = filled.with(field.name.as_str(), field.default_value());
        }
        field
            .check_for(filled.get(&field.name), Some(plugin_id))
            .ok()
            .ok_or(StepRejection::InvalidInputs)?;
    }
    let encoded = filled.encode().ok().ok_or(StepRejection::InputsTooLarge)?;
    if encoded.len() > MAX_ARGUMENTS_BYTES {
        return Err(StepRejection::InputsTooLarge);
    }
    Ok(filled)
}

fn check_set_step(
    id: u32,
    node_id: u64,
    field_name: &str,
    value: &Setting,
    env: &PlanEnvironment<'_>,
) -> CheckedStep {
    let original = PlanStep::Set {
        node: node_id,
        field: String::from(field_name),
        value: value.clone(),
    };
    let Some(node) = env.chart_nodes.iter().find(|n| n.node == node_id) else {
        return rejected(
            id,
            original,
            String::from(UNKNOWN_NODE_TITLE),
            StepRejection::NodeNotOnChart,
        );
    };
    match validate_set_on_node(node, field_name, value, &original, env) {
        Ok(title) => CheckedStep {
            id,
            step: original,
            title,
            status: StepStatus::Allowed,
            enabled: true,
            needs: None,
        },
        Err((title, rejection)) => rejected(id, original, title, rejection),
    }
}

fn validate_set_on_node(
    node: &PlanNode,
    field_name: &str,
    value: &Setting,
    step: &PlanStep,
    env: &PlanEnvironment<'_>,
) -> Result<String, (String, StepRejection)> {
    // The field may be one the plugin doesn't have, so its name stays out of the title.
    let fallback = || format!("{}: an input", node.name);
    let plugin = env
        .plugins
        .iter()
        .find(|p| p.id == node.plugin_id)
        .ok_or_else(|| (fallback(), StepRejection::PluginNotInstalled))?;
    if let Some(reason) = containment_rejection(&plugin.manifest) {
        return Err((fallback(), from_containment(reason)));
    }
    let (group_role, field) = find_field_with_role(&plugin.schema, field_name)
        .ok_or_else(|| (fallback(), StepRejection::UnknownField))?;
    let label_title = format!("{}: {}", node.name, field.label);
    if group_role != GroupRole::Inputs {
        return Err((label_title, StepRejection::NotAnInputField));
    }
    if field.check_for(Some(value), Some(&plugin.id)).is_err() {
        return Err((label_title, StepRejection::InvalidValue));
    }
    if !set_value_fits_cap(step) {
        return Err((label_title, StepRejection::ValueTooLarge));
    }
    Ok(format!(
        "{}: {} → {}",
        node.name,
        field.label,
        format_setting_value(value)
    ))
}

fn set_value_fits_cap(step: &PlanStep) -> bool {
    let probe = AskAnswer::Answer {
        text: String::new(),
        plan: Some(vec![step.clone()]),
    };
    probe.encode().is_ok()
}

fn find_field_with_role<'a>(
    schema: &'a SettingsSchema,
    name: &str,
) -> Option<(GroupRole, &'a Field)> {
    for group in &schema.groups {
        if let Some(field) = group.fields.iter().find(|field| field.name == name) {
            return Some((group.role, field));
        }
    }
    None
}

fn command_step_title(cmd: &Command, arguments: Option<&Settings>) -> String {
    let (Some(schema), Some(args)) = (&cmd.parameters, arguments) else {
        return cmd.title.clone();
    };
    let parts = format_schema_values(schema, args);
    if parts.is_empty() {
        cmd.title.clone()
    } else {
        format!("{} ({})", cmd.title, parts.join(", "))
    }
}

fn add_step_title(
    plugin_name: &str,
    schema: &SettingsSchema,
    supplied_inputs: &Settings,
    place: PanePlace,
) -> String {
    let mut parts = format_schema_values(schema, supplied_inputs);
    let place_label = match place {
        PanePlace::Price => "price pane",
        PanePlace::New => "new pane",
    };
    parts.push(String::from(place_label));
    format!("Add {plugin_name} ({})", parts.join(", "))
}

fn format_schema_values(schema: &SettingsSchema, values: &Settings) -> Vec<String> {
    let mut parts = Vec::new();
    for field in schema.fields() {
        if let Some(value) = values.get(&field.name) {
            parts.push(format!("{} {}", field.label, format_setting_value(value)));
        }
    }
    parts
}

fn rejected(id: u32, step: PlanStep, title: String, rejection: StepRejection) -> CheckedStep {
    CheckedStep {
        id,
        step,
        title,
        status: StepStatus::Rejected(rejection),
        enabled: false,
        needs: None,
    }
}

const fn from_containment(reason: ContainmentReason) -> StepRejection {
    match reason {
        ContainmentReason::Orders => StepRejection::NoOrders,
        ContainmentReason::Secrets => StepRejection::NoSecrets,
        ContainmentReason::Network => StepRejection::NoNetwork,
        ContainmentReason::Permission => StepRejection::NotContained,
    }
}
