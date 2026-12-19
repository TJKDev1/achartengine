//! Editing your defaults: the preferences file and the workspace's copy of it in one undo step,
//! and the undo and redo that put both back (ADR 0062, #615).
//!
//! The graph's history can't take back a file, so the edit records an app edit in its group
//! that holds each field it changed in the file, before and after. An undo or a redo through
//! [`Host::undo_with_preferences`] or [`Host::redo_with_preferences`] walks the graph, then
//! makes those changes in the file, and walks the graph back if the file can't be written.

use std::fmt;

use achart_abi::{Setting, Settings, SettingsCodec};
use achart_core::{AbandonError, AppEdit, Graph, SettingsLayer, UndoError, Walked};
use achart_host::LayerValues;
use achart_host::settings_schema::SettingsSchema;
use achart_workspace::share::DefaultsVariant;

use super::{LayerTarget, Pending, Plan, StackError, TargetScope, Variant, encoded, layer_bytes};
use crate::host::Host;
use crate::settings::{
    FieldChange, Preferences, PreferencesError, check_plugin_fields, names_its_rule, with_field,
};
use crate::windows::edit::{netstring, next};

/// Why the host couldn't edit your defaults, with [`Host::set_your_defaults`], or reset a
/// chart, with [`Host::reset_chart`]. It then made no edit, in the file or the graph, except
/// with [`NotTakenBack`](Self::NotTakenBack).
#[derive(Debug)]
pub enum DefaultsError {
    /// The workspace's copy couldn't be resolved or edited, as for
    /// [`Host::set_settings_layer`].
    Stack(StackError),
    /// The values don't fit the plugin's schema, or the preferences file couldn't be written.
    Preferences(PreferencesError),
    /// The file couldn't be written, and the graph's edits of the copy couldn't be taken back,
    /// so they stay made, in an undo group of their own.
    NotTakenBack {
        /// Why the file wasn't written.
        error: Box<PreferencesError>,
        /// Why the graph's edits stay.
        undo: Box<AbandonError>,
    },
}

/// An edit of one layer of the workspace's copy of your defaults: the layer to set under `key`,
/// or `None` to remove it.
struct CopyEdit {
    key: Vec<u8>,
    layer: Option<SettingsLayer>,
}

/// Why an undo or a redo through [`Host::undo_with_preferences`] or
/// [`Host::redo_with_preferences`] didn't happen.
#[derive(Debug)]
pub enum PreferencesUndoError {
    /// The graph couldn't walk the step, as for [`Host::undo`]. Nothing changed, except after
    /// [`UndoError::Diverged`], whose file changes were made and whose `app_edits` hold only
    /// the app's.
    Walk(UndoError),
    /// The step changes the preferences file, which couldn't be written. The graph walked the
    /// step back again, unless `put_back` says why the graph is left walked and the file not.
    Preferences {
        /// Why the file wasn't written.
        error: Box<PreferencesError>,
        /// Why the graph is left walked: it couldn't walk back, or the walk diverged
        /// ([`UndoError::Diverged`]) and made part of the step.
        put_back: Option<Box<UndoError>>,
    },
}

impl Host {
    /// Sets each of `fields` in your defaults for `plugin`, or takes it out with `None`.
    /// `variant` says which of your defaults: those for every symbol and timeframe, or a rule
    /// such as "for BTC/USD" or "on 1h charts". The change goes to the preferences file and the
    /// workspace's copy as one undo step (ADR 0062).
    ///
    /// The copy changes only if the workspace has taken one: it has a copy, or a node or series
    /// of the plugin. Then every node and series whose settings that changes is replaced or set
    /// in the group. The step holds the file's change as an app edit, which
    /// [`undo_with_preferences`](Self::undo_with_preferences) and
    /// [`redo_with_preferences`](Self::redo_with_preferences) make in the file; a plain
    /// [`undo`](Self::undo) leaves it to the app.
    ///
    /// # Errors
    ///
    /// [`DefaultsError::Preferences`] if the host holds no preferences
    /// ([`PreferencesError::NotHeld`]), a value doesn't fit the plugin's schema, `variant` names
    /// an empty symbol or timeframe ([`PreferencesError::EmptyRule`]) or the file can't be
    /// written, and [`DefaultsError::Stack`] as for
    /// [`set_settings_layer`](Self::set_settings_layer). The host then makes no edit, except with
    /// [`DefaultsError::NotTakenBack`].
    pub fn set_your_defaults(
        &mut self,
        plugin: &str,
        variant: &Variant,
        fields: &[(&str, Option<Setting>)],
    ) -> Result<(), DefaultsError> {
        self.with_preferences(DefaultsError::Preferences, |host, preferences| {
            host.set_your_defaults_in(preferences, plugin, variant, fields)
        })
    }

    /// [`set_your_defaults`](Self::set_your_defaults) in `preferences`.
    fn set_your_defaults_in(
        &mut self,
        preferences: &mut Preferences,
        plugin: &str,
        variant: &Variant,
        fields: &[(&str, Option<Setting>)],
    ) -> Result<(), DefaultsError> {
        let schema = self.schema_of(plugin).map_err(DefaultsError::Stack)?;
        check_plugin_fields(plugin, schema, fields).map_err(DefaultsError::Preferences)?;
        if !names_its_rule(variant.file_variant().as_ref()) {
            return Err(DefaultsError::Preferences(PreferencesError::EmptyRule));
        }
        // The step's app edit holds each value encoded, so a value that can't be is refused
        // before any edit.
        let set = fields
            .iter()
            .filter_map(|(field, value)| Some((*field, value.clone()?)))
            .fold(Settings::new(), |set, (field, value)| {
                set.with(field, value)
            });
        encoded(&set).map_err(DefaultsError::Stack)?;
        let (plan, copy) = self.plan_copy(plugin, variant, fields)?;
        self.graph.begin_group();
        let made = self
            .edit_copy(plan, copy)
            .and_then(|()| self.write_your_defaults(preferences, plugin, variant, fields))
            .map_err(|error| self.abandon_defaults(error));
        self.graph.end_group();
        made
    }

    /// Takes back the latest step, as [`undo`](Self::undo) does, and the changes the step made
    /// in the preferences file with [`set_your_defaults`](Self::set_your_defaults). A field the
    /// file no longer holds the step's value for, such as one set again in another window, is
    /// left as it is, and so is a change of a plugin that isn't loaded or a value that doesn't
    /// fit its field, which a saved history from someone else's workspace could hold. Returns
    /// what [`undo`](Self::undo) does, without the app edits of the preferences file.
    ///
    /// # Errors
    ///
    /// [`PreferencesUndoError::Walk`] as for [`undo`](Self::undo), and
    /// [`PreferencesUndoError::Preferences`] if the file can't be written, after the graph made
    /// the step again, or if the host holds no preferences, before it walks.
    pub fn undo_with_preferences(&mut self) -> Result<Walked, PreferencesUndoError> {
        self.with_preferences(not_held, |host, preferences| {
            let walked = host.undo();
            host.walk_preferences(preferences, walked, Self::redo)
        })
    }

    /// Makes the latest undone step again, as [`redo`](Self::redo) does, and its changes in the
    /// preferences file, as [`undo_with_preferences`](Self::undo_with_preferences) takes them
    /// back.
    ///
    /// # Errors
    ///
    /// As [`undo_with_preferences`](Self::undo_with_preferences), after the graph took the step
    /// back again.
    pub fn redo_with_preferences(&mut self) -> Result<Walked, PreferencesUndoError> {
        self.with_preferences(not_held, |host, preferences| {
            let walked = host.redo();
            host.walk_preferences(preferences, walked, Self::undo)
        })
    }

    /// Makes the preferences file's changes among `walked`'s app edits, and returns the rest.
    /// If the file can't be written, walks the graph back with `back`. A walk that diverged
    /// made the app edits it lists, so their changes are made in the file too.
    fn walk_preferences(
        &mut self,
        preferences: &mut Preferences,
        walked: Result<Walked, UndoError>,
        back: fn(&mut Self) -> Result<Walked, UndoError>,
    ) -> Result<Walked, PreferencesUndoError> {
        match walked {
            Ok(Walked::Step { app_edits, label }) => {
                let (mut changes, others) = split_preference_edits(app_edits);
                changes.retain(|change| self.fits_your_defaults(change));
                let schema_of = |plugin: &str| self.schema_of(plugin).ok();
                if let Err(error) = make_changes(preferences, &changes, schema_of) {
                    let put_back = back(self).err().map(Box::new);
                    return Err(PreferencesUndoError::Preferences {
                        error: Box::new(error),
                        put_back,
                    });
                }
                Ok(Walked::Step {
                    app_edits: others,
                    label,
                })
            }
            // Nothing was walked.
            Ok(nothing) => Ok(nothing),
            Err(UndoError::Diverged { edit, app_edits }) => {
                let (mut changes, others) = split_preference_edits(app_edits);
                changes.retain(|change| self.fits_your_defaults(change));
                let diverged = UndoError::Diverged {
                    edit,
                    app_edits: others,
                };
                let schema_of = |plugin: &str| self.schema_of(plugin).ok();
                match make_changes(preferences, &changes, schema_of) {
                    Ok(()) => Err(PreferencesUndoError::Walk(diverged)),
                    Err(error) => Err(PreferencesUndoError::Preferences {
                        error: Box::new(error),
                        put_back: Some(Box::new(diverged)),
                    }),
                }
            }
            Err(error @ (UndoError::Build { .. } | UndoError::OtherPorts { .. })) => {
                Err(PreferencesUndoError::Walk(error))
            }
        }
    }

    /// Whether the workspace has taken a copy of your defaults for `plugin`: it holds the copy,
    /// or a node or series of the plugin (ADR 0062).
    fn took_defaults_copy(&self, plugin: &str) -> bool {
        let all = LayerTarget {
            plugin: plugin.to_owned(),
            scope: TargetScope::Defaults,
            variant: Variant::All,
        };
        self.graph.layer(&all.key()).is_some()
            || self
                .graph
                .descriptions()
                .any(|(_, node)| node.kind == plugin)
            || self
                .graph
                .series_in_order()
                .any(|(_, series)| series.kind == plugin)
    }

    /// The edit of the workspace's copy that setting `fields` makes, if the workspace has
    /// taken one, and the replaces and series edits it causes.
    fn plan_copy(
        &self,
        plugin: &str,
        variant: &Variant,
        fields: &[(&str, Option<Setting>)],
    ) -> Result<(Plan, Option<CopyEdit>), DefaultsError> {
        if !self.took_defaults_copy(plugin) {
            return Ok((Plan::default(), None));
        }
        let target = LayerTarget {
            plugin: plugin.to_owned(),
            scope: TargetScope::Defaults,
            variant: variant.clone(),
        };
        let copy = CopyEdit {
            key: target.key(),
            layer: self.copy_after(&target, fields)?,
        };
        let mut pending = Pending::default();
        pending.layers.insert(copy.key.clone(), copy.layer.clone());
        let plan = self
            .plan(pending, self.reached(&target))
            .map_err(DefaultsError::Stack)?;
        Ok((plan, Some(copy)))
    }

    /// Makes `copy` and `plan` in the graph's open group.
    fn edit_copy(&mut self, plan: Plan, copy: Option<CopyEdit>) -> Result<(), DefaultsError> {
        self.apply_grouped(plan, |graph| match copy {
            Some(CopyEdit {
                key,
                layer: Some(layer),
            }) => graph.set_layer(key, layer).map_err(StackError::Layer),
            Some(CopyEdit { key, layer: None }) => {
                drop(graph.remove_layer(&key));
                Ok(())
            }
            None => Ok(()),
        })
        .map_err(DefaultsError::Stack)
    }

    /// Writes `fields` to `plugin`'s section of the file for `variant`, and records what
    /// changed in the graph's open group.
    fn write_your_defaults(
        &mut self,
        preferences: &mut Preferences,
        plugin: &str,
        variant: &Variant,
        fields: &[(&str, Option<Setting>)],
    ) -> Result<(), DefaultsError> {
        let schema = self.schema_of(plugin).map_err(DefaultsError::Stack)?;
        let changes = preferences
            .set_plugin_fields(plugin, variant.file_variant().as_ref(), schema, fields)
            .map_err(DefaultsError::Preferences)?;
        record(&mut self.graph, &changes);
        Ok(())
    }

    /// Whether `change`, read from a step's app edit, is one `set_your_defaults` could have
    /// made: its plugin is loaded with a settings schema, its variant's symbol and timeframe
    /// aren't empty, and its value fits the field. A saved history comes from a file, perhaps
    /// one someone sent, so a walk checks what it writes.
    fn fits_your_defaults(&self, change: &FieldChange) -> bool {
        names_its_rule(change.variant.as_ref())
            && self.schema_of(&change.plugin).is_ok_and(|schema| {
                let field = [(change.field.as_str(), change.after.clone())];
                check_plugin_fields(&change.plugin, schema, &field).is_ok()
            })
    }

    /// The workspace's copy's layer `target` with `fields` set, or `None` if that leaves it
    /// empty.
    fn copy_after(
        &self,
        target: &LayerTarget,
        fields: &[(&str, Option<Setting>)],
    ) -> Result<Option<SettingsLayer>, DefaultsError> {
        let schema = self
            .schema_of(&target.plugin)
            .map_err(DefaultsError::Stack)?;
        let current = match self.layer_values(schema, target) {
            None => Settings::new(),
            Some(LayerValues::Applied(values)) => values,
            Some(LayerValues::Newer(_) | LayerValues::Unreadable) => {
                return Err(DefaultsError::Stack(StackError::Unwritable(target.clone())));
            }
        };
        let values = fields.iter().fold(current, |values, (field, value)| {
            with_field(&values, field, value.clone())
        });
        let bytes = layer_bytes(&values).map_err(DefaultsError::Stack)?;
        Ok(bytes.map(|values| SettingsLayer {
            scope: target.graph_scope(),
            version: schema.version,
            values,
        }))
    }

    /// Takes back the open group's edits after `error`, and returns the error to report.
    pub(super) fn abandon_defaults(&mut self, error: DefaultsError) -> DefaultsError {
        match self.with_factory(|graph, factory| graph.abandon_group(factory)) {
            // The group recorded no app edit, so none needs taking back.
            Ok(_walked) => error,
            Err(undo) => match error {
                DefaultsError::Preferences(error) => DefaultsError::NotTakenBack {
                    error: Box::new(error),
                    undo: Box::new(undo),
                },
                DefaultsError::Stack(_) | DefaultsError::NotTakenBack { .. } => error,
            },
        }
    }
}

/// What the app edits of the preferences file start with: whose bytes they are, and their
/// version. The bytes are netstrings, as the windows' app edits are (ADR 0066): the tag, then
/// for each field the plugin, the variant, the field, and its value before and after, each a
/// [`Settings`] holding only that field as [`Settings::encode`] writes it, or empty for none.
/// The variant is its kind, `all`, `timeframe`, `symbol` or `both`, then its symbol, its
/// timeframe, or the symbol and then the timeframe, as in a settings layer's key (ADR 0062).
const TAG: &[u8] = b"achart-desktop.preferences.2";

/// The error of a walk with the preferences file when the host holds none, before it walks.
fn not_held(error: PreferencesError) -> PreferencesUndoError {
    PreferencesUndoError::Preferences {
        error: Box::new(error),
        put_back: None,
    }
}

/// The tag of the app edits before variants, whose changes are all of your defaults for every
/// symbol and timeframe and hold no variant. A saved history may hold them.
const TAG_1: &[u8] = b"achart-desktop.preferences.1";

/// What the tag of an app edit of the preferences file starts with, in any version.
const TAG_PREFIX: &[u8] = b"achart-desktop.preferences.";

/// Makes `changes` in the file, which isn't read when there are none, so a step that didn't
/// edit your defaults walks whatever the file holds.
fn make_changes<'s>(
    preferences: &mut Preferences,
    changes: &[FieldChange],
    schema_of: impl Fn(&str) -> Option<&'s SettingsSchema>,
) -> Result<(), PreferencesError> {
    if changes.is_empty() {
        return Ok(());
    }
    preferences.make_changes(changes, schema_of)
}

/// The preferences file's changes among `app_edits`, in order, and the other app edits.
fn split_preference_edits(app_edits: Vec<Vec<u8>>) -> (Vec<FieldChange>, Vec<Vec<u8>>) {
    let (preference_edits, others): (Vec<_>, Vec<_>) = app_edits
        .into_iter()
        .partition(|bytes| is_preferences(bytes));
    let changes = preference_edits
        .iter()
        .filter_map(|bytes| decode(bytes))
        .flatten()
        .collect();
    (changes, others)
}

/// Records `changes` in the graph's open group as an app edit, if there are any.
pub(super) fn record(graph: &mut Graph, changes: &[FieldChange]) {
    if changes.is_empty() {
        return;
    }
    // Latest first, so a field changed twice in one edit ends at its first value.
    let inverse: Vec<FieldChange> = changes.iter().rev().map(FieldChange::inverse).collect();
    graph.app_edit(AppEdit {
        apply: encode(changes),
        take_back: encode(&inverse),
    });
}

fn encode(changes: &[FieldChange]) -> Vec<u8> {
    let mut bytes = Vec::new();
    netstring(&mut bytes, TAG);
    for change in changes {
        netstring(&mut bytes, change.plugin.as_bytes());
        match &change.variant {
            None => netstring(&mut bytes, b"all"),
            Some(DefaultsVariant::Timeframe(timeframe)) => {
                netstring(&mut bytes, b"timeframe");
                netstring(&mut bytes, timeframe.as_bytes());
            }
            Some(DefaultsVariant::Symbol(symbol)) => {
                netstring(&mut bytes, b"symbol");
                netstring(&mut bytes, symbol.as_bytes());
            }
            Some(DefaultsVariant::Both { symbol, timeframe }) => {
                netstring(&mut bytes, b"both");
                netstring(&mut bytes, symbol.as_bytes());
                netstring(&mut bytes, timeframe.as_bytes());
            }
        }
        netstring(&mut bytes, change.field.as_bytes());
        for value in [&change.before, &change.after] {
            netstring(&mut bytes, &value_bytes(&change.field, value.as_ref()));
        }
    }
    bytes
}

/// `value` as a [`Settings`] holding only `field`, or empty for none. `set_your_defaults`
/// checked that the new values encode, and the values before come from a file of at most
/// [`Preferences::MAX_BYTES`], which encode too, so one that doesn't can't reach here.
fn value_bytes(field: &str, value: Option<&Setting>) -> Vec<u8> {
    value
        .and_then(|value| Settings::new().with(field, value.clone()).encode().ok())
        .unwrap_or_default()
}

/// Whether `bytes` are an app edit of the preferences file, of this version or another.
fn is_preferences(bytes: &[u8]) -> bool {
    let mut rest = bytes;
    next(&mut rest).is_some_and(|tag| tag.starts_with(TAG_PREFIX))
}

/// The changes of an app edit [`encode`] wrote, or one of [`TAG_1`], or `None` if `bytes` aren't
/// one, such as one of a later version, which an undo then skips.
fn decode(bytes: &[u8]) -> Option<Vec<FieldChange>> {
    let mut rest = bytes;
    let tag = next(&mut rest)?;
    let with_variants = match tag {
        TAG => true,
        TAG_1 => false,
        _ => return None,
    };
    let mut changes = Vec::new();
    while !rest.is_empty() {
        let plugin = text(&mut rest)?;
        let variant = if with_variants {
            decode_variant(&mut rest).ok()?
        } else {
            None
        };
        let field = text(&mut rest)?;
        let before = decode_value(&field, next(&mut rest)?).ok()?;
        let after = decode_value(&field, next(&mut rest)?).ok()?;
        changes.push(FieldChange {
            plugin,
            variant,
            field,
            before,
            after,
        });
    }
    Some(changes)
}

/// The next netstring of `rest` as text.
fn text(rest: &mut &[u8]) -> Option<String> {
    std::str::from_utf8(next(rest)?).ok().map(str::to_owned)
}

/// The variant [`encode`] wrote next in `rest`, `None` for every symbol and timeframe, or `Err`
/// if the bytes don't read.
fn decode_variant(rest: &mut &[u8]) -> Result<Option<DefaultsVariant>, ()> {
    let kind = next(rest).ok_or(())?;
    let mut next_text = || text(rest).ok_or(());
    let variant = match kind {
        b"all" => None,
        b"timeframe" => Some(DefaultsVariant::Timeframe(next_text()?)),
        b"symbol" => Some(DefaultsVariant::Symbol(next_text()?)),
        b"both" => Some(DefaultsVariant::Both {
            symbol: next_text()?,
            timeframe: next_text()?,
        }),
        _ => return Err(()),
    };
    Ok(variant)
}

/// The value [`value_bytes`] wrote for `field`, `None` for none, or `Err` if the bytes don't
/// read.
fn decode_value(field: &str, bytes: &[u8]) -> Result<Option<Setting>, ()> {
    if bytes.is_empty() {
        return Ok(None);
    }
    let settings = Settings::decode(bytes).map_err(drop)?;
    settings.get(field).cloned().map(Some).ok_or(())
}

impl fmt::Display for DefaultsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stack(error) => write!(f, "{error}"),
            Self::Preferences(error) => write!(f, "{error}"),
            Self::NotTakenBack { error, undo } => {
                write!(f, "{error}, and the workspace's edits stay made: {undo}")
            }
        }
    }
}

impl std::error::Error for DefaultsError {}

impl fmt::Display for PreferencesUndoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Walk(error) => write!(f, "{error}"),
            Self::Preferences {
                error,
                put_back: None,
            } => write!(f, "{error}, so the workspace was put back"),
            Self::Preferences {
                error,
                put_back: Some(undo),
            } => write!(f, "{error}, and the workspace and the file differ: {undo}"),
        }
    }
}

impl std::error::Error for PreferencesUndoError {}

#[cfg(test)]
mod tests;
