//! The libraries of several runs of one build. A later run leaves out a server that gave no answer, so it can lack
//! what the first one has. It only adds: the first run is the graph of the project.

use std::collections::BTreeSet;

use super::build::{Artifact, Coordinate};

fn is_there(library: &Artifact) -> bool {
    library.unresolved.is_none()
}

fn has_archive(library: &Artifact) -> bool {
    library.sources.is_some() || library.binary.is_some()
}

/// The libraries of `first`, and from `next` those that are missing there. A library that `first` has in another
/// version stays in that version. One that `first` only wanted gives way to the version that `next` has.
pub(super) fn filled(first: Vec<Artifact>, next: Vec<Artifact>) -> Vec<Artifact> {
    let there: BTreeSet<(String, String)> = first.iter().filter(|library| is_there(library)).map(|library| library.at.key()).collect();
    let still_wanted: BTreeSet<Coordinate> = next.iter().filter(|library| !is_there(library)).map(|library| library.at.clone()).collect();
    let brought: BTreeSet<(String, String)> = next.iter().filter(|library| is_there(library)).map(|library| library.at.key()).collect();
    let mut libraries: Vec<Artifact> =
        first.into_iter().filter(|library| is_there(library) || still_wanted.contains(&library.at) || !brought.contains(&library.at.key())).collect();
    for library in next {
        let same = libraries.iter_mut().find(|known| known.at == library.at);
        if let Some(known) = same {
            if is_there(&library) && !has_archive(known) && (has_archive(&library) || !is_there(known)) {
                *known = Artifact { direct: known.direct || library.direct, ..library };
            } else if known.binary.is_some() && known.binary == library.binary && known.sources.is_none() {
                known.sources = library.sources;
            }
        } else if !there.contains(&library.at.key()) {
            libraries.push(library);
        }
    }
    libraries.sort_by(|a, b| a.at.cmp(&b.at));
    libraries
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `name version` with an archive of `run`, or `name version?` for a library that the run did not get.
    fn library(text: &str, run: &str) -> Artifact {
        let (name, version) = text.split_once(' ').unwrap();
        let at = |version: &str| Coordinate::new("io.demo", name, version).unwrap();
        match version.strip_suffix('?') {
            Some(version) => Artifact { at: at(version), unresolved: Some(run.into()), ..Default::default() },
            None => Artifact { at: at(version), binary: Some(format!("/{run}/{name}.jar").into()), ..Default::default() },
        }
    }

    #[test]
    fn a_later_run_only_adds_to_the_first_one() {
        for (what, first, next, expected) in [
            (
                "a server is down, and its other libraries are in the cache",
                &["a 1", "b 1", "c 1?"][..],
                &["a 1?", "b 1?", "c 1?"][..],
                &["a 1 first", "b 1 first", "c 1? first"][..],
            ),
            ("another server has the missing one", &["a 1", "c 1?"], &["a 1?", "c 1", "of-c 2"], &["a 1 first", "c 1 next", "of-c 2 next"]),
            ("the time of a snapshot is over", &["a 1", "s 1-SNAPSHOT?"], &["a 1?", "s 1-SNAPSHOT?"], &["a 1 first", "s 1-SNAPSHOT? first"]),
            ("both have a library in different versions", &["a 1", "c 1?"], &["a 2", "c 1"], &["a 1 first", "c 1 next"]),
            ("the wanted version gives way to the one that came", &["c 1?"], &["c 2"], &["c 2 next"]),
            ("another configuration still wants the first version", &["c 1?"], &["c 1?", "c 2"], &["c 1? first", "c 2 next"]),
            ("the first run has it in another version", &["c 2"], &["c 1?"], &["c 2 first"]),
            ("a later run wants one more", &["a 1"], &["d 1?"], &["a 1 first", "d 1? next"]),
        ] {
            let of = |libraries: &[&str], run: &str| libraries.iter().map(|text| library(text, run)).collect::<Vec<_>>();
            let found = filled(of(first, "first"), of(next, "next")).into_iter().map(|library| {
                let run = library.unresolved.clone().unwrap_or_else(|| library.binary.as_ref().unwrap().iter().nth(1).unwrap().to_string_lossy().into_owned());
                format!("{} {}{} {run}", library.at.artifact, library.at.version, if is_there(&library) { "" } else { "?" })
            });
            assert_eq!(found.collect::<Vec<_>>(), expected, "{what}");
        }
    }

    #[test]
    fn a_library_without_an_archive_gets_all_of_the_run_that_has_one() {
        let bare = Artifact { binary: None, direct: true, ..library("a 1", "first") };
        let whole = Artifact { public: true, ..library("a 1", "next") };
        let found = filled(vec![bare], vec![whole.clone()]).remove(0);
        assert_eq!((found.binary, found.public, found.direct), (whole.binary, true, true));
        // Sources come only to the same archive, as another server can have other code under one name.
        for (binary, sources) in [("/first/a.jar", Some("/s.jar".into())), ("/next/a.jar", None)] {
            let next = Artifact { binary: Some(binary.into()), sources: Some("/s.jar".into()), ..library("a 1", "next") };
            assert_eq!(filled(vec![library("a 1", "first")], vec![next]).remove(0).sources, sources, "{binary}");
        }
    }
}
