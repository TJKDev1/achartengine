//! The theme's tables: a value for some tokens, in a slot for each token.
//!
//! The theme keeps these where a `BTreeMap<Token, V>` would do, because each map type compiles to
//! its own copy of the B-tree's code, 4 to 10 KB of the web build's `.wasm` per value type
//! (#527), and the 118 tokens are known at compile time. A lookup indexes a `Vec`.

use alloc::vec::Vec;
use core::fmt;

use super::Token;
use super::tokens::{ALL, COUNT};

/// A value for some of the tokens, iterated in the order of [`Token::all`], which is the order of
/// `Token`'s `Ord`, so it lists what a `BTreeMap<Token, V>` would in the same order.
#[derive(Clone, PartialEq)]
pub(super) struct TokenMap<V> {
    /// A slot for each token, at the token's [`Token::index`]. Always [`COUNT`] long, so two
    /// maps with the same values are equal.
    slots: Vec<Option<V>>,
}

impl<V> TokenMap<V> {
    /// A map with no values.
    pub(super) fn new() -> Self {
        let mut slots = Vec::with_capacity(COUNT);
        slots.resize_with(COUNT, || None);
        Self { slots }
    }

    /// The value of `token`, if the map has one.
    pub(super) fn get(&self, token: Token) -> Option<&V> {
        self.slots.get(token.index())?.as_ref()
    }

    /// Whether the map has a value for `token`.
    pub(super) fn contains(&self, token: Token) -> bool {
        self.get(token).is_some()
    }

    /// Sets the value of `token`, replacing any it had.
    pub(super) fn insert(&mut self, token: Token, value: V) {
        if let Some(slot) = self.slots.get_mut(token.index()) {
            *slot = Some(value);
        }
    }

    /// Removes every value.
    pub(super) fn clear(&mut self) {
        self.slots.fill_with(|| None);
    }

    /// Each token that has a value, with the value, in the order of [`Token::all`].
    pub(super) fn iter(&self) -> impl Iterator<Item = (Token, &V)> {
        ALL.iter()
            .zip(&self.slots)
            .filter_map(|(&token, slot)| Some((token, slot.as_ref()?)))
    }

    /// The map with `f` applied to each value.
    pub(super) fn map<W>(self, mut f: impl FnMut(V) -> W) -> TokenMap<W> {
        TokenMap {
            slots: self
                .slots
                .into_iter()
                .map(|slot| slot.map(&mut f))
                .collect(),
        }
    }
}

impl<V> FromIterator<(Token, V)> for TokenMap<V> {
    fn from_iter<I: IntoIterator<Item = (Token, V)>>(iter: I) -> Self {
        let mut map = Self::new();
        for (token, value) in iter {
            map.insert(token, value);
        }
        map
    }
}

/// Written as a map from token to value, as a `BTreeMap<Token, V>` is.
impl<V: fmt::Debug> fmt::Debug for TokenMap<V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.iter()).finish()
    }
}

#[cfg(test)]
mod tests {
    use alloc::collections::BTreeMap;
    use alloc::format;
    use alloc::vec::Vec;

    use super::TokenMap;
    use crate::theme::{ColorToken, DashToken, Knob, Token};

    /// Tokens out of order, one of them twice: the first and last tokens, and some between.
    const ENTRIES: [(Token, u32); 5] = [
        (Token::Dash(DashToken::Series8), 1),
        (Token::Knob(Knob::Density), 2),
        (Token::Color(ColorToken::Background), 3),
        (Token::Knob(Knob::Density), 4),
        (Token::Color(ColorToken::Surface1), 5),
    ];

    #[test]
    fn holds_and_lists_what_a_btree_map_does() {
        let map: TokenMap<u32> = ENTRIES.into_iter().collect();
        let btree: BTreeMap<Token, u32> = ENTRIES.into_iter().collect();
        let listed: Vec<(Token, &u32)> = map.iter().collect();
        assert_eq!(
            listed,
            btree
                .iter()
                .map(|(&token, value)| (token, value))
                .collect::<Vec<_>>()
        );
        assert_eq!(format!("{map:?}"), format!("{btree:?}"));
        for token in Token::all() {
            assert_eq!(map.get(token), btree.get(&token), "{token:?}");
            assert_eq!(map.contains(token), btree.contains_key(&token), "{token:?}");
        }
    }

    #[test]
    fn maps_and_clears_every_value() {
        let mut map: TokenMap<u32> = ENTRIES.into_iter().collect();
        let doubled = map.clone().map(|value| value * 2);
        assert_eq!(doubled.get(Token::Knob(Knob::Density)), Some(&8));
        assert_eq!(doubled.iter().count(), 4);
        map.clear();
        assert_eq!(map, TokenMap::new());
        assert_eq!(map.iter().count(), 0);
    }
}
