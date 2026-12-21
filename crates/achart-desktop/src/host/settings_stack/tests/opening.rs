use std::fs;

use achart_abi::{Settings, SettingsCodec};
use achart_core::{HistoryDropped, Series};
use achart_host::settings_schema::{Rename, Step};
use achart_series::Line;

use crate::host::SeriesKind;
use crate::host::tests::host;
use crate::tests::empty_folder;

const LINE: &str = "test.line";

fn line(settings: &Settings) -> Series {
    Series {
        kind: LINE.into(),
        settings_version: Some(1),
        settings: settings.encode().unwrap(),
        inputs: Vec::new(),
        owner: None,
        placements: Vec::new(),
    }
}

#[test]
fn opening_upgrades_the_series_and_drops_undo_with_the_old_version() {
    let folder = empty_folder("open-series-upgrade");
    let mut host = host(&folder.join("stores"));
    host.add_native_series(LINE, || Box::new(Line)).unwrap();
    let old = |source: &str| line(&Settings::new().with("source", source));
    let id = host.graph_mut().add_series(old("low")).unwrap();
    host.graph_mut().set_series(id, old("high")).unwrap();
    host.save_workspace(&folder, &[]).unwrap();

    let SeriesKind::Native { schema, .. } = host.series_kinds.get_mut(LINE).unwrap() else {
        panic!("expected a native line");
    };
    schema.version = 2;
    schema.steps.push(Step {
        to: 2,
        renames: vec![Rename {
            old: "source".into(),
            new: "column".into(),
        }],
        transforms: vec![],
        resets: vec![],
    });
    let opened = host.open_workspace(&folder).unwrap();
    assert_eq!(opened.rewritten_series, [id]);
    let series = host.graph().series(id).unwrap();
    assert_eq!(series.settings_version, Some(2));
    assert_eq!(
        Settings::decode(&series.settings).unwrap(),
        Line::SETTINGS.defaults().with("column", "high")
    );
    assert_eq!(
        opened.history_dropped,
        Some(HistoryDropped::SettingsVersion {
            kind: LINE.into(),
            saved: 1,
            installed: 2,
        })
    );
    assert!(!host.graph().can_undo());
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn opening_keeps_unknown_series_and_redo_at_the_installed_version() {
    let folder = empty_folder("open-series-redo");
    let mut host = host(&folder.join("stores"));
    host.add_native_series(LINE, || Box::new(Line)).unwrap();
    for series in [
        Series {
            kind: "missing.line".into(),
            settings_version: Some(5),
            ..line(&Settings::new().with("source", "low"))
        },
        Series {
            settings_version: None,
            ..line(&Settings::new().with("source", "high"))
        },
    ] {
        let id = host.graph_mut().add_series(series.clone()).unwrap();
        host.graph_mut()
            .set_series(
                id,
                Series {
                    settings: Settings::new().with("source", "open").encode().unwrap(),
                    ..series
                },
            )
            .unwrap();
    }
    let current = line(&Line::SETTINGS.defaults().with("column", "open"));
    let id = host.graph_mut().add_series(current.clone()).unwrap();
    assert!(host.undo().unwrap().is_step());
    let saved = host.graph().save();
    host.save_workspace(&folder, &[]).unwrap();

    let opened = host.open_workspace(&folder).unwrap();
    assert!(opened.rewritten_series.is_empty());
    assert_eq!(opened.history_dropped, None);
    assert_eq!(host.graph().save().series, saved.series);
    assert!(host.redo().unwrap().is_step());
    assert_eq!(host.graph().series(id), Some(&current));
    fs::remove_dir_all(folder).unwrap();
}
