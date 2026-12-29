//! The Lua files that a package of the system or a build by hand put into a folder for all users, such as
//! `/usr/share/lua/5.4`. Some distributions install rocks there with the files of LuaRocks, and those are
//! rocks like all others. For the rest, nothing says which rock and which version they are, so all of them are one
//! library.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::Result;

use super::rocks::{Modules, Tree};
use super::{Exact, Library, files};

/// The code of LuaRocks itself, which no project calls.
const TOOLS: [&str; 1] = ["luarocks"];
/// How many folders deep a module can lie.
const DEEPEST: usize = 12;

/// The Lua files below `root` for the version `lua` that belong to no rock. None if there are none.
pub(super) fn modules(root: &Path, lua: &str) -> Result<Option<Library>> {
    let tree = Tree::at(root, lua);
    let folder = tree.modules();
    // Debian and Alpine keep the files of all versions of Lua in one folder. Debian links each file from the
    // others, and Alpine a whole folder.
    let found = if folder.is_dir() { files::find_linked(&folder, root, &TOOLS, DEEPEST, &|name| name.ends_with(".lua"))? } else { Vec::new() };
    let of_rocks: BTreeSet<PathBuf> = tree.installed().iter().filter_map(|rock| rock.modules().ok()).flat_map(|modules| modules.lua).collect();
    let mut loose: Vec<PathBuf> = found.iter().filter_map(|file| file.strip_prefix(&folder).ok()).map(PathBuf::from).filter(|file| !of_rocks.contains(file)).collect();
    if loose.is_empty() {
        return Ok(None);
    }
    loose.sort();
    let modules = Modules { folder, lua: loose, ..Default::default() };
    let Exact { version, .. } = Exact::of_files(lua, &modules.content()?, false);
    let name = format!("modules-of-{}", root.components().filter_map(|part| part.as_os_str().to_str()).filter(|part| *part != "/").collect::<Vec<_>>().join("-"));
    let import = Some("require(\"{module=init}\")".into());
    Ok(Some(Library { ecosystem: "lua".into(), name, version, direct: true, source: Some(modules.folder), parts: modules.lua, import, ..Default::default() }))
}
