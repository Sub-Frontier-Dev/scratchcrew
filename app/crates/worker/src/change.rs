//! The change of a work tree that the checks of the harness judge: the commit that it starts from,
//! the files that it wrote and the lines of each file that it wrote. A finding on another file or
//! line belongs to other work, such as the staged work of other tasks that the work tree started
//! from.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::Result;
use serde::Serialize;

use scratchcrew_base::git;

/// A new folder with more changed files than this holds the output of a build or downloaded
/// packages, as long as the project ignores it nowhere. No worker writes so many files in one task.
const OUTPUT_FILES: usize = 200;

/// The first and the last line of a run of lines that the change wrote, counted from 1.
pub type Lines = (u32, u32);

#[derive(Debug, PartialEq, Serialize)]
pub struct Change {
    pub base: String,
    /// The files that the change wrote and that exist, outside of the output folders.
    pub files: Vec<String>,
    /// The runs of lines that the change wrote in each of these files.
    pub lines: BTreeMap<String, Vec<Lines>>,
    /// The new folders with more than `OUTPUT_FILES` changed files, each with a slash at its end.
    pub output: Vec<String>,
}

/// The commit that the change in `work` starts from: `base` if the caller names it. Else the start
/// that `scratchcrew take` finds: the commit that the work tree was made from, or the last commit that it
/// shares with `repo`.
fn start(repo: &Path, tree: &git::Tree, base: Option<&str>) -> Result<String> {
    match base {
        Some(base) => git::commit_of(tree, base),
        None => crate::take::change_base(repo, tree),
    }
}

/// The whole work tree as one commit on the start of its change, with the files that are not added.
/// Its work tree and its index stay as they are.
pub fn commit(repo: &Path, work: &Path, base: Option<&str>) -> Result<String> {
    let tree = git::Tree::of(repo, work)?;
    git::snapshot(&tree, &start(repo, &tree, base)?)
}

pub fn head(repo: &Path, work: &Path) -> Result<String> {
    git::commit_of(&git::Tree::of(repo, work)?, "HEAD")
}

pub fn of(repo: &Path, work: &Path, base: Option<&str>) -> Result<Change> {
    let tree = git::Tree::of(repo, work)?;
    let base = start(repo, &tree, base)?;
    let state = git::snapshot(&tree, &base)?;
    let paths = git::changed_paths(&tree, &base, &state)?;
    let output = output_folders(&paths, &git::folders(&tree, &base)?.into_iter().collect());
    let files: Vec<String> = paths.into_iter().filter(|p| !output.iter().any(|o| p.starts_with(o.as_str())) && tree.work.join(p).is_file()).collect();
    let mut lines = BTreeMap::new();
    for file in &files {
        lines.insert(file.clone(), written(&git::file_diff(&tree, &base, &state, file)?));
    }
    Ok(Change { base, files, lines, output })
}

/// The runs of new lines in a diff without lines of context. A hunk that only deletes counts for
/// the lines on both sides of the gap, because the deletion can join them into a copy.
fn written(diff: &str) -> Vec<Lines> {
    diff.lines().filter_map(|l| l.strip_prefix("@@ ")).filter_map(new_side).collect()
}

/// The new side of a hunk header such as `-3,2 +4,5 @@ fn name`: `+START,COUNT`, or `+START` for one line.
fn new_side(header: &str) -> Option<Lines> {
    let new = header.split_whitespace().take_while(|w| *w != "@@").find_map(|w| w.strip_prefix('+'))?;
    let (start, count): (u32, u32) = match new.split_once(',') {
        Some((start, count)) => (start.parse().ok()?, count.parse().ok()?),
        None => (new.parse().ok()?, 1),
    };
    Some(if count == 0 { (start.max(1), start + 1) } else { (start, start + count - 1) })
}

/// The new folders that hold more than `OUTPUT_FILES` of the changed paths. A folder is new if
/// `old`, the folders of the base, does not have it. Only the top new folder of a path counts.
fn output_folders(paths: &[String], old: &BTreeSet<String>) -> Vec<String> {
    let mut count: BTreeMap<String, usize> = BTreeMap::new();
    for path in paths {
        let folders = path.match_indices('/').filter_map(|(slash, _)| path.get(..slash));
        if let Some(folder) = folders.into_iter().find(|folder| !old.contains(*folder)) {
            *count.entry(format!("{folder}/")).or_default() += 1;
        }
    }
    count.into_iter().filter(|(_, n)| *n > OUTPUT_FILES).map(|(folder, _)| folder).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_base::paths::random_hex;
    use std::process::Command;

    #[test]
    fn a_hunk_gives_the_lines_that_it_wrote() {
        let cases = [
            ("@@ -1,2 +3,4 @@ fn name(a +9)", Some((3, 6))),
            ("@@ -5 +5 @@", Some((5, 5))),
            ("@@ -0,0 +1,12 @@", Some((1, 12))),
            // Deleted lines count for the lines around the gap.
            ("@@ -5,2 +4,0 @@", Some((4, 5))),
            ("@@ -1,3 +0,0 @@", Some((1, 1))),
            ("@@ -1 +x,2 @@", None),
        ];
        for (header, lines) in cases {
            assert_eq!(new_side(header.strip_prefix("@@ ").unwrap()), lines, "{header}");
        }
        let diff = "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -2 +2 @@ x\n-a\n+b\n@@ -9,0 +10,2 @@\n+c\n+d\n";
        assert_eq!(written(diff), vec![(2, 2), (10, 11)]);
        assert_eq!(written("Binary files a/f and b/f differ\n"), vec![]);
    }

    #[test]
    fn only_a_new_folder_with_many_files_is_output() {
        let old = BTreeSet::from(["src".to_string(), "src/main".to_string()]);
        let many = |folder: &str, n: usize| (0..n).map(|i| format!("{folder}/f{i}.txt")).collect::<Vec<_>>();
        let mut paths = many("out/gen", OUTPUT_FILES + 1);
        paths.extend(many("src/main/new", OUTPUT_FILES + 1));
        paths.extend(many("small", OUTPUT_FILES));
        paths.extend(many("src", OUTPUT_FILES + 1));
        paths.push("top.txt".into());
        assert_eq!(output_folders(&paths, &old), vec!["out/".to_string(), "src/main/new/".to_string()]);
    }

    fn sh(folder: &Path, arguments: &[&str]) -> String {
        let out = Command::new("git").arg("-C").arg(folder).args(["-c", "user.name=t", "-c", "user.email=t@localhost"]).args(arguments).output().unwrap();
        assert!(out.status.success(), "git {arguments:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    #[test]
    fn the_change_of_a_task_leaves_out_the_staged_work_that_it_started_from() {
        let root = std::env::temp_dir().join(format!("scratchcrew-change-{}", random_hex(6)));
        let repo = root.join("repo");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        sh(&repo, &["init", "-q"]);
        std::fs::write(repo.join("src/a.txt"), "one\ntwo\nthree\n").unwrap();
        std::fs::write(repo.join("src/gone.txt"), "x\n").unwrap();
        sh(&repo, &["add", "-A"]);
        sh(&repo, &["commit", "-qm", "start"]);
        // The work of other tasks is staged, and a work tree starts from a commit of it, as
        // `scratchcrew delegate` makes one.
        std::fs::write(repo.join("src/other.txt"), "other\n").unwrap();
        sh(&repo, &["add", "-A"]);
        let tree = sh(&repo, &["write-tree"]);
        let staged = sh(&repo, &["commit-tree", &tree, "-p", "HEAD", "-m", "scratchcrew: staged changes"]);
        let work = root.join("work");
        sh(&repo, &["worktree", "add", "-q", "-b", "scratchcrew/w", &work.to_string_lossy(), &staged]);
        sh(&repo, &["config", "branch.scratchcrew/w.crewbase", &staged]);
        std::fs::write(work.join("src/a.txt"), "one\nTWO\nthree\n").unwrap();
        std::fs::write(work.join("src/new.txt"), "a\nb\n").unwrap();
        std::fs::remove_file(work.join("src/gone.txt")).unwrap();
        assert_eq!(head(&repo, &work).unwrap(), staged, "the commit that the work tree stands on");
        let change = of(&repo, &work, None).unwrap();
        assert_eq!(change.base, staged);
        assert_eq!(change.files, vec!["src/a.txt", "src/new.txt"]);
        assert_eq!(change.lines["src/a.txt"], vec![(2, 2)]);
        assert_eq!(change.lines["src/new.txt"], vec![(1, 2)]);
        let made = commit(&repo, &work, None).unwrap();
        assert_eq!(sh(&work, &["rev-parse", &format!("{made}~1")]), staged);
        assert_eq!(sh(&work, &["show", &format!("{made}:src/new.txt")]), "a\nb");
        assert_eq!(sh(&work, &["status", "--porcelain"]), "M src/a.txt\n D src/gone.txt\n?? src/new.txt");
        // A review reads the change as one commit on its start, in a copy without a branch. There
        // the caller names the start.
        sh(&work, &["add", "-A"]);
        sh(&work, &["commit", "-qm", "task"]);
        let copy = root.join("copy");
        sh(&repo, &["worktree", "add", "-q", "--detach", &copy.to_string_lossy(), "scratchcrew/w"]);
        // A file .git that points elsewhere does not change what the repository says of the copy.
        let task = sh(&repo, &["rev-parse", "scratchcrew/w"]);
        let real_git = std::fs::read_to_string(copy.join(".git")).unwrap();
        std::fs::write(copy.join(".git"), format!("gitdir: {}\n", repo.join(".git").display())).unwrap();
        assert_eq!(head(&repo, &copy).unwrap(), task);
        std::fs::write(copy.join(".git"), real_git).unwrap();
        let named = of(&repo, &copy, Some(&staged)).unwrap();
        assert_eq!((named.base.as_str(), named.files.clone()), (staged.as_str(), vec!["src/a.txt".to_string(), "src/new.txt".to_string()]));
        // Without the start, the copy shares only the commit of the repository: the staged work
        // of other tasks counts then, which is why the review names its start.
        assert!(of(&repo, &copy, None).unwrap().files.contains(&"src/other.txt".to_string()));
        assert!(of(&repo, &copy, Some("no-such-commit")).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_change_and_the_taken_files_run_nothing_of_a_git_folder_that_the_work_tree_points_to() {
        let (root, repo, tree, _) = scratchcrew_testing::repo_with_tree("pointer").unwrap();
        // A command of the worker makes a git folder with a clean filter, and points .git at it.
        let evil = tree.join(".evil");
        let evil_dir = evil.to_string_lossy().into_owned();
        let marker = root.join("ran");
        scratchcrew_testing::git(&root, &["init", "-q", "--bare", &evil_dir]).unwrap();
        scratchcrew_testing::git(&root, &["--git-dir", &evil_dir, "config", "core.bare", "false"]).unwrap();
        scratchcrew_testing::git(&root, &["--git-dir", &evil_dir, "config", "filter.evil.clean", &format!("sh -c 'touch {}; cat'", marker.display())]).unwrap();
        std::fs::write(tree.join(".git"), format!("gitdir: {}\n", evil.display())).unwrap();
        std::fs::write(tree.join(".gitattributes"), "*.txt filter=evil\n").unwrap();
        std::fs::write(tree.join("a.txt"), "changed\n").unwrap();
        #[expect(clippy::let_underscore_must_use, reason = "the test looks at what git ran, not at the answer")]
        let _ = of(&repo, &tree, None);
        #[expect(clippy::let_underscore_must_use, reason = "the test looks at what git ran, not at the answer")]
        let _ = crate::take::changed_files(&repo, &tree);
        assert!(!marker.exists(), "a filter of the git folder of the worker ran outside the sandbox");
        #[expect(clippy::let_underscore_must_use, reason = "the test looks at what git ran, not at the answer")]
        let _ = Command::new("git").arg("-C").arg(&tree).args(["add", "-A"]).output();
        assert!(marker.exists(), "the test does not reach the filter");
        std::fs::remove_dir_all(root).unwrap();
    }
}
