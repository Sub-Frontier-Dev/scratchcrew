//! Whose libraries the call `related` asks for: those of the direct libraries, or those of the libraries that
//! the index names, such as one that holds no code and only brings others.

use anyhow::{Context, Result};
use scratchcrew_index::index::provider::Library;

use super::exact::released;

pub(crate) struct Owners(Vec<Library>);

impl Owners {
    #[cfg(test)]
    pub(crate) const DIRECT: Owners = Owners(Vec::new());

    /// From the arguments of the call: one library in JSON each, as the index writes it. None means the direct ones.
    pub(crate) fn read(arguments: &[&str]) -> Result<Owners> {
        let read = |text: &&str| serde_json::from_str(text).with_context(|| format!("this is no library: {text}"));
        Ok(Owners(arguments.iter().map(read).collect::<Result<_>>()?))
    }

    pub(crate) fn are_direct(&self) -> bool {
        self.0.is_empty()
    }

    /// The libraries that the index names.
    pub(crate) fn named(&self) -> &[Library] {
        &self.0
    }

    /// True if the library with this name and version of its author is one of them. `direct`: the project names it.
    pub(crate) fn hold(&self, name: &str, version: &str, direct: bool) -> bool {
        if self.are_direct() { direct } else { self.0.iter().any(|owner| owner.name == name && released(&owner.version) == version) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_named_owner_counts_with_its_version_and_without_the_marks_of_the_index() {
        let named = Owners::read(&[r#"{"ecosystem":"x","name":"pack","version":"1.0#ab12"}"#, r#"{"ecosystem":"x","name":"starter","version":"2.0-signatures"}"#]).unwrap();
        assert!(named.hold("pack", "1.0", false) && named.hold("starter", "2.0", false));
        assert!(!named.hold("pack", "2.0", true) && !named.hold("other", "1.0", true), "the project names them, and the index does not");
        let direct = Owners::read(&[]).unwrap();
        assert!(direct.hold("other", "1.0", true) && !direct.hold("other", "1.0", false));
        assert!(Owners::read(&["pack"]).is_err());
    }
}
