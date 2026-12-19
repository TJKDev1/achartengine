//! Reading named members of a JSON object, shared by the messages and the discovery file.

use achart_json::Json;

use crate::message::ParseError;

/// The members of a JSON object. Members this crate doesn't know are ignored, so a newer peer
/// can add fields without a protocol change (ADR 0074).
pub(crate) struct Fields<'a>(&'a [(String, Json)]);

impl<'a> Fields<'a> {
    /// The members of an object.
    pub(crate) fn new(members: &'a [(String, Json)]) -> Self {
        Self(members)
    }

    /// The members of `value`, which must be an object.
    pub(crate) fn of(value: &'a Json) -> Result<Self, ParseError> {
        let Json::Object(members) = value else {
            return Err(ParseError::NotObject);
        };
        Ok(Self(members))
    }

    pub(crate) fn get(&self, name: &str) -> Option<&'a Json> {
        self.0
            .iter()
            .find(|(member, _)| member == name)
            .map(|(_, value)| value)
    }

    pub(crate) fn required(&self, name: &'static str) -> Result<&'a Json, ParseError> {
        self.get(name).ok_or(ParseError::Missing(name))
    }

    pub(crate) fn u64(&self, name: &'static str) -> Result<u64, ParseError> {
        let Json::Number(text) = self.required(name)? else {
            return Err(ParseError::Invalid(name));
        };
        text.parse().ok().ok_or(ParseError::Invalid(name))
    }

    pub(crate) fn u32(&self, name: &'static str) -> Result<u32, ParseError> {
        u32::try_from(self.u64(name)?)
            .ok()
            .ok_or(ParseError::Invalid(name))
    }

    pub(crate) fn str(&self, name: &'static str) -> Result<&'a str, ParseError> {
        let Json::Str(text) = self.required(name)? else {
            return Err(ParseError::Invalid(name));
        };
        Ok(text)
    }
}

/// Removes the member `name` from an object's members and returns its value.
pub(crate) fn take_member(members: &mut Vec<(String, Json)>, name: &str) -> Option<Json> {
    let index = members.iter().position(|(member, _)| member == name)?;
    Some(members.swap_remove(index).1)
}

/// A JSON number from an unsigned integer.
pub(crate) fn number(value: impl Into<u64>) -> Json {
    Json::Number(value.into().to_string())
}

/// A JSON string.
pub(crate) fn string(value: &str) -> Json {
    Json::Str(value.to_owned())
}

/// A JSON object member.
pub(crate) fn member(name: &str, value: Json) -> (String, Json) {
    (name.to_owned(), value)
}
