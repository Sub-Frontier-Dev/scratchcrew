//! The work trees of the workers: their folder, how scratchcrew makes and removes one, and the ref that keeps the
//! commit of a worker.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use super::{At, Tree, git, lock, run, staged};
use crate::paths::random_hex;

/// The start of the name of the branch of each work tree of a worker. `remove_worktree` deletes only
/// such branches, never one of the user.
pub const WORKER_BRANCH: &str = "scratchcrew/";

/// How often a step that git can refuse for a lock of another git command is tried, a second apart.
const TRIES: usize = 5;

/// The folder of the work trees of the workers: SCRATCHCREW_WORKTREES, or `.cache/scratchcrew-worktrees` in the home folder.
pub fn worktrees_folder() -> Result<PathBuf> {
    match std::env::var_os("SCRATCHCREW_WORKTREES").filter(|v| !v.is_empty()) {
        Some(folder) => Ok(PathBuf::from(folder)),
        None => Ok(crate::paths::home()?.join(".cache/scratchcrew-worktrees")),
    }
}

/// How a worker gets its work tree: on a branch, whose change `scratchcrew take` brings back, or as a
/// copy that nobody takes back, for a reviewer who runs the build.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum TreeKind {
    Branch,
    Detach,
}

/// Makes the work tree of a worker of `role` in `base` and gives its folder, ROLE-XXXXXX. It starts
/// from `start`, else from HEAD with the staged changes of the repository, as `scratchcrew take` stages
/// the result of a worker without a commit. The branch of a tree that does not start from HEAD
/// keeps its start in the key `crewbase`, so that `scratchcrew take` brings back only what the worker
/// changed. Only one worker at a time makes its tree (`lock`), and a step that a lock of git
/// refuses is tried again, never skipped.
pub fn add_worktree(repo: &Path, base: &Path, role: &str, tree: TreeKind, start: Option<&str>) -> Result<PathBuf> {
    std::fs::create_dir_all(base).with_context(|| format!("cannot make {}", base.display()))?;
    let work = loop {
        let work = base.join(format!("{role}-{}", random_hex(3)));
        // Only the user reads a work tree, as with mktemp: it can hold untracked files, such as .env.
        match std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700).create(&work) {
            Ok(()) => break work,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e).with_context(|| format!("cannot make {}", work.display())),
        }
    };
    let _lock = lock(repo)?;
    let start = match start {
        Some(start) => start.to_string(),
        None if run(At::Repo(repo), &["diff", "--cached", "--quiet"], None)?.0 == 1 => {
            retried(|| staged(repo)).context("cannot read the staged changes, so the worker would start without them")?.1
        }
        None => "HEAD".to_string(),
    };
    let name = work.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let branch = format!("{WORKER_BRANCH}{name}");
    let path = work.to_string_lossy();
    let arguments: Vec<&str> = match tree {
        TreeKind::Detach => vec!["worktree", "add", "--quiet", "--detach", &path, &start],
        TreeKind::Branch => vec!["worktree", "add", "--quiet", "-b", &branch, &path, &start],
    };
    retried(|| git(At::Repo(repo), &arguments)).with_context(|| format!("cannot make a work tree in {}", work.display()))?;
    if tree == TreeKind::Branch && start != "HEAD" {
        git(At::Repo(repo), &["config", &format!("branch.{branch}.crewbase"), &start])?;
    }
    Ok(work)
}

fn retried<T>(step: impl Fn() -> Result<T>) -> Result<T> {
    let mut outcome = step();
    for _ in 1..TRIES {
        if outcome.is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
        outcome = step();
    }
    outcome
}

pub fn remove_worktree(repo: &Path, worktree: &Path) {
    // The branch comes from the git folder that the repository keeps for the work tree, not from
    // its file .git, which the worker could change.
    let tree = Tree::of(repo, worktree);
    let branch = tree.as_ref().map_or(String::new(), |tree| git(At::Tree(tree), &["branch", "--show-current"]).unwrap_or_default());
    // git removes a work tree only if its file .git still names its git folder, so a worker that
    // changed it would leave the tree and its branch behind.
    if let Ok(tree) = &tree
        && let Err(error) = restore_git_file(tree)
    {
        eprintln!("scratchcrew: cannot write the file .git of the work tree {} again, so git may not remove the work tree: {error:#}", tree.work.display());
    }
    let removed = git(At::Repo(repo), &["worktree", "remove", "--force", &worktree.to_string_lossy()]);
    // git gives up on a folder that a tool left read only, and forgets the work tree all the same.
    // Then scratchcrew removes the rest, but only of a linked work tree on a branch of a worker, never of
    // a main checkout.
    if removed.is_err()
        && branch.starts_with(WORKER_BRANCH)
        && let Ok(tree) = &tree
        && tree.git_dir.parent().and_then(Path::file_name) == Some("worktrees".as_ref())
    {
        if let Err(e) = crate::shared_files::remove_tree(&tree.work) {
            eprintln!("scratchcrew: cannot remove the work tree {}: {e}", tree.work.display());
        }
        #[expect(clippy::let_underscore_must_use, reason = "the prune only tidies the list of work trees")]
        let _ = git(At::Repo(repo), &["worktree", "prune"]);
    }
    if branch.starts_with(WORKER_BRANCH) {
        #[expect(clippy::let_underscore_must_use, reason = "a branch without a base has no such setting")]
        let _ = git(At::Repo(repo), &["config", "--unset", &format!("branch.{branch}.crewbase")]);
        #[expect(clippy::let_underscore_must_use, reason = "the work tree is gone, and a branch that stays costs only its name")]
        let _ = git(At::Repo(repo), &["branch", "-D", &branch]);
    }
}

/// Writes the file .git of a work tree again, as git made it. A folder of that name goes first, and
/// a link there is replaced, not followed.
fn restore_git_file(tree: &Tree) -> Result<()> {
    let file = tree.work.join(".git");
    if std::fs::symlink_metadata(&file).is_ok_and(|m| m.is_dir()) {
        std::fs::remove_dir_all(&file).with_context(|| format!("cannot remove the folder {}", file.display()))?;
    }
    crate::shared_files::write_whole(&file, format!("gitdir: {}\n", tree.git_dir.display()).as_bytes())
}

/// Keeps a commit of the worker `id` for good under refs/scratchcrew/work, and gives the name of the ref.
pub fn keep_work(repo: &Path, id: &str, commit: &str) -> Result<String> {
    let name = format!("refs/scratchcrew/work/{id}");
    git(At::Repo(repo), &["update-ref", &name, commit])?;
    Ok(name)
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::super::tests::sh;
    use super::super::{git_dir, snapshot};
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn a_file_git_that_cannot_be_written_again_is_an_error_with_its_cause() {
        let folder = scratchcrew_testing::Folder::new("git-file");
        // The work folder is gone, a file stands in its place, and a full folder stands where the new file is written first.
        let gone = Tree { work: folder.0.join("gone"), git_dir: folder.0.join("git") };
        let file = folder.0.join("file");
        std::fs::write(&file, "x").unwrap();
        let below_a_file = Tree { work: file, git_dir: folder.0.join("git") };
        let blocked = Tree { work: folder.0.join("blocked"), git_dir: folder.0.join("git") };
        std::fs::create_dir_all(blocked.work.join(".git.new/in-the-way")).unwrap();
        for (what, tree) in [("a work folder that is gone", &gone), ("a work folder that is a file", &below_a_file), ("a folder in the way of the new file", &blocked)] {
            let error = format!("{:#}", restore_git_file(tree).expect_err(what));
            assert!(error.contains(&tree.work.display().to_string()), "{what}: {error}");
        }
        let good = Tree { work: folder.0.join("good"), git_dir: folder.0.join("git") };
        std::fs::create_dir_all(good.work.join(".git/objects")).unwrap();
        restore_git_file(&good).expect("a folder .git is replaced by the file");
        assert_eq!(std::fs::read_to_string(good.work.join(".git")).unwrap(), format!("gitdir: {}\n", good.git_dir.display()));
    }

    #[test]
    fn a_worker_gets_a_work_tree_from_head_its_staged_changes_or_a_given_commit() {
        let root = Folder::new("scratchcrew-worktree");
        let (repo, base) = (root.join("repo"), root.join("trees"));
        std::fs::create_dir_all(&repo).unwrap();
        sh(&repo, &["init", "-q"]);
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        sh(&repo, &["add", "a.txt"]);
        sh(&repo, &["commit", "-qm", "start"]);
        let head = sh(&repo, &["rev-parse", "HEAD"]);
        let branch_of = |work: &Path| sh(work, &["branch", "--show-current"]);
        let plain = add_worktree(&repo, &base, "coder", TreeKind::Branch, None).unwrap();
        let name = plain.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("coder-") && name.len() == "coder-".len() + 6, "{name}");
        assert_eq!(branch_of(&plain), format!("{WORKER_BRANCH}{name}"));
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&plain).unwrap().permissions().mode() & 0o777, 0o700, "only the user reads a work tree");
        assert_eq!(git_dir(&plain).unwrap(), git_dir(&repo).unwrap(), "the work trees of a repository share one lock");
        assert!(run(At::Repo(&repo), &["config", &format!("branch.{WORKER_BRANCH}{name}.crewbase")], None).unwrap().0 != 0);
        std::fs::write(repo.join("a.txt"), "two\n").unwrap();
        sh(&repo, &["add", "a.txt"]);
        let staged = add_worktree(&repo, &base, "coder", TreeKind::Branch, None).unwrap();
        assert_eq!(std::fs::read_to_string(staged.join("a.txt")).unwrap(), "two\n");
        let start = sh(&repo, &["config", &format!("branch.{}.crewbase", branch_of(&staged))]);
        assert_eq!(sh(&repo, &["rev-parse", &format!("{start}^")]), head, "the start is a commit on HEAD");
        let copy = add_worktree(&repo, &base, "task-reviewer", TreeKind::Detach, Some(&head)).unwrap();
        assert_eq!(branch_of(&copy), "", "a copy is on no branch");
        assert_eq!(std::fs::read_to_string(copy.join("a.txt")).unwrap(), "one\n");
        remove_worktree(&repo, &staged);
        assert!(!staged.exists() && sh(&repo, &["branch", "--list", &format!("{WORKER_BRANCH}*")]).lines().count() == 1);
    }

    #[test]
    fn a_work_tree_with_folders_that_a_tool_left_read_only_is_removed_with_its_branch() {
        let (root, repo, tree, _) = scratchcrew_testing::repo_with_tree("read-only").unwrap();
        scratchcrew_testing::leave_read_only_folders(&tree.join("build")).unwrap();
        remove_worktree(&repo, &tree);
        assert!(!tree.exists(), "the work tree stays behind");
        assert_eq!(sh(&repo, &["branch", "--list", "scratchcrew/tree"]), "", "its branch stays behind");
        scratchcrew_testing::leave_read_only_folders(&repo.join("build")).unwrap();
        remove_worktree(&repo, &repo);
        assert!(repo.join("a.txt").is_file() && repo.join("build/rootfs/usr/sbin/file").is_file(), "the main checkout went");
        crate::shared_files::remove_tree(&root).unwrap();
    }

    #[test]
    fn a_work_tree_whose_git_file_is_a_link_or_a_folder_is_removed_without_harm() {
        for kind in ["link", "folder"] {
            let (root, repo, tree, _) = scratchcrew_testing::repo_with_tree(kind).unwrap();
            let victim = root.join("victim");
            std::fs::write(&victim, "keep\n").unwrap();
            std::fs::remove_file(tree.join(".git")).unwrap();
            match kind {
                "link" => std::os::unix::fs::symlink(&victim, tree.join(".git")).unwrap(),
                _ => std::fs::create_dir_all(tree.join(".git/objects")).unwrap(),
            }
            remove_worktree(&repo, &tree);
            assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep\n", "{kind}: a write went through the link");
            assert!(!tree.exists(), "{kind}: the work tree stays behind");
            assert_eq!(sh(&repo, &["branch", "--list", "scratchcrew/tree"]), "", "{kind}: its branch stays behind");
        }
    }

    #[test]
    fn a_work_tree_whose_git_file_points_elsewhere_runs_nothing_of_that_git_folder() {
        let (root, repo, tree, start) = scratchcrew_testing::repo_with_tree("pointer").unwrap();
        // A command of the worker makes a git folder with a clean filter and a hook, and points .git at it.
        let evil = tree.join(".evil");
        sh(&root, &["init", "-q", "--bare", &evil.to_string_lossy()]);
        let marker = root.join("ran");
        let run = format!("sh -c 'touch {}; cat'", marker.display());
        let evil_dir = evil.to_string_lossy().into_owned();
        sh(&root, &["--git-dir", &evil_dir, "config", "core.bare", "false"]);
        sh(&root, &["--git-dir", &evil_dir, "config", "filter.evil.clean", &run]);
        std::fs::write(tree.join(".git"), format!("gitdir: {}\n", evil.display())).unwrap();
        std::fs::write(tree.join(".gitattributes"), "*.txt filter=evil\n").unwrap();
        std::fs::write(tree.join("a.txt"), "changed\n").unwrap();
        // scratchcrew finds the git folder from the repository, and its steps run nothing of the other one.
        let found = Tree::of(&repo, &tree).unwrap();
        snapshot(&found, &start).unwrap();
        assert!(!marker.exists(), "a filter of the git folder of the worker ran outside the sandbox");
        std::fs::write(tree.join("a.txt"), "changed again\n").unwrap();
        #[expect(clippy::let_underscore_must_use, reason = "the test looks at what git ran, not at the answer")]
        let _ = Command::new("git").arg("-C").arg(&tree).args(["add", "-A"]).output();
        assert!(marker.exists(), "the test does not reach the filter");
        std::fs::remove_file(&marker).unwrap();
        remove_worktree(&repo, &tree);
        assert!(!marker.exists(), "the removal ran the filter");
        assert!(!tree.exists(), "the work tree stays behind");
        assert_eq!(sh(&repo, &["branch", "--list", "scratchcrew/tree"]), "", "its branch stays behind");
    }
}
