//! The rocks that `luarocks install --local` keeps in the home folder, for the commands of workers. Each
//! work tree has a tree of its own at that place, which starts with a copy of the rocks of the user. So a
//! command can install a rock beside them, and no command changes the rocks of the user or of another
//! work tree. All rooms of a work tree have the same tree.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::tree_folders::{TreeFolders, copy_or};

/// The folder of LuaRocks in the home folder.
const PLACE: &str = ".luarocks";
/// The rocks in it. The rest stays hidden, as LuaRocks keeps the key of its server there.
const ROCKS: [&str; 3] = ["bin", "lib", "share"];
/// The folder in the cache of scratchcrew with one folder for each work tree. It lies outside `workers`, as a
/// command could swap a folder there for a link.
const TREES: &str = "rock-trees";
const TREE: &str = "luarocks";

pub(crate) fn trees(cache: &Path) -> TreeFolders<'_> {
    TreeFolders { workers: cache, name: TREES }
}

/// The folder of the work tree with this `owner` that its commands see as the folder of LuaRocks.
pub(crate) fn own(cache: &Path, owner: &str) -> PathBuf {
    trees(cache).of(owner).join(TREE)
}

pub(crate) fn place(home: &Path) -> PathBuf {
    home.join(PLACE)
}

/// The folders of the user that a worker may read.
pub(crate) fn of_user(home: &Path) -> impl Iterator<Item = PathBuf> {
    let place = place(home);
    ROCKS.into_iter().map(move |part| place.join(part))
}

/// Makes the tree of the work tree `work`. It appears only when it is whole. A file of the user that nobody can
/// read stays out, as the other rocks work without it.
pub(crate) fn prepare(cache: &Path, owner: &str, work: &Path, home: &Path) -> Result<()> {
    trees(cache).prepare(owner, "", work)?;
    let tree = own(cache, owner);
    if tree.is_dir() {
        return Ok(());
    }
    let part = tree.with_extension(scratchcrew_base::paths::random_hex(6));
    std::fs::create_dir(&part).with_context(|| format!("cannot make {}", part.display()))?;
    let mut leave_out = |path: &Path, e: std::io::Error| {
        eprintln!("scratchcrew: the commands of the workers do not have {}: {e}", path.display());
        Ok(())
    };
    let copied = copy_rocks(home, &part, &mut leave_out);
    let made = copied.and_then(|()| std::fs::rename(&part, &tree));
    if made.is_err() {
        scratchcrew_base::shared_files::remove_tree(&part).with_context(|| format!("cannot remove {}", part.display()))?;
    }
    match made {
        // Another room of the work tree was faster.
        Err(_) if tree.is_dir() => Ok(()),
        made => made.with_context(|| format!("cannot copy your rocks to {}", tree.display())),
    }
}

/// Copies the rocks of the user to `to`. `leave_out` learns what cannot be read.
fn copy_rocks(home: &Path, to: &Path, leave_out: &mut dyn FnMut(&Path, std::io::Error) -> std::io::Result<()>) -> std::io::Result<()> {
    of_user(home).zip(ROCKS).try_for_each(|(folder, name)| match folder.metadata() {
        Ok(about) if about.is_dir() => copy_or(&folder, &to.join(name), leave_out),
        // The folder above can be closed too.
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => leave_out(&folder, e),
        Ok(_) | Err(_) => Ok(()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sandbox::{Inputs, View, Writable, tests::inputs};
    use scratchcrew_testing::Folder;

    #[test]
    fn each_work_tree_gets_a_copy_of_the_rocks_of_the_user_and_no_key() {
        let home = Folder::new("scratchcrew-luarocks");
        let cache = home.join(".cache/scratchcrew");
        for (file, text) in [("share/lua/5.4/tool.lua", "of the user"), ("bin/tool", "#!/bin/sh"), ("upload_config.lua", "key"), ("config-5.4.lua", "key")] {
            home.file(&format!(".luarocks/{file}"), text);
        }
        for work in ["one", "two"] {
            std::fs::create_dir_all(home.join(work)).unwrap();
            prepare(&cache, work, &home.join(work), &home).unwrap();
        }
        let read = |folder: &Path| std::fs::read_to_string(folder.join("share/lua/5.4/tool.lua")).unwrap();
        let (one, two) = (own(&cache, "one"), own(&cache, "two"));
        std::fs::write(one.join("share/lua/5.4/tool.lua"), "of the worker").unwrap();
        // A later room keeps what an earlier one installed.
        prepare(&cache, "one", &home.join("one"), &home).unwrap();
        assert_eq!([read(&one), read(&two), read(&place(&home))], ["of the worker", "of the user", "of the user"]);
        for tree in [&one, &two] {
            let mut names: Vec<_> = std::fs::read_dir(tree).unwrap().map(|entry| entry.unwrap().file_name()).collect();
            names.sort();
            assert_eq!(names, ["bin", "share"]);
        }
        let left = std::fs::read_dir(one.parent().unwrap()).unwrap().count();
        assert_eq!(left, 2, "the tree and the file that names the work tree");
    }

    #[test]
    fn a_rock_that_the_user_cannot_read_stays_out_and_the_others_come() {
        use std::os::unix::fs::PermissionsExt;
        let home = Folder::new("scratchcrew-luarocks");
        for file in ["share/lua/5.4/closed.lua", "share/lua/5.4/tool.lua", "lib/luarocks/closed/manifest", "bin/closed", "bin/tool"] {
            home.file(&format!(".luarocks/{file}"), "");
        }
        let closed = ["share/lua/5.4/closed.lua", "lib/luarocks/closed", "bin/closed"].map(|path| place(&home).join(path));
        let set = |mode: u32| closed.iter().for_each(|path| std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap());
        set(0);
        // The user root can read everything.
        let is_closed = std::fs::read(&closed[0]).is_err();
        let cache = home.join(".cache/scratchcrew");
        let made = prepare(&cache, "one", &home, &home);
        set(0o755);
        made.unwrap();
        let own = own(&cache, "one");
        assert!(own.join("share/lua/5.4/tool.lua").is_file() && own.join("bin/tool").is_file() && own.join("lib/luarocks").is_dir());
        for path in ["share/lua/5.4/closed.lua", "lib/luarocks/closed", "bin/closed"] {
            assert_eq!(own.join(path).exists(), !is_closed, "{path}");
        }
    }

    #[test]
    fn a_closed_folder_of_all_rocks_is_named_and_a_missing_one_is_not() {
        use std::os::unix::fs::PermissionsExt;
        let home = Folder::new("scratchcrew-luarocks");
        let left_out = || {
            let mut paths = Vec::new();
            copy_rocks(&home.0, &home.join("copy"), &mut |path, _| {
                paths.push(path.to_path_buf());
                Ok(())
            })
            .unwrap();
            paths
        };
        assert!(left_out().is_empty(), "the user has no rocks");
        home.file(".luarocks/share/lua/5.4/tool.lua", "");
        let set = |mode: u32| std::fs::set_permissions(place(&home), std::fs::Permissions::from_mode(mode)).unwrap();
        set(0);
        // The user root can read everything.
        let is_closed = std::fs::read_dir(place(&home)).is_err();
        let paths = left_out();
        set(0o755);
        assert_eq!(paths, if is_closed { ROCKS.map(|name| place(&home).join(name)).to_vec() } else { Vec::new() });
    }

    #[test]
    fn the_commands_of_a_room_see_the_tree_of_their_work_tree() {
        let home = Folder::new("scratchcrew-luarocks");
        home.file(".luarocks/share/lua/5.4/tool.lua", "");
        home.file("rooms/a/owner", "one");
        let with_room = Inputs { tmp: Some(home.join("rooms/a/tmp")), ..inputs(&home) };
        let rocks = |inputs: &Inputs| View::new(inputs).writable.into_iter().find(|entry| entry.place == Some(place(&home)));
        assert_eq!(rocks(&with_room), None, "without a tree, the commands read the rocks of the user");
        prepare(&with_room.cache, "one", &home, &home).unwrap();
        let own = own(&with_room.cache, "one");
        assert_eq!(rocks(&with_room), Some(Writable { folder: own.clone(), place: Some(place(&home)) }));
        assert_eq!(View::new(&with_room).on_host(&home.join(".luarocks/share/lua/5.4/tool.lua")), own.join("share/lua/5.4/tool.lua"));
        assert_eq!(rocks(&inputs(&home)), None, "a worker that only reads");
        // A setting of the user for this place wins.
        for entry in ["~/.luarocks".to_string(), format!("/srv/rocks={}", place(&home).display()), "-~/.luarocks".into()] {
            let mut set = with_room.clone();
            set.settings_file.write = vec![entry.clone()];
            assert_ne!(rocks(&set).map(|entry| entry.folder), Some(own.clone()), "{entry}");
        }
    }
}
