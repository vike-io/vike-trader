//! **A word a person sent in a request** (the refusal frame's spec, §1.1): [`RequestWord`], the one
//! `vike_errors::RequestSource`, so a refusal that names what the person asked for carries it as foreign words and
//! never our own sentence. A hub reads one only inside its request decoder's `deserialize_with` ([`read`],
//! [`read_option`], [`read_vec`]); a client builds one from what a person typed ([`RequestWord::of`], in the gate's
//! `REQUEST_WORD_FILES`, PR 1c). It has no `Deserialize`, no `From` and no `FromStr`. Not used yet.
//!
//! ```compile_fail
//! let _: vike_hub_protocol::request_word::RequestWord = serde_json::from_str("\"ours\"").unwrap();
//! ```

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A word a person sent, as sent.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RequestWord(String);

impl RequestWord {
    /// What a person typed, as a client sends it.
    #[must_use]
    pub fn of(word: String) -> Self {
        RequestWord(word)
    }

    /// The word.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Serialize for RequestWord {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl vike_errors::RequestSource for RequestWord {
    fn request_text(&self) -> &str {
        &self.0
    }
}

/// A request field's word, read (`#[serde(deserialize_with = "vike_hub_protocol::request_word::read")]`).
///
/// # Errors
/// The deserializer's own, for a value that is no string.
pub fn read<'de, D: Deserializer<'de>>(reader: D) -> Result<RequestWord, D::Error> {
    String::deserialize(reader).map(RequestWord)
}

/// An optional request field's word, read.
///
/// # Errors
/// The deserializer's own.
pub fn read_option<'de, D: Deserializer<'de>>(reader: D) -> Result<Option<RequestWord>, D::Error> {
    Ok(Option::<String>::deserialize(reader)?.map(RequestWord))
}

/// A request field's words, read.
///
/// # Errors
/// The deserializer's own.
pub fn read_vec<'de, D: Deserializer<'de>>(reader: D) -> Result<Vec<RequestWord>, D::Error> {
    Ok(Vec::<String>::deserialize(reader)?.into_iter().map(RequestWord).collect())
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::RequestWord;

    #[derive(Deserialize)]
    struct Asked {
        #[serde(deserialize_with = "super::read")]
        symbol: RequestWord,
        #[serde(default, deserialize_with = "super::read_option")]
        label: Option<RequestWord>,
        #[serde(deserialize_with = "super::read_vec")]
        venues: Vec<RequestWord>,
    }

    #[test]
    fn a_request_word_is_read_only_inside_its_field_and_writes_as_sent() {
        let asked: Asked =
            serde_json::from_str(r#"{"symbol":"BTC/USDT","venues":["a","b"]}"#).expect("reads");
        assert_eq!(asked.symbol.as_str(), "BTC/USDT");
        assert_eq!(asked.label, None);
        assert_eq!(asked.venues, [RequestWord::of("a".into()), RequestWord::of("b".into())]);
        assert_eq!(vike_errors::Foreign::request(&asked.symbol).as_str(), "BTC/USDT");
        assert_eq!(serde_json::to_string(&asked.symbol).expect("writes"), r#""BTC/USDT""#);
    }
}
