//! A project can have folders that the user has no right to read, such as the data that a container wrote. Each
//! provider leaves them out.

use std::os::unix::fs::PermissionsExt;

use super::beds::beds;

const RIGHTS: [(&str, u32); 3] = [("none", 0o000), ("enter", 0o100), ("list", 0o400)];
/// A broken build file of each language. A provider that reads one gives another list or an error.
const BUILD_FILES: [&str; 10] =
    ["CMakeLists.txt", "vcpkg.json", "package.json", "go.mod", "Cargo.toml", "pyproject.toml", "composer.json", "Gemfile.lock", "pom.xml", "packages.lock.json"];

#[test]
fn a_closed_folder_changes_no_list() {
    for (provider, bed) in beds() {
        let before = bed.call(provider, &["list"]).unwrap();
        for (folder, _) in RIGHTS {
            BUILD_FILES.iter().for_each(|name| drop(bed.tree.file(&format!("{folder}/{name}"), "{ broken")));
        }
        let set = |of: &dyn Fn(u32) -> u32| {
            RIGHTS.iter().for_each(|(folder, mode)| std::fs::set_permissions(bed.tree.join(folder), std::fs::Permissions::from_mode(of(*mode))).unwrap());
        };
        set(&|mode| mode);
        let is_administrator = std::fs::read_dir(bed.tree.join("none")).is_ok();
        let after = bed.call(provider, &["list"]);
        set(&|_| 0o700);
        if !is_administrator {
            let after = after.unwrap_or_else(|e| panic!("{provider}: {e}"));
            // Two whole lists are too long to find the entry that differs.
            for at in 0..before.len().max(after.len()) {
                assert_eq!(after.get(at), before.get(at), "{provider}: entry {at}");
            }
        }
    }
}
