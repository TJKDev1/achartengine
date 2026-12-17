//! JSON writer.

use alloc::string::String;
use core::fmt::Write as _;

use crate::Json;

/// Writes `value` with two spaces of indent per level and a final newline, so a change to one
/// part changes few lines. Arrays that hold no arrays or objects stay on one line.
#[must_use]
pub fn write(value: &Json) -> String {
    let mut out = String::new();
    write_value(&mut out, value, Layout::Indented(0));
    out.push('\n');
    out
}

/// Writes `value` on one line with no trailing newline, keeping object members in order.
///
/// Strings and member names escape line breaks and control characters below `U+0020`, so a valid
/// value contains no `\n` or `\r`.
#[must_use]
pub fn write_compact(value: &Json) -> String {
    let mut out = String::new();
    write_value(&mut out, value, Layout::Compact);
    out
}

#[derive(Clone, Copy)]
enum Layout {
    Indented(usize),
    Compact,
}

fn write_value(out: &mut String, value: &Json, layout: Layout) {
    match value {
        Json::Null => out.push_str("null"),
        Json::Bool(true) => out.push_str("true"),
        Json::Bool(false) => out.push_str("false"),
        Json::Number(text) => out.push_str(text),
        Json::Str(text) => write_string(out, text),
        Json::Array(items) => match layout {
            Layout::Indented(depth) => write_indented_array(out, items, depth),
            Layout::Compact => write_compact_array(out, items),
        },
        Json::Object(members) => match layout {
            Layout::Indented(depth) => write_indented_object(out, members, depth),
            Layout::Compact => write_compact_object(out, members),
        },
    }
}

fn write_indented_array(out: &mut String, items: &[Json], depth: usize) {
    let flat = items
        .iter()
        .all(|item| !matches!(item, Json::Array(_) | Json::Object(_)));
    if flat {
        out.push('[');
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            write_value(out, item, Layout::Indented(depth));
        }
        out.push(']');
        return;
    }
    out.push('[');
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        new_line(out, depth + 1);
        write_value(out, item, Layout::Indented(depth + 1));
    }
    new_line(out, depth);
    out.push(']');
}

fn write_compact_array(out: &mut String, items: &[Json]) {
    out.push('[');
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        write_value(out, item, Layout::Compact);
    }
    out.push(']');
}

fn write_indented_object(out: &mut String, members: &[(String, Json)], depth: usize) {
    if members.is_empty() {
        out.push_str("{}");
        return;
    }
    out.push('{');
    for (i, (name, value)) in members.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        new_line(out, depth + 1);
        write_string(out, name);
        out.push_str(": ");
        write_value(out, value, Layout::Indented(depth + 1));
    }
    new_line(out, depth);
    out.push('}');
}

fn write_compact_object(out: &mut String, members: &[(String, Json)]) {
    out.push('{');
    for (i, (name, value)) in members.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        write_string(out, name);
        out.push(':');
        write_value(out, value, Layout::Compact);
    }
    out.push('}');
}

fn new_line(out: &mut String, depth: usize) {
    out.push('\n');
    for _ in 0..depth {
        out.push_str("  ");
    }
}

fn write_string(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if u32::from(c) < 0x20 => {
                // Writing to a String can't fail.
                let _infallible = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}
