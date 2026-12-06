//! Schemas: the shape of a dataset without its values, used to check graph connections
//! (DESIGN §6.2).

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::column::ColumnType;

/// The columns of a dataset and the type of its key, without any values.
///
/// An output port's schema lists every column the node produces, key included. An input port's
/// schema lists only the columns the node reads by name, so an SMA input that needs `close`
/// accepts full OHLCV bars. [`satisfies`](Self::satisfies) checks one against the other.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Schema {
    /// The columns, by name and type.
    pub columns: Vec<ColumnSpec>,
    /// The type of the key column, or `None` for a dataset without a key.
    ///
    /// The key is matched by type alone, so an input that needs a time key accepts one called
    /// `t` or `time`. An input lists the key column in `columns` only if it needs that name.
    pub key: Option<ColumnType>,
    /// What the port is, beyond its columns: on an output what it carries, on an input what it
    /// needs. An output satisfies an input only if it has every tag the input lists.
    ///
    /// The core gives tags no meaning. The host gives a plugin's ports the tags its grants
    /// allow, such as `orders` for a strategy's orders, so an output with the right columns
    /// but without the grant can't feed a broker (ADR 0031).
    pub tags: Vec<String>,
}

impl Schema {
    /// Checks that a dataset with this schema has everything `required` asks for.
    ///
    /// Extra columns and tags are fine. If `required` has no key, any key or none is fine.
    ///
    /// # Errors
    ///
    /// The tags are checked first, then the key, then the required columns in order. The first
    /// failure is returned.
    pub fn satisfies(&self, required: &Self) -> Result<(), SchemaMismatch> {
        if let Some(tag) = required.tags.iter().find(|tag| !self.tags.contains(tag)) {
            return Err(SchemaMismatch::MissingTag { tag: tag.clone() });
        }
        if let Some(expected) = required.key {
            match self.key {
                None => return Err(SchemaMismatch::MissingKey { expected }),
                Some(found) if found != expected => {
                    return Err(SchemaMismatch::KeyType { expected, found });
                }
                Some(_) => {}
            }
        }
        required
            .columns
            .iter()
            .try_for_each(|needed| self.check_column(needed))
    }

    fn check_column(&self, needed: &ColumnSpec) -> Result<(), SchemaMismatch> {
        let Some(column) = self.columns.iter().find(|c| c.name == needed.name) else {
            return Err(SchemaMismatch::MissingColumn {
                column: needed.name.clone(),
            });
        };
        if column.column_type == needed.column_type {
            Ok(())
        } else {
            Err(SchemaMismatch::ColumnType {
                column: needed.name.clone(),
                expected: needed.column_type,
                found: column.column_type,
            })
        }
    }
}

/// A column's name and type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnSpec {
    /// Name of the column.
    pub name: String,
    /// Type of its values.
    pub column_type: ColumnType,
}

impl ColumnSpec {
    /// Creates a column spec from a name and a type.
    #[must_use]
    pub fn new(name: impl Into<String>, column_type: ColumnType) -> Self {
        Self {
            name: name.into(),
            column_type,
        }
    }
}

/// Why a schema doesn't satisfy another, from [`Schema::satisfies`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SchemaMismatch {
    /// A required tag is missing, so the output isn't the kind of port the input takes.
    MissingTag {
        /// The tag the input needs.
        tag: String,
    },
    /// A key is required, but there is none.
    MissingKey {
        /// The required key type.
        expected: ColumnType,
    },
    /// The key has the wrong type.
    KeyType {
        /// The required key type.
        expected: ColumnType,
        /// The key type there is.
        found: ColumnType,
    },
    /// A required column is missing.
    MissingColumn {
        /// Name of the missing column.
        column: String,
    },
    /// A required column has the wrong type.
    ColumnType {
        /// Name of the column.
        column: String,
        /// The required type.
        expected: ColumnType,
        /// The type there is.
        found: ColumnType,
    },
}

impl fmt::Display for SchemaMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingTag { tag } => write!(f, "isn't tagged `{tag}`, which is needed"),
            Self::MissingKey { expected } => {
                write!(f, "has no key, but a {expected:?} key is needed")
            }
            Self::KeyType { expected, found } => {
                write!(f, "has a {found:?} key, but a {expected:?} key is needed")
            }
            Self::MissingColumn { column } => write!(f, "has no column named `{column}`"),
            Self::ColumnType {
                column,
                expected,
                found,
            } => write!(
                f,
                "has column `{column}` as {found:?}, but {expected:?} is needed"
            ),
        }
    }
}

impl core::error::Error for SchemaMismatch {}

#[cfg(test)]
mod tests {
    use super::{ColumnSpec, Schema, SchemaMismatch};
    use crate::column::ColumnType;
    use alloc::borrow::ToOwned;
    use alloc::string::ToString;
    use alloc::vec;

    fn bars() -> Schema {
        Schema {
            columns: vec![
                ColumnSpec::new("t", ColumnType::Timestamp),
                ColumnSpec::new("close", ColumnType::F64),
                ColumnSpec::new("volume", ColumnType::I64),
            ],
            key: Some(ColumnType::Timestamp),
            tags: vec![],
        }
    }

    fn needs(column: &str, column_type: ColumnType, key: Option<ColumnType>) -> Schema {
        Schema {
            columns: vec![ColumnSpec::new(column, column_type)],
            key,
            tags: vec![],
        }
    }

    #[test]
    fn extra_columns_are_fine() {
        let close = needs("close", ColumnType::F64, Some(ColumnType::Timestamp));
        assert_eq!(bars().satisfies(&close), Ok(()), "bars have a close column");
    }

    #[test]
    fn the_key_is_matched_by_type_not_name() {
        let renamed = Schema {
            columns: vec![
                ColumnSpec::new("time", ColumnType::Timestamp),
                ColumnSpec::new("close", ColumnType::F64),
            ],
            key: Some(ColumnType::Timestamp),
            tags: vec![],
        };
        let close = needs("close", ColumnType::F64, Some(ColumnType::Timestamp));
        assert_eq!(renamed.satisfies(&close), Ok(()), "key called `time`");
    }

    #[test]
    fn no_required_key_accepts_any_key() {
        let close = needs("close", ColumnType::F64, None);
        assert_eq!(bars().satisfies(&close), Ok(()), "keyed bars");
        let unkeyed = Schema {
            key: None,
            ..bars()
        };
        assert_eq!(unkeyed.satisfies(&close), Ok(()), "unkeyed bars");
    }

    #[test]
    fn each_mismatch_is_reported() {
        let unkeyed = Schema {
            key: None,
            ..bars()
        };
        let cases = [
            (
                unkeyed,
                needs("close", ColumnType::F64, Some(ColumnType::Timestamp)),
                SchemaMismatch::MissingKey {
                    expected: ColumnType::Timestamp,
                },
            ),
            (
                bars(),
                needs("close", ColumnType::F64, Some(ColumnType::F64)),
                SchemaMismatch::KeyType {
                    expected: ColumnType::F64,
                    found: ColumnType::Timestamp,
                },
            ),
            (
                bars(),
                needs("high", ColumnType::F64, None),
                SchemaMismatch::MissingColumn {
                    column: "high".to_owned(),
                },
            ),
            (
                bars(),
                needs("volume", ColumnType::F64, None),
                SchemaMismatch::ColumnType {
                    column: "volume".to_owned(),
                    expected: ColumnType::F64,
                    found: ColumnType::I64,
                },
            ),
        ];
        for (schema, required, mismatch) in cases {
            assert_eq!(
                schema.satisfies(&required),
                Err(mismatch.clone()),
                "{mismatch}"
            );
        }
    }

    fn tagged(schema: Schema, tags: &[&str]) -> Schema {
        Schema {
            tags: tags.iter().map(|&tag| tag.to_owned()).collect(),
            ..schema
        }
    }

    #[test]
    fn an_output_needs_every_tag_the_input_needs() {
        let orders = needs("quantity", ColumnType::F64, Some(ColumnType::Timestamp));
        let live = tagged(orders.clone(), &["orders", "orders-live"]);
        let cases = [
            (&[][..], Some("orders")),
            (&["orders"], Some("orders-live")),
            (&["orders-live"], Some("orders")),
            (&["orders", "orders-live"], None),
            (&["other", "orders-live", "orders"], None),
        ];
        for (tags, missing) in cases {
            let expected = missing.map_or(Ok(()), |tag| {
                Err(SchemaMismatch::MissingTag {
                    tag: tag.to_owned(),
                })
            });
            assert_eq!(
                tagged(orders.clone(), tags).satisfies(&live),
                expected,
                "an output tagged {tags:?}"
            );
        }
        assert_eq!(
            tagged(orders.clone(), &["orders"]).satisfies(&orders),
            Ok(()),
            "an input without tags takes a tagged output"
        );
    }

    #[test]
    fn the_tags_are_checked_before_the_key() {
        let required = tagged(
            needs("high", ColumnType::F64, Some(ColumnType::I64)),
            &["orders"],
        );
        assert!(
            matches!(
                bars().satisfies(&required),
                Err(SchemaMismatch::MissingTag { .. })
            ),
            "a missing tag, a wrong key and a missing column: the tag is reported"
        );
    }

    #[test]
    fn the_key_is_checked_before_the_columns() {
        let required = needs("high", ColumnType::F64, Some(ColumnType::I64));
        assert!(
            matches!(
                bars().satisfies(&required),
                Err(SchemaMismatch::KeyType { .. })
            ),
            "wrong key and missing column: the key is reported"
        );
    }

    #[test]
    fn error_messages() {
        let cases = [
            (
                SchemaMismatch::MissingTag {
                    tag: "orders".to_owned(),
                },
                "isn't tagged `orders`, which is needed",
            ),
            (
                SchemaMismatch::MissingKey {
                    expected: ColumnType::Timestamp,
                },
                "has no key, but a Timestamp key is needed",
            ),
            (
                SchemaMismatch::KeyType {
                    expected: ColumnType::Timestamp,
                    found: ColumnType::F64,
                },
                "has a F64 key, but a Timestamp key is needed",
            ),
            (
                SchemaMismatch::MissingColumn {
                    column: "close".to_owned(),
                },
                "has no column named `close`",
            ),
            (
                SchemaMismatch::ColumnType {
                    column: "volume".to_owned(),
                    expected: ColumnType::F64,
                    found: ColumnType::I64,
                },
                "has column `volume` as I64, but F64 is needed",
            ),
        ];
        for (mismatch, message) in cases {
            assert_eq!(mismatch.to_string(), message, "message for {mismatch:?}");
        }
    }
}
