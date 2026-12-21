//! Deterministic TOML-dialect writer for [`ShareFile`].

use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use core::fmt::Write as _;

use achart_abi::Settings;
use achart_draw::theme::{Mode, ThemeFile, Token, Value};

use crate::toml::{TomlValue, format_key, format_setting, format_string, format_value};

use super::{
    DefaultsShare, DefaultsVariant, LayoutShare, PluginNeed, PresetShare, SHARE_FORMAT_VERSION,
    SetupShare, ShareBody, ShareFile, ShareHeader, StudyInput, StudySetShare, is_host_only_token,
};

/// Serializes `file` deterministically in format 1 TOML dialect.
pub(super) fn share(file: &ShareFile) -> String {
    let mut out = String::new();
    write_header_top(&mut out, &file.header, file.kind().as_str());
    match &file.body {
        ShareBody::Theme(theme) | ShareBody::Overlay(theme) => {
            write_theme_top(&mut out, theme);
            write_needs(&mut out, &file.header.needs);
            write_theme_modes(&mut out, theme);
        }
        ShareBody::Setup(setup) => {
            write_setup_top(&mut out, setup);
            write_needs(&mut out, &file.header.needs);
        }
        ShareBody::Preset(preset) => {
            write_needs(&mut out, &file.header.needs);
            write_preset(&mut out, preset);
        }
        ShareBody::Defaults(defaults) => {
            write_needs(&mut out, &file.header.needs);
            write_defaults(&mut out, defaults);
        }
        ShareBody::StudySet(set) => {
            write_needs(&mut out, &file.header.needs);
            write_study_set(&mut out, set);
        }
        ShareBody::Layout(layout) => {
            write_needs(&mut out, &file.header.needs);
            write_layout(&mut out, layout);
        }
    }
    out
}

fn write_header_top(out: &mut String, header: &ShareHeader, kind: &str) {
    let _infallible = writeln!(out, "about.format = {SHARE_FORMAT_VERSION}");
    let _infallible = writeln!(out, "about.kind = {}", format_string(kind));
    let about_fields = [
        ("name", header.about.name.as_deref()),
        ("author", header.about.author.as_deref()),
        ("version", header.about.version.as_deref()),
        ("description", header.about.description.as_deref()),
        ("license", header.about.license.as_deref()),
    ];
    for (field, value) in about_fields {
        if let Some(text) = value {
            let _infallible = writeln!(out, "about.{field} = {}", format_string(text));
        }
    }
}

fn write_needs(out: &mut String, needs: &BTreeMap<String, PluginNeed>) {
    for (plugin, need) in needs {
        let _infallible = writeln!(out, "\n[needs.{}]", format_string(plugin));
        let _infallible = writeln!(
            out,
            "version = {}",
            format_string(&need.version.to_string())
        );
        let _infallible = writeln!(out, "settings = {}", need.settings.max(1));
    }
}

fn write_theme_top(out: &mut String, theme: &ThemeFile) {
    if let Some(base) = &theme.base {
        let _infallible = writeln!(out, "base = {}", format_string(base));
    }
    if let Some(modes) = theme.modes {
        let _infallible = writeln!(out, "modes = {}", format_string(modes.name()));
    }
    write_theme_tokens(out, &theme.layer.values);
    write_plugin_tokens(out, theme, None);
}

fn write_theme_modes(out: &mut String, theme: &ThemeFile) {
    for mode in Mode::ALL {
        let values = theme.layer.for_mode(mode);
        let has_allowed = values.keys().any(|&token| !is_host_only_token(token));
        if has_allowed
            || theme
                .layer
                .plugin_values
                .iter()
                .any(|((_, section), _)| *section == Some(mode))
        {
            let _infallible = writeln!(out, "\n[{mode}]");
            write_theme_tokens(out, values);
            write_plugin_tokens(out, theme, Some(mode));
        }
    }
}

fn write_plugin_tokens(out: &mut String, theme: &ThemeFile, section: Option<Mode>) {
    for ((name, mode), value) in theme.layer.plugin_values.iter() {
        if *mode == section {
            let _infallible = writeln!(
                out,
                "{} = {}",
                format_string(name),
                format_string(&value.to_string())
            );
        }
    }
}

fn write_theme_tokens(out: &mut String, values: &BTreeMap<Token, Value>) {
    for (&token, value) in values {
        if is_host_only_token(token) {
            continue;
        }
        let text = value.to_string();
        if is_plain_finite_number(&text) {
            let _infallible = writeln!(out, "{} = {text}", token.name());
        } else {
            let _infallible = writeln!(out, "{} = {}", token.name(), format_string(&text));
        }
    }
}

pub(super) fn is_plain_finite_number(text: &str) -> bool {
    text.parse::<i64>().is_ok()
        || (text.contains(['.', 'e', 'E']) && text.parse::<f64>().is_ok_and(f64::is_finite))
}

fn write_preset(out: &mut String, preset: &PresetShare) {
    let _infallible = writeln!(out, "\n[settings.{}]", format_string(&preset.plugin));
    write_settings(out, &preset.values);
}

fn write_defaults(out: &mut String, defaults: &DefaultsShare) {
    for (plugin, entry) in &defaults.plugins {
        if !entry.values.is_empty() || entry.variants.is_empty() {
            let _infallible = writeln!(out, "\n[settings.{}]", format_string(plugin));
            write_settings(out, &entry.values);
        }
        for (variant, values) in &entry.variants {
            match variant {
                DefaultsVariant::Timeframe(tf) => {
                    let _infallible = writeln!(
                        out,
                        "\n[settings.{}.timeframe.{}]",
                        format_string(plugin),
                        format_string(tf)
                    );
                }
                DefaultsVariant::Symbol(sym) => {
                    let _infallible = writeln!(
                        out,
                        "\n[settings.{}.symbol.{}]",
                        format_string(plugin),
                        format_string(sym)
                    );
                }
                DefaultsVariant::Both { symbol, timeframe } => {
                    let _infallible = writeln!(
                        out,
                        "\n[settings.{}.symbol.{}.timeframe.{}]",
                        format_string(plugin),
                        format_string(symbol),
                        format_string(timeframe)
                    );
                }
            }
            write_settings(out, values);
        }
    }
}

fn write_study_set(out: &mut String, set: &StudySetShare) {
    for (name, node) in &set.nodes {
        let quoted_name = format_string(name);
        let _infallible = writeln!(out, "\n[node.{quoted_name}]");
        let _infallible = writeln!(out, "plugin = {}", format_string(&node.plugin));
        if let Some(preset) = &node.preset {
            let _infallible = writeln!(out, "preset = {}", format_string(preset));
        }
        if !node.values.is_empty() {
            let _infallible = writeln!(out, "\n[node.{quoted_name}.values]");
            write_settings(out, &node.values);
        }
        if !node.inputs.is_empty() {
            let _infallible = writeln!(out, "\n[node.{quoted_name}.inputs]");
            for (port, input) in &node.inputs {
                let target = format_study_input(input);
                let _infallible = writeln!(out, "{port} = {}", format_string(&target));
            }
        }
    }
}

fn format_study_input(input: &StudyInput) -> String {
    match input {
        StudyInput::Chart { port: 0 } => "chart".into(),
        StudyInput::Chart { port } => alloc::format!("chart:{port}"),
        StudyInput::Node { name, port: 0 } => alloc::format!("node:{name}"),
        StudyInput::Node { name, port } => alloc::format!("node:{name}:{port}"),
    }
}

fn write_layout(out: &mut String, layout: &LayoutShare) {
    for (window_name, window) in &layout.windows {
        let quoted_window = format_string(window_name);
        let _infallible = writeln!(out, "\n[window.{quoted_window}]");
        if let Some(direction) = window.direction {
            let _infallible = writeln!(out, "direction = {}", format_string(direction.as_str()));
        }
        if !window.order.is_empty() {
            write_str_array(out, "charts", &window.order);
        }
        if !window.shares.is_empty() {
            let values: alloc::vec::Vec<TomlValue> =
                window.shares.iter().copied().map(TomlValue::F64).collect();
            let _infallible = writeln!(out, "shares = {}", format_value(&TomlValue::Array(values)));
        }
        for (chart_name, chart) in &window.charts {
            let _infallible = writeln!(
                out,
                "\n[window.{quoted_window}.chart.{}]",
                format_string(chart_name)
            );
            if !chart.symbol.is_empty() {
                let _infallible = writeln!(out, "symbol = {}", format_string(&chart.symbol));
            }
            if !chart.timeframe.is_empty() {
                let _infallible = writeln!(out, "timeframe = {}", format_string(&chart.timeframe));
            }
            if let Some(link) = &chart.link {
                let _infallible = writeln!(out, "link = {}", format_string(link));
            }
        }
    }
}

fn write_setup_top(out: &mut String, setup: &SetupShare) {
    if let Some(theme) = &setup.theme {
        let _infallible = writeln!(out, "theme = {}", format_string(theme));
    }
    if !setup.overlays.is_empty() {
        write_str_array(out, "overlays", &setup.overlays);
    }
    if let Some(layout) = &setup.layout {
        let _infallible = writeln!(out, "layout = {}", format_string(layout));
    }
    if let Some(defaults) = &setup.defaults {
        let _infallible = writeln!(out, "defaults = {}", format_string(defaults));
    }
    if !setup.presets.is_empty() {
        write_str_array(out, "presets", &setup.presets);
    }
    if !setup.study_sets.is_empty() {
        write_str_array(out, "study-sets", &setup.study_sets);
    }
}

fn write_str_array(out: &mut String, key: &str, items: &[String]) {
    let values = items
        .iter()
        .cloned()
        .map(TomlValue::Str)
        .collect::<alloc::vec::Vec<_>>();
    let _infallible = writeln!(out, "{key} = {}", format_value(&TomlValue::Array(values)));
}

fn write_settings(out: &mut String, settings: &Settings) {
    for (name, value) in settings.iter() {
        let _infallible = writeln!(out, "{} = {}", format_key(name), format_setting(value));
    }
}
