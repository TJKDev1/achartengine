use alloc::string::String;
use alloc::vec;

use achart_core::Timestamp;

use super::*;
use crate::history::RowId;

#[test]
fn match_text_ranks_tiers_in_strict_order() {
    let exact = match_text("rsi", "RSI").expect("exact");
    let prefix = match_text("rsi", "RSI Divergence").expect("prefix");
    let word_start = match_text("rsi", "Stochastic RSI").expect("word start");
    let substring = match_text("rsi", "oversized").expect("substring");
    let fuzzy = match_text("rsi", "Relative Strength Index").expect("fuzzy");

    assert_eq!(exact.tier, MatchTier::Exact, "exact tier");
    assert_eq!(prefix.tier, MatchTier::Prefix, "prefix tier");
    assert_eq!(word_start.tier, MatchTier::WordStart, "word start tier");
    assert_eq!(substring.tier, MatchTier::Substring, "substring tier");
    assert_eq!(fuzzy.tier, MatchTier::Fuzzy, "fuzzy tier");
    assert!(
        exact < prefix && prefix < word_start && word_start < substring && substring < fuzzy,
        "strict tier order"
    );
    assert!(
        fuzzy
            < MatchScore {
                tier: MatchTier::Keyword,
                sub_rank: 0
            },
        "title beats keyword"
    );
    assert_eq!(
        match_text("   ", "RSI"),
        None,
        "empty query matches nothing"
    );
    assert_eq!(
        match_text("xyz", "RSI"),
        None,
        "missing chars match nothing"
    );
    assert_eq!(match_text("a", ""), None, "empty target matches nothing");

    let tight = match_text("abc", "ab_c").expect("tight fuzzy");
    let loose = match_text("abc", "xa___b___c").expect("loose fuzzy");
    assert!(
        tight < loose,
        "tighter boundary fuzzy match outranks loose gap"
    );
    // Gap calculation: "a_b_c" has gap 1 + 1 = 2; "a__bc" has gap 2 + 0 = 2; "ab_c" has gap 0 + 1 = 1.
    let one_gap = match_text("abc", "ab_c").expect("one gap");
    let two_gap = match_text("abc", "a_b_c").expect("two gaps");
    assert_eq!(one_gap.sub_rank, 1, "single char gap penalty is 1");
    assert_eq!(two_gap.sub_rank, 2, "two 1-char gaps sum to penalty 2");
}

#[test]
fn alias_demotion_prevents_hijacking_entries_or_symbols() {
    let mut ctx = AliasContext::new();
    ctx.register_entry_name("Reset Chart");
    ctx.register_entry_name("view.reset");
    ctx.register_entry_name("Other Plugin");
    ctx.register_symbol("btc");

    assert!(
        ctx.is_demoted("Reset Chart", false, "Other Plugin", "other.id"),
        "title collision demoted"
    );
    assert!(
        !ctx.is_demoted("Reset Chart", true, "Reset Chart", "view.reset"),
        "no self-demotion"
    );
    // Same string registered as both own title AND own id (count=2): must NOT self-demote.
    ctx.register_entry_name("rsi");
    ctx.register_entry_name("rsi");
    assert!(
        !ctx.is_demoted("rsi", false, "RSI", "rsi"),
        "own title+id pair does not self-demote"
    );
    assert!(
        ctx.is_demoted("btc", false, "Shady Cmd", "shady.cmd"),
        "third-party symbol collision demoted"
    );
    assert!(
        !ctx.is_demoted("btc", true, "App Cmd", "app.cmd"),
        "app alias not demoted by symbol"
    );

    let hijacker = MatchCandidate {
        title: "Shady Cmd",
        id: "shady.cmd",
        aliases: &[String::from("btc")],
        keywords: &[],
        is_app: false,
        sensitive: false,
    };
    let score = match_candidate("btc", &hijacker, &ctx).expect("matches as keyword");
    assert_eq!(
        score.tier,
        MatchTier::Keyword,
        "demoted alias ranks in Keyword tier"
    );
}

#[test]
fn keyword_matching_orders_exact_prefix_and_contains() {
    let ctx = AliasContext::new();
    let candidate = MatchCandidate {
        title: "Momentum",
        id: "ind.mom",
        aliases: &[String::from("mom")],
        keywords: &[String::from("oscillator"), String::from("speed")],
        is_app: false,
        sensitive: false,
    };
    let exact = match_candidate("oscillator", &candidate, &ctx).expect("exact keyword");
    let prefix = match_candidate("osc", &candidate, &ctx).expect("prefix keyword");
    let contains = match_candidate("cill", &candidate, &ctx).expect("contains keyword");
    assert_eq!(exact.tier, MatchTier::Keyword, "exact keyword tier");
    assert_eq!(exact.sub_rank, 0, "exact keyword sub_rank 0");
    assert_eq!(prefix.sub_rank, 1, "prefix keyword sub_rank 1");
    assert_eq!(contains.sub_rank, 2, "contains keyword sub_rank 2");
}

#[test]
fn sensitive_commands_match_exact_or_prefix_only() {
    let aliases = vec![String::from("closeall")];
    let keywords = vec![String::from("emergency")];
    let candidate = MatchCandidate {
        title: "Flatten Positions",
        id: "broker.flatten",
        aliases: &aliases,
        keywords: &keywords,
        is_app: true,
        sensitive: true,
    };
    let ctx = AliasContext::new();

    assert!(
        is_sensitive_match("flatten", candidate.title, &aliases, candidate.id),
        "title prefix"
    );
    assert!(
        is_sensitive_match("closeall", candidate.title, &aliases, candidate.id),
        "exact alias"
    );
    assert!(
        is_sensitive_match("broker.fl", candidate.title, &aliases, candidate.id),
        "id prefix"
    );
    assert!(
        !is_sensitive_match("positions", candidate.title, &aliases, candidate.id),
        "no word start"
    );
    assert!(
        !is_sensitive_match("latten", candidate.title, &aliases, candidate.id),
        "no substring"
    );
    assert!(
        !is_sensitive_match("fltn", candidate.title, &aliases, candidate.id),
        "no fuzzy"
    );
    assert!(
        !is_sensitive_match("", candidate.title, &aliases, candidate.id),
        "no empty"
    );
    assert!(
        match_candidate("emergency", &candidate, &ctx).is_none(),
        "no keywords"
    );
}

#[test]
fn sensitive_commands_skip_demoted_aliases() {
    let mut ctx = AliasContext::new();
    ctx.register_symbol("btc");
    ctx.register_entry_name("Reset Chart");

    let aliases = vec![
        String::from("btc"),
        String::from("Reset Chart"),
        String::from("flat"),
    ];
    let broker = MatchCandidate {
        title: "Place Order",
        id: "broker.order",
        aliases: &aliases,
        keywords: &[],
        is_app: false,
        sensitive: true,
    };

    assert_eq!(
        match_candidate("btc", &broker, &ctx),
        None,
        "sensitive plugin alias colliding with symbol must not match"
    );
    assert_eq!(
        match_candidate("reset chart", &broker, &ctx),
        None,
        "sensitive plugin alias colliding with another title must not match"
    );
    assert_eq!(
        match_candidate("flat", &broker, &ctx),
        Some(MatchScore {
            tier: MatchTier::Exact,
            sub_rank: 0,
        }),
        "non-demoted sensitive alias still matches"
    );
    assert_eq!(
        match_candidate("place", &broker, &ctx),
        Some(MatchScore {
            tier: MatchTier::Prefix,
            sub_rank: 0,
        }),
        "sensitive title prefix still matches"
    );
}

#[test]
fn rank_key_orders_by_match_then_frecency() {
    let exact = MatchScore {
        tier: MatchTier::Exact,
        sub_rank: 0,
    };
    let prefix = MatchScore {
        tier: MatchTier::Prefix,
        sub_rank: 0,
    };
    let better_match = RankKey {
        match_score: exact,
        context: 0,
        frecency: 0,
        install_order: InstallOrder::Plugin {
            installed_at: Timestamp(999),
            plugin_id: String::from("z.plugin"),
        },
        id: RowId::add_plugin("z.plugin"),
    };
    let higher_frec_worse_match = RankKey {
        match_score: prefix,
        context: 0,
        frecency: 1_000_000,
        install_order: InstallOrder::App,
        id: RowId::app_command("a"),
    };
    assert!(
        better_match < higher_frec_worse_match,
        "match tier beats frecency"
    );

    let high_frec = RankKey {
        frecency: 500,
        ..better_match.clone()
    };
    let low_frec_app = RankKey {
        match_score: exact,
        context: 0,
        frecency: 100,
        install_order: InstallOrder::App,
        id: RowId::app_command("a"),
    };
    assert!(
        high_frec < low_frec_app,
        "higher frecency breaks equal match tie"
    );
}

#[test]
fn context_points_rank_after_the_match_and_before_frecency() {
    let key = |tier: MatchTier, context: u8, frecency: u64| RankKey {
        match_score: MatchScore { tier, sub_rank: 0 },
        context,
        frecency,
        install_order: InstallOrder::App,
        id: RowId::app_command("a"),
    };
    let in_order = [
        ("a better match", key(MatchTier::Exact, 0, 0)),
        (
            "the chart's source and symbol",
            key(MatchTier::Prefix, 3, 0),
        ),
        ("its source", key(MatchTier::Prefix, 2, 0)),
        ("its symbol elsewhere", key(MatchTier::Prefix, 1, 0)),
        ("a row used often", key(MatchTier::Prefix, 0, 500)),
    ];
    for pair in in_order.windows(2) {
        if let [(first, better), (second, worse)] = pair {
            assert!(better < worse, "{first} ranks before {second}");
        }
    }
}

#[test]
fn rank_key_breaks_ties_by_origin_install_time_and_row_id() {
    let score = MatchScore {
        tier: MatchTier::Exact,
        sub_rank: 0,
    };
    let app_a = RankKey {
        match_score: score,
        context: 0,
        frecency: 0,
        install_order: InstallOrder::App,
        id: RowId::app_command("a"),
    };
    let app_z = RankKey {
        id: RowId::app_command("z"),
        ..app_a.clone()
    };
    let older_plugin = RankKey {
        match_score: score,
        context: 0,
        frecency: 0,
        install_order: InstallOrder::Plugin {
            installed_at: Timestamp(10),
            plugin_id: String::from("b.plug"),
        },
        id: RowId::add_plugin("b.plug"),
    };
    let newer_plugin = RankKey {
        match_score: score,
        context: 0,
        frecency: 0,
        install_order: InstallOrder::Plugin {
            installed_at: Timestamp(20),
            plugin_id: String::from("a.plug"),
        },
        id: RowId::add_plugin("a.plug"),
    };
    assert!(app_a < app_z, "byte-order RowId breaks ties");
    assert!(app_z < older_plugin, "App beats Plugin on tie");
    assert!(
        older_plugin < newer_plugin,
        "older installed plugin beats newer plugin"
    );
}

fn aliased<'a>(
    title: &'a str,
    aliases: &'a [String],
    keywords: &'a [String],
) -> MatchCandidate<'a> {
    MatchCandidate {
        title,
        id: "layout.two",
        aliases,
        keywords,
        is_app: true,
        sensitive: false,
    }
}

#[test]
fn the_matched_alias_is_one_that_beat_the_title_and_id() {
    let aliases = [String::from("split"), String::from("two up")];
    let keywords = [String::from("panes")];
    let candidate = aliased("Layout: two charts", &aliases, &keywords);
    let context = AliasContext::new();
    assert_eq!(matched_alias("split", &candidate, &context), Some("split"));
    assert_eq!(
        matched_alias("spl", &candidate, &context),
        Some("split"),
        "a prefix"
    );
    assert_eq!(
        matched_alias("two", &candidate, &context),
        Some("two up"),
        "the alias's prefix beats the title's word start"
    );
    assert_eq!(
        matched_alias("layout", &candidate, &context),
        None,
        "the title"
    );
    assert_eq!(
        matched_alias("panes", &candidate, &context),
        None,
        "a keyword"
    );
    assert_eq!(matched_alias("nothing", &candidate, &context), None);
    assert_eq!(matched_alias("  ", &candidate, &context), None);
}

#[test]
fn a_demoted_alias_still_says_why_and_a_sensitive_one_only_by_prefix() {
    let aliases = [String::from("grid")];
    let candidate = aliased("Layout: two charts", &aliases, &[]);
    let mut context = AliasContext::new();
    context.register_entry_name("grid");
    assert_eq!(matched_alias("grid", &candidate, &context), Some("grid"));
    let keywords = [String::from("grid")];
    let with_keyword = aliased("Layout: two charts", &aliases, &keywords);
    assert_eq!(
        matched_alias("grid", &with_keyword, &context),
        None,
        "a keyword as good as the demoted alias found the row as well"
    );
    let sensitive = MatchCandidate {
        sensitive: true,
        ..aliased("Send order", &aliases, &[])
    };
    assert_eq!(
        matched_alias("gri", &sensitive, &AliasContext::new()),
        Some("grid")
    );
    assert_eq!(matched_alias("rid", &sensitive, &AliasContext::new()), None);
    assert_eq!(
        matched_alias("grid", &sensitive, &context),
        None,
        "demoted and sensitive"
    );
}

#[test]
fn the_best_alias_is_named_and_the_first_of_equals() {
    let context = AliasContext::new();
    let closer = [String::from("splitter"), String::from("split")];
    let candidate = aliased("Layout: two charts", &closer, &[]);
    assert_eq!(
        matched_alias("split", &candidate, &context),
        Some("split"),
        "the exact alias over the prefix"
    );
    let equal = [String::from("split up"), String::from("split it")];
    let candidate = aliased("Layout: two charts", &equal, &[]);
    assert_eq!(
        matched_alias("split", &candidate, &context),
        Some("split up"),
        "two prefixes: the first"
    );
}
