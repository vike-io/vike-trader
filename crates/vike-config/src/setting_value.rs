//! **A settings or profile value, as read** (the refusal frame's spec, §1.1): [`SettingValue`], a `vike_errors::SettingSource`, so a refusal that names
//! a value a person wrote in a setting or a profile carries it as foreign words, never our own sentence. Built only by its reader, [`SettingValue::read`], inside a
//! `deserialize_with` (the settings and profile row readers); no `From`, no `Deserialize` of its own. Its impl is in the gate's `BOUNDARY_FILES` (PR
//! 1c). Not used yet: PR 4 types `RefusalConfig`'s value fields with it.

use serde::{Deserialize, Deserializer};

/// A setting's or a profile key's value, as its row or file held it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SettingValue(String);

impl SettingValue {
    /// The value a settings or profile reader read (`#[serde(deserialize_with = "vike_config::SettingValue::read")]`).
    ///
    /// # Errors
    /// The deserializer's own, for a value that is no string.
    pub fn read<'de, D: Deserializer<'de>>(reader: D) -> Result<Self, D::Error> {
        String::deserialize(reader).map(SettingValue)
    }

    /// The value as read.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl vike_errors::SettingSource for SettingValue {
    fn setting_text(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::SettingValue;

    #[derive(serde::Deserialize)]
    struct Row {
        #[serde(deserialize_with = "SettingValue::read")]
        value: SettingValue,
    }

    #[test]
    fn a_value_is_read_inside_its_field_and_is_foreign() {
        let row: Row = serde_json::from_str(r#"{"value":"x y"}"#).expect("reads");
        assert_eq!(row.value.as_str(), "x y");
        assert_eq!(vike_errors::Foreign::setting(&row.value).as_str(), "x y");
    }
}
