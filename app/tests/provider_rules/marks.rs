//! A caller can ask each provider for a version with the mark of its content, as the list of libraries
//! shows it. It then gets this content or an error, and never another content.

use super::beds::beds;

/// The provider that gets no library by its name, as C has no registry for all libraries.
const NO_REGISTRY: &str = "c";

#[test]
fn a_version_with_a_mark_gives_its_content_or_an_error() {
    for (provider, bed) in beds().into_iter().filter(|(provider, _)| *provider != NO_REGISTRY) {
        let list = bed.call(provider, &["list"]).unwrap();
        let library = list.iter().find(|library| library["name"] == bed.name).unwrap_or_else(|| panic!("{provider}: {list:?}"));
        let version = library["version"].as_str().unwrap();
        let (release, mark) = version.split_once('#').unwrap_or_else(|| panic!("{provider}: {version} has no mark"));
        let other = format!("{release}#{}", if mark == "bbbbbbbbbbbb" { "cccccccccccc" } else { "bbbbbbbbbbbb" });
        for (asked, is_there) in [(release, true), (version, true), (&*other, false), (&format!("{release}#"), false)] {
            let (own_form, with_at) = ((bed.with_version)(asked), format!("{}@{asked}", bed.name));
            for call in ["resolve", "origin"] {
                for arguments in [vec![call, &own_form], vec![call, &with_at], vec![call, bed.name, asked]] {
                    let answer = bed.call(provider, &arguments);
                    if !is_there {
                        let error = answer.expect_err(&format!("{provider} {arguments:?}"));
                        assert!(error.contains(asked), "{provider} {arguments:?}: the error names what the caller asked for: {error}");
                        continue;
                    }
                    let found = answer.unwrap_or_else(|e| panic!("{provider} {arguments:?}: {e}"));
                    if call == "resolve" {
                        assert_eq!((found[0]["version"].as_str(), &found[0]["source"]), (Some(version), &library["source"]), "{provider} {arguments:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn a_provider_without_a_registry_gets_no_library_by_its_name() {
    let (_, bed) = beds().into_iter().find(|(provider, _)| *provider == NO_REGISTRY).unwrap();
    let error = bed.call(NO_REGISTRY, &["resolve", "lib@1.0#aaaaaaaaaaaa"]).unwrap_err();
    assert!(error.contains("no package registry"), "{error}");
}
