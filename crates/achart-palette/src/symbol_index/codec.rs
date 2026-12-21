//! Version 1 starts with the signature and a u16 entry count. Each record holds a u8 length
//! and plugin id, i64 activity timestamp, then a u16 length and catalog answer. The lengths
//! count bytes. All integers outside the catalog answer are little endian.

use alloc::vec;
use alloc::vec::Vec;

use achart_abi::catalog::{CatalogAnswer, CatalogError, MAX_ENTRY_BYTES, Page};
use achart_abi::manifest::{MAX_ID_LEN, valid_id};
use achart_core::Timestamp;

use super::{MAX_INDEXED_SYMBOLS, SymbolIndex};

const SIGNATURE: &[u8; 4] = b"ASI\x01";
// MessagePack adds one byte each for the answer array, page tag, entries array and nil cursor.
const MAX_ANSWER_BYTES: usize = MAX_ENTRY_BYTES + 4;

/// Maximum size of a symbol index cache in bytes. Hosts can cap reads at this limit.
pub const MAX_SYMBOL_INDEX_BYTES: usize =
    SIGNATURE.len() + 2 + MAX_INDEXED_SYMBOLS * (1 + MAX_ID_LEN + 8 + 2 + MAX_ANSWER_BYTES);

impl SymbolIndex {
    /// Encodes the local cache in plugin id then entry id order.
    ///
    /// # Errors
    ///
    /// Returns the catalog error if an entry can no longer be encoded.
    pub fn encode(&self) -> Result<Vec<u8>, CatalogError> {
        let count =
            u16::try_from(self.entries.len()).map_err(|_overflow| CatalogError::TooLarge)?;
        let mut bytes = SIGNATURE.to_vec();
        bytes.extend_from_slice(&count.to_le_bytes());
        for (plugin, entry, active) in self.entries() {
            let answer = CatalogAnswer::Page(Page {
                entries: vec![entry.clone()],
                next: None,
            })
            .encode()?;
            let len = u16::try_from(answer.len()).map_err(|_overflow| CatalogError::TooLarge)?;
            bytes.push(u8::try_from(plugin.len()).map_err(|_overflow| CatalogError::TooLarge)?);
            bytes.extend_from_slice(plugin.as_bytes());
            bytes.extend_from_slice(&active.0.to_le_bytes());
            bytes.extend_from_slice(&len.to_le_bytes());
            bytes.extend_from_slice(&answer);
        }
        Ok(bytes)
    }

    /// Restores the whole local cache, including the order in which entries will be evicted.
    ///
    /// Returns `None` for an unknown format, invalid record, repeated key or excess bytes.
    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > MAX_SYMBOL_INDEX_BYTES {
            return None;
        }
        let mut rest = bytes.strip_prefix(SIGNATURE)?;
        let count = usize::from(u16::from_le_bytes(take(&mut rest)?));
        if count > MAX_INDEXED_SYMBOLS {
            return None;
        }
        let mut index = Self::default();
        for _ in 0..count {
            let plugin_len = usize::from(*rest.split_off_first()?);
            let plugin = core::str::from_utf8(rest.split_off(..plugin_len)?).ok()?;
            if !valid_id(plugin) {
                return None;
            }
            let active = Timestamp(i64::from_le_bytes(take(&mut rest)?));
            let len = usize::from(u16::from_le_bytes(take(&mut rest)?));
            if len > MAX_ANSWER_BYTES {
                return None;
            }
            let CatalogAnswer::Page(mut page) =
                CatalogAnswer::decode(rest.split_off(..len)?).ok()?
            else {
                return None;
            };
            let entry = page.entries.pop()?;
            if page.next.is_some() || !page.entries.is_empty() {
                return None;
            }
            let key = (plugin.into(), entry.id.clone());
            if index.entries.insert(key.clone(), (entry, active)).is_some() {
                return None;
            }
            index.activity.insert((active, key));
        }
        rest.is_empty().then_some(index)
    }
}

fn take<const N: usize>(bytes: &mut &[u8]) -> Option<[u8; N]> {
    bytes.split_off(..N)?.try_into().ok()
}
