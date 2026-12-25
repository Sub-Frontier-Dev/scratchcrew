//! The paths that the text and the files of a task name: which of them a text names, what the
//! files of a task show to its worker and to a reader of its work, and which named paths the work
//! tree lacks or the view hides. This is the one place that reads paths out of a text.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use crate::sandbox::{View, real};

/// The paths that a text names, written as /PATH or ~/PATH after a space, a code mark, a quote or a
/// bracket, or at the start of a line. A final dot, comma or bracket is not part of the path.
pub fn named_paths(text: &str, home: &Path) -> Vec<PathBuf> {
    let part = |c: char| c.is_ascii_alphanumeric() || "._/@+-".contains(c);
    let chars: Vec<char> = text.chars().collect();
    let mut found = BTreeSet::new();
    let mut i = 0;
    while let Some(&first) = chars.get(i) {
        let before = i.checked_sub(1).and_then(|before| chars.get(before));
        let starts = (first == '/' || first == '~') && before.is_none_or(|c| c.is_whitespace() || "`\"'(".contains(*c));
        if !starts {
            i += 1;
            continue;
        }
        let end = i + 1 + chars.iter().skip(i + 1).take_while(|c| part(**c)).count();
        let word: String = chars.iter().take(end).skip(i).collect();
        i = end;
        let word = word.trim_end_matches(['.', ',', ')']);
        if word.len() < 2 {
            continue;
        }
        let path = match word.strip_prefix("~/") {
            Some(rest) => home.join(rest),
            None if word.starts_with('/') => PathBuf::from(word),
            None => continue,
        };
        found.insert(path);
    }
    found.into_iter().collect()
}

/// Folders that many programs share, such as the temporary folders. Each holds files of other
/// programs, sockets and secrets, so it never comes back whole.
const SHARED: [&str; 4] = ["/tmp", "/var/tmp", "/dev/shm", "/run/user"];

/// What the files of a task show to its worker, read-only: its task, plan and checklist. This is
/// the one rule of it. `scratchcrew delegate` shows them to the worker, and a review of the work
/// shows the same to its reviewer through `read_for_reader`.
pub fn shown_by_task(files: &[&Path], home: &Path) -> Vec<PathBuf> {
    files.iter().map(|file| readable_for(file, home)).collect()
}

/// The value of `READ` for a worker that reads the work of another, such as a reviewer: `before`,
/// the value of its caller, and what the files of the task of that work show. No more, so the
/// reviewer sees no folder that the worker of the task did not see.
pub fn read_for_reader(before: Option<&str>, task_files: &[&Path], home: &Path) -> String {
    let before = before.filter(|b| !b.is_empty()).map(str::to_string);
    let shown = shown_by_task(task_files, home).into_iter().map(|p| p.display().to_string());
    before.into_iter().chain(shown).collect::<Vec<_>>().join(":")
}

/// What a worker can read of one file of its task: the folder of the file, because the file names
/// its neighbours. Where that folder would show far more (`/`, a folder that holds the home folder,
/// a shared folder, the top of a checkout), only the file.
fn readable_for(file: &Path, home: &Path) -> PathBuf {
    let file = real(file);
    let home = real(home);
    match file.parent() {
        Some(folder)
            if folder != Path::new("/")
                && !home.starts_with(folder)
                && !SHARED.iter().any(|s| folder == Path::new(s))
                && folder.parent() != Some(Path::new("/run/user"))
                && !folder.join(".git").exists() =>
        {
            folder.to_path_buf()
        }
        _ => file,
    }
}

/// The files and folders that a text names and that are in the checkout `repo` but not in the work
/// tree `work`, because they are not committed. A link that leads out of the checkout and a file
/// that git ignores do not count.
pub fn missing_in_work(text: &str, home: &Path, repo: &Path, work: &Path) -> Vec<PathBuf> {
    let (repo, work) = (real(repo), real(work));
    let mut relative: Vec<String> = Vec::new();
    for span in scratchcrew_base::code_marks::spans(text) {
        let span = span.trim_start_matches("./");
        if !span.is_empty() && !span.starts_with(['-', '/', '~']) && !span.contains("://") && !span.contains(char::is_whitespace) {
            relative.push(span.to_string());
        }
    }
    for path in named_paths(text, home) {
        if let Ok(rest) = real(&path).strip_prefix(&repo) {
            relative.push(rest.to_string_lossy().into_owned());
        }
    }
    let mut found = Vec::new();
    for rel in relative {
        let rel = Path::new(&rel);
        if rel.as_os_str().is_empty() || rel.components().any(|c| !matches!(c, Component::Normal(_))) {
            continue;
        }
        // A link can lead out of the checkout, and an ignored file can hold secrets.
        // The target counts too: a committed link can point to an ignored file.
        let there = real(&repo.join(rel));
        let ignored = |path: &Path| scratchcrew_base::git::ignored(&repo, path);
        if !there.starts_with(&repo) || !there.exists() || work.join(rel).exists() || ignored(rel) || there.strip_prefix(&repo).is_ok_and(ignored) || found.contains(&there) {
            continue;
        }
        found.push(there);
    }
    found
}

/// The paths that a text names, that exist, and that the sandbox hides, except those below a folder
/// of `skip`. The caller skips the checkout, because the work tree has its files and
/// `missing_in_work` handles the rest. It also skips the folder of the work trees: a text such as a
/// review names the work tree of a worker as the place of the work, and never as a file to read.
pub fn hidden_named(view: &View, text: &str, home: &Path, skip: &[&Path]) -> Vec<PathBuf> {
    let skip: Vec<PathBuf> = skip.iter().map(|folder| real(folder)).collect();
    let mut out = Vec::new();
    for path in named_paths(text, home) {
        if !path.exists() {
            continue;
        }
        let path = real(&path);
        if skip.iter().any(|folder| path.starts_with(folder)) || view.visible(&path) || out.contains(&path) {
            continue;
        }
        out.push(path);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sandbox::tests::{inputs, scratch};
    use std::fs;

    #[test]
    fn files_of_the_checkout_that_the_work_tree_lacks_are_named() {
        let home = scratch("missing");
        for folder in ["repo/.run", "repo/src", "work/src"] {
            fs::create_dir_all(home.join(folder)).unwrap();
        }
        for file in ["repo/.run/plan.md", "repo/src/A.kt", "work/src/A.kt", "repo/SPEC.md"] {
            fs::write(home.join(file), "x").unwrap();
        }
        let text = format!("Read `.run/plan.md`, `./SPEC.md`, `src/A.kt`, `{0}/repo/.run`, `../x`, `--flag`, `https://h/a.md` and {0}/repo/.run/plan.md.", home.display());
        let found = missing_in_work(&text, &home, &home.join("repo"), &home.join("work"));
        assert_eq!(found, vec![home.join("repo/.run/plan.md"), home.join("repo/SPEC.md"), home.join("repo/.run")]);
    }

    #[test]
    fn links_out_of_the_checkout_and_ignored_files_are_not_named() {
        let home = scratch("missing-links");
        for folder in ["repo/docs", "work/docs", "secret", "repo/inside"] {
            fs::create_dir_all(home.join(folder)).unwrap();
        }
        fs::write(home.join("secret/key"), "x").unwrap();
        fs::write(home.join("repo/inside/notes.md"), "x").unwrap();
        fs::write(home.join("repo/.env"), "TOKEN=x").unwrap();
        fs::write(home.join("repo/.gitignore"), ".env\nprivate/\n").unwrap();
        fs::create_dir_all(home.join("repo/private")).unwrap();
        fs::write(home.join("repo/private/k"), "x").unwrap();
        std::os::unix::fs::symlink(".env", home.join("repo/cfg")).unwrap();
        std::os::unix::fs::symlink("private", home.join("repo/notes")).unwrap();
        std::os::unix::fs::symlink("../secret", home.join("repo/out")).unwrap();
        std::os::unix::fs::symlink(home.join("secret"), home.join("repo/abs")).unwrap();
        std::os::unix::fs::symlink("inside", home.join("repo/near")).unwrap();
        let status = std::process::Command::new("git").arg("-C").arg(home.join("repo")).args(["init", "-q"]).status().unwrap();
        assert!(status.success());
        let text = "Read `out/key`, `abs/key`, `near/notes.md`, `.env`, `cfg` and `notes/k`.";
        let found = missing_in_work(text, &home, &home.join("repo"), &home.join("work"));
        assert_eq!(found, vec![home.join("repo/inside/notes.md")], "only the link inside the checkout counts");
    }

    #[test]
    fn a_task_file_shows_its_folder_but_never_the_home_folder() {
        let home = scratch("readable");
        fs::create_dir_all(home.join("run")).unwrap();
        assert_eq!(readable_for(&home.join("run/plan.md"), &home), home.join("run"));
        assert_eq!(readable_for(&home.join("plan.md"), &home), home.join("plan.md"), "the folder is the home folder");
        assert_eq!(readable_for(Path::new("/plan.md"), &home), PathBuf::from("/plan.md"), "the folder is /");
        assert_eq!(readable_for(&home.join("plan.md"), &home.join("sub")), home.join("plan.md"), "the folder holds the home folder");
        for shared in ["/tmp/task.md", "/var/tmp/plan.md", "/dev/shm/plan.md", "/run/user/1000/plan.md"] {
            assert_eq!(readable_for(Path::new(shared), &home), PathBuf::from(shared), "a shared folder: {shared}");
        }
        fs::create_dir_all(home.join("repo/.git")).unwrap();
        assert_eq!(readable_for(&home.join("repo/plan.md"), &home), home.join("repo/plan.md"), "the top of a checkout");
        fs::create_dir_all(home.join("repo/run")).unwrap();
        assert_eq!(readable_for(&home.join("repo/run/plan.md"), &home), home.join("repo/run"), "a folder inside it");
    }

    #[test]
    fn a_reader_of_the_work_of_a_task_reads_what_the_files_of_the_task_show() {
        let home = Path::new("/r");
        assert_eq!(read_for_reader(None, &[Path::new("/r/run/plan.md")], home), "/r/run");
        assert_eq!(read_for_reader(Some("/ref"), &[Path::new("/r/run/plan.md")], home), "/ref:/r/run");
        assert_eq!(read_for_reader(None, &[Path::new("/r/plan.md")], home), "/r/plan.md", "never the home folder");
        assert_eq!(read_for_reader(Some(""), &[Path::new("/plan.md")], home), "/plan.md");
        assert_eq!(read_for_reader(None, &[Path::new("/r/run/task.md"), Path::new("/var/tmp/list.md")], home), "/r/run:/var/tmp/list.md");
        assert_eq!(read_for_reader(Some("/ref"), &[], home), "/ref");
    }

    #[test]
    fn a_task_names_hidden_paths() {
        let home = scratch("named");
        for folder in ["ref", "repo/src", "work", ".ssh"] {
            fs::create_dir_all(home.join(folder)).unwrap();
        }
        let mut given = inputs(&home);
        given.own = format!("{}/work", home.display());
        let view = View::new(&given);
        let text = format!("Read `{0}/ref`, then ~/.ssh. See {0}/repo/src/a.kt and {0}/work, not {0}/missing or https://host/x.\n/etc/hostname", home.display());
        assert_eq!(hidden_named(&view, &text, &home, &[&home.join("repo")]), vec![home.join(".ssh"), home.join("ref")]);
        // A link in a folder that the worker sees counts by its hidden target. A file to be written
        // does not exist yet, so it is never hidden.
        fs::create_dir_all(home.join("work/run")).unwrap();
        fs::write(home.join(".ssh/id"), "key").unwrap();
        std::os::unix::fs::symlink(home.join(".ssh/id"), home.join("work/run/key")).unwrap();
        let text = format!("Read {0}/work/run/key and write {0}/ref/new.md.", home.display());
        assert_eq!(hidden_named(&view, &text, &home, &[&home.join("repo")]), vec![home.join(".ssh/id")]);
        // A review names the work tree of the worker, the one of its reviewer and a file in one of
        // them. They are places of work in the folder of the work trees, and no files to read.
        for tree in ["trees/coder-1/build", "trees/task-reviewer-2"] {
            fs::create_dir_all(home.join(tree)).unwrap();
        }
        fs::write(home.join("trees/coder-1/build/report.xml"), "x").unwrap();
        let review = format!(
            "worktree: {0}/trees/task-reviewer-2\nThe folder `{0}/trees/coder-1/build/` is hidden from me, so I did not read {0}/trees/coder-1/build/report.xml. See {0}/ref.",
            home.display()
        );
        let (repo, trees) = (home.join("repo"), home.join("trees"));
        assert_eq!(hidden_named(&view, &review, &home, &[&repo, &trees]), vec![home.join("ref")]);
        assert_eq!(hidden_named(&view, &review, &home, &[&repo]).len(), 4, "without the folder of the work trees, each of its paths counts");
        let named = named_paths("(/a/b), \"/c\" x/d ~/e. ~", &home);
        assert_eq!(named, vec![PathBuf::from("/a/b"), PathBuf::from("/c"), home.join("e")]);
    }
}
