//! Resolves a node's settings from its schema's defaults and ordered layers, migrates a layer
//! written for an older settings version, and checks saved node descriptions against their saved
//! layers (ADR 0062).

use achart_abi::settings_schema::Problem;
use achart_abi::{DecodeError, Setting, Settings, SettingsCodec, SettingsSchema};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;

mod check;
mod migrate;

pub use check::{
    DescriptionMismatch, FieldDiff, FieldDiffKind, LayerWarning, PresetId, SettingsDiff,
    check_description, check_saved_descriptions,
};
pub use migrate::{DropReason, Dropped, Migration, migrate, migrate_for};

/// The most bytes a layer's values may take. A larger layer isn't decoded, and resolves as if it
/// weren't there.
///
/// The limit bounds how many values a layer has, and how long their names and strs are. The
/// work and memory each layer then takes grow with that count times its logarithm, plus the
/// schema's fields and steps, which [`SettingsSchema::decode`] limits: [`migrate`] looks
/// each rename, transform and reset up by name, and the resolver looks each value's field up
/// by name.
pub const MAX_LAYER_BYTES: usize = 64 * 1024;

/// One layer of a stack, as the graph or a file holds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layer<'a> {
    /// The name the host gives the layer, such as "Your defaults" or "This chart, BTC".
    pub name: &'a str,
    /// The settings version the values were written for.
    pub version: u32,
    /// The values, the bytes of a [`Settings`] that may hold any of the schema's fields or none.
    pub values: &'a [u8],
}

/// Settings resolved from a stack: every field of the schema, with where each value came from
/// and what was skipped.
#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    /// A value for every field of the schema and nothing else. They always pass
    /// [`check_settings`](crate::check_settings) once encoded with [`Settings::encode`].
    pub settings: Settings,
    /// What was skipped or dropped, layer by layer from the bottom: for each, first how it was
    /// read, then the values that don't fit in the schema's order, then the names the schema
    /// doesn't have in byte order.
    pub warnings: Vec<Warning>,
    layers: Vec<ReadLayer>,
    /// The layers holding a value that fits each field, topmost first. A field no layer sets
    /// isn't here.
    setters: BTreeMap<String, Vec<usize>>,
    /// The plugin id whose own tokens `{plugin/<plugin>/<token>}` were accepted, if any.
    plugin: Option<String>,
}

/// Where a resolved value came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The schema's default.
    Base,
    /// The layer at this index of the stack, from 0 at the bottom.
    Layer(usize),
}

/// A layer as the resolver read it.
#[derive(Clone, Debug, PartialEq)]
pub struct ReadLayer {
    /// The layer's name.
    pub name: String,
    /// What the resolver did with its values.
    pub values: LayerValues,
}

/// What the resolver did with a layer's values.
#[derive(Clone, Debug, PartialEq)]
pub enum LayerValues {
    /// It applied these values, migrated to the schema's settings version. A value that doesn't
    /// fit its field, or that the schema doesn't have, is here but was skipped.
    Applied(Settings),
    /// The layer was written for this settings version, newer than the schema's, so it was kept
    /// whole and not applied. A form can't edit it.
    Newer(u32),
    /// The bytes are too large or don't decode, so the layer wasn't applied.
    Unreadable,
}

/// Something the resolver skipped or dropped in one layer.
#[derive(Clone, Debug, PartialEq)]
pub struct Warning {
    /// The layer's index in the stack.
    pub layer: usize,
    /// What it skipped or dropped.
    pub kind: WarningKind,
}

/// What the resolver skipped or dropped.
#[derive(Clone, Debug, PartialEq)]
pub enum WarningKind {
    /// The layer's values take more than [`MAX_LAYER_BYTES`], so the layer wasn't applied.
    TooLarge {
        /// How many bytes they take.
        len: usize,
    },
    /// The layer's values don't decode as [`Settings`], so the layer wasn't applied.
    Malformed(DecodeError),
    /// The layer was written for this newer settings version, so it wasn't applied.
    Newer(u32),
    /// Migrating the layer from an older settings version dropped a value.
    Dropped(Dropped),
    /// The layer's value for a field doesn't fit it, so the field took its next value down. The
    /// value stays in the layer.
    DoesNotFit {
        /// The field's name.
        field: String,
        /// What is wrong with the value.
        problem: Problem,
    },
    /// The layer sets a name the schema doesn't have. The value stays in the layer.
    Unknown {
        /// The setting's name.
        name: String,
    },
}

impl Resolved {
    /// Where the value of `field` came from: the topmost layer holding a value that fits it, or
    /// the base. A name the schema doesn't have comes from the base too.
    #[must_use]
    pub fn source(&self, field: &str) -> Source {
        self.setters(field)
            .first()
            .map_or(Source::Base, |layer| Source::Layer(*layer))
    }

    /// Every layer holding a value that fits `field`, topmost first, so an inspector can show
    /// "set on this chart, 21 in the workspace, default 14".
    #[must_use]
    pub fn setters(&self, field: &str) -> &[usize] {
        self.setters.get(field).map_or(&[], Vec::as_slice)
    }

    /// The layer at `index`, as the resolver read it.
    #[must_use]
    pub fn layer(&self, index: usize) -> Option<&ReadLayer> {
        self.layers.get(index)
    }

    /// The layers, from the bottom, as the resolver read them.
    #[must_use]
    pub fn layers(&self) -> &[ReadLayer] {
        &self.layers
    }

    /// The plugin id whose own tokens `{plugin/<plugin>/<token>}` were accepted, if any.
    #[must_use]
    pub fn plugin(&self) -> Option<&str> {
        self.plugin.as_deref()
    }
}

/// Resolves `schema`'s settings from its defaults and `layers`, ordered from the bottom.
///
/// For each field, the topmost layer holding a value that fits wins, and the field's default
/// fills it if none does. A layer from an older settings version is migrated first
/// ([`migrate`]); one from a newer version, or one whose bytes are too large or don't decode,
/// isn't applied. Each value skipped or dropped is a warning.
///
/// Plugin tokens `{plugin/<plugin>/<token>}` aren't accepted without a plugin id; use
/// [`resolve_for`] when resolving layers for a plugin.
#[must_use]
pub fn resolve(schema: &SettingsSchema, layers: &[Layer<'_>]) -> Resolved {
    resolve_for(schema, layers, None)
}

/// As [`resolve`], accepting `plugin`'s own tokens `{plugin/<plugin>/<token>}` in colour and
/// line-style fields when `plugin` is `Some`.
#[must_use]
pub fn resolve_for(
    schema: &SettingsSchema,
    layers: &[Layer<'_>],
    plugin: Option<&str>,
) -> Resolved {
    let mut warnings = Vec::new();
    let read: Vec<ReadLayer> = layers
        .iter()
        .enumerate()
        .map(|(index, layer)| read_layer(schema, index, layer, plugin, &mut warnings))
        .collect();
    let mut setters = BTreeMap::new();
    let settings = schema.fields().fold(Settings::new(), |settings, field| {
        let fitting: Vec<usize> = read
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, layer)| {
                applied(layer)
                    .and_then(|values| values.get(&field.name))
                    .is_some_and(|value| field.check_for(Some(value), plugin).is_ok())
            })
            .map(|(index, _)| index)
            .collect();
        let value = fitting
            .first()
            .and_then(|index| read.get(*index))
            .and_then(applied)
            .and_then(|values| values.get(&field.name))
            .cloned()
            .unwrap_or_else(|| field.default_value());
        if !fitting.is_empty() {
            setters.insert(field.name.clone(), fitting);
        }
        settings.with(field.name.as_str(), value)
    });
    Resolved {
        settings,
        warnings,
        layers: read,
        setters,
        plugin: plugin.map(String::from),
    }
}

/// The values the resolver applies from `layer`, if it applies any.
fn applied(layer: &ReadLayer) -> Option<&Settings> {
    match &layer.values {
        LayerValues::Applied(values) => Some(values),
        LayerValues::Newer(_) | LayerValues::Unreadable => None,
    }
}

/// Decodes and migrates one layer, and adds its warnings.
fn read_layer(
    schema: &SettingsSchema,
    index: usize,
    layer: &Layer<'_>,
    plugin: Option<&str>,
    warnings: &mut Vec<Warning>,
) -> ReadLayer {
    let mut warn = |kind| warnings.push(Warning { layer: index, kind });
    let values = match decode(layer.values) {
        Err(kind) => {
            warn(kind);
            LayerValues::Unreadable
        }
        Ok(decoded) => match migrate_for(schema, layer.version, decoded, plugin) {
            Migration::Newer => {
                warn(WarningKind::Newer(layer.version));
                LayerValues::Newer(layer.version)
            }
            Migration::Current { values, dropped } => {
                for dropped in dropped {
                    warn(WarningKind::Dropped(dropped));
                }
                skipped(schema, &values, plugin).for_each(&mut warn);
                LayerValues::Applied(values)
            }
        },
    };
    ReadLayer {
        name: layer.name.into(),
        values,
    }
}

/// The layer's values decoded, if they take at most [`MAX_LAYER_BYTES`] and decode.
fn decode(bytes: &[u8]) -> Result<Settings, WarningKind> {
    if bytes.len() > MAX_LAYER_BYTES {
        return Err(WarningKind::TooLarge { len: bytes.len() });
    }
    Settings::decode(bytes).map_err(WarningKind::Malformed)
}

/// The values the resolver skips in a layer: those that don't fit their field in the schema's
/// order, then the names the schema doesn't have.
fn skipped<'a>(
    schema: &'a SettingsSchema,
    values: &'a Settings,
    plugin: Option<&'a str>,
) -> impl Iterator<Item = WarningKind> + 'a {
    let unfit = schema.fields().filter_map(move |field| {
        let value: &Setting = values.get(&field.name)?;
        let problem = field.check_for(Some(value), plugin).err()?;
        Some(WarningKind::DoesNotFit {
            field: field.name.clone(),
            problem,
        })
    });
    let names: BTreeSet<&str> = schema.fields().map(|field| field.name.as_str()).collect();
    let unknown = values
        .iter()
        .filter(move |(name, _)| !names.contains(name))
        .map(|(name, _)| WarningKind::Unknown { name: name.into() });
    unfit.chain(unknown)
}

#[cfg(test)]
mod tests;
