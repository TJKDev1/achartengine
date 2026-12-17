//! Small sorted `Vec`-backed maps and sets for [`Graph`](super::Graph)'s tables.
//!
//! A workspace holds at most a few windows, charts, layers, owners and drawings. Keeping them in
//! sorted `Vec`s preserves O(log n) lookup and key-ordered iteration while avoiding six separate
//! `BTreeMap`/`BTreeSet` instantiations in the lite `.wasm` (#527).

use alloc::vec::Vec;
use core::borrow::Borrow;
use core::mem;

/// A sorted `Vec`-backed map keyed by `K`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SortedMap<K, V> {
    entries: Vec<(K, V)>,
}

impl<K, V> Default for SortedMap<K, V> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
        }
    }
}

impl<K: Ord, V> SortedMap<K, V> {
    pub(super) fn get<Q: Ord + ?Sized>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        let index = self.index_of(key).ok()?;
        self.entries.get(index).map(|(_, value)| value)
    }

    pub(super) fn get_mut<Q: Ord + ?Sized>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
    {
        let index = self.index_of(key).ok()?;
        self.entries.get_mut(index).map(|(_, value)| value)
    }

    pub(super) fn contains_key<Q: Ord + ?Sized>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
    {
        self.index_of(key).is_ok()
    }

    pub(super) fn insert(&mut self, key: K, value: V) -> Option<V> {
        match self.index_of(&key) {
            Ok(index) => self
                .entries
                .get_mut(index)
                .map(|(_, slot)| mem::replace(slot, value)),
            Err(index) => {
                self.entries.insert(index, (key, value));
                None
            }
        }
    }

    pub(super) fn remove<Q: Ord + ?Sized>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
    {
        let index = self.index_of(key).ok()?;
        Some(self.entries.remove(index).1)
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.entries.iter().map(|(key, value)| (key, value))
    }

    pub(super) fn keys(&self) -> impl Iterator<Item = &K> {
        self.entries.iter().map(|(key, _)| key)
    }

    pub(super) fn values(&self) -> impl Iterator<Item = &V> {
        self.entries.iter().map(|(_, value)| value)
    }

    fn index_of<Q: Ord + ?Sized>(&self, key: &Q) -> Result<usize, usize>
    where
        K: Borrow<Q>,
    {
        self.entries
            .binary_search_by(|(entry, _)| entry.borrow().cmp(key))
    }
}

/// A sorted `Vec`-backed set of `K`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SortedSet<K> {
    items: Vec<K>,
}

impl<K> Default for SortedSet<K> {
    fn default() -> Self {
        Self { items: Vec::new() }
    }
}

impl<K: Ord> SortedSet<K> {
    pub(super) fn contains<Q: Ord + ?Sized>(&self, item: &Q) -> bool
    where
        K: Borrow<Q>,
    {
        self.items
            .binary_search_by(|entry| entry.borrow().cmp(item))
            .is_ok()
    }

    pub(super) fn insert(&mut self, item: K) -> bool {
        match self.items.binary_search(&item) {
            Ok(_) => false,
            Err(index) => {
                self.items.insert(index, item);
                true
            }
        }
    }

    pub(super) fn remove<Q: Ord + ?Sized>(&mut self, item: &Q) -> bool
    where
        K: Borrow<Q>,
    {
        let Ok(index) = self
            .items
            .binary_search_by(|entry| entry.borrow().cmp(item))
        else {
            return false;
        };
        self.items.remove(index);
        true
    }

    pub(super) fn extend(&mut self, items: impl IntoIterator<Item = K>) {
        for item in items {
            self.insert(item);
        }
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &K> {
        self.items.iter()
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec;
    use alloc::vec::Vec;

    use super::{SortedMap, SortedSet};

    #[test]
    fn sorted_map_keeps_entries_in_key_order() {
        let mut map: SortedMap<Vec<u8>, u32> = SortedMap::default();
        assert_eq!(map.insert(vec![2], 20), None, "insert first");
        assert_eq!(map.insert(vec![1], 10), None, "insert before first");
        assert_eq!(map.insert(vec![3], 30), None, "insert at end");
        assert_eq!(map.insert(vec![2], 25), Some(20), "replace existing");
        assert!(map.contains_key([2_u8].as_slice()), "contains inserted key");
        assert!(!map.contains_key([4_u8].as_slice()), "lacks missing key");
        assert_eq!(map.get([1_u8].as_slice()), Some(&10), "get existing");
        assert_eq!(map.get([4_u8].as_slice()), None, "get missing");
        if let Some(value) = map.get_mut([3_u8].as_slice()) {
            *value = 35;
        }
        assert_eq!(
            map.keys().cloned().collect::<Vec<_>>(),
            vec![vec![1], vec![2], vec![3]],
            "keys in order"
        );
        assert_eq!(
            map.values().copied().collect::<Vec<_>>(),
            vec![10, 25, 35],
            "values in key order"
        );
        assert_eq!(
            map.iter().map(|(k, &v)| (k.clone(), v)).collect::<Vec<_>>(),
            vec![(vec![1], 10), (vec![2], 25), (vec![3], 35)],
            "iter in key order"
        );
        assert_eq!(map.remove([2_u8].as_slice()), Some(25), "remove existing");
        assert_eq!(map.remove([2_u8].as_slice()), None, "remove absent");
        assert_eq!(
            map.values().copied().collect::<Vec<_>>(),
            vec![10, 35],
            "remaining values stay ordered"
        );
    }

    #[test]
    fn sorted_set_keeps_unique_items_in_order() {
        let mut set: SortedSet<u32> = SortedSet::default();
        assert!(set.insert(3), "first insert");
        assert!(set.insert(1), "insert before");
        assert!(!set.insert(3), "duplicate insert");
        set.extend([2, 1, 4]);
        assert!(set.contains(&2), "contains extended");
        assert!(!set.contains(&5), "lacks missing");
        assert_eq!(
            set.iter().copied().collect::<Vec<_>>(),
            vec![1, 2, 3, 4],
            "items in order"
        );
        assert!(set.remove(&2), "remove existing");
        assert!(!set.remove(&2), "remove absent");
        assert_eq!(
            set.iter().copied().collect::<Vec<_>>(),
            vec![1, 3, 4],
            "remaining items stay ordered"
        );
    }
}
