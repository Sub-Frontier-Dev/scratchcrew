//! What became of each library that a caller of the index asked for by name (`--library`): held in
//! projects, without sources on this computer, or failed. It owns the rule that chooses the case
//! (`reached`) and the struct that `scratchcrew index --library NAME --json` prints, which the
//! notes of a worker read (`bring`). `Catalog::text` shows the same outcome as text.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::catalog::Entry;
use super::short;

/// What `scratchcrew index --library NAME --json` prints: one outcome for each name, in the order of
/// the call.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Outcomes {
    pub libraries: Vec<Asked>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Asked {
    /// The name as the caller gave it.
    pub name: String,
    pub reached: Reached,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case", deny_unknown_fields)]
pub enum Reached {
    /// The index holds it in these projects.
    Held {
        projects: Vec<Project>,
        /// Why its package registry gave nothing better, if it was asked.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        registry: Option<String>,
    },
    /// No library that the name found has its sources on this computer, or the name found none. The
    /// index cannot hold it, and a read of its files by hand finds none here either.
    NotHere { reason: String },
    /// Its sources are on this computer, but they did not come into the index, or the index gave no
    /// answer.
    Failed { reason: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub project: String,
    /// It came from the package registry for this name.
    #[serde(default)]
    pub from_registry: bool,
}

/// One library that an asked name found, in the build or in its package registry.
pub(super) struct Found<'a> {
    pub(super) entry: &'a Entry,
    /// Its sources lie on this computer.
    pub(super) here: bool,
    /// It came from the package registry for this name.
    pub(super) from_registry: bool,
}

/// The outcome for one asked name. The projects of what it found count, those from its package
/// registry in place of the others. Without a project, it failed if a library that it found has its
/// sources on this computer, and else they are not here. `registry` is why the registry gave nothing
/// better.
pub(super) fn reached(found: &[Found<'_>], registry: Option<String>) -> Reached {
    let better = found.iter().any(|f| f.from_registry && f.entry.project.is_some());
    let projects: Vec<Project> =
        found.iter().filter(|f| !better || f.from_registry).filter_map(|f| Some(Project { project: f.entry.project.clone()?, from_registry: f.from_registry })).collect();
    if !projects.is_empty() {
        return Reached::Held { projects, registry };
    }
    let mut reasons: Vec<String> =
        found.iter().map(|f| format!("{} {} is not indexed: {}", f.entry.name, f.entry.version, f.entry.note.as_deref().unwrap_or("unknown reason"))).collect();
    reasons.extend(registry.map(|why| format!("its package registry gave nothing better: {why}")));
    let reason = if reasons.is_empty() { "the index found no library of this name".to_string() } else { reasons.join(", ") };
    match found.iter().any(|f| f.here) {
        true => Reached::Failed { reason },
        false => Reached::NotHere { reason },
    }
}

/// The outcome for each wanted name: `hits` names the places of its libraries in `entries`, `fetched`
/// the projects that came from its package registry, and `registry` why that gave nothing better.
/// `here` says for each entry whether its sources lie on this computer.
pub(super) fn outcomes(wanted: &[String], hits: &[Vec<usize>], fetched: &[BTreeSet<String>], entries: &[Entry], here: &[bool], registry: Vec<Option<String>>) -> Vec<Asked> {
    let asked = wanted.iter().zip(hits).zip(fetched).zip(registry);
    asked
        .map(|(((name, hits), fetched), registry)| {
            let found: Vec<Found<'_>> = hits
                .iter()
                .filter_map(|at| {
                    let entry = entries.get(*at)?;
                    let from_registry = entry.project.as_ref().is_some_and(|p| fetched.contains(p));
                    Some(Found { entry, here: here.get(*at).copied().unwrap_or_default(), from_registry })
                })
                .collect();
            Asked { name: name.clone(), reached: reached(&found, registry) }
        })
        .collect()
}

impl Asked {
    /// The lines of the text of the index for this name.
    pub(super) fn text(&self) -> String {
        let name = &self.name;
        match &self.reached {
            Reached::Held { projects, registry } => {
                let before = registry.as_ref().map(|why| format!("Library \"{name}\": its package registry gave nothing better: {why}\n")).unwrap_or_default();
                let shown: Vec<String> = projects.iter().map(|p| if p.from_registry { format!("{} (from its package registry)", p.project) } else { p.project.clone() }).collect();
                format!("{before}Library \"{name}\": {}\n", shown.join(", "))
            }
            Reached::NotHere { reason } | Reached::Failed { reason } => format!("Library \"{name}\": {reason}\n"),
        }
    }
}

impl Outcomes {
    /// The outcomes of a call of the index that failed as a whole. A name that nothing knows has no
    /// sources on this computer. For the others the failure is not about them.
    pub fn of_error(names: &[String], error: &anyhow::Error) -> Outcomes {
        let unknown = error.downcast_ref::<Unknown>();
        let reason = short(&format!("{error:#}"));
        let reached = |name: &String| match unknown {
            Some(unknown) if unknown.name == *name => Reached::NotHere { reason: reason.clone() },
            Some(_) | None => Reached::Failed { reason: reason.clone() },
        };
        Outcomes { libraries: names.iter().map(|name| Asked { name: name.clone(), reached: reached(name) }).collect() }
    }
}

/// The error for a name that neither the build nor a package registry knows.
#[derive(Debug)]
pub(super) struct Unknown {
    pub(super) name: String,
    pub(super) text: String,
}

impl std::fmt::Display for Unknown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::error::Error for Unknown {}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, project: Option<&str>, note: Option<&str>) -> Entry {
        Entry { name: name.into(), version: "1.0".into(), project: project.map(String::from), note: note.map(String::from), ..Default::default() }
    }

    #[test]
    fn the_case_of_a_name_follows_its_projects_and_the_place_of_its_sources() {
        let held = entry("a", Some("lib-a-1.0"), None);
        let signatures = entry("a", Some("lib-a-1.0-signatures"), None);
        let registry = entry("a", Some("lib-a-2.0"), None);
        let image = entry("a", None, Some("in the image of the build, could not be read: no image was found"));
        let broken = entry("a", None, Some("no source files"));
        fn found(entry: &Entry, here: bool, from_registry: bool) -> Found<'_> {
            Found { entry, here, from_registry }
        }
        let (held, signatures, registry, image, broken) = (&held, &signatures, &registry, &image, &broken);
        let project = |name: &str, from_registry| Project { project: name.into(), from_registry };
        for (found, asked_registry, expected) in [
            (vec![found(held, true, false)], None, Reached::Held { projects: vec![project("lib-a-1.0", false)], registry: None }),
            (
                vec![found(signatures, true, false), found(registry, true, true)],
                None,
                Reached::Held { projects: vec![project("lib-a-2.0", true)], registry: None },
            ),
            (
                vec![found(signatures, true, false)],
                Some("the way to the web is closed".to_string()),
                Reached::Held { projects: vec![project("lib-a-1.0-signatures", false)], registry: Some("the way to the web is closed".into()) },
            ),
            (
                vec![found(image, false, false)],
                Some("the way to the web is closed".to_string()),
                Reached::NotHere {
                    reason: "a 1.0 is not indexed: in the image of the build, could not be read: no image was found, its package registry gave nothing better: the way to the web is closed".into(),
                },
            ),
            (vec![found(broken, true, false), found(image, false, false)], None, Reached::Failed { reason: format!("a 1.0 is not indexed: no source files, a 1.0 is not indexed: {}", image.note.as_deref().unwrap()) }),
            (vec![], None, Reached::NotHere { reason: "the index found no library of this name".into() }),
        ] {
            assert_eq!(reached(&found, asked_registry), expected);
        }
    }

    #[test]
    fn the_outcome_is_one_json_struct_and_the_same_text_as_before() {
        let asked =
            Asked { name: "a".into(), reached: Reached::Held { projects: vec![Project { project: "lib-a-2.0".into(), from_registry: true }], registry: Some("gone".into()) } };
        assert_eq!(asked.text(), "Library \"a\": its package registry gave nothing better: gone\nLibrary \"a\": lib-a-2.0 (from its package registry)\n");
        let outcomes = Outcomes { libraries: vec![asked, Asked { name: "b".into(), reached: Reached::NotHere { reason: "why".into() } }] };
        let json = serde_json::to_string(&outcomes).unwrap();
        assert_eq!(
            json,
            r#"{"libraries":[{"name":"a","reached":{"outcome":"held","projects":[{"project":"lib-a-2.0","from_registry":true}],"registry":"gone"}},{"name":"b","reached":{"outcome":"not_here","reason":"why"}}]}"#
        );
        assert_eq!(serde_json::from_str::<Outcomes>(&json).unwrap(), outcomes);
        assert!(serde_json::from_str::<Outcomes>(r#"{"libraries":[{"name":"b","reached":{"outcome":"gone_away","reason":"why"}}]}"#).is_err());
    }

    #[test]
    fn a_call_that_failed_gives_each_name_a_case() {
        let names = vec!["known".to_string(), "nobody".to_string()];
        let unknown = anyhow::Error::new(Unknown { name: "nobody".into(), text: "no package registry gives the library \"nobody\"".into() });
        let cases: Vec<&str> = Outcomes::of_error(&names, &unknown)
            .libraries
            .iter()
            .map(|a| match a.reached {
                Reached::Held { .. } => "held",
                Reached::NotHere { .. } => "not here",
                Reached::Failed { .. } => "failed",
            })
            .collect();
        assert_eq!(cases, ["failed", "not here"]);
        let other = Outcomes::of_error(&names, &anyhow::anyhow!("the graph program does not start"));
        assert!(other.libraries.iter().all(|a| a.reached == Reached::Failed { reason: "the graph program does not start".into() }));
    }
}
