use alloc::format;
use alloc::string::{String, ToString as _};
use core::fmt::Write as _;

use achart_core::{NodeId, Timestamp};

use super::*;

#[test]
fn row_id_storability_distinguishes_host_and_ephemeral_ids() {
    let storable = [
        RowId::app_command("view.reset"),
        RowId::plugin_command("achart.sma", "recalc"),
        RowId::catalog_entry("ex.bin", "BTCUSDT"),
        RowId::add_plugin("achart.rsi"),
        RowId::app_setting("crosshair"),
        RowId::node_setting(NodeId::from_index(4), "period"),
        RowId::workspace("/tmp/swing"),
    ];
    for id in &storable {
        assert!(id.is_storable(), "id `{id}` must be storable in history");
        assert_eq!(id.to_string(), id.as_str(), "Display matches as_str");
    }

    let non_storable = [
        RowId::provider("p.search", "r1"),
        RowId::provider_search("p.search"),
        RowId::provider_status("p.search"),
        RowId::trust("p.untrusted"),
        RowId::ask("p.ai"),
        RowId::intent("alert-btc"),
        RowId::plan_step(0),
        RowId::plan_run(),
        RowId(String::from("cmd:app:")),
        RowId(String::from("unknown:foo")),
    ];
    for id in &non_storable {
        assert!(!id.is_storable(), "id `{id}` must never be storable");
    }
}

#[test]
fn history_record_skips_sensitive_provider_and_disabled() {
    let mut history = History::new();
    assert!(history.is_enabled(), "new history starts enabled");
    assert!(history.is_empty(), "new history starts empty");

    let cmd = RowId::app_command("view.reset");
    let t1 = Timestamp(10_000_000_000);
    let t2 = Timestamp(20_000_000_000);

    assert!(
        history.record(&cmd, Sensitivity::Normal, t1),
        "normal row records"
    );
    assert!(
        !history.record(
            &RowId::app_command("broker.flatten"),
            Sensitivity::Sensitive,
            t1
        ),
        "sensitive skipped"
    );
    assert!(
        !history.record(&RowId::provider("p.s", "row1"), Sensitivity::Normal, t1),
        "provider skipped"
    );
    assert_eq!(
        history.len(),
        1,
        "only storable non-sensitive entry recorded"
    );
    assert!(
        !history.is_empty(),
        "non-empty history reports is_empty=false"
    );
    assert_eq!(
        history.get(&cmd),
        Some(HistoryEntry {
            id: cmd.clone(),
            count: 1,
            last_used: t1
        }),
        "first pick has count 1"
    );

    assert!(
        history.record(&cmd, Sensitivity::Normal, t2),
        "second pick updates entry"
    );
    assert_eq!(
        history.get(&cmd).expect("present").count,
        2,
        "count increments"
    );
    assert_eq!(
        history.get(&cmd).expect("present").last_used,
        t2,
        "last_used updates"
    );
}

#[test]
fn disabled_history_blocks_recording_and_zeroes_frecency() {
    let mut history = History::new();
    let cmd = RowId::app_command("view.reset");
    let t = Timestamp(20_000_000_000);
    assert!(
        history.record(&cmd, Sensitivity::Normal, t),
        "records while enabled"
    );
    history.set_enabled(false);
    assert!(!history.is_enabled(), "disabled flag applied");
    assert_eq!(history.frecency(&cmd, t), 0, "disabled gives zero frecency");
    assert!(
        !history.record(&RowId::app_command("other"), Sensitivity::Normal, t),
        "disabled skips record"
    );
    history.set_enabled(true);
    assert!(
        history.frecency(&cmd, t) > 0,
        "re-enabling restores frecency"
    );
    assert!(
        !History::disabled().is_enabled(),
        "History::disabled starts disabled"
    );
}

#[test]
fn history_remove_remove_plugin_and_clear() {
    let mut history = History::new();
    let t = Timestamp(20_000_000_000);
    let plug_cmd = RowId::plugin_command("acme.tools", "run");
    let plug_sym = RowId::catalog_entry("acme.tools", "BTC");
    let plug_add = RowId::add_plugin("acme.tools");
    let other_plug = RowId::add_plugin("acme.tools.extra");
    assert!(
        history.record(&plug_cmd, Sensitivity::Normal, t),
        "records plugin cmd"
    );
    assert!(
        history.record(&plug_sym, Sensitivity::Normal, t),
        "records plugin sym"
    );
    assert!(
        history.record(&plug_add, Sensitivity::Normal, t),
        "records plugin add"
    );
    assert!(
        history.record(&other_plug, Sensitivity::Normal, t),
        "records sibling plugin"
    );

    history.remove_plugin("acme.tools");
    assert!(history.get(&plug_cmd).is_none(), "plugin command removed");
    assert!(
        history.get(&plug_sym).is_none(),
        "plugin catalog entry removed"
    );
    assert!(history.get(&plug_add).is_none(), "plugin add row removed");
    assert!(
        history.get(&other_plug).is_some(),
        "shared-prefix sibling preserved"
    );
    assert!(
        history.remove(&other_plug),
        "remove returns true when present"
    );
    assert!(
        !history.remove(&other_plug),
        "remove returns false when absent"
    );

    assert!(
        history.record(&other_plug, Sensitivity::Normal, t),
        "re-records entry"
    );
    history.clear();
    assert!(history.is_empty(), "clear removes every entry");
}

#[test]
fn history_evicts_oldest_past_200_with_deterministic_tie_break() {
    let mut history = History::new();
    for i in 0..MAX_HISTORY_ENTRIES {
        let id = RowId::app_command(&format!("e{i:03}"));
        let ts = if i < 2 {
            Timestamp(100)
        } else {
            Timestamp(1_000 + i64::try_from(i).unwrap_or(0))
        };
        assert!(
            history.record(&id, Sensitivity::Normal, ts),
            "entry records"
        );
    }
    assert_eq!(
        history.len(),
        MAX_HISTORY_ENTRIES,
        "holds exactly 200 entries"
    );

    let extra = RowId::app_command("newest");
    assert!(
        history.record(&extra, Sensitivity::Normal, Timestamp(999_999)),
        "201st records"
    );
    assert_eq!(
        history.len(),
        MAX_HISTORY_ENTRIES,
        "size stays capped at 200"
    );
    assert!(
        history.get(&RowId::app_command("e000")).is_none(),
        "smallest tied oldest evicted"
    );
    assert!(
        history.get(&RowId::app_command("e001")).is_some(),
        "second tied oldest kept"
    );
    assert!(history.get(&extra).is_some(), "newest entry kept");
}

#[test]
fn frecency_score_is_monotonic_deterministic_and_handles_clock_skew() {
    let day = 86_400_i64 * 1_000_000_000;
    let now = Timestamp(100 * day);

    assert_eq!(frecency_score(0, now, now), 0, "zero count scores 0");
    let fresh_once = frecency_score(1, now, now);
    let week_old_once = frecency_score(1, Timestamp(now.0 - 7 * day), now);
    let fresh_twice = frecency_score(2, now, now);
    let future_skew = frecency_score(1, Timestamp(now.0 + 10 * day), now);

    assert!(fresh_once > week_old_once, "recent outranks 7-day-old");
    assert_eq!(
        week_old_once,
        fresh_once / 2,
        "7-day half-life halves score"
    );
    assert_eq!(fresh_twice, fresh_once * 2, "double count doubles score");
    assert_eq!(future_skew, fresh_once, "clock skew clamps age to 0");
    assert!(
        frecency_score(1, Timestamp(0), Timestamp(i64::MAX)) >= 1,
        "positive count >= 1"
    );
}

#[test]
fn encode_and_decode_round_trip_including_escaped_characters() {
    let mut history = History::new();
    let ws = RowId::workspace("/path/with\ttab\\slash\nnewline\rcr");
    let cmd = RowId::app_command("view.reset");
    assert!(
        history.record(&cmd, Sensitivity::Normal, Timestamp(1000)),
        "records cmd"
    );
    assert!(
        history.record(&cmd, Sensitivity::Normal, Timestamp(2000)),
        "increments cmd"
    );
    assert!(
        history.record(&ws, Sensitivity::Normal, Timestamp(3000)),
        "records ws"
    );

    let encoded = history.encode();
    assert!(
        encoded.starts_with("achart-palette-history 1\n"),
        "versioned header written"
    );
    let decoded = History::decode(&encoded).expect("valid history decodes");
    assert!(
        decoded.warnings.is_empty(),
        "clean round-trip yields zero warnings"
    );
    assert_eq!(decoded.history, history, "decoded history equals original");
    let ordered = decoded.history.entries();
    assert_eq!(ordered[0].id, ws, "most recently used listed first");
    assert_eq!(ordered[1].id, cmd, "older listed second");
}

#[test]
fn decode_rejects_bad_headers() {
    assert_eq!(
        History::decode(""),
        Err(HistoryError::InvalidHeader),
        "empty fails"
    );
    assert_eq!(
        History::decode("wrong\n"),
        Err(HistoryError::InvalidHeader),
        "bad header fails"
    );
    assert_eq!(
        History::decode("achart-palette-history \n"),
        Err(HistoryError::InvalidHeader),
        "empty version fails"
    );
    assert_eq!(
        History::decode("achart-palette-history 99\n"),
        Err(HistoryError::UnsupportedVersion(String::from("99"))),
        "unknown version fails"
    );
    assert!(
        !HistoryError::InvalidHeader.to_string().is_empty(),
        "InvalidHeader Display"
    );
    assert!(
        HistoryError::UnsupportedVersion(String::from("2"))
            .to_string()
            .contains('2'),
        "UnsupportedVersion Display names version"
    );
}

#[test]
fn decode_recovers_valid_lines_and_caps_overflow_with_warnings() {
    let damaged = "\
achart-palette-history 1

3\t500\tcmd:app:view.reset
0\t500\tcmd:app:zero_count
bad\t500\tcmd:app:bad_count
1\tnot_i64\tcmd:app:bad_time
1\t500\tcmd:app:extra\tcol
1\t500\tprovider:p:row1
1\t500\tcmd:app:bad\\escape
1\t500\tcmd:app:trailing\\
1\t500\tcmd:app:view.reset
2\t600\tws:/work
";
    let decoded = History::decode(damaged).expect("recovers valid entries");
    assert_eq!(decoded.history.len(), 2, "kept both valid distinct entries");
    assert_eq!(
        decoded.warnings.len(),
        8,
        "every damaged/duplicate line emits warning"
    );
    assert_eq!(
        decoded.warnings[0].line, 4,
        "first bad line is one-based line 4"
    );
    assert!(
        decoded.warnings[0].to_string().contains("line 4:"),
        "line warning shows exact line"
    );

    let mut big = String::from("achart-palette-history 1\n");
    for i in 0..(MAX_HISTORY_ENTRIES + 25) {
        writeln!(big, "1\t{}\tcmd:app:c{i:03}", 100 + i).expect("write to String");
    }
    let capped = History::decode(&big).expect("overflow decodes with warning");
    assert_eq!(capped.history.len(), MAX_HISTORY_ENTRIES, "capped at 200");
    assert!(
        capped.history.get(&RowId::app_command("c000")).is_none()
            && capped.history.get(&RowId::app_command("c024")).is_none()
            && capped.history.get(&RowId::app_command("c025")).is_some(),
        "batch eviction drops the 25 oldest entries and keeps the 200 newest"
    );
    assert_eq!(capped.warnings.len(), 1, "one overflow warning");
    assert_eq!(capped.warnings[0].line, 0, "overflow warning has line 0");
    assert!(
        !capped.warnings[0].to_string().starts_with("line "),
        "line-0 display format"
    );
}

#[test]
fn non_catalog_rows_have_no_catalog_key() {
    for id in [
        RowId::app_command("view.reset"),
        RowId::app_setting("crosshair"),
        RowId::symbol_level("tf:1h"),
    ] {
        assert_eq!(id.catalog_key(), None);
    }
}
