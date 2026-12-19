//! Runs a source's catalog outside the graph, and checks the entries it lists (ADR 0067).

use achart_abi::catalog::Entry;
use achart_abi::manifest::Permission;
use achart_abi::settings_schema::{GroupRole, Problem};
use achart_abi::{
    Response, Settings, SettingsSchema, encode_init, encode_init_catalog, encode_update,
};
use achart_core::{Context, Licence, NodeError, Rng, Timestamp};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::node::{exchange, node_error};
use crate::{NodeLink, Plugin};

/// A source's catalog: an instance of the plugin outside the graph that lists and searches what
/// the source can load, by serving the `source.catalog` contract to the app (ADR 0067).
///
/// The app makes the plugin's services with
/// [`HostServices::for_catalog`](crate::HostServices::for_catalog), so that its serve calls take
/// the requests the app sends with [`Bus::call_catalog`](crate::Bus::call_catalog) and no
/// plugin's call. [`open`](Self::open) checks that the plugin is a source and builds the
/// catalog, and [`update`](Self::update) runs it when its link
/// [`has_results`](NodeLink::has_results): a request, or the result of one of its host calls.
/// Nothing of it reaches the graph or the journal.
///
/// A catalog that traps, runs out of fuel or fails an update fails the requests it hasn't
/// answered and stops serving, and every later update fails with the same error. The app drops
/// it and opens it again the next time its picker opens.
#[derive(Debug)]
pub struct PluginCatalog<P> {
    plugin: P,
    /// Fuel for each request.
    fuel: u64,
    link: NodeLink,
    rng: Rng,
    /// Whether the catalog has had an update, so the next isn't its first.
    updated: bool,
    /// Why the catalog failed, if it did.
    failed: Option<NodeError>,
}

impl<P: Plugin> PluginCatalog<P> {
    /// Checks that `plugin` is a source and builds its catalog with `settings`, giving each
    /// request `fuel`. The catalog's updates draw from a generator seeded with `seed`. `link`
    /// is the link of the plugin's services, which must be a catalog's.
    ///
    /// A catalog's answers carry no licence, so the host opens one only for a source: it sends
    /// the plugin Init with `settings` first, and refuses a plugin whose node has inputs, since
    /// that node reads rows of the graph. During that Init the services refuse every call except
    /// a log or a forget, so the check sends nothing out of the app. Then it sends `InitCatalog`
    /// with the same settings, with no orders grant, and the plugin answers with no ports.
    ///
    /// The plugin can tell the check from a node's Init, such as by its refused calls, and
    /// answer it with ports it wouldn't have otherwise. The check doesn't stop such a plugin:
    /// what keeps rows out of a catalog is that the instance has no ports and that its services
    /// refuse every bus call that could bring rows in (see
    /// [`HostServices`](crate::HostServices)).
    ///
    /// # Errors
    ///
    /// That the link isn't a catalog's, that the plugin's node has inputs, the plugin's own
    /// error if it refuses either request, as one without a catalog refuses `InitCatalog`, why
    /// a request failed (a trap, a limit, or a response that breaks the ABI), or that the
    /// catalog has ports.
    pub fn open(
        mut plugin: P,
        settings: &[u8],
        fuel: u64,
        seed: u64,
        link: NodeLink,
    ) -> Result<Self, NodeError> {
        if !link.is_catalog() {
            return Err(NodeError {
                message: "a catalog's services come from HostServices::for_catalog".into(),
            });
        }
        let init = encode_init(settings, None).map_err(|error| node_error(&error))?;
        link.set_probing(true);
        let (probed, _spent) = exchange(&mut plugin, fuel, &init);
        link.set_probing(false);
        match probed? {
            Response::Ports { inputs, .. } if inputs.is_empty() => {}
            Response::Ports { .. } => {
                return Err(NodeError {
                    message: "only a source has a catalog, and the plugin's node has inputs".into(),
                });
            }
            Response::Error(message) => return Err(NodeError { message }),
            Response::Changes { .. }
            | Response::Outputs(_)
            | Response::Created(_)
            | Response::Dragged(_)
            | Response::Drawn(_)
            | Response::Bound(_)
            | Response::Fed
            | Response::SeriesDrawn(_) => return Err(wrong_answer("Init", "its ports")),
        }
        let request = encode_init_catalog(settings).map_err(|error| node_error(&error))?;
        let read_licence = link.read_licence();
        // A catalog reads no rows, so it may send what it holds anywhere.
        read_licence.set(Some(Licence::default()));
        let (response, _spent) = exchange(&mut plugin, fuel, &request);
        read_licence.set(None);
        match response? {
            Response::Ports { inputs, outputs } if inputs.is_empty() && outputs.is_empty() => {
                Ok(Self {
                    plugin,
                    fuel,
                    link,
                    rng: Rng::new(seed),
                    updated: false,
                    failed: None,
                })
            }
            Response::Ports { .. } => Err(NodeError {
                message: "a catalog has no ports, but the plugin declared some".into(),
            }),
            Response::Error(message) => Err(NodeError { message }),
            Response::Changes { .. }
            | Response::Outputs(_)
            | Response::Created(_)
            | Response::Dragged(_)
            | Response::Drawn(_)
            | Response::Bound(_)
            | Response::Fed
            | Response::SeriesDrawn(_) => Err(wrong_answer("InitCatalog", "no ports")),
        }
    }

    /// Whether a request or the result of a host call waits for the catalog, so the app should
    /// [`update`](Self::update) it. A catalog that failed waits for nothing.
    #[must_use]
    pub fn has_work(&self) -> bool {
        self.failed.is_none() && self.link.has_results()
    }

    /// Runs the catalog with what waits for it, at `now`, the time the host steps it at. The
    /// update carries no inputs, the results of its host calls and the requests to it, and
    /// lends it a licence that allows everything, since it has read no rows.
    ///
    /// # Errors
    ///
    /// Why the update failed: a trap, a limit, the plugin's own error, or an answer other than
    /// changes for no outputs. The catalog then fails the requests it hasn't answered with
    /// that, and every later update fails with it too.
    pub fn update(&mut self, now: Timestamp) -> Result<(), NodeError> {
        if let Some(failed) = &self.failed {
            return Err(failed.clone());
        }
        let outcome = self.run(now);
        if let Err(error) = &outcome {
            self.link
                .inbox()
                .fail_all(&format!("the catalog failed: {}", error.message));
            self.failed = Some(error.clone());
        }
        outcome
    }

    /// The permissions whose absence made the host refuse a call of the catalog since the app's
    /// latest request reached it, each once, in the order of first refusal (ADR 0067). Each is
    /// as narrow as the call needed, such as `net` with the one host it tried to reach.
    ///
    /// A [`Problem::Denied`](achart_abi::catalog::Problem::Denied) answer is only the plugin's
    /// claim, so the app offers to review the plugin's grants only when this list isn't empty,
    /// and names the permissions in it. Calls refused for other reasons, such as a bus call no
    /// catalog may make, aren't listed, since no grant would allow them. Refusals during
    /// `InitCatalog` stay listed until the first request arrives and clears them. The list holds
    /// at most 16.
    #[must_use]
    pub fn refused_permissions(&self) -> Vec<Permission> {
        self.link.inbox().refused_permissions()
    }

    /// The link of the catalog's services.
    #[must_use]
    pub fn link(&self) -> &NodeLink {
        &self.link
    }

    fn run(&mut self, now: Timestamp) -> Result<(), NodeError> {
        let results = self.link.take_results();
        let mut context = Context::new(now, &mut self.rng, !self.updated);
        let request =
            encode_update(&mut context, &[], &results).map_err(|error| node_error(&error))?;
        let read_licence = self.link.read_licence();
        read_licence.set(Some(Licence::default()));
        let (response, _spent) = {
            let _step = self.link.enter_step(now);
            exchange(&mut self.plugin, self.fuel, &request)
        };
        read_licence.set(None);
        match response? {
            Response::Changes { outputs, rng, .. } if outputs.is_empty() => {
                self.rng = rng;
                self.updated = true;
                Ok(())
            }
            Response::Changes { .. } => Err(NodeError {
                message: "a catalog has no outputs, but the plugin answered with changes".into(),
            }),
            Response::Error(message) => Err(NodeError { message }),
            Response::Ports { .. }
            | Response::Outputs(_)
            | Response::Created(_)
            | Response::Dragged(_)
            | Response::Drawn(_)
            | Response::Bound(_)
            | Response::Fed
            | Response::SeriesDrawn(_) => Err(wrong_answer("Update", "changes")),
        }
    }
}

fn wrong_answer(request: &str, expected: &str) -> NodeError {
    NodeError {
        message: format!("the plugin answered {request} with something other than {expected}"),
    }
}

/// Why a catalog's entry can't be opened: values that don't fit the plugin's settings schema
/// (ADR 0067). The app shows such an entry as one it can't open, with this.
#[derive(Clone, Debug, PartialEq)]
pub struct InvalidEntry {
    /// Each value that doesn't fit: the entry's, then each timeframe's in order. At least one.
    pub invalid: Vec<InvalidValue>,
}

/// A value of an entry, or an input value, that doesn't fit the plugin's settings schema.
#[derive(Clone, Debug, PartialEq)]
pub struct InvalidValue {
    /// The setting's name.
    pub name: String,
    /// What is wrong with it.
    pub problem: ValueProblem,
}

/// What is wrong with a value of an entry or an input value.
#[derive(Clone, Debug, PartialEq)]
pub enum ValueProblem {
    /// It doesn't fit its field, or the schema has no field of its name.
    Invalid(Problem),
    /// Its field only changes how the node looks, which the theme decides, so a catalog or the
    /// palette may not set it (ADR 0062, ADR 0075).
    NotAnInput,
}

/// Checks `entry`'s values, and each of its timeframes', against `schema`: each names a field
/// the schema has, in a group of inputs, and fits it. An entry need not set every field, since
/// its values go into one layer of the node's settings stack (ADR 0062).
///
/// Plugin tokens `{plugin/<plugin>/<token>}` aren't accepted without a plugin id; use
/// [`check_entry_for`] when checking entries for a plugin.
///
/// # Errors
///
/// [`InvalidEntry`], listing every value that doesn't fit.
pub fn check_entry(schema: &SettingsSchema, entry: &Entry) -> Result<(), InvalidEntry> {
    check_entry_for(schema, entry, None)
}

/// As [`check_entry`], accepting `plugin`'s own tokens `{plugin/<plugin>/<token>}` in colour and
/// line-style fields when `plugin` is `Some`.
///
/// # Errors
///
/// As [`check_entry`].
pub fn check_entry_for(
    schema: &SettingsSchema,
    entry: &Entry,
    plugin: Option<&str>,
) -> Result<(), InvalidEntry> {
    let timeframes = entry.timeframes.iter().map(|timeframe| &timeframe.settings);
    let invalid: Vec<InvalidValue> = core::iter::once(&entry.settings)
        .chain(timeframes)
        .flat_map(|settings| check_values(schema, settings, plugin))
        .collect();
    if invalid.is_empty() {
        Ok(())
    } else {
        Err(InvalidEntry { invalid })
    }
}

/// Checks a node's input values against `schema` as [`check_entry_for`] checks an entry's: each
/// names a field the schema has, in a group of inputs, and fits it. The palette's Add gives such
/// values (ADR 0075). Returns every value that doesn't fit, so an empty list means all of them
/// do.
#[must_use]
pub fn check_input_values(
    schema: &SettingsSchema,
    values: &Settings,
    plugin: Option<&str>,
) -> Vec<InvalidValue> {
    check_values(schema, values, plugin)
}

fn check_values(
    schema: &SettingsSchema,
    settings: &Settings,
    plugin: Option<&str>,
) -> Vec<InvalidValue> {
    settings
        .iter()
        .filter_map(|(name, value)| {
            let field = schema.groups.iter().find_map(|group| {
                let field = group.fields.iter().find(|field| field.name == name)?;
                Some((group.role, field))
            });
            let problem = match field {
                None => ValueProblem::Invalid(Problem::Unknown),
                Some((role, field)) => match (field.check_for(Some(value), plugin), role) {
                    (Err(problem), _) => ValueProblem::Invalid(problem),
                    (Ok(()), GroupRole::Style) => ValueProblem::NotAnInput,
                    (Ok(()), GroupRole::Inputs) => return None,
                },
            };
            Some(InvalidValue {
                name: name.into(),
                problem,
            })
        })
        .collect()
}

impl fmt::Display for InvalidEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut separator = "";
        for value in &self.invalid {
            write!(f, "{separator}{value}")?;
            separator = "; ";
        }
        Ok(())
    }
}

impl core::error::Error for InvalidEntry {}

impl fmt::Display for InvalidValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.problem {
            ValueProblem::Invalid(problem) => write!(f, "the setting `{}` {problem}", self.name),
            ValueProblem::NotAnInput => write!(
                f,
                "the setting `{}` sets how the node looks, which a catalog may not",
                self.name
            ),
        }
    }
}

#[cfg(test)]
mod tests;
