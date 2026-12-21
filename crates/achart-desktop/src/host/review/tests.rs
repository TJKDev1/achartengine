use achart_draw::Color;
use achart_host::manifest::Permission;

use super::{PaletteReview, ReviewOutcome};
use crate::host::tests::host;
use crate::install::fixtures::{FEED_1, FEED_2, PLAIN, encoded, plugin};
use crate::tests::empty_folder;
use crate::{
    Approval, Host, InstallError, PaletteAction, PluginFolder, Purpose, Regranted, TrustMark,
};

fn action() -> PaletteAction {
    PaletteAction::ReviewPlugin {
        plugin: FEED_1.id.into(),
    }
}

fn setup(name: &str) -> (Host, PluginFolder) {
    let path = empty_folder(name);
    let folder = PluginFolder::new(path.join("plugins"));
    folder
        .install(&plugin(&encoded!(FEED_1)), &Approval::default())
        .unwrap();
    (host(&path), folder)
}

fn review(host: &Host, folder: &PluginFolder) -> PaletteReview {
    PaletteReview::open(host, folder, &action(), |_| false)
        .unwrap()
        .unwrap()
}

#[test]
fn the_row_reviews_only_the_named_install_with_its_running_grants() {
    let (mut host, folder) = setup("review-running");
    folder
        .install(&plugin(&encoded!(PLAIN)), &Approval::default())
        .unwrap();
    host.load_plugin(plugin(&encoded!(FEED_1)).wasm(), &[Permission::Storage])
        .unwrap();
    host.set_trust_mark(Some(TrustMark::new("◆", Color::rgb(20, 36, 92)).unwrap()));
    let mut row = review(&host, &folder);
    assert_eq!(row.prompt.plugin(), FEED_1.id);
    assert_eq!(row.prompt.purpose(), &Purpose::Review);
    assert_eq!(row.prompt.trust_mark(), host.trust_mark());
    assert_eq!(row.prompt.approval().approved, [Permission::Storage]);
    assert!(row.prompt.toggle(1));
    row.prompt.approve();
    let result = row.finish(&mut host).unwrap();
    assert_eq!(result, ReviewOutcome::Applied(Regranted::default()));
    assert_eq!(result.notice(), None);
    assert!(host.grants(FEED_1.id).unwrap().permissions().is_empty());
    assert_eq!(
        folder.approval(PLAIN.id).unwrap(),
        Some(Approval::default())
    );
    assert_eq!(
        folder.approval(FEED_1.id).unwrap().unwrap().asked,
        plugin(&encoded!(FEED_1)).manifest().permissions
    );
}

#[test]
fn only_an_installed_unbundled_plugin_has_a_review() {
    let (host, folder) = setup("review-bundled");
    assert!(
        PaletteReview::open(&host, &folder, &action(), |id| id == FEED_1.id)
            .unwrap()
            .is_none()
    );
    assert!(
        PaletteReview::open(&host, &folder, &PaletteAction::NoOp, |_| false)
            .unwrap()
            .is_none()
    );
    folder.remove_anyway(FEED_1.id).unwrap();
    assert!(
        matches!(PaletteReview::open(&host, &folder, &action(), |_| false), Err(InstallError::NotInstalled(id)) if id == FEED_1.id)
    );
}

#[test]
fn a_change_to_another_module_needs_a_restart() {
    let (mut host, folder) = setup("review-restart");
    host.load_plugin(plugin(&encoded!(FEED_2)).wasm(), &[])
        .unwrap();
    let mut row = review(&host, &folder);
    assert!(row.prompt.approval().approved.is_empty());
    assert!(row.prompt.toggle(1));
    row.prompt.approve();
    let outcome = row.finish(&mut host).unwrap();
    assert_eq!(outcome.notice(), Some("Restart to apply"));
    assert!(host.grants(FEED_1.id).unwrap().permissions().is_empty());
    let mut again = review(&host, &folder);
    assert_eq!(again.prompt.approval().approved, [Permission::Storage]);
    again.prompt.approve();
    assert_eq!(again.finish(&mut host).unwrap(), ReviewOutcome::Unchanged);
}

#[test]
fn cancelling_or_replacing_the_install_discards_the_choices() {
    let (mut host, folder) = setup("review-cancel");
    let mut row = review(&host, &folder);
    assert!(row.prompt.toggle(1));
    row.prompt.refuse();
    assert_eq!(row.finish(&mut host).unwrap(), ReviewOutcome::Unchanged);
    assert_eq!(
        folder.approval(FEED_1.id).unwrap(),
        Some(Approval::default())
    );
    let mut row = review(&host, &folder);
    assert!(row.prompt.toggle(1));
    row.prompt.approve();
    folder
        .install(&plugin(&encoded!(FEED_2)), &Approval::default())
        .unwrap();
    let outcome = row.finish(&mut host).unwrap();
    assert_eq!(outcome, ReviewOutcome::Stale);
    assert_eq!(
        outcome.notice(),
        Some("Plugin changed. Review permissions again.")
    );
    assert_eq!(
        folder.approval(FEED_1.id).unwrap(),
        Some(Approval::default())
    );
}

#[test]
fn a_pending_reload_would_restore_the_revoked_grant() {
    let (mut host, folder) = setup("review-reloading");
    let file = plugin(&encoded!(FEED_1));
    let approval = Approval {
        asked: file.manifest().permissions.clone(),
        approved: vec![Permission::Storage],
    };
    folder.set_approval(&file, &approval).unwrap();
    host.load_plugin(file.wasm(), &approval.approved).unwrap();
    let mut row = review(&host, &folder);
    assert!(row.prompt.toggle(1));
    row.prompt.approve();
    host.begin_reload(FEED_1.id, file.wasm().to_vec(), &approval)
        .unwrap();
    assert_eq!(row.finish(&mut host).unwrap(), ReviewOutcome::Stale);
    assert_eq!(folder.approval(FEED_1.id).unwrap(), Some(approval));
}

#[test]
fn a_review_cannot_restore_a_grant_revoked_while_the_prompt_was_open() {
    let (mut host, folder) = setup("review-running-change");
    host.load_plugin(plugin(&encoded!(FEED_1)).wasm(), &[Permission::Storage])
        .unwrap();
    let mut row = review(&host, &folder);
    host.set_approval(FEED_1.id, &[]).unwrap();
    row.prompt.approve();
    assert_eq!(row.finish(&mut host).unwrap(), ReviewOutcome::Stale);
    assert!(host.grants(FEED_1.id).unwrap().permissions().is_empty());
}

#[test]
fn a_concurrent_grant_change_or_removal_stops_the_save() {
    let (mut host, folder) = setup("review-stale-grants");
    let file = plugin(&encoded!(FEED_1));
    host.load_plugin(file.wasm(), &[]).unwrap();
    let mut row = review(&host, &folder);
    assert!(row.prompt.toggle(1));
    row.prompt.approve();
    let other = Approval {
        asked: file.manifest().permissions.clone(),
        approved: vec![],
    };
    folder.set_approval(&file, &other).unwrap();
    assert_eq!(row.finish(&mut host).unwrap(), ReviewOutcome::Stale);
    assert_eq!(folder.approval(FEED_1.id).unwrap(), Some(other));
    let mut row = review(&host, &folder);
    assert!(row.prompt.toggle(1));
    row.prompt.approve();
    folder.remove_anyway(FEED_1.id).unwrap();
    assert!(
        matches!(row.finish(&mut host), Err(InstallError::NotInstalled(id)) if id == FEED_1.id)
    );
    assert!(host.grants(FEED_1.id).unwrap().permissions().is_empty());
}
