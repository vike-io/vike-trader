//! **A saved run's words, as read** (the refusal frame's spec, §1.1): [`SavedWords`], a `vike_errors::SettingSource`, so a refusal that names
//! the words an older build saved in a run's row carries it as foreign words, never our own sentence. Built only by its reader, [`SavedWords::read`], inside a
//! `deserialize_with` (the run store's reader); no `From`, no `Deserialize` of its own. Its impl is in the gate's `BOUNDARY_FILES` (PR
//! 1c). Not used yet: PR 6 types `RefusalBacktesthubLegacy::Words` with it.

use serde::{Deserialize, Deserializer};

/// Words an older build saved in a run's row, as read back.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SavedWords(String);

impl SavedWords {
    /// The value a run store's reader read (`#[serde(deserialize_with = "vike_runs::SavedWords::read")]`).
    ///
    /// # Errors
    /// The deserializer's own, for a value that is no string.
    pub fn read<'de, D: Deserializer<'de>>(reader: D) -> Result<Self, D::Error> {
        String::deserialize(reader).map(SavedWords)
    }

    /// The value as read.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl vike_errors::SettingSource for SavedWords {
    fn setting_text(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::SavedWords;

    #[derive(serde::Deserialize)]
    struct Row {
        #[serde(deserialize_with = "SavedWords::read")]
        value: SavedWords,
    }

    #[test]
    fn a_value_is_read_inside_its_field_and_is_foreign() {
        let row: Row = serde_json::from_str(r#"{"value":"x y"}"#).expect("reads");
        assert_eq!(row.value.as_str(), "x y");
        assert_eq!(vike_errors::Foreign::setting(&row.value).as_str(), "x y");
    }
}
