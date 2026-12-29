//! The git steps of scratchcrew: a commit of a work tree, a merge that changes no file before it is known
//! to be clean, the change of a work tree, and the questions to git of the sandbox. `worktrees` makes and
//! removes the work trees.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};

use crate::child_text::plain;
use crate::paths::random_hex;

mod worktrees;
pub use worktrees::{TreeKind, WORKER_BRANCH, add_worktree, keep_work, remove_worktree, worktrees_folder};

const IDENTITY: [&str; 4] = ["-c", "user.name=scratchcrew", "-c", "user.email=scratchcrew@localhost"];

/// The work tree of a worker, with the git folder that the repository keeps for it. A command of the
/// worker can change the file .git of its work tree, and with it the config and the hooks that git
/// runs. So every git step of scratchcrew on a work tree names this git folder and runs no hook.
#[derive(Debug, Clone, PartialEq)]
pub struct Tree {
    pub work: PathBuf,
    git_dir: PathBuf,
}

impl Tree {
    /// The work tree `work` of the repository `repo`. Its git folder comes from the repository: the
    /// entry of `worktrees` whose file `gitdir` names `work`, or the one that `git worktree list` gives
    /// for a checkout. A folder that none names is no work tree of the repository.
    pub fn of(repo: &Path, work: &Path) -> Result<Tree> {
        let real = |p: &Path| p.canonicalize().with_context(|| format!("cannot find {}", p.display()));
        let work = real(work)?;
        if real(&top(repo)?)? == work {
            let own = git(At::Repo(repo), &["rev-parse", "--absolute-git-dir"])?;
            return Ok(Tree { work, git_dir: PathBuf::from(own) });
        }
        let common = git_dir(repo)?;
        if main_checkout(repo).ok().as_ref() == Some(&work) {
            return Ok(Tree { work, git_dir: common });
        }
        for entry in std::fs::read_dir(common.join("worktrees")).into_iter().flatten().flatten() {
            let named = std::fs::read_to_string(entry.path().join("gitdir")).unwrap_or_default();
            if Path::new(named.trim()).parent().and_then(|p| p.canonicalize().ok()).as_ref() == Some(&work) {
                return Ok(Tree { work, git_dir: entry.path() });
            }
        }
        bail!("{} is no work tree of the repository {}", work.display(), repo.display())
    }
}

/// The main checkout of the repository of `repo`: the first that `git worktree list` names, with its
/// links resolved. The work trees of workers are the others.
pub fn main_checkout(repo: &Path) -> Result<PathBuf> {
    let list = git(At::Repo(repo), &["worktree", "list", "--porcelain"])?;
    let main = list.lines().next().and_then(|line| line.strip_prefix("worktree ")).context("git names no checkout")?;
    Path::new(main).canonicalize().with_context(|| format!("cannot find {main}"))
}

#[derive(Clone, Copy)]
pub enum At<'a> {
    Repo(&'a Path),
    Tree(&'a Tree),
}

impl At<'_> {
    fn command(&self) -> Command {
        let mut command = Command::new("git");
        match self {
            At::Repo(repo) => {
                command.arg("-C").arg(repo);
            }
            At::Tree(tree) => {
                command.arg("--git-dir").arg(&tree.git_dir).arg("--work-tree").arg(&tree.work).current_dir(&tree.work);
                // A repository that a command makes in the work tree has a config of its own. Git
                // starts a child git in it for a gitlink, so it is never entered.
                command.args(["-c", "diff.ignoreSubmodules=all", "-c", "submodule.recurse=false"]);
            }
        }
        // A step of scratchcrew runs no hook and no file system monitor, also in the repository itself:
        // a project can keep its hooks in the repository, where a change of a worker reaches them,
        // and a merge would run them outside the sandbox.
        command.args(["-c", "core.hooksPath=/dev/null", "-c", "core.fsmonitor=false"]);
        command.args(IDENTITY);
        command
    }

    fn folder(&self) -> &Path {
        match self {
            At::Repo(repo) => repo,
            At::Tree(tree) => &tree.work,
        }
    }
}

/// The variables with which git, and each program that starts git, uses no setting and no stored password of the
/// user. A project names the addresses, and a worker can change the project. `HOME` is the task of the caller,
/// because git also takes a password from the file `.netrc` there.
pub const WITHOUT_LOGINS: [(&str, &str); 4] = [("GIT_CONFIG_NOSYSTEM", "1"), ("GIT_CONFIG_GLOBAL", "/dev/null"), ("GIT_CONFIG_COUNT", "0"), ("GIT_TERMINAL_PROMPT", "0")];

/// The variables that give git a login or a program that has one.
pub const LOGINS: [&str; 6] = ["GIT_ASKPASS", "SSH_ASKPASS", "SSH_AUTH_SOCK", "GIT_SSH", "GIT_SSH_COMMAND", "GIT_CONFIG_PARAMETERS"];

fn run(at: At, arguments: &[&str], index: Option<&Path>) -> Result<(i32, String, String)> {
    let mut command = at.command();
    command.args(arguments).stdin(Stdio::null());
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    let output = command.output().context("cannot run git")?;
    Ok((output.status.code().unwrap_or(-1), String::from_utf8_lossy(&output.stdout).trim_end().to_string(), plain(&output.stderr).trim().to_string()))
}

fn git(at: At, arguments: &[&str]) -> Result<String> {
    let (status, out, err) = run(at, arguments, None)?;
    if status != 0 {
        bail!("git {} failed in {}: {err}", arguments.join(" "), at.folder().display());
    }
    Ok(out)
}

pub fn output(at: At, arguments: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>> {
    output_with(at, arguments, input, &[0])
}

/// `good`: the exit codes that say no failure.
fn output_with(at: At, arguments: &[&str], input: Option<&[u8]>, good: &[i32]) -> Result<Vec<u8>> {
    let mut child = at
        .command()
        .args(arguments)
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("cannot run git")?;
    if let (Some(mut stdin), Some(bytes)) = (child.stdin.take(), input) {
        use std::io::Write;
        stdin.write_all(bytes)?;
    }
    let done = child.wait_with_output()?;
    if !done.status.code().is_some_and(|code| good.contains(&code)) {
        bail!("git {} failed:\n{}", arguments.join(" "), plain(&done.stderr).trim());
    }
    Ok(done.stdout)
}

/// The git folder that all work trees of the repository share, where the lock of the work trees
/// lies. In a linked work tree, `--absolute-git-dir` names the folder of that work tree alone.
pub fn git_dir(repo: &Path) -> Result<PathBuf> {
    Ok(PathBuf::from(git(At::Repo(repo), &["rev-parse", "--path-format=absolute", "--git-common-dir"])?))
}

/// The git folder that the repository of the linked work tree `work` shares, if that repository
/// names `work` as one of its work trees. A command of a worker can point the file .git of its work
/// tree anywhere, so the folder that the file names counts only if its entry in `worktrees` names
/// this work tree back. A main checkout has its git folder in itself and gives None.
pub fn shared_folder_of(work: &Path) -> Option<PathBuf> {
    let dot = work.join(".git");
    if !std::fs::symlink_metadata(&dot).ok()?.is_file() {
        return None;
    }
    let text = std::fs::read_to_string(&dot).ok()?;
    let own = work.join(text.trim().strip_prefix("gitdir:")?.trim()).canonicalize().ok()?;
    let entries = own.parent().filter(|p| p.file_name().is_some_and(|n| n == "worktrees"))?;
    let back = std::fs::read_to_string(own.join("gitdir")).ok()?;
    let named = Path::new(back.trim()).parent()?.canonicalize().ok()?;
    if named != work.canonicalize().ok()? {
        return None;
    }
    entries.parent().map(Path::to_path_buf)
}

/// The lock that `scratchcrew delegate` takes while it makes a work tree from the staged changes.
/// A merge holds it, so that no work tree starts from a half-merged state.
pub fn lock(repo: &Path) -> Result<crate::flock::Held> {
    let path = git_dir(repo)?.join("scratchcrew-worktree.lock");
    crate::flock::Held::wait(crate::flock::open(&path)?).with_context(|| format!("cannot lock {}", path.display()))
}

/// The files that tools make as a side effect, which a change never holds unless the project
/// tracks them: data in worker/byproducts.gitignore.
const BYPRODUCTS: &str = include_str!("../../../../worker/byproducts.gitignore");

/// The path of a new temporary file. The caller removes the file.
#[expect(clippy::disallowed_methods, reason = "git reads the file by its path, and each caller removes it after the command")]
fn temp_file(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("scratchcrew-{name}-{}", random_hex(6)))
}

/// The whole state of a work tree, also the files that are not added, without the byproducts of
/// tools, as one commit on `parent`. The work tree and its index stay as they are.
pub fn snapshot(tree: &Tree, parent: &str) -> Result<String> {
    let index = temp_file("run-index");
    // The byproducts of tools stay out, also in a project whose .gitignore does not name them yet.
    let excluded = index.with_extension("exclude");
    std::fs::write(&excluded, BYPRODUCTS).context("cannot write the list of byproducts")?;
    let exclude = format!("core.excludesFile={}", excluded.display());
    let made = (|| {
        let step = |arguments: &[&str]| -> Result<String> {
            let (status, out, err) = run(At::Tree(tree), arguments, Some(&index))?;
            if status != 0 {
                bail!("git {} failed in {}: {err}", arguments.join(" "), tree.work.display());
            }
            Ok(out)
        };
        step(&["read-tree", "HEAD"])?;
        step(&["-c", &exclude, "add", "-A"])?;
        let made = step(&["write-tree"])?;
        git(At::Tree(tree), &["commit-tree", &made, "-p", parent, "-m", "scratchcrew: change of a worker"])
    })();
    #[expect(clippy::let_underscore_must_use, reason = "a temporary file that stays does not change the snapshot")]
    let _ = std::fs::remove_file(&index);
    #[expect(clippy::let_underscore_must_use, reason = "a temporary file that stays does not change the snapshot")]
    let _ = std::fs::remove_file(&excluded);
    made
}

pub fn commit_of(tree: &Tree, revision: &str) -> Result<String> {
    git(At::Tree(tree), &["rev-parse", "--verify", &format!("{revision}^{{commit}}")])
}

/// The paths that differ between two commits, by their names in `to`. A renamed file counts as new.
pub fn changed_paths(tree: &Tree, from: &str, to: &str) -> Result<Vec<String>> {
    let out = git(At::Tree(tree), &["diff", "--name-only", "-z", "--no-renames", from, to])?;
    Ok(out.split('\0').filter(|p| !p.is_empty()).map(str::to_string).collect())
}

pub fn folders(tree: &Tree, commit: &str) -> Result<Vec<String>> {
    let out = git(At::Tree(tree), &["ls-tree", "-r", "-d", "--name-only", "-z", commit])?;
    Ok(out.split('\0').filter(|p| !p.is_empty()).map(str::to_string).collect())
}

pub fn file_diff(tree: &Tree, from: &str, to: &str, path: &str) -> Result<String> {
    git(At::Tree(tree), &["--literal-pathspecs", "diff", "-U0", "--no-color", "--no-ext-diff", "--no-textconv", "--no-renames", from, to, "--", path])
}

/// The subject of the commit that the work tree `work` is at.
pub fn subject(work: &Path) -> Result<String> {
    git(At::Repo(work), &["log", "-1", "--format=%s"])
}

/// The subject of the commit with the staged changes that a work tree starts from.
pub const STAGED: &str = "scratchcrew: staged changes";

/// The staged changes of the repository, as a tree and as a commit on HEAD.
fn staged(repo: &Path) -> Result<(String, String)> {
    let tree = git(At::Repo(repo), &["write-tree"])?;
    let commit = git(At::Repo(repo), &["commit-tree", &tree, "-p", "HEAD", "-m", STAGED])?;
    Ok((tree, commit))
}

#[derive(Debug, PartialEq)]
pub enum Merge {
    Clean(Vec<String>),
    Conflict(Vec<String>),
    /// The repository refused the change, for example over a file with changes that are not staged.
    Refused(String),
}

/// Merge the change from `base` to `change` into the staged changes and the files of the
/// repository. Nothing changes if the merge has a conflict.
pub fn merge(repo: &Path, base: &str, change: &str) -> Result<Merge> {
    let _lock = lock(repo)?;
    let (tree, ours) = staged(repo)?;
    let (status, out, err) = run(At::Repo(repo), &["merge-tree", "--write-tree", "--name-only", &format!("--merge-base={base}"), &ours, change], None)?;
    match status {
        0 => {}
        1 => {
            let files = out.lines().skip(1).take_while(|l| !l.is_empty()).map(str::to_string).collect();
            return Ok(Merge::Conflict(files));
        }
        _ => bail!("git merge-tree failed: {err}"),
    }
    let merged = out.lines().next().unwrap_or_default().to_string();
    if merged == tree {
        return Ok(Merge::Clean(Vec::new()));
    }
    let files: Vec<String> = git(At::Repo(repo), &["diff-tree", "-r", "--name-only", &tree, &merged])?.lines().map(str::to_string).collect();
    // This refuses to overwrite a file with changes that are not staged, and changes nothing then.
    let (status, _, err) = run(At::Repo(repo), &["read-tree", "-m", "-u", &tree, &merged], None)?;
    if status != 0 {
        return Ok(Merge::Refused(err));
    }
    Ok(Merge::Clean(files))
}

pub fn current(repo: &Path) -> Result<String> {
    let _lock = lock(repo)?;
    Ok(staged(repo)?.1)
}

pub fn same_files(repo: &Path, a: &str, b: &str) -> Result<bool> {
    let tree = |commit: &str| git(At::Repo(repo), &["rev-parse", &format!("{commit}^{{tree}}")]);
    Ok(tree(a)? == tree(b)?)
}

/// The git tree of the files of a work tree, if git can name it: the tree of its index, while each
/// tracked file is as the index has it and each other file is one that a `.gitignore` leaves out.
/// None if a file differs. Two work trees with the same tree hold the same files, also when one
/// holds staged changes and the other a commit of them. With `byproducts`, the files that tools
/// make as a side effect count as other files too. Without it they are passed over, as in the
/// change of a worker.
pub fn files_tree(tree: &Tree, byproducts: bool) -> Result<Option<String>> {
    let status = output(At::Tree(tree), &["--no-optional-locks", "status", "--porcelain", "-z", "--no-renames", "--untracked-files=no"], None)?;
    if !only_staged(&String::from_utf8_lossy(&status)) {
        return Ok(None);
    }
    // Only the `.gitignore` files count here. An exclude list of the user is unknown to a program that reads the folder.
    if !others(tree, byproducts)?.is_empty() {
        return Ok(None);
    }
    if status.is_empty() {
        return git(At::Tree(tree), &["rev-parse", "--verify", "HEAD^{tree}"]).map(Some);
    }
    // `git write-tree` locks the index that it reads. It gets a copy, so that it never stands in
    // the way of a git command of the user or of a second call.
    let copy = temp_file("files-index");
    std::fs::copy(tree.git_dir.join("index"), &copy).with_context(|| format!("cannot copy the git index of {}", tree.work.display()))?;
    let made = run(At::Tree(tree), &["write-tree"], Some(&copy));
    #[expect(clippy::let_underscore_must_use, reason = "a temporary file that stays does not change the tree")]
    let _ = std::fs::remove_file(&copy);
    match made? {
        (0, tree_id, _) => Ok(Some(tree_id)),
        (_, _, error) => bail!("git write-tree failed in {}: {error}", tree.work.display()),
    }
}

/// What git lists for a folder of a work tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    /// The path below the folder.
    pub path: String,
    pub kind: Kind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    /// A link to a file or to a folder.
    Link,
    /// The folder of another repository, which git does not enter.
    Repository,
}

/// The files below a folder of a work tree that git tracks or that nothing tells it to ignore.
pub fn listed(folder: &Path) -> Result<Vec<Listed>> {
    let found = output(At::Repo(folder), &["ls-files", "--cached", "--others", "--exclude-standard", "--stage", "-z"], None)?;
    let of = |entry: &str| {
        // Only a tracked file has its mode, its content and its stage before the name.
        let (mode, path) = match entry.split_once('\t').and_then(|(about, path)| Some((about.split_once(' ').filter(|(mode, _)| mode.len() == 6)?.0, path))) {
            Some((mode, path)) => (Some(mode), path),
            None => (None, entry),
        };
        let kind = match mode {
            Some("120000") => Kind::Link,
            Some("160000") => Kind::Repository,
            None if path.ends_with('/') => Kind::Repository,
            None if folder.join(path).is_symlink() => Kind::Link,
            _ => Kind::File,
        };
        Listed { path: path.trim_end_matches('/').into(), kind }
    };
    let mut listed: Vec<Listed> = String::from_utf8_lossy(&found).split('\0').filter(|entry| !entry.is_empty()).map(of).collect();
    // A file with a conflict has an entry for each side.
    listed.dedup();
    Ok(listed)
}

/// The folders of the submodules of a work tree, as its index names them.
pub fn submodules(tree: &Tree) -> Result<Vec<PathBuf>> {
    let staged = output(At::Tree(tree), &["ls-files", "--stage", "-z"], None)?;
    let staged = String::from_utf8_lossy(&staged);
    Ok(staged.split('\0').filter_map(|entry| entry.strip_prefix("160000 ")?.split_once('\t')).map(|(_, path)| tree.work.join(path)).collect())
}

/// The files of a work tree that git does not track and that no `.gitignore` leaves out, as git
/// prints them. Without `byproducts`, the byproducts of tools are left out too.
fn others(tree: &Tree, byproducts: bool) -> Result<Vec<u8>> {
    let list = ["ls-files", "--others", "--exclude-per-directory=.gitignore", "--directory", "--no-empty-directory", "-z"];
    if byproducts {
        return output(At::Tree(tree), &list, None);
    }
    let excluded = temp_file("files-exclude");
    std::fs::write(&excluded, BYPRODUCTS).context("cannot write the list of byproducts")?;
    let exclude = format!("--exclude-from={}", excluded.display());
    let found = output(At::Tree(tree), &[&list[..], &[exclude.as_str()]].concat(), None);
    #[expect(clippy::let_underscore_must_use, reason = "a temporary file that stays does not change the list")]
    let _ = std::fs::remove_file(&excluded);
    found
}

/// True if each entry of `git status --porcelain -z --no-renames` is a staged change alone: the
/// second letter of its state, which stands for the work tree, is a space.
fn only_staged(status: &str) -> bool {
    status.split('\0').filter(|entry| !entry.is_empty()).all(|entry| entry.as_bytes().get(1) == Some(&b' '))
}

/// Merge `theirs` into a work tree, so that its worker can resolve a conflict with the work of
/// other tasks. `base` is the commit that the work tree started from. The merge compares the work
/// tree and `theirs`, both as commits on `base`, so it sees only what changed since then and not
/// each file that the staged state of the repository holds as new. The result goes into the files
/// of the work tree, with conflict markers. No `git commit` runs, so no hook runs outside the
/// sandbox, and no merge state stays. A conflict without text markers, such as in a binary file or
/// in a file that one side deleted, is an error: a worker cannot resolve it by editing. Gives the
/// commit of `theirs` on `base`, the next start of the work tree, and the conflict files.
pub fn merge_into_worktree(tree: &Tree, theirs: &str, base: &str) -> Result<(String, Vec<String>)> {
    let merged_tree = git(At::Tree(tree), &["rev-parse", &format!("{theirs}^{{tree}}")])?;
    let theirs = git(At::Tree(tree), &["commit-tree", &merged_tree, "-p", base, "-m", "scratchcrew: the work of other tasks"])?;
    let ours = snapshot(tree, base)?;
    let (status, out, err) = run(At::Tree(tree), &["merge-tree", "--write-tree", "--name-only", &format!("--merge-base={base}"), &ours, &theirs], None)?;
    if status > 1 {
        bail!("git merge-tree failed in {}: {err}", tree.work.display());
    }
    let merged = out.lines().next().unwrap_or_default().to_string();
    let conflicts: Vec<String> = if status == 1 { out.lines().skip(1).take_while(|l| !l.is_empty()).map(str::to_string).collect() } else { Vec::new() };
    let unmarked: Vec<&String> = conflicts
        .iter()
        .filter(|file| {
            let (code, text, _) = run(At::Tree(tree), &["cat-file", "-p", &format!("{merged}:{file}")], None).unwrap_or((1, String::new(), String::new()));
            code != 0 || !text.lines().any(|l| l.starts_with("<<<<<<< "))
        })
        .collect();
    if !unmarked.is_empty() {
        let names: Vec<&str> = unmarked.iter().map(|f| f.as_str()).collect();
        bail!("a conflict in {} has no text markers (a binary file, or a file that one side deleted), so a worker cannot resolve it", names.join(", "));
    }
    git(At::Tree(tree), &["read-tree", "--reset", "-u", &merged])?;
    Ok((theirs, conflicts))
}

/// A conflict marker is a line that starts with seven < or > and a space.
pub fn markers(worktree: &Path, files: &[String]) -> Vec<String> {
    let marked = |text: &str| text.lines().any(|l| l.starts_with("<<<<<<< ") || l.starts_with(">>>>>>> "));
    files.iter().filter(|f| std::fs::read_to_string(worktree.join(f)).is_ok_and(|t| marked(&t))).cloned().collect()
}

/// The files that a commit changes on its parent, each after a letter for the kind of its change.
pub fn changed_in(repo: &Path, commit: &str) -> Result<String> {
    git(At::Repo(repo), &["diff", "--name-status", &format!("{commit}~1"), commit])
}

/// True if git ignores this path of the checkout, as it ignores a file with secrets such as .env.
pub fn ignored(repo: &Path, relative: &Path) -> bool {
    run(At::Repo(repo), &["check-ignore", "-q", "--", &relative.to_string_lossy()], None).is_ok_and(|(code, _, _)| code == 0)
}

/// Those of `paths`, which are paths below the checkout and in no other repository, that git ignores. A file in a
/// commit is none of them.
pub fn all_ignored(repo: &Path, paths: &BTreeSet<PathBuf>) -> Result<BTreeSet<PathBuf>> {
    let asked: Vec<u8> = paths.iter().flat_map(|path| [path.as_os_str().as_encoded_bytes(), b"\0"].concat()).collect();
    // Git ends with 1 if it ignores none of them.
    let answer = output_with(At::Repo(repo), &["check-ignore", "-z", "--stdin"], Some(&asked), &[0, 1])?;
    let ignored = String::from_utf8_lossy(&answer);
    Ok(ignored.split('\0').filter(|path| !path.is_empty()).map(PathBuf::from).collect())
}

pub fn top(folder: &Path) -> Result<PathBuf> {
    Ok(PathBuf::from(git(At::Repo(folder), &["rev-parse", "--show-toplevel"])?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    pub(super) fn sh(folder: &Path, arguments: &[&str]) -> String {
        git(At::Repo(folder), arguments).unwrap()
    }

    #[test]
    fn only_staged_changes_leave_the_files_as_the_index_has_them() {
        for (status, staged, why) in [
            ("", true, "no change"),
            ("M  a.txt\0A  new file.txt\0D  gone.txt\0", true, "staged changes"),
            (" M a.txt\0", false, "a change that is not staged"),
            ("M  a.txt\0MM b.txt\0", false, "a file changed again after it was staged"),
            ("AD b.txt\0", false, "a staged file that is gone"),
            ("UU a.txt\0", false, "a conflict"),
            ("?? new.txt\0", false, "an untracked file"),
            ("x", false, "a line of another form"),
        ] {
            assert_eq!(only_staged(status), staged, "{why}");
        }
    }

    #[test]
    fn git_lists_the_files_links_and_repositories_that_it_does_not_ignore() {
        let root = Folder::new("scratchcrew-listed");
        for file in [".ci/new", "build/a\tb", "kept", "ignored/x", "inner/x"] {
            root.file(file, "");
        }
        root.file(".gitignore", "ignored\n");
        std::os::unix::fs::symlink("build", root.join("known")).unwrap();
        std::os::unix::fs::symlink("absent", root.join("new")).unwrap();
        sh(&root.0, &["init", "-q"]);
        sh(&root.join("inner"), &["init", "-q"]);
        sh(&root.0, &["add", "known", "kept"]);
        let mut found: Vec<(String, Kind)> = listed(&root.0).unwrap().into_iter().map(|file| (file.path, file.kind)).collect();
        found.sort_by(|one, other| one.0.cmp(&other.0));
        let wanted = [
            (".ci/new", Kind::File),
            (".gitignore", Kind::File),
            ("build/a\tb", Kind::File),
            ("inner", Kind::Repository),
            ("kept", Kind::File),
            ("known", Kind::Link),
            ("new", Kind::Link),
        ];
        assert_eq!(found, wanted.map(|(path, kind)| (path.to_string(), kind)));
    }

    #[test]
    fn the_files_of_two_work_trees_are_the_same_by_their_git_tree() {
        let root = Folder::new("scratchcrew-files-tree");
        let (repo, base) = (root.join("repo"), root.join("trees"));
        std::fs::create_dir_all(&repo).unwrap();
        sh(&repo, &["init", "-q"]);
        std::fs::write(repo.join(".gitignore"), "out/\n").unwrap();
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        sh(&repo, &["add", "-A"]);
        sh(&repo, &["commit", "-qm", "start"]);
        let files = |work: &Path| files_tree(&Tree::of(&repo, work).unwrap(), true).unwrap();
        let committed = files(&repo).expect("a checkout without changes");
        assert_eq!(committed, sh(&repo, &["rev-parse", "HEAD^{tree}"]));
        // A staged change, as `scratchcrew take` leaves it, and a work tree that starts from it.
        std::fs::write(repo.join("a.txt"), "two\n").unwrap();
        assert_eq!(files(&repo), None, "a change that is not staged");
        sh(&repo, &["add", "a.txt"]);
        let staged = files(&repo).expect("only staged changes");
        assert_ne!(staged, committed);
        let work = add_worktree(&repo, &base, "coder", TreeKind::Branch, None).unwrap();
        assert_eq!(files(&work), Some(staged.clone()), "the work tree holds the staged files as a commit");
        // What a `.gitignore` leaves out does not count. Any other new file does, also an empty folder's file.
        std::fs::create_dir_all(work.join("out")).unwrap();
        std::fs::write(work.join("out/built.bin"), "x").unwrap();
        assert_eq!(files(&work), Some(staged.clone()));
        std::fs::write(work.join("new.txt"), "x").unwrap();
        assert_eq!(files(&work), None, "an untracked file");
        std::fs::remove_file(work.join("new.txt")).unwrap();
        std::fs::write(work.join("a.txt"), "three\n").unwrap();
        assert_eq!(files(&work), None, "a changed file");
        std::fs::write(work.join("a.txt"), "two\n").unwrap();
        assert_eq!(files(&work), Some(staged.clone()), "the same bytes again");
        assert_eq!(submodules(&Tree::of(&repo, &work).unwrap()).unwrap(), Vec::<PathBuf>::new());
        // A byproduct of a tool counts only on request.
        std::fs::create_dir_all(work.join("__pycache__")).unwrap();
        std::fs::write(work.join("__pycache__/a.pyc"), "x").unwrap();
        assert_eq!(files(&work), None, "a byproduct that no .gitignore names");
        assert_eq!(files_tree(&Tree::of(&repo, &work).unwrap(), false).unwrap(), Some(staged));
    }

    #[test]
    fn the_shared_git_folder_of_a_work_tree_counts_only_if_the_repository_names_the_work_tree() {
        let root = Folder::new("scratchcrew-shared-git");
        let (repo, other, base) = (root.join("repo"), root.join("other"), root.join("trees"));
        for folder in [&repo, &other] {
            std::fs::create_dir_all(folder).unwrap();
            sh(folder, &["init", "-q"]);
            std::fs::write(folder.join("a.txt"), "one\n").unwrap();
            sh(folder, &["add", "a.txt"]);
            sh(folder, &["commit", "-qm", "start"]);
        }
        let head = sh(&repo, &["rev-parse", "HEAD"]);
        let shared = Some(repo.join(".git").canonicalize().unwrap());
        let on_branch = add_worktree(&repo, &base, "coder", TreeKind::Branch, None).unwrap();
        let detached = add_worktree(&repo, &base, "task-reviewer", TreeKind::Detach, Some(&head)).unwrap();
        assert_eq!(shared_folder_of(&on_branch), shared);
        assert_eq!(shared_folder_of(&detached), shared);
        assert_eq!(shared_folder_of(&repo), None, "a main checkout holds its git folder");
        assert_eq!(shared_folder_of(&root), None, "no repository");
        // The work tree of another repository has an entry there, but that entry names another folder.
        let of_other = add_worktree(&other, &base, "coder", TreeKind::Branch, None).unwrap();
        let entry = std::fs::read_to_string(of_other.join(".git")).unwrap();
        let real = std::fs::read_to_string(on_branch.join(".git")).unwrap();
        std::fs::write(on_branch.join(".git"), &entry).unwrap();
        assert_eq!(shared_folder_of(&on_branch), None, "the entry names the work tree of the other repository");
        // A folder that only looks like a git folder, and one that is no entry of `worktrees`.
        let fake = root.join("fake/worktrees/x");
        std::fs::create_dir_all(&fake).unwrap();
        std::fs::write(on_branch.join(".git"), format!("gitdir: {}\n", fake.display())).unwrap();
        assert_eq!(shared_folder_of(&on_branch), None, "no file gitdir names the work tree back");
        std::fs::write(on_branch.join(".git"), format!("gitdir: {}\n", other.join(".git").display())).unwrap();
        assert_eq!(shared_folder_of(&on_branch), None, "the git folder of a checkout is no entry of work trees");
        std::fs::remove_file(on_branch.join(".git")).unwrap();
        std::os::unix::fs::symlink(of_other.join(".git"), on_branch.join(".git")).unwrap();
        assert_eq!(shared_folder_of(&on_branch), None, "a link in place of the file");
        std::fs::remove_file(on_branch.join(".git")).unwrap();
        std::fs::write(on_branch.join(".git"), real).unwrap();
        assert_eq!(shared_folder_of(&on_branch), shared);
    }

    #[test]
    fn the_change_of_a_worker_leaves_out_the_byproducts_of_tools() {
        let root = Folder::new("scratchcrew-byproducts");
        let repo = root.join("repo");
        std::fs::create_dir_all(repo.join("kept")).unwrap();
        sh(&repo, &["init", "-q"]);
        // A file of a kind that is mostly a byproduct, but that the project tracks.
        std::fs::write(repo.join("kept/old.pyc"), "tracked").unwrap();
        sh(&repo, &["add", "-A"]);
        sh(&repo, &["commit", "-qm", "start"]);
        let head = sh(&repo, &["rev-parse", "HEAD"]);
        let work = add_worktree(&repo, &root.join("trees"), "coder", TreeKind::Branch, None).unwrap();
        for (file, text) in [
            ("src/Main.kt", "fun main() {}"),
            ("scripts/fake.py", "print(1)"),
            ("scripts/__pycache__/fake.cpython-315.pyc", "x"),
            (".kotlin/errors/errors-1.log", "x"),
            ("tool.pyc", "x"),
            ("web/node_modules/a/index.js", "x"),
            ("kept/old.pyc", "changed"),
        ] {
            std::fs::create_dir_all(work.join(file).parent().unwrap()).unwrap();
            std::fs::write(work.join(file), text).unwrap();
        }
        let commit = snapshot(&Tree::of(&repo, &work).unwrap(), &head).unwrap();
        let files = sh(&repo, &["ls-tree", "-r", "--name-only", &commit]);
        let files: Vec<&str> = files.lines().collect();
        assert_eq!(files, ["kept/old.pyc", "scripts/fake.py", "src/Main.kt"]);
    }

    #[test]
    fn a_work_tree_from_the_staged_state_gets_only_the_real_conflict() {
        let root = Folder::new("scratchcrew-run-git");
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        sh(&repo, &["init", "-q"]);
        std::fs::write(repo.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        sh(&repo, &["add", "-A"]);
        sh(&repo, &["commit", "-qm", "start"]);
        let head = sh(&repo, &["rev-parse", "HEAD"]);
        std::fs::write(repo.join("base.txt"), "base\n").unwrap();
        std::fs::write(repo.join("shared.txt"), "first\n").unwrap();
        sh(&repo, &["add", "-A"]);
        let start = current(&repo).unwrap();
        let tree = |name: &str| {
            let path = root.join(name);
            sh(&repo, &["worktree", "add", "-q", "-b", &format!("scratchcrew/{name}"), &path.to_string_lossy(), &start]);
            path
        };
        let (left, right, probe) = (tree("left"), tree("right"), tree("probe"));
        std::fs::write(left.join("a.txt"), "ONE\ntwo\nthree\n").unwrap();
        std::fs::write(left.join("shared.txt"), "first\nleft\n").unwrap();
        std::fs::write(right.join("a.txt"), "uno\ntwo\nthree\n").unwrap();
        std::fs::write(probe.join("a.txt"), "uno\ntwo\nthree\n").unwrap();
        let one = snapshot(&Tree::of(&repo, &left).unwrap(), &start).unwrap();
        assert!(matches!(merge(&repo, &start, &one).unwrap(), Merge::Clean(_)));
        let two = snapshot(&Tree::of(&repo, &right).unwrap(), &start).unwrap();
        assert_eq!(merge(&repo, &start, &two).unwrap(), Merge::Conflict(vec!["a.txt".into()]));

        // With the commit of the repository as the base, the files of the base task count as
        // added on both sides, and their changes since then become conflicts too.
        let (_, wrong) = merge_into_worktree(&Tree::of(&repo, &probe).unwrap(), &current(&repo).unwrap(), &head).unwrap();
        assert!(wrong.contains(&"shared.txt".to_string()), "{wrong:?}");
        let (theirs, conflicts) = merge_into_worktree(&Tree::of(&repo, &right).unwrap(), &current(&repo).unwrap(), &start).unwrap();
        assert_eq!(conflicts, vec!["a.txt".to_string()], "the files of the base and of the first task are no conflict");
        assert_eq!(std::fs::read_to_string(right.join("shared.txt")).unwrap(), "first\nleft\n");
        std::fs::write(right.join("a.txt"), "UNO\ntwo\nthree\n").unwrap();
        let resolved = snapshot(&Tree::of(&repo, &right).unwrap(), &theirs).unwrap();
        assert!(matches!(merge(&repo, &theirs, &resolved).unwrap(), Merge::Clean(files) if files == ["a.txt"]));
        assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "UNO\ntwo\nthree\n");
    }

    fn other_task(repo: &Path, file: &str, text: &str) -> String {
        std::fs::write(repo.join(file), text).unwrap();
        sh(repo, &["add", "-A"]);
        current(repo).unwrap()
    }

    #[test]
    fn a_second_round_gets_only_its_new_conflict() {
        let (_root, repo, tree, start) = scratchcrew_testing::repo_with_tree("rounds").unwrap();
        std::fs::write(tree.join("a.txt"), "ONE\ntwo\nthree\n").unwrap();
        other_task(&repo, "a.txt", "uno\ntwo\nthree\n");
        let first = other_task(&repo, "b.txt", "b1\n");
        let (theirs, conflicts) = merge_into_worktree(&Tree::of(&repo, &tree).unwrap(), &first, &start).unwrap();
        assert_eq!(conflicts, vec!["a.txt".to_string()]);
        std::fs::write(tree.join("a.txt"), "UNO\ntwo\nthree\n").unwrap();
        let second = other_task(&repo, "b.txt", "b2\n");
        let (_, conflicts) = merge_into_worktree(&Tree::of(&repo, &tree).unwrap(), &second, &theirs).unwrap();
        assert!(conflicts.is_empty(), "a file that only other tasks changed is no conflict: {conflicts:?}");
        assert_eq!(std::fs::read_to_string(tree.join("b.txt")).unwrap(), "b2\n");
        assert_eq!(std::fs::read_to_string(tree.join("a.txt")).unwrap(), "UNO\ntwo\nthree\n");
    }

    #[test]
    fn the_merge_round_runs_no_hook_of_the_repository() {
        let (root, repo, tree, start) = scratchcrew_testing::repo_with_tree("hooks").unwrap();
        sh(&repo, &["config", "core.hooksPath", ".hooks"]);
        std::fs::create_dir_all(tree.join(".hooks")).unwrap();
        let probe = root.join("hook-ran");
        for hook in ["post-commit", "prepare-commit-msg", "pre-commit", "post-merge", "post-checkout"] {
            let file = tree.join(".hooks").join(hook);
            scratchcrew_testing::script(&file, &format!("#!/bin/sh\necho {hook} >> {}\n", probe.display())).unwrap();
        }
        std::fs::write(tree.join("a.txt"), "ONE\ntwo\nthree\n").unwrap();
        let theirs = other_task(&repo, "a.txt", "uno\ntwo\nthree\n");
        merge_into_worktree(&Tree::of(&repo, &tree).unwrap(), &theirs, &start).unwrap();
        assert!(!probe.exists(), "a hook ran: {}", std::fs::read_to_string(&probe).unwrap_or_default());
    }

    #[test]
    fn a_step_in_the_repository_runs_no_hook_that_the_project_keeps_there() {
        let (root, repo, _tree, start) = scratchcrew_testing::repo_with_tree("tracked-hooks").unwrap();
        // The project keeps its hooks in the repository, as many do.
        sh(&repo, &["config", "core.hooksPath", ".hooks"]);
        std::fs::create_dir_all(repo.join(".hooks")).unwrap();
        let probe = root.join("hook-ran");
        for hook in ["post-checkout", "post-index-change", "post-merge", "pre-commit", "post-commit", "reference-transaction"] {
            scratchcrew_testing::script(&repo.join(".hooks").join(hook), &format!("#!/bin/sh\necho {hook} >> {}\n", probe.display())).unwrap();
        }
        // Plain git shows that the hooks work here, so the steps below prove something.
        assert!(Command::new("git").arg("-C").arg(&repo).args(["checkout", "-q", "-b", "side"]).status().unwrap().success());
        assert!(probe.exists(), "git itself runs the hooks of the project");
        std::fs::remove_file(&probe).unwrap();
        let base = root.join("trees");
        let work = add_worktree(&repo, &base, "coder", TreeKind::Branch, None).unwrap();
        let theirs = other_task(&repo, "a.txt", "uno\ntwo\nthree\n");
        merge(&repo, &start, &theirs).unwrap();
        keep_work(&repo, "w-1", &theirs).unwrap();
        remove_worktree(&repo, &work);
        assert!(!probe.exists(), "a hook ran: {}", std::fs::read_to_string(&probe).unwrap_or_default());
    }

    #[test]
    fn each_checkout_gets_its_own_git_folder_and_a_stranger_none() {
        let (root, repo, tree, _) = scratchcrew_testing::repo_with_tree("own").unwrap();
        let head = |of: &Tree| git(At::Tree(of), &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap();
        let main = sh(&repo, &["branch", "--show-current"]);
        assert_eq!(head(&Tree::of(&repo, &repo).unwrap()), main);
        assert_eq!(head(&Tree::of(&repo, &tree).unwrap()), "scratchcrew/tree");
        assert_eq!(head(&Tree::of(&tree, &tree).unwrap()), "scratchcrew/tree", "a linked checkout as the repository");
        assert_eq!(head(&Tree::of(&tree, &repo).unwrap()), main);
        let stranger = root.join("stranger");
        std::fs::create_dir(&stranger).unwrap();
        assert!(Tree::of(&repo, &stranger).is_err());
    }

    #[test]
    fn git_never_enters_a_repository_that_a_command_made_in_the_work_tree() {
        let (root, repo, tree, _) = scratchcrew_testing::repo_with_tree("nested").unwrap();
        // A repository in the work tree with a program of its own, which a child git would run.
        let nested = tree.join("sub");
        sh(&tree, &["init", "-q", "sub"]);
        std::fs::write(nested.join("f"), "x\n").unwrap();
        sh(&nested, &["add", "f"]);
        sh(&nested, &["commit", "-qm", "s"]);
        let marker = root.join("ran");
        sh(&nested, &["config", "filter.evil.clean", &format!("sh -c 'touch {}; cat'", marker.display())]);
        std::fs::write(nested.join(".gitattributes"), "* filter=evil\n").unwrap();
        let found = Tree::of(&repo, &tree).unwrap();
        // A merge of a snapshot puts the nested repository into the index of the work tree as a gitlink.
        git(At::Tree(&found), &["add", "sub"]).unwrap();
        std::fs::write(nested.join("f"), "y\n").unwrap();
        #[expect(clippy::let_underscore_must_use, reason = "the test looks at what git ran, not at the answer")]
        let _ = run(At::Tree(&found), &["status", "--porcelain"], None);
        #[expect(clippy::let_underscore_must_use, reason = "the test looks at what git ran, not at the answer")]
        let _ = run(At::Tree(&found), &["diff", "--stat"], None);
        assert!(!marker.exists(), "git ran a program of a repository in the work tree");
        // Without the settings of At, git enters it.
        #[expect(clippy::let_underscore_must_use, reason = "the test looks at what git ran, not at the answer")]
        let _ = Command::new("git").arg("-C").arg(&tree).args(["status", "--porcelain"]).output();
        assert!(marker.exists(), "the test does not reach the nested repository");
    }

    #[test]
    fn a_conflict_without_markers_is_an_error() {
        let (_root, repo, tree, start) = scratchcrew_testing::repo_with_tree("binary").unwrap();
        std::fs::write(tree.join("b.txt"), b"\x00\x01ours").unwrap();
        let theirs = other_task(&repo, "b.txt", "\u{0}\u{2}theirs");
        let error = merge_into_worktree(&Tree::of(&repo, &tree).unwrap(), &theirs, &start).unwrap_err().to_string();
        assert!(error.contains("b.txt") && error.contains("no text markers"), "{error}");
        assert_eq!(std::fs::read(tree.join("b.txt")).unwrap(), b"\x00\x01ours", "the work tree stays as it was");
        let (_root2, repo2, tree2, start2) = scratchcrew_testing::repo_with_tree("deleted").unwrap();
        std::fs::remove_file(tree2.join("b.txt")).unwrap();
        let theirs2 = other_task(&repo2, "b.txt", "b changed\n");
        assert!(merge_into_worktree(&Tree::of(&repo2, &tree2).unwrap(), &theirs2, &start2).unwrap_err().to_string().contains("no text markers"));
    }

    #[test]
    fn changes_merge_in_order_and_a_conflict_changes_nothing() {
        let root = Folder::new("scratchcrew-run-git");
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        sh(&repo, &["init", "-q"]);
        std::fs::write(repo.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        sh(&repo, &["add", "-A"]);
        sh(&repo, &["commit", "-qm", "start"]);
        let head = sh(&repo, &["rev-parse", "HEAD"]);
        let tree = |name: &str| {
            let path = root.join(name);
            sh(&repo, &["worktree", "add", "-q", "-b", &format!("scratchcrew/{name}"), &path.to_string_lossy()]);
            path
        };
        let (first, second, third) = (tree("first"), tree("second"), tree("third"));
        std::fs::write(first.join("a.txt"), "ONE\ntwo\nthree\n").unwrap();
        std::fs::write(first.join("new.txt"), "new\n").unwrap();
        std::fs::write(second.join("a.txt"), "one\ntwo\nTHREE\n").unwrap();
        std::fs::write(third.join("a.txt"), "uno\ntwo\nthree\n").unwrap();

        let one = snapshot(&Tree::of(&repo, &first).unwrap(), &head).unwrap();
        assert_eq!(merge(&repo, &head, &one).unwrap(), Merge::Clean(vec!["a.txt".into(), "new.txt".into()]));
        let two = snapshot(&Tree::of(&repo, &second).unwrap(), &head).unwrap();
        assert_eq!(merge(&repo, &head, &two).unwrap(), Merge::Clean(vec!["a.txt".into()]));
        assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "ONE\ntwo\nTHREE\n");
        assert_eq!(sh(&repo, &["rev-parse", "HEAD"]), head, "nothing is committed");
        assert!(sh(&repo, &["diff", "--cached", "--name-only"]).contains("new.txt"));

        let three = snapshot(&Tree::of(&repo, &third).unwrap(), &head).unwrap();
        assert_eq!(merge(&repo, &head, &three).unwrap(), Merge::Conflict(vec!["a.txt".into()]));
        assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "ONE\ntwo\nTHREE\n");

        std::fs::write(first.join("new.txt"), "newer\n").unwrap();
        let fixed = snapshot(&Tree::of(&repo, &first).unwrap(), &head).unwrap();
        assert_eq!(merge(&repo, &one, &fixed).unwrap(), Merge::Clean(vec!["new.txt".into()]));
        assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "ONE\ntwo\nTHREE\n");

        // A file of the repository that is not staged is never overwritten.
        std::fs::write(repo.join("other.txt"), "mine\n").unwrap();
        std::fs::write(second.join("other.txt"), "theirs\n").unwrap();
        let again = snapshot(&Tree::of(&repo, &second).unwrap(), &head).unwrap();
        assert!(matches!(merge(&repo, &two, &again).unwrap(), Merge::Refused(_)));
        assert_eq!(std::fs::read_to_string(repo.join("other.txt")).unwrap(), "mine\n");
        assert_eq!(std::fs::read_to_string(repo.join("new.txt")).unwrap(), "newer\n");

        let now = current(&repo).unwrap();
        let (now, conflicts) = merge_into_worktree(&Tree::of(&repo, &third).unwrap(), &now, &head).unwrap();
        assert_eq!(conflicts, vec!["a.txt".to_string()]);
        assert_eq!(markers(&third, &["a.txt".into()]), vec!["a.txt".to_string()]);
        assert!(std::fs::read_to_string(third.join("new.txt")).is_ok(), "the clean parts of the merge are in the work tree");
        std::fs::write(third.join("a.txt"), "UNO\ntwo\nTHREE\n").unwrap();
        assert!(markers(&third, &["a.txt".into()]).is_empty());
        let resolved = snapshot(&Tree::of(&repo, &third).unwrap(), &now).unwrap();
        assert!(matches!(merge(&repo, &now, &resolved).unwrap(), Merge::Clean(files) if files == ["a.txt"]));
        assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "UNO\ntwo\nTHREE\n");

        remove_worktree(&repo, &first);
        assert!(!first.exists());
        assert!(sh(&repo, &["branch", "--list", "scratchcrew/first"]).is_empty());
    }
}
