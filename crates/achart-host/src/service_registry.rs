//! Which plugin provides each service another plugin needs (ADR 0046).

use achart_abi::Services;
use achart_abi::services::{Needed, Version, VersionRange};
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

/// The services of the installed plugins, by plugin id, and the provider each need resolves to.
///
/// A need resolves to the highest version of the service that its range takes, among every
/// installed plugin but the one that needs it. Two plugins with the same version are told apart
/// by id, the first in byte order winning, so the choice doesn't depend on the order the app
/// installed them in.
#[derive(Clone, Debug, Default)]
pub(crate) struct ServiceRegistry {
    plugins: BTreeMap<String, Services>,
}

/// A plugin that provides a service, and the version it provides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Provider {
    /// The plugin's id.
    pub plugin: String,
    /// The version of the service's contract it implements.
    pub version: Version,
}

/// A need of an installed plugin that no installed plugin meets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnmetNeed {
    /// The id of the plugin that needs the service.
    pub plugin: String,
    /// The service it needs, and the versions it takes.
    pub need: Needed,
    /// Why no plugin meets it.
    pub problem: NeedProblem,
}

/// Why no plugin meets a need.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NeedProblem {
    /// No installed plugin provides the service.
    Missing,
    /// Plugins provide the service, but none in a version the range takes. They are listed in
    /// id order.
    Incompatible {
        /// The plugins that provide it, with their versions.
        offered: Vec<Provider>,
    },
}

/// A plugin whose need resolves to the plugin the app asked about, from
/// [`Bus::dependents`](crate::Bus::dependents).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dependent {
    /// The id of the plugin that needs the service.
    pub plugin: String,
    /// The service it needs, and the versions it takes.
    pub need: Needed,
    /// The provider its need would resolve to without the plugin asked about, or `None` if the
    /// need would be unmet.
    pub fallback: Option<Provider>,
}

impl ServiceRegistry {
    /// Records the services of `plugin`, in place of those it had.
    pub(crate) fn install(&mut self, plugin: &str, services: Services) {
        self.plugins.insert(plugin.into(), services);
    }

    /// Forgets the services of `plugin`.
    pub(crate) fn remove(&mut self, plugin: &str) {
        self.plugins.remove(plugin);
    }

    /// The provider `need` of `plugin` resolves to, leaving out `plugin` itself and `without`.
    ///
    /// # Errors
    ///
    /// Why no plugin meets the need.
    pub(crate) fn resolve(
        &self,
        plugin: &str,
        need: &Needed,
        without: Option<&str>,
    ) -> Result<Provider, NeedProblem> {
        let offered: Vec<Provider> = self
            .providers(&need.name)
            .into_iter()
            .filter(|provider| {
                provider.plugin != plugin && Some(provider.plugin.as_str()) != without
            })
            .collect();
        if offered.is_empty() {
            return Err(NeedProblem::Missing);
        }
        highest_in(&need.range, &offered).ok_or(NeedProblem::Incompatible { offered })
    }

    /// Every installed plugin that provides `service`, in id order.
    pub(crate) fn providers(&self, service: &str) -> Vec<Provider> {
        self.plugins
            .iter()
            .filter_map(|(id, services)| {
                Some(Provider {
                    plugin: id.clone(),
                    version: services.provided(service)?,
                })
            })
            .collect()
    }

    /// The needs of the installed plugins that no installed plugin meets, by plugin id and then
    /// in the order each plugin lists them.
    pub(crate) fn unmet_needs(&self) -> Vec<UnmetNeed> {
        self.plugins
            .keys()
            .flat_map(|plugin| self.unmet_needs_of(plugin))
            .collect()
    }

    /// The needs of `plugin` that no installed plugin meets, in the order it lists them.
    pub(crate) fn unmet_needs_of(&self, plugin: &str) -> Vec<UnmetNeed> {
        let Some(services) = self.plugins.get(plugin) else {
            return Vec::new();
        };
        services
            .needs
            .iter()
            .filter_map(|need| {
                let problem = self.resolve(plugin, need, None).err()?;
                Some(UnmetNeed {
                    plugin: plugin.into(),
                    need: need.clone(),
                    problem,
                })
            })
            .collect()
    }

    /// The needs of other plugins that resolve to `provider`, by plugin id and then in the
    /// order each plugin lists them, with what each would resolve to without it.
    pub(crate) fn dependents(&self, provider: &str) -> Vec<Dependent> {
        let mut dependents = Vec::new();
        for (plugin, services) in &self.plugins {
            for need in &services.needs {
                let resolved = self.resolve(plugin, need, None);
                if resolved.is_ok_and(|resolved| resolved.plugin == provider) {
                    dependents.push(Dependent {
                        plugin: plugin.clone(),
                        need: need.clone(),
                        fallback: self.resolve(plugin, need, Some(provider)).ok(),
                    });
                }
            }
        }
        dependents
    }
}

/// The provider in `offered` with the highest version `range` takes, the first of them if
/// several have it.
fn highest_in(range: &VersionRange, offered: &[Provider]) -> Option<Provider> {
    let mut best: Option<&Provider> = None;
    for provider in offered
        .iter()
        .filter(|provider| range.contains(provider.version))
    {
        if best.is_none_or(|best| provider.version > best.version) {
            best = Some(provider);
        }
    }
    best.cloned()
}

impl fmt::Display for UnmetNeed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            plugin,
            need,
            problem,
        } = self;
        write!(f, "`{plugin}` needs `{}` {}, ", need.name, need.range)?;
        match problem {
            NeedProblem::Missing => f.write_str("which no installed plugin provides"),
            NeedProblem::Incompatible { offered } => {
                f.write_str("but the installed plugins provide only ")?;
                for (index, provider) in offered.iter().enumerate() {
                    if index > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{} in `{}`", provider.version, provider.plugin)?;
                }
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests;
