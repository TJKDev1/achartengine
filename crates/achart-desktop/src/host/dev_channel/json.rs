//! Building answers and reading arguments as JSON values.

use achart_core::NodeId;
use achart_dev_channel::{ErrorAnswer, ErrorKind, Json};

/// An object of `members`, in the order given: the host writes each object's keys in a fixed
/// order, so answers to the same state are the same bytes (ADR 0074).
pub(super) fn object<const N: usize>(members: [(&str, Json); N]) -> Json {
    Json::Object(
        members
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect(),
    )
}

pub(super) fn text(value: &str) -> Json {
    Json::Str(value.to_owned())
}

/// A list of texts.
pub(super) fn text_list<'a>(items: impl Iterator<Item = &'a str>) -> Json {
    Json::Array(items.map(text).collect())
}

pub(super) fn number(value: impl Into<i128>) -> Json {
    Json::Number(value.into().to_string())
}

/// A finite `f64` as a JSON number; NaN and the infinities, which JSON can't write, as text.
pub(super) fn float(value: f64) -> Json {
    if value.is_finite() {
        Json::Number(format!("{value:?}"))
    } else {
        Json::Str(format!("{value}"))
    }
}

pub(super) fn optional(value: Option<Json>) -> Json {
    value.unwrap_or(Json::Null)
}

/// A node's id as the channel writes it: its index in the graph.
pub(super) fn node(id: NodeId) -> Json {
    number(u64::try_from(id.index()).unwrap_or(u64::MAX))
}

/// The arguments of a request, which must be an object or left out.
pub(super) struct Args<'a>(&'a [(String, Json)]);

impl<'a> Args<'a> {
    pub(super) fn of(args: Option<&'a Json>) -> Result<Self, ErrorAnswer> {
        match args {
            None => Ok(Self(&[])),
            Some(Json::Object(members)) => Ok(Self(members)),
            Some(Json::Null | Json::Bool(_) | Json::Number(_) | Json::Str(_) | Json::Array(_)) => {
                Err(bad_request("the arguments must be an object"))
            }
        }
    }

    pub(super) fn get(&self, name: &str) -> Option<&'a Json> {
        self.0
            .iter()
            .find(|(member, _)| member == name)
            .map(|(_, value)| value)
    }

    /// The member `name` as a whole number of at most `max`, or `default` if it is left out.
    pub(super) fn count(&self, name: &str, default: u64, max: u64) -> Result<u64, ErrorAnswer> {
        let Some(value) = self.get(name) else {
            return Ok(default);
        };
        let Json::Number(text) = value else {
            return Err(bad_request(&format!("{name} must be a number")));
        };
        match text.parse::<u64>() {
            Ok(count) if count <= max => Ok(count),
            Ok(_) | Err(_) => Err(bad_request(&format!(
                "{name} must be a whole number from 0 to {max}"
            ))),
        }
    }

    /// The member `name` as an object's members, or `None` if it is left out.
    pub(super) fn object(&self, name: &str) -> Result<Option<&'a [(String, Json)]>, ErrorAnswer> {
        match self.get(name) {
            None => Ok(None),
            Some(Json::Object(members)) => Ok(Some(members)),
            Some(_) => Err(bad_request(&format!("{name} must be an object"))),
        }
    }

    /// The member `name` as text, which the request must give.
    pub(super) fn required_text(&self, name: &str) -> Result<&'a str, ErrorAnswer> {
        self.text(name)?
            .ok_or_else(|| bad_request(&format!("{name} is missing")))
    }

    /// Whether the member `name` is `true`. It counts as `false` if it is left out.
    pub(super) fn flag(&self, name: &str) -> Result<bool, ErrorAnswer> {
        match self.get(name) {
            None => Ok(false),
            Some(Json::Bool(value)) => Ok(*value),
            Some(_) => Err(bad_request(&format!("{name} must be true or false"))),
        }
    }

    /// The member `name` as text, or `None` if it is left out.
    pub(super) fn text(&self, name: &str) -> Result<Option<&'a str>, ErrorAnswer> {
        match self.get(name) {
            None => Ok(None),
            Some(Json::Str(value)) => Ok(Some(value)),
            Some(_) => Err(bad_request(&format!("{name} must be text"))),
        }
    }

    /// The member `name` as a node id, or `None` if it is left out.
    pub(super) fn node_id(&self, name: &str) -> Result<Option<NodeId>, ErrorAnswer> {
        if self.get(name).is_none() {
            return Ok(None);
        }
        let index = self.count(name, 0, u64::MAX)?;
        let index = usize::try_from(index).map_err(|_too_large| bad_request("no such node"))?;
        Ok(Some(NodeId::from_index(index)))
    }

    /// The member `name` as a list of node ids, or `None` if it is left out.
    pub(super) fn node_ids(&self, name: &str) -> Result<Option<Vec<NodeId>>, ErrorAnswer> {
        let Some(value) = self.get(name) else {
            return Ok(None);
        };
        let Json::Array(items) = value else {
            return Err(bad_request(&format!("{name} must be a list of node ids")));
        };
        items
            .iter()
            .map(|item| match item {
                Json::Number(text) => {
                    text.parse::<usize>()
                        .map(NodeId::from_index)
                        .map_err(|_not_an_index| {
                            bad_request(&format!("{name} must be a list of node ids"))
                        })
                }
                Json::Null | Json::Bool(_) | Json::Str(_) | Json::Array(_) | Json::Object(_) => {
                    Err(bad_request(&format!("{name} must be a list of node ids")))
                }
            })
            .collect::<Result<_, _>>()
            .map(Some)
    }
}

pub(super) fn bad_request(message: &str) -> ErrorAnswer {
    error(ErrorKind::BadRequest, message)
}

pub(super) fn error(kind: ErrorKind, message: &str) -> ErrorAnswer {
    ErrorAnswer {
        kind,
        message: message.to_owned(),
    }
}
