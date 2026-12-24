#!/usr/bin/env bash
# Checks crate layering (DESIGN §4, §11): a crate may only depend on the workspace crates listed
# for it below, so lower layers can never reach up into higher ones. Engine crates also may not
# pull in windowing, GPU, WASM-runtime or Python crates, directly or through another crate.
# Only normal and build dependencies count; dev-dependencies may reach up for tests.
#
# Every workspace crate must have an entry. When you add a crate, add its line here; the check
# fails until you do, so the layering is decided on purpose rather than by accident.
#
# Usage: scripts/check-layering.sh   (needs cargo and jq)
set -euo pipefail

# crate -> space-separated workspace crates it may depend on.
declare -A allowed=(
  [achart-core]=""
  # The view: scales, the viewport, layout and hit-testing (ADR 0013); hit shapes use draw points.
  [achart-view]="achart-core achart-draw"
  # The tool role's messages carry frames, draw commands and hit shapes (ADR 0048), and the
  # series role's what a series binds and draws (ADR 0065).
  [achart-abi]="achart-core achart-draw achart-view achart-tools achart-series"
  # `PluginTool` runs a tool plugin as a `Tool` of achart-tools (ADR 0048), and `PluginSeries`
  # a series plugin with achart-series' types (ADR 0065).
  [achart-host]="achart-core achart-abi achart-draw achart-tools achart-series"
  # Its test harness runs plugins in a graph, and gives series plugins frames (ADR 0065).
  [achart-host-wasmtime]="achart-host achart-core achart-view"
  [achart-draw]=""
  # Series read their settings and declare their schemas with core's types (ADR 0073).
  [achart-series]="achart-core achart-draw achart-view"
  # Inter, shaped, measured and drawn into glyph masks, for both native frontends (ADR 0007).
  [achart-text]="achart-draw"
  [achart-frontend-wgpu]="achart-draw achart-text"
  # The headless rasterizer answers the Canvas2D calls the canvas frontend maps commands to, and
  # draws text with achart-text, as the wgpu frontend does (DESIGN §11).
  [achart-render-cpu]="achart-draw achart-frontend-canvas achart-text"
  # The widget library: widget trees laid out with the theme's lengths and drawn as draw
  # commands, which panels and native hosts link (ADR 0063).
  [achart-ui]="achart-draw"
  # Command palette: scopes, query parsing, frecency ranking, text routing, Ask plan checks,
  # history format and achart-ui view (ADR 0075).
  [achart-palette]="achart-core achart-abi achart-draw achart-ui"
  # The Canvas2D frontend maps draw commands to a trait the browser host implements (ADR 0068).
  [achart-frontend-canvas]="achart-draw"
  # Drawing tools and the editor that drives them (ADR 0038): drawings live in the graph, and
  # tools draw with draw commands and hit-test with the view.
  [achart-tools]="achart-core achart-draw achart-view"
  # JSON value tree, parser and writer (ADR 0035, ADR 0074).
  [achart-json]=""
  # The developer control channel's shared types and client (ADR 0074): JSON only, so the app's
  # command line links it without wasmtime, wgpu or winit.
  [achart-dev-channel]="achart-json"
  # workspace.json and share files: the saved graph from core, settings from the ABI, themes from
  # achart-draw (ADR 0062), viewport and panes from the view, and JSON from achart-json
  # (ADR 0035, ADR 0074).
  [achart-workspace]="achart-core achart-abi achart-draw achart-view achart-json"
  # The plugin side of the ABI: plugins link it instead of the host. A tool plugin implements
  # achart-tools' `Tool` and draws with achart-draw (ADR 0048), and a series plugin
  # achart-series' `Series` (ADR 0065).
  [achart-sdk]="achart-core achart-abi achart-draw achart-view achart-tools achart-series"
  # First-party market crates in plugins/ (ADR 0030). The engine crates above may use them only
  # as dev-dependencies; the test plugins below may build them as plugins.
  [achart-sources]="achart-core"
  # Indicators one bar at a time, which ChartScript's VM links without the engine (ADR 0094).
  [achart-indicator-maths]=""
  [achart-indicators]="achart-core achart-indicator-maths"
  [achart-transforms]="achart-core"
  # Orders, fills and positions, with a strategy and a backtest broker (T8, ADR 0027).
  [achart-trading]="achart-core"
  [achart-market-series]="achart-core achart-draw achart-view achart-series"
  # The chart a user pans, zooms and reads, shared by the desktop and web hosts (ADR 0068).
  [achart-chart]="achart-core achart-draw achart-view achart-series"
  # First-party plugins: a native crate's node, built as a plugin with the SDK.
  [achart-plugin-sma]="achart-indicators achart-sdk"
  [achart-plugin-ema]="achart-indicators achart-sdk"
  [achart-plugin-alert]="achart-sdk"
  # achart-tools' trendline as a tool plugin (ADR 0048).
  [achart-plugin-trendline]="achart-tools achart-sdk"
  # The candles of achart-market-series and the line of achart-series as series plugins
  # (ADR 0065); the SDK re-exports achart-series.
  [achart-plugin-candles]="achart-market-series achart-sdk"
  [achart-plugin-line]="achart-sdk"
  # Test fixtures, built with the SDK: achart-sources' random walk as a plugin, one that logs
  # as it walks, one that counts in its store and its next build, one that fetches a URL, one
  # that holds a WebSocket open, achart-transforms' bar replay, which passes its input's
  # columns on, two that provide and call a service, one that offers commands and follows the
  # crosshair, a source that caches the older bars it fetches, achart-series' histogram as a
  # series and its next build, a button that counts its clicks as a panel drawn on its canvas, a
  # settings form as a panel built with achart-ui, a watchlist built with achart-ui and a
  # sparkline drawn on its canvas, a contained plugin whose toggle may be a plan step, and the
  # minimal shell of T10, which docks the watchlist beside the charts, a source that quotes
  # many symbols outside the graph, a panel that lists the rows an app hands it, and an
  # account under a name its node claims.
  [achart-test-plugin-account]="achart-sdk"
  [achart-test-plugin-bar-replay]="achart-transforms achart-sdk"
  [achart-test-plugin-catalog]="achart-sdk"
  [achart-test-plugin-broker]="achart-sdk"
  [achart-test-plugin-counter]="achart-sdk"
  [achart-test-plugin-counter-next]="achart-sdk"
  [achart-test-plugin-dock]="achart-sdk"
  [achart-test-plugin-form]="achart-ui achart-sdk"
  [achart-test-plugin-exchange]="achart-sdk"
  [achart-test-plugin-feed]="achart-sdk"
  [achart-test-plugin-fetcher]="achart-sdk"
  [achart-test-plugin-greeter]="achart-sdk"
  [achart-test-plugin-histogram]="achart-sdk"
  [achart-test-plugin-histogram-next]="achart-sdk"
  [achart-test-plugin-history]="achart-sdk"
  [achart-test-plugin-palette]="achart-sdk"
  [achart-test-plugin-panel]="achart-sdk"
  [achart-test-plugin-quote-list]="achart-sdk"
  [achart-test-plugin-quotes]="achart-sdk"
  [achart-test-plugin-shell]="achart-sdk"
  [achart-test-plugin-sparkline]="achart-sdk"
  [achart-test-plugin-ticket]="achart-sdk"
  [achart-test-plugin-watchlist]="achart-ui achart-sdk"
  [achart-test-plugin-listener]="achart-sdk"
  [achart-test-plugin-logger]="achart-sources achart-sdk"
  [achart-test-plugin-marker]="achart-sdk"
  [achart-test-plugin-random-walk]="achart-sources achart-sdk"
  [achart-test-plugin-switch]="achart-sdk"
  [achart-test-plugin-visitor]="achart-sdk"
  # The code of the "your first plugin" guide (docs/guide/first-plugin.md): a plugin built with
  # the SDK, and a program that runs it in a graph with the wasmtime host, as an app would.
  [achart-example-sma]="achart-sdk"
  [achart-example-run]="achart-core achart-host achart-host-wasmtime"
  # The desktop host joins the engine to the frontend: the graph, plugins on wasmtime with the
  # bus and real I/O, the charts in windows laid out with the view, and workspaces (ADR 0053,
  # ADR 0055, ADR 0068). It draws its trust screens and settings forms with achart-ui (ADR 0063)
  # and runs the command palette model with achart-palette (ADR 0075). It prepares installed
  # fonts with achart-text (ADR 0061). No market crates or plugins.
  [achart-desktop]="achart-core achart-abi achart-draw achart-view achart-series achart-chart achart-host achart-host-wasmtime achart-frontend-wgpu achart-text achart-ui achart-palette achart-workspace achart-dev-channel"
  # The browser host, the web counterpart of the desktop host: the graph, feeds, the chart, the
  # theme stack and the state hand-off (ADR 0068). No market crates or plugins; the plugin host
  # joins with its `plugins` feature (#227).
  [achart-web]="achart-core achart-abi achart-draw achart-view achart-series achart-chart achart-frontend-canvas achart-workspace"
  # The lite web build's .wasm: the browser host with the series and indicators it compiles in
  # (ADR 0068). The engine's other types reach it through achart-web.
  [achart-web-package]="achart-web achart-core achart-series achart-market-series achart-indicators"
  # The demo of the desktop host, which loads its plugins as .wasm files (ADR 0023, ADR 0053),
  # and lays out its windows' charts with the view's layout (ADR 0058).
  [achart-demo]="achart-desktop achart-chart achart-core achart-draw achart-host achart-series achart-view"
  # The Python bindings sit on top, as a host does: the graph with the CSV reader and the SMA,
  # the chart with the candle and line series, and the headless rasterizer (DESIGN D11, T11).
  [achart-py]="achart-abi achart-chart achart-core achart-draw achart-indicators achart-market-series achart-render-cpu achart-series achart-sources achart-view"
  # The benchmark scenarios (ADR 0070): never published, so they may use any crate.
  [achart-bench]="achart-abi achart-chart achart-core achart-draw achart-frontend-canvas achart-frontend-wgpu achart-host achart-host-wasmtime achart-indicators achart-market-series achart-series achart-sources achart-tools achart-view achart-workspace"
)

# crate -> space-separated patterns that no crate in its resolved dependency tree may match.
# wasmi builds on wasm32v1-none, so only this check would catch it (ADR 0005). The browser glue
# (wasm-bindgen, js-sys, web-sys) stays in the web host (ADR 0068).
# achart-host-wasmtime has no entry: it is the crate that brings in wasmtime.
engine_forbidden="wgpu* winit* wasmtime* wasmi* extism* pyo3* tokio* wasm-bindgen* js-sys web-sys"
declare -A forbidden=(
  [achart-core]="$engine_forbidden"
  [achart-abi]="$engine_forbidden"
  [achart-host]="achart-host-wasmtime $engine_forbidden"
  [achart-sources]="$engine_forbidden"
  [achart-indicator-maths]="$engine_forbidden"
  [achart-indicators]="$engine_forbidden"
  [achart-transforms]="$engine_forbidden"
  [achart-trading]="$engine_forbidden"
  [achart-draw]="$engine_forbidden"
  [achart-ui]="$engine_forbidden"
  [achart-palette]="$engine_forbidden"
  [achart-view]="$engine_forbidden"
  [achart-json]="$engine_forbidden"
  [achart-dev-channel]="$engine_forbidden"
  [achart-workspace]="$engine_forbidden"
  [achart-series]="$engine_forbidden"
  [achart-frontend-canvas]="$engine_forbidden"
  [achart-text]="$engine_forbidden"
  [achart-render-cpu]="$engine_forbidden"
  [achart-tools]="$engine_forbidden"
  [achart-market-series]="$engine_forbidden"
  [achart-chart]="$engine_forbidden"
  [achart-sdk]="$engine_forbidden"
  [achart-plugin-sma]="$engine_forbidden"
  [achart-plugin-ema]="$engine_forbidden"
  [achart-plugin-trendline]="$engine_forbidden"
  [achart-plugin-candles]="$engine_forbidden"
  [achart-plugin-line]="$engine_forbidden"
  [achart-test-plugin-account]="$engine_forbidden"
  [achart-test-plugin-bar-replay]="$engine_forbidden"
  [achart-test-plugin-catalog]="$engine_forbidden"
  [achart-test-plugin-quote-list]="$engine_forbidden"
  [achart-test-plugin-quotes]="$engine_forbidden"
  [achart-test-plugin-broker]="$engine_forbidden"
  [achart-test-plugin-counter]="$engine_forbidden"
  [achart-test-plugin-counter-next]="$engine_forbidden"
  [achart-test-plugin-dock]="$engine_forbidden"
  [achart-test-plugin-form]="$engine_forbidden"
  [achart-test-plugin-exchange]="$engine_forbidden"
  [achart-test-plugin-feed]="$engine_forbidden"
  [achart-test-plugin-fetcher]="$engine_forbidden"
  [achart-test-plugin-greeter]="$engine_forbidden"
  [achart-test-plugin-histogram]="$engine_forbidden"
  [achart-test-plugin-histogram-next]="$engine_forbidden"
  [achart-test-plugin-history]="$engine_forbidden"
  [achart-test-plugin-palette]="$engine_forbidden"
  [achart-test-plugin-panel]="$engine_forbidden"
  [achart-test-plugin-ticket]="$engine_forbidden"
  [achart-test-plugin-sparkline]="$engine_forbidden"
  [achart-test-plugin-watchlist]="$engine_forbidden"
  [achart-test-plugin-listener]="$engine_forbidden"
  [achart-test-plugin-logger]="$engine_forbidden"
  [achart-test-plugin-random-walk]="$engine_forbidden"
  [achart-test-plugin-visitor]="$engine_forbidden"
  [achart-example-sma]="$engine_forbidden"
  # The frontend draws with wgpu and may manage windows (DESIGN §4.5), so only the plugin
  # runtimes and tokio stay out.
  [achart-frontend-wgpu]="wasmtime* wasmi* extism* pyo3* tokio*"
  # The desktop host draws with the frontend and runs plugins on wasmtime (ADR 0053), so only
  # the other plugin runtimes and tokio stay out.
  [achart-desktop]="wasmi* extism* pyo3* tokio*"
  [achart-demo]="wasmi* extism* pyo3* tokio*"
  # The web host may use the browser glue, and nothing that needs a window, a GPU or a native
  # plugin runtime (ADR 0068).
  [achart-web]="wgpu* winit* wasmtime* wasmi* extism* pyo3* tokio*"
  [achart-web-package]="wgpu* winit* wasmtime* wasmi* extism* pyo3* tokio*"
  # The bindings bring in pyo3, and nothing that needs a window, a GPU or a plugin runtime.
  [achart-py]="wgpu* winit* wasmtime* wasmi* extism* tokio* wasm-bindgen* js-sys web-sys"
)

meta=$(cargo metadata --format-version 1 --no-deps --locked)
# jq on Windows prints CRLF; strip the CR so names compare cleanly.
names() { jq -r "$@" <<<"$meta" | tr -d '\r' | sort -u; }
members=$(names '.packages[].name')

status=0

# Fails if any crate in the normal and build dependency tree of $1, with its default features
# or with all of them, matches a forbidden pattern. Checking with all features too means a
# crate behind an optional feature, such as a host's `plugins`, can't slip through.
check_tree() {
  local crate=$1 dep pattern patterns tree
  [[ -v "forbidden[$crate]" ]] || return 0
  read -ra patterns <<<"${forbidden[$crate]}"
  # Assigned on their own lines so a failing `cargo tree` stops the script instead of looping
  # over nothing.
  tree=$(cargo tree -p "$crate" -e normal,build --prefix none --format '{p}' --locked)
  tree+=$'\n'$(cargo tree -p "$crate" -e normal,build --prefix none --format '{p}' --locked --all-features)
  for dep in $(cut -d' ' -f1 <<<"$tree" | tr -d '\r' | sort -u); do
    for pattern in "${patterns[@]}"; do
      # shellcheck disable=SC2053 # the pattern is meant to glob
      if [[ $dep == $pattern ]]; then
        echo "layering: $crate must not depend on $dep, even indirectly" >&2
        status=1
      fi
    done
  done
}

for crate in $members; do
  if [[ ! -v "allowed[$crate]" ]]; then
    echo "layering: $crate has no entry in scripts/check-layering.sh; decide what it may depend on" >&2
    status=1
    continue
  fi
  deps=$(jq -r --arg c "$crate" \
    '.packages[] | select(.name == $c) | .dependencies[] | select(.kind != "dev") | .name' <<<"$meta" | sort -u)
  for dep in $deps; do
    if grep -qx "$dep" <<<"$members"; then
      if [[ " ${allowed[$crate]} " != *" $dep "* ]]; then
        echo "layering: $crate must not depend on $dep (allowed: ${allowed[$crate]:-none})" >&2
        status=1
      fi
    fi
  done
  check_tree "$crate"
done

[ "$status" -eq 0 ] && echo "layering: ok ($(wc -w <<<"$members") crates)"
exit "$status"
