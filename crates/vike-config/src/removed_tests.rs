//! `removed`'s unit tests: the `env` helper every family shares lives here, one child per family.

use super::*;

fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect()
}

#[path = "removed_tests/constructors.rs"]
#[cfg(test)]
mod constructors;
#[path = "removed_tests/decision_0111.rs"]
#[cfg(test)]
mod decision_0111;
#[path = "removed_tests/project_file.rs"]
#[cfg(test)]
mod project_file;
#[path = "removed_tests/refusal.rs"]
#[cfg(test)]
mod refusal;
#[path = "removed_tests/tools_and_halt.rs"]
#[cfg(test)]
mod tools_and_halt;
#[path = "removed_tests/venues.rs"]
#[cfg(test)]
mod venues;
