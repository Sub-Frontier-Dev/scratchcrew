//! The parts of a Python environment that its programs read. pipx and uv give each program an environment of its own
//! and put a link to the program into a folder of `PATH`. The variables `PIPX_HOME`, `UV_TOOL_DIR` and
//! `XDG_DATA_HOME` move the environments, but the links always lead to them.

use std::path::{Path, PathBuf};

use crate::sandbox::{absolute, real};

/// The file that marks a Python environment, and what its programs read beside their folder `bin`. The rest of the
/// folder stays hidden, as it can be a project with files of its own.
const MARK: &str = "pyvenv.cfg";
const PARTS: [&str; 3] = [MARK, "lib", "lib64"];
/// The most links from an environment to its Python.
const MOST_LINKS: usize = 8;

/// What the programs in the folders `programs` of `PATH` read of their environments below `home`.
pub(crate) fn read_by(home: &Path, programs: &[PathBuf]) -> Vec<PathBuf> {
    let below = |folder: &Path| folder.starts_with(home) && folder != home;
    let is_environment = |folder: &&Path| below(folder) && folder.join(MARK).is_file();
    let parts = |folder: &Path| PARTS.map(|part| folder.join(part));
    let mut found: Vec<PathBuf> = programs.iter().filter_map(|bin| bin.parent()).filter(is_environment).flat_map(parts).collect();
    for link in programs.iter().flat_map(|bin| std::fs::read_dir(bin).into_iter().flatten().flatten()).filter_map(|entry| target(&entry.path())) {
        let Some((bin, folder)) = link.parent().and_then(|bin| Some((bin, bin.parent()?))).filter(|(_, folder)| is_environment(folder)) else { continue };
        if !found.iter().any(|known| known == bin) {
            found.push(bin.to_path_buf());
            found.extend(parts(folder));
            found.extend(interpreter(&bin.join("python")).into_iter().filter(|part| below(part.parent().unwrap_or(home))));
        }
    }
    found
}

/// The path that a link names. It can have further links in it.
fn target(link: &Path) -> Option<PathBuf> {
    Some(absolute(&link.parent()?.join(std::fs::read_link(link).ok()?)))
}

/// The programs and the modules of the Python to which the link `python` leads.
fn interpreter(python: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = std::iter::successors(target(python), |link| target(link)).take(MOST_LINKS).collect();
    paths.push(real(python));
    let has_modules = |lib: &Path| std::fs::read_dir(lib).into_iter().flatten().flatten().any(|entry| entry.file_name().to_string_lossy().starts_with("python"));
    let folders = paths.iter().filter_map(|path| path.parent()?.parent()).filter(|folder| has_modules(&folder.join("lib")));
    folders.flat_map(|folder| ["bin", "lib"].map(|part| folder.join(part))).collect()
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use scratchcrew_testing::Folder;

    use crate::sandbox::{View, tests::inputs};

    #[test]
    fn a_program_of_pipx_or_uv_runs_wherever_its_environment_is() {
        let home = Folder::new("scratchcrew-python");
        for (tool, python) in [("mypipx/venvs/lint", "/usr/bin/python3"), ("myuv/cover", "../../../pythons/3.12/bin/python3.12")] {
            for file in ["pyvenv.cfg", "lib/python3/x.py", ".env"] {
                home.file(&format!("{tool}/{file}"), "");
            }
            let name = tool.rsplit('/').next().unwrap();
            home.file(&format!("{tool}/bin/{name}"), "");
            symlink(python, home.join(tool).join("bin/python")).unwrap();
            std::fs::create_dir_all(home.join(".local/bin")).unwrap();
            symlink(home.join(tool).join("bin").join(name), home.join(".local/bin").join(name)).unwrap();
        }
        // uv has a link with the short version of each Python.
        home.file("pythons/3.12.5/bin/python3.12", "");
        home.file("pythons/3.12.5/lib/python3.12/os.py", "");
        symlink("3.12.5", home.join("pythons/3.12")).unwrap();
        for file in ["mypipx/key", "myuv/credentials/key", "pythons/key", "code/bin/run", "code/lib/x"] {
            home.file(file, "");
        }
        symlink(home.join("code/bin/run"), home.join(".local/bin/run")).unwrap();
        symlink("gone/bin/a", home.join(".local/bin/a")).unwrap();

        let view = View::new(&inputs(&home.0));
        for shown in ["mypipx/venvs/lint/bin/lint", "mypipx/venvs/lint/lib/python3/x.py", "myuv/cover/bin/cover", "myuv/cover/pyvenv.cfg", "pythons/3.12.5/lib/python3.12/os.py"] {
            assert!(view.visible(&home.join(shown)), "{shown}");
        }
        assert!(view.places().contains(&home.join("pythons/3.12/bin")), "the environment names this folder: {:?}", view.places());
        for hidden in ["mypipx/key", "mypipx/venvs/lint/.env", "myuv/credentials/key", "myuv/cover/.env", "pythons/key", "code/lib/x"] {
            assert!(!view.visible(&home.join(hidden)), "{hidden}");
        }
    }
}
