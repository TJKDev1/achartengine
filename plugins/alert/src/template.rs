//! An alert's text, with `{column}` replaced by a row's value in that column.

use achart_sdk::core::{Column, ColumnValues, Dataset};

/// A text with placeholders, parsed once when the node is built.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Template {
    parts: Vec<Part>,
}

#[derive(Clone, Debug, PartialEq)]
enum Part {
    Text(String),
    /// The name of the column whose value goes here.
    Column(String),
}

impl Template {
    /// Parses `text`, in which `{name}` stands for the value in column `name`, and `{{` and `}}`
    /// for `{` and `}`.
    ///
    /// # Errors
    ///
    /// If a `{` has no `}` after it, a `}` is neither doubled nor closes a name, or a name is
    /// empty.
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        let mut parts = Vec::new();
        let mut literal = String::new();
        let mut rest = text;
        while let Some(brace) = rest.find(['{', '}']) {
            let (before, from_brace) = rest.split_at(brace);
            literal.push_str(before);
            if let Some(after) = from_brace
                .strip_prefix("{{")
                .or_else(|| from_brace.strip_prefix("}}"))
            {
                literal.push_str(from_brace.get(..1).unwrap_or_default());
                rest = after;
                continue;
            }
            let Some(inside) = from_brace.strip_prefix('{') else {
                return Err(format!("the text has a `}}` without a `{{`: {text:?}"));
            };
            let Some((name, after)) = inside.split_once('}') else {
                return Err(format!("the text has a `{{` without a `}}`: {text:?}"));
            };
            if name.is_empty() || name.contains('{') {
                return Err(format!(
                    "each `{{` in the text must have a column's name and a `}}` after it: \
                     {text:?}"
                ));
            }
            if !literal.is_empty() {
                parts.push(Part::Text(core::mem::take(&mut literal)));
            }
            parts.push(Part::Column(name.into()));
            rest = after;
        }
        literal.push_str(rest);
        if !literal.is_empty() {
            parts.push(Part::Text(literal));
        }
        Ok(Self { parts })
    }

    /// The text for `row` of `rows`.
    ///
    /// # Errors
    ///
    /// If `rows` has no column a placeholder names.
    pub(crate) fn render(&self, rows: &Dataset, row: usize) -> Result<String, String> {
        let mut text = String::new();
        for part in &self.parts {
            match part {
                Part::Text(literal) => text.push_str(literal),
                Part::Column(name) => {
                    let column = rows
                        .column(name)
                        .ok_or_else(|| format!("the input has no column `{name}`"))?;
                    text.push_str(&value(column, row));
                }
            }
        }
        Ok(text)
    }
}

/// The value of `column` in `row`, or `-` if the row has none.
fn value(column: &Column, row: usize) -> String {
    if !column.is_valid(row) {
        return "-".into();
    }
    let value = match &column.values {
        ColumnValues::F64(values) => values.get(row).map(ToString::to_string),
        ColumnValues::I64(values) => values.get(row).map(ToString::to_string),
        ColumnValues::Timestamp(values) => values.get(row).map(|time| time.0.to_string()),
        ColumnValues::Str(values) => values.get(row).map(String::from),
        ColumnValues::Bool(values) => values.get(row).map(ToString::to_string),
    };
    value.unwrap_or_else(|| "-".into())
}

#[cfg(test)]
mod tests;
