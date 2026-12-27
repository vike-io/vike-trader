//! **A strategy header's value, as read** (the refusal frame's spec, §1.1): [`StrategyHeaderValue`], a `vike_errors::SettingSource`, so a refusal that names
//! what a strategy file's header says carries it as foreign words, never our own sentence. Built only by its reader, [`StrategyHeaderValue::read`], inside a
//! `deserialize_with` (the strategy header's toml reader; vike-strategy cannot link vike-config, a layer beside it); no `From`, no `Deserialize` of its own. Its impl is in the gate's `BOUNDARY_FILES` (PR
//! 1c). Not used yet: PR 4 types the header and param notes with it.

use serde::{Deserialize, Deserializer};

/// A value of a strategy file's header, as the file held it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StrategyHeaderValue(String);

impl StrategyHeaderValue {
    /// The value a strategy header's toml reader read (`#[serde(deserialize_with = "vike_strategy::file::StrategyHeaderValue::read")]`).
    ///
    /// # Errors
    /// The deserializer's own, for a value that is no string.
    pub fn read<'de, D: Deserializer<'de>>(reader: D) -> Result<Self, D::Error> {
        String::deserialize(reader).map(StrategyHeaderValue)
    }

    /// The value as read.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl vike_errors::SettingSource for StrategyHeaderValue {
    fn setting_text(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::StrategyHeaderValue;

    #[derive(serde::Deserialize)]
    struct Row {
        #[serde(deserialize_with = "StrategyHeaderValue::read")]
        value: StrategyHeaderValue,
    }

    #[test]
    fn a_value_is_read_inside_its_field_and_is_foreign() {
        let row: Row = serde_json::from_str(r#"{"value":"x y"}"#).expect("reads");
        assert_eq!(row.value.as_str(), "x y");
        assert_eq!(vike_errors::Foreign::setting(&row.value).as_str(), "x y");
    }
}
