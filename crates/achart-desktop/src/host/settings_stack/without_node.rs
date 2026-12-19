//! A settings form for a plugin with no node or series of it in view, such as the full settings
//! page editing your defaults, in the context of the chart the user is looking at (ADR 0062,
//! #616).

use achart_abi::Setting;
use achart_core::{Owner, OwnerError, Schema};
use achart_host::{LayerValues, Resolved, SettingsForm, View};

use super::entry::defaults_layers;
use super::{LayerTarget, Pending, StackError, TargetScope, YourDefaults};
use crate::host::Host;

/// What a form without a node edits, and where.
#[derive(Clone, Copy, Debug)]
pub struct FormWithoutNode<'a> {
    /// The plugin, or the kind of the series, whose settings the form shows.
    pub plugin: &'a str,
    /// The chart or window a new node of the plugin would have as its owner, whose layers and
    /// variants the form takes into account, or `None` for no owner.
    pub owner: Option<Owner>,
    /// Your defaults for the plugin from the preferences file, which the form reads while the
    /// graph holds none of your defaults' layers in this stack.
    pub your_defaults: YourDefaults<'a>,
    /// The layer the form edits, such as your defaults for every symbol and timeframe.
    pub target: &'a LayerTarget,
}

/// A form for one layer of the stack a new node of a plugin would resolve from, with that
/// stack, so an app can say which narrower layer wins a field and offer to edit it there.
#[derive(Clone, Debug)]
pub struct PluginForm<'a> {
    /// The form for the target layer. An entry's [`overridden_by`] and a
    /// [`Source::Layer`](achart_host::Source::Layer) are indexes into [`stack`](Self::stack).
    ///
    /// [`overridden_by`]: achart_host::FormEntry::overridden_by
    pub form: SettingsForm<'a>,
    /// The layers the settings resolve from, from the bottom, above the plugin's defaults.
    pub stack: Vec<LayerTarget>,
    /// The settings resolved from `stack`, with the layers that set each field.
    pub resolved: Resolved,
    /// The target's index in `stack`.
    target: usize,
}

/// A layer above a form's target that sets a field, from [`PluginForm::narrower`].
#[derive(Clone, Debug, PartialEq)]
pub struct Narrower<'a> {
    /// The layer, which a form for it edits: the app's "Edit there".
    pub target: &'a LayerTarget,
    /// The value it sets.
    pub value: &'a Setting,
}

impl PluginForm<'_> {
    /// The layers above the target that set `field` in this context, from the one that wins
    /// down, with their values, so a form can say "Set for BTC 15m charts: 9 bars". The list is
    /// empty when the target or a layer below it gives the value.
    #[must_use]
    pub fn narrower(&self, field: &str) -> Vec<Narrower<'_>> {
        self.resolved
            .setters(field)
            .iter()
            .take_while(|&&index| index > self.target)
            .filter_map(|&index| {
                let target = self.stack.get(index)?;
                let value = match &self.resolved.layer(index)?.values {
                    LayerValues::Applied(values) => values.get(field)?,
                    LayerValues::Newer(_) | LayerValues::Unreadable => return None,
                };
                Some(Narrower { target, value })
            })
            .collect()
    }

    /// The target the form edits.
    #[must_use]
    pub fn target(&self) -> Option<&LayerTarget> {
        self.stack.get(self.target)
    }
}

impl Host {
    /// The form for `request.target`, a layer of the stack a new node of `request.plugin` owned
    /// by `request.owner` would resolve from, in `view`, with no node or series of the plugin
    /// needed. `input` is as for [`SettingsForm::new`].
    ///
    /// A field a layer above the target sets shows that layer's value, with the layer in the
    /// entry's [`overridden_by`](achart_host::FormEntry::overridden_by);
    /// [`PluginForm::narrower`] lists every such layer. Your defaults come from the workspace's
    /// copy if the graph holds any of its layers in this stack, even only a variant, and from
    /// `request.your_defaults` otherwise, whether or not the workspace has nodes of the plugin.
    ///
    /// # Errors
    ///
    /// [`StackError::NoSchema`] if the plugin has no settings schema, [`StackError::Owner`] if
    /// the graph has no such chart or window, [`StackError::NotInStack`] if the target isn't in
    /// that stack, such as a node's own layer, and [`StackError::TooLarge`] if your defaults take
    /// more than a layer may.
    pub fn form_without_node<'a>(
        &'a self,
        request: &FormWithoutNode<'_>,
        view: View,
        input: Option<&'a Schema>,
    ) -> Result<PluginForm<'a>, StackError> {
        let schema = self.schema_of(request.plugin)?;
        if let Some(owner) = request.owner
            && !self.has_owner(owner)
        {
            return Err(StackError::Owner(OwnerError::NoSuchOwner(owner)));
        }
        let stack = self.stack_of(request.plugin, request.owner, None, &Pending::default());
        let mut pending = Pending::default();
        if !self.holds_defaults(&stack) {
            for (key, copy) in defaults_layers(request.plugin, request.your_defaults)? {
                pending.layers.insert(key, Some(copy));
            }
        }
        let target = stack
            .iter()
            .position(|layer| layer == request.target)
            .ok_or_else(|| StackError::NotInStack(request.target.clone()))?;
        let resolved = self.resolve_stack(schema, &stack, &pending, true)?;
        let form = SettingsForm::for_layer(schema, &resolved, target, view, input);
        Ok(PluginForm {
            form,
            stack,
            resolved,
            target,
        })
    }

    /// Whether the graph holds a layer of your defaults in `stack`: the workspace has a copy
    /// that reaches it, which the form shows in place of the file's, even if it holds only a
    /// variant.
    fn holds_defaults(&self, stack: &[LayerTarget]) -> bool {
        stack.iter().any(|target| {
            target.scope == TargetScope::Defaults && self.graph.layer(&target.key()).is_some()
        })
    }
}

#[cfg(test)]
mod tests;
