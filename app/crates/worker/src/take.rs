//! Bring the changes of a worker's work tree into a repository, without a commit.

use std::path::Path;

use anyhow::{Context, Result, bail};

use scratchcrew_base::git::{At, Tree, output};
use scratchcrew_index::index::work_tree;

fn line(at: At, arguments: &[&str]) -> Result<String> {
    Ok(String::from_utf8_lossy(&output(at, arguments, None)?).trim().to_string())
}

/// The commit with staged changes that `scratchcrew delegate` made the work tree from, if
/// it did.
fn start(worker: &Tree) -> Option<String> {
    let branch = line(At::Tree(worker), &["branch", "--show-current"]).ok().filter(|b| !b.is_empty())?;
    let commit = line(At::Tree(worker), &["config", "--get", &format!("branch.{branch}.crewbase")]).ok()?;
    output(At::Tree(worker), &["merge-base", "--is-ancestor", &commit, "HEAD"], None).ok()?;
    Some(commit)
}

/// The commit that the change of `worker` starts from: the commit with staged changes
/// that its work tree was made from, or else the last commit that it shares with `here`.
pub fn change_base(here: &Path, worker: &Tree) -> Result<String> {
    match start(worker) {
        Some(commit) => Ok(commit),
        None => {
            let ours = line(At::Repo(here), &["rev-parse", "HEAD"])?;
            line(At::Tree(worker), &["merge-base", &ours, "HEAD"])
        }
    }
}

/// Apply all changes of `worker` (committed or not) to the repository at `here`.
/// Gives the list of changed files.
pub fn take(here: &Path, worker: &Path) -> Result<String> {
    let here = work_tree(here)?;
    // Not a work tree of this repository is an error here. Its git folder comes from here.
    let worker = Tree::of(&here, worker)?;
    if here.canonicalize()? == worker.work {
        bail!("name the work tree of the worker, not this one");
    }
    output(At::Tree(&worker), &["add", "--all"], None)?;
    let base = change_base(&here, &worker)?;
    let changes = output(At::Tree(&worker), &["diff", "--cached", "--binary", "--full-index", &base], None)?;
    if changes.is_empty() {
        return Ok("the worker changed nothing\n".into());
    }
    let files = line(At::Tree(&worker), &["diff", "--cached", "--stat", &base])?;
    output(At::Repo(&here), &["apply", "--3way", "--whitespace=nowarn"], Some(&changes))
        .context("the changes do not fit. Give a worker the task to bring its work tree up to date.")?;
    Ok(format!("{files}\nThe changes are staged here. Nothing is committed. A new worker gets staged changes too, but no other change that is not committed.\n"))
}

pub fn changed_files(here: &Path, worker: &Path) -> Result<Vec<String>> {
    let here = work_tree(here)?;
    let worker = Tree::of(&here, worker)?;
    output(At::Tree(&worker), &["add", "--all"], None)?;
    let base = change_base(&here, &worker)?;
    Ok(line(At::Tree(&worker), &["diff", "--cached", "--name-only", &base])?.lines().map(String::from).collect())
}
