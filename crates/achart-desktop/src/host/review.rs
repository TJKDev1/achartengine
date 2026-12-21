//! Reviewing the plugin named by a palette trust row (ADR 0075).

use achart_host::ModuleDigest;
use achart_host::manifest::Permission;

use super::{Host, Regranted};
use crate::{
    Approval, Decision, InstallError, InstalledPlugin, PaletteAction, PermissionPrompt,
    PluginFolder,
};

/// The permission prompt for one trust row and the install it reviews.
#[derive(Debug)]
pub struct PaletteReview {
    /// Draw this over the palette and give it input until the user decides.
    pub prompt: PermissionPrompt,
    folder: PluginFolder,
    installed: InstalledPlugin,
    running: Option<Vec<Permission>>,
}

/// What the app should report after a palette review.
#[derive(Debug, PartialEq, Eq)]
pub enum ReviewOutcome {
    /// The user cancelled or left the grants as they were.
    Unchanged,
    /// The plugin runs with the new grants. Check [`Regranted`] for removed nodes and failed
    /// restarts. Refresh a restarted catalog from its first page.
    Applied(Regranted),
    /// The reviewed module isn't running. Show "Restart to apply".
    RestartRequired,
    /// The install or grants changed, or a load is pending. Ask the user to review again.
    Stale,
}

impl ReviewOutcome {
    /// Feedback for the app to show when the user needs to restart or review again.
    #[must_use]
    pub fn notice(&self) -> Option<&'static str> {
        match self {
            Self::RestartRequired => Some("Restart to apply"),
            Self::Stale => Some("Plugin changed. Review permissions again."),
            Self::Unchanged | Self::Applied(_) => None,
        }
    }
}

impl PaletteReview {
    /// Opens a trust row's review with the running module's choices, or the installed
    /// module's saved choices if it isn't running. The app supplies its own bundled list
    /// through `is_bundled`, as it does when marking the palette's providers.
    ///
    /// Returns `None` for a bundled plugin or any other action.
    ///
    /// # Errors
    ///
    /// [`InstallError::NotInstalled`] if the plugin is gone, or the error reading its files.
    pub fn open(
        host: &Host,
        folder: &PluginFolder,
        action: &PaletteAction,
        is_bundled: impl FnOnce(&str) -> bool,
    ) -> Result<Option<Self>, InstallError> {
        let PaletteAction::ReviewPlugin { plugin } = action else {
            return Ok(None);
        };
        if is_bundled(plugin) {
            return Ok(None);
        }
        let installed = folder
            .plugin(plugin)?
            .ok_or_else(|| InstallError::NotInstalled(plugin.clone()))?;
        let saved = installed.approval.as_ref();
        let running = running_approval(host, &installed);
        let approved = running
            .or_else(|| saved.map(|approval| approval.approved.as_slice()))
            .unwrap_or_default();
        // An install with no approval runs with nothing. The install prompt's first-time
        // defaults would start with permissions checked that the plugin doesn't have.
        let choices = Approval {
            asked: installed.file.manifest().permissions.clone(),
            approved: approved.to_vec(),
        };
        let prompt = PermissionPrompt::review_from(&installed.file, Some(&choices))
            .with_trust_mark(host.trust_mark().cloned());
        Ok(Some(Self {
            prompt,
            folder: folder.clone(),
            installed,
            running: running.map(<[Permission]>::to_vec),
        }))
    }

    /// Saves an approved review and applies it to the same module at once (ADR 0079).
    /// Closing the prompt without approving leaves the plugin alone.
    ///
    /// # Errors
    ///
    /// An error reading the install or saving the approval leaves the running grants alone.
    pub fn finish(self, host: &mut Host) -> Result<ReviewOutcome, InstallError> {
        let Some(Decision::Approved(approval)) = self.prompt.decision() else {
            return Ok(ReviewOutcome::Unchanged);
        };
        let file = &self.installed.file;
        let manifest = file.manifest();
        let id = &manifest.id;
        let Some(current) = self.folder.plugin(id)? else {
            return Err(InstallError::NotInstalled(id.clone()));
        };
        // A pending load carries its own approval and would replace the user's decision.
        if host.is_compiling(id)
            || self.prompt.plugin() != id
            || current.file.wasm() != file.wasm()
            || current.approval != self.installed.approval
            || running_approval(host, &current) != self.running.as_deref()
        {
            return Ok(ReviewOutcome::Stale);
        }
        if current.approval.as_ref() != Some(approval) {
            self.folder.set_approval(file, approval)?;
        }
        let grants = approval.grants(manifest);
        if self.running.is_none() {
            return Ok(if current.grants() == grants {
                ReviewOutcome::Unchanged
            } else {
                ReviewOutcome::RestartRequired
            });
        }
        if host.grants(id).as_ref() == Some(&grants) {
            return Ok(ReviewOutcome::Unchanged);
        }
        Ok(match host.set_approval(id, &approval.approved) {
            Ok(restarted) => ReviewOutcome::Applied(restarted),
            Err(_) => ReviewOutcome::RestartRequired,
        })
    }
}

/// A plugin id can name a different module after an upgrade. Never transfer its grants.
fn running_approval<'a>(host: &'a Host, installed: &InstalledPlugin) -> Option<&'a [Permission]> {
    let file = &installed.file;
    let loaded = host.plugins.get(&file.manifest().id)?;
    (loaded.digest == ModuleDigest::of(file.wasm())).then_some(&loaded.approved)
}

#[cfg(test)]
mod tests;
