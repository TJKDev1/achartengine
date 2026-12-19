//! The bytes of the app edits [`Windows`](super::Windows) records in the graph's history when it
//! changes the layout of a window (ADR 0065, ADR 0066).
//!
//! An app edit names each window it changes, with the layout the window gets: the one after the
//! edit in its `apply` and the one before in its `take_back`. A whole window's layout takes a few
//! hundred bytes, and splitting a chart and removing it again doesn't always give back the shares
//! it had (ADR 0051), so a layout is cheaper to keep than a list of edits that undo exactly. The
//! layouts carry no viewports, which stay view state outside the history.
//!
//! The bytes are netstrings, `<length>:<bytes>,` as settings-layer keys are (ADR 0062): first
//! [`TAG`], which says the bytes are these and in which version, then for each window its key in
//! decimal and its layout as `workspace.json` writes one, or `null` for none. The engine can't
//! renumber ids in an app's bytes, so the tag tells this version's edits apart from an app's and
//! from a later version's (ADR 0066). A tag that starts with [`TAG_PREFIX`] is the windows' own
//! in any version, and this version reads only [`TAG`]'s, skipping the rest.
//!
//! Saved histories keep these bytes, so the layouts in them must stay readable:
//! [`layout_from_json`] has to read every layout [`layout_to_json`] ever wrote under this tag. A
//! change that breaks that takes a new tag, and the decoder of the old one stays.

use achart_view::ChartLayout;
use achart_workspace::{layout_from_json, layout_to_json};

use super::WindowKey;

/// What an app edit of the windows starts with: whose bytes they are, and their version.
pub(super) const TAG: &[u8] = b"achart-desktop.layouts.1";

/// What the tag of an app edit of the windows starts with, in any version.
pub(super) const TAG_PREFIX: &[u8] = b"achart-desktop.layouts.";

/// The bytes of an app edit that gives each window of `layouts` its layout, or none.
pub(super) fn encode(layouts: &[(WindowKey, Option<ChartLayout>)]) -> Vec<u8> {
    let mut bytes = Vec::new();
    netstring(&mut bytes, TAG);
    for (key, layout) in layouts {
        netstring(&mut bytes, key.0.to_string().as_bytes());
        let text = layout
            .as_ref()
            .map_or_else(|| "null".to_owned(), layout_to_json);
        netstring(&mut bytes, text.as_bytes());
    }
    bytes
}

/// Whether `bytes` are an app edit of the windows, of this version or another: whether their
/// tag starts with [`TAG_PREFIX`], whatever follows.
pub(super) fn is_windows(bytes: &[u8]) -> bool {
    let mut rest = bytes;
    next(&mut rest).is_some_and(|tag| tag.starts_with(TAG_PREFIX))
}

/// The layouts of an app edit [`encode`] wrote, or `None` if `bytes` aren't one, as for an
/// app's own edits.
pub(super) fn decode(bytes: &[u8]) -> Option<Vec<(WindowKey, Option<ChartLayout>)>> {
    let mut rest = bytes;
    if next(&mut rest)? != TAG {
        return None;
    }
    let mut layouts = Vec::new();
    while !rest.is_empty() {
        let key = std::str::from_utf8(next(&mut rest)?).ok()?.parse().ok()?;
        let text = std::str::from_utf8(next(&mut rest)?).ok()?;
        let layout = match text {
            "null" => None,
            text => Some(layout_from_json(text).ok()?),
        };
        layouts.push((WindowKey(key), layout));
    }
    Some(layouts)
}

/// Appends `bytes` to `out` as a netstring.
pub(crate) fn netstring(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(bytes.len().to_string().as_bytes());
    out.push(b':');
    out.extend_from_slice(bytes);
    out.push(b',');
}

/// The netstring at the start of `rest`, which then starts after it, or `None` if there isn't
/// one.
pub(crate) fn next<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    let colon = rest.iter().position(|&byte| byte == b':')?;
    let length: usize = std::str::from_utf8(rest.get(..colon)?).ok()?.parse().ok()?;
    let start = colon.checked_add(1)?;
    let end = start.checked_add(length)?;
    let bytes = rest.get(start..end)?;
    if rest.get(end) != Some(&b',') {
        return None;
    }
    *rest = rest.get(end.checked_add(1)?..)?;
    Some(bytes)
}

#[cfg(test)]
mod tests;
