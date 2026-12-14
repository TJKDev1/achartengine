//! Widget keys: how `Ui` knows a widget from one tree to the next.

/// The name a panel gives a widget, the same each time it builds the tree, under which [`Ui`]
/// keeps the widget's focus, hover, scroll and caret, and which the widget's semantic node
/// carries as its id.
///
/// Two widgets in one tree must not share a key, and none may be `Key(0)`, the semantic tree's
/// node for the panel itself. A list's rows are keyed by [`Rows::key`](crate::Rows::key), or by
/// their index under the list's key; a panel names a row by what it shows, such as its symbol,
/// so the row keeps its hover when rows above it change. [`Key::named`] makes a key from a name,
/// such as a setting's, for screens built from data.
///
/// [`Ui`]: crate::Ui
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key(pub u64);

impl Key {
    /// The key for `name`, such as a setting's name in a form built from a schema: the 64-bit
    /// FNV-1a hash of its bytes, mixed as [`Key::child`] mixes, the same on every machine.
    #[must_use]
    pub const fn named(name: &str) -> Self {
        let mut bytes = name.as_bytes();
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        while let [byte, rest @ ..] = bytes {
            hash = (hash ^ *byte as u64).wrapping_mul(0x0000_0100_0000_01b3);
            bytes = rest;
        }
        Self(hash).child(0)
    }

    /// The key of this widget's part or child named `n`, such as a row of a list.
    ///
    /// It mixes the two numbers with SplitMix64's finalizer, so keys derived from different
    /// parents or different `n` rarely meet; the result is the same on every machine.
    #[must_use]
    pub const fn child(self, n: u64) -> Self {
        let mut z = self.0
            ^ n.wrapping_add(0x9e37_79b9_7f4a_7c15)
                .wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        Self(z ^ (z >> 31))
    }
}

#[cfg(test)]
mod tests {
    use super::Key;

    #[test]
    fn child_keys_differ_by_parent_and_name_and_repeat_exactly() {
        let list = Key(7);
        let keys = [list.child(0), list.child(1), Key(8).child(0), list];
        for (i, a) in keys.iter().enumerate() {
            for b in keys.iter().skip(i + 1) {
                assert_ne!(a, b, "{a:?} and {b:?}");
            }
        }
        assert_eq!(list.child(1), Key(7).child(1), "the same each time");
        // A fixed value, so a change to the mixing shows up here rather than in a panel's
        // saved hover.
        assert_eq!(Key(0).child(0), Key(0x5c47_22af_355e_9512), "zero, zero");
    }
}
