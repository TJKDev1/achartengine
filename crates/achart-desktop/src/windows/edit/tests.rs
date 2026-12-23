use achart_view::{Chart, ChartId, ChartLayout, ChartRange, PaneLayout};

use super::{TAG, decode, encode, is_windows};
use crate::WindowKey;

/// An edit of the windows as this crate wrote it. Saved histories keep these bytes: this version
/// must read them as long as it reads `TAG`.
const FROZEN: &[u8] = b"24:achart-desktop.layouts.1,1:5,227:{\n  \"chart\": 9,\n  \"viewport\": null,\n  \"panes\": [\n    {\n      \"id\": 0,\n      \"height\": 1.0,\n      \"axes\": [\n        {\n          \"id\": 1,\n          \"side\": \"right\",\n          \"y\": \"auto\"\n        }\n      ]\n    }\n  ],\n  \"link\": 2\n},1:6,4:null,";

fn single(id: u64) -> ChartLayout {
    ChartLayout::single(
        ChartId(id),
        Chart {
            range: ChartRange::All,
            panes: PaneLayout::default(),
            link: None,
        },
    )
}

#[test]
fn an_edit_reads_back_as_written() {
    let layouts = vec![(WindowKey(3), Some(single(7))), (WindowKey(12), None)];
    let bytes = encode(&layouts);
    assert!(
        bytes.starts_with(b"24:achart-desktop.layouts.1,1:3,"),
        "{bytes:?}"
    );
    assert!(is_windows(&bytes));
    assert_eq!(decode(&bytes), Some(layouts));
    assert_eq!(decode(&encode(&[])), Some(Vec::new()), "no window");
}

#[test]
fn bytes_that_arent_an_edit_of_the_windows_are_not_read() {
    let tagged = |rest: &[u8]| {
        let mut bytes = format!("{}:", TAG.len()).into_bytes();
        bytes.extend_from_slice(TAG);
        bytes.push(b',');
        bytes.extend_from_slice(rest);
        bytes
    };
    let cases: [(&[u8], &str); 4] = [
        (b"", "nothing"),
        (b"\x01\x02", "an app's bytes"),
        (b"3:abc,", "another tag"),
        (
            b"14:achart-desktop,",
            "a tag that is the prefix's start alone",
        ),
    ];
    for (bytes, case) in cases {
        assert!(!is_windows(bytes), "{case}");
        assert_eq!(decode(bytes), None, "{case}");
    }
    let later = b"24:achart-desktop.layouts.2,1:3,4:null,";
    assert!(is_windows(later), "a later version's edit is the windows'");
    assert_eq!(decode(later), None, "which this version doesn't read");
    let broken = [
        (tagged(b"1:3,"), "a key without a layout"),
        (tagged(b"1:x,4:null,"), "a key that isn't a number"),
        (tagged(b"1:3,1:{,"), "a layout that isn't JSON"),
        (tagged(b"1:3,9:null,"), "a length past the end"),
        (tagged(b"1:3,4:null;"), "no comma after it"),
        (tagged(b"1:3,x:null,"), "a length that isn't a number"),
        (tagged(b"1:3,4null,"), "no colon"),
        (tagged(b"1:\xff,4:null,"), "a key that isn't UTF-8"),
        (
            tagged(b"1:3,4:\xff\xff\xff\xff,"),
            "a layout that isn't UTF-8",
        ),
    ];
    for (bytes, case) in broken {
        assert!(is_windows(&bytes), "{case}: tagged");
        assert_eq!(decode(&bytes), None, "{case}");
    }
}

#[test]
fn a_frozen_edit_still_reads() {
    let chart = Chart {
        range: ChartRange::All,
        panes: PaneLayout::default(),
        link: Some(achart_view::LinkGroup(2)),
    };
    assert_eq!(
        decode(FROZEN),
        Some(vec![
            (WindowKey(5), Some(ChartLayout::single(ChartId(9), chart))),
            (WindowKey(6), None),
        ])
    );
}

#[test]
fn the_public_reader_names_the_windows_an_edit_lays_out() {
    // An app reads the windows through the public function without knowing the format (#473).
    assert_eq!(
        crate::layout_edit_windows(FROZEN),
        Some(vec![WindowKey(5), WindowKey(6)])
    );
    let written = encode(&[(WindowKey(12), None), (WindowKey(3), Some(single(7)))]);
    assert_eq!(
        crate::layout_edit_windows(&written),
        Some(vec![WindowKey(12), WindowKey(3)]),
        "in the order the edit names them"
    );
    assert_eq!(crate::layout_edit_windows(&encode(&[])), Some(Vec::new()));
    let cases: [(&[u8], &str); 4] = [
        (b"", "nothing"),
        (b"\x01\x02", "an app's bytes"),
        (
            b"24:achart-desktop.layouts.2,1:3,4:null,",
            "a later version's",
        ),
        (
            b"24:achart-desktop.layouts.1,1:3,",
            "a key without a layout",
        ),
    ];
    for (bytes, case) in cases {
        assert_eq!(crate::layout_edit_windows(bytes), None, "{case}");
    }
}
