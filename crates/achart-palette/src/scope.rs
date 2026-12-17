//! Palette scopes and prefix parsing (ADR 0075).
//!
//! Each scope has a single-character prefix (`>`, `@`, `+`, `#`, `~`, `!`) and a wire number (`0`
//! to `5`) defined by [`Scope`].

pub use achart_abi::palette::Scope;

#[cfg(test)]
mod tests;

/// The result of splitting a palette input string into an active scope and query text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParsedQuery<'a> {
    /// The active scope, either passed in or parsed from the leading prefix character.
    pub scope: Option<Scope>,
    /// The query body with leading and trailing whitespace trimmed, ready for matching.
    pub body: &'a str,
    /// The query body after any stripped prefix and optional single space, keeping trailing text.
    pub raw_body: &'a str,
    /// Whether `scope` was parsed from a leading prefix character in the input string.
    pub from_prefix: bool,
}

/// Splits `input` into a scope and query body.
///
/// When `active_scope` is `Some`, it stays active and leading prefix characters in `input` are
/// kept as part of the query. When `active_scope` is `None`, a leading prefix character (`>`,
/// `@`, `+`, `#`, `~`, `!`) selects that scope and is stripped from the body.
#[must_use]
pub fn parse_scope(input: &str, active_scope: Option<Scope>) -> ParsedQuery<'_> {
    if active_scope.is_some() {
        return ParsedQuery {
            scope: active_scope,
            body: input.trim(),
            raw_body: input,
            from_prefix: false,
        };
    }
    let Some(first) = input.chars().next() else {
        return ParsedQuery {
            scope: None,
            body: "",
            raw_body: "",
            from_prefix: false,
        };
    };
    let Some(scope) = Scope::from_prefix(first) else {
        return ParsedQuery {
            scope: None,
            body: input.trim(),
            raw_body: input,
            from_prefix: false,
        };
    };
    let after_prefix = input.strip_prefix(first).unwrap_or("");
    let raw_body = after_prefix.strip_prefix(' ').unwrap_or(after_prefix);
    ParsedQuery {
        scope: Some(scope),
        body: raw_body.trim(),
        raw_body,
        from_prefix: true,
    }
}

/// Strips a leading scope prefix from `input`, returning the matched scope and trimmed body.
#[must_use]
pub fn strip_scope_prefix(input: &str) -> (Option<Scope>, &str) {
    let parsed = parse_scope(input, None);
    (parsed.scope, parsed.body)
}

/// Display label for `scope`, shown in the palette's scope badge and headings.
#[must_use]
pub const fn scope_label(scope: Scope) -> &'static str {
    match scope {
        Scope::Commands => "Commands",
        Scope::Symbols => "Symbols",
        Scope::Add => "Add",
        Scope::Settings => "Settings",
        Scope::Workspaces => "Workspaces",
        Scope::Ask => "Ask",
    }
}

/// Placeholder text describing what the user can type in `scope`.
#[must_use]
pub const fn scope_placeholder(scope: Option<Scope>) -> &'static str {
    match scope {
        None => "Type a command, symbol, indicator or setting...",
        Some(Scope::Commands) => "Search commands...",
        Some(Scope::Symbols) => "Search symbols...",
        Some(Scope::Add) => "Add indicator or plugin...",
        Some(Scope::Settings) => "Search settings...",
        Some(Scope::Workspaces) => "Open workspace...",
        Some(Scope::Ask) => "Ask a question...",
    }
}
