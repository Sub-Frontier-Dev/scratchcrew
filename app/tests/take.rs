//! Bringing the changes of a worker back.

use std::path::Path;
use std::process::Command;

use scratchcrew_base::paths::random_hex;
use scratchcrew_worker::take::take;

fn git(folder: &Path, arguments: &[&str]) -> String {
    let output = Command::new("git").arg("-C").arg(folder).args(["-c", "user.name=t", "-c", "user.email=t@example.org"]).args(arguments).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn changes_of_a_worker_arrive_without_a_commit() {
    let root = std::env::temp_dir().join(format!("scratchcrew-take-{}", random_hex(6)));
    let (here, worker, other) = (root.join("here"), root.join("worker"), root.join("other"));
    for repository in [&here, &other] {
        std::fs::create_dir_all(repository).unwrap();
        git(repository, &["init", "-q"]);
        std::fs::write(repository.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        git(repository, &["add", "-A"]);
        git(repository, &["commit", "-qm", "start"]);
    }
    git(&here, &["worktree", "add", "-q", "-b", "scratchcrew/w", worker.to_str().unwrap()]);
    assert!(take(&here, &worker).unwrap().contains("changed nothing"));
    // One change is committed by the worker, one is a new file.
    std::fs::write(worker.join("a.txt"), "one\nTWO\nthree\n").unwrap();
    git(&worker, &["commit", "-qam", "change"]);
    std::fs::write(worker.join("new.txt"), "new\n").unwrap();
    let head = git(&here, &["rev-parse", "HEAD"]);
    let said = take(&here, &worker).unwrap();
    assert!(said.contains("a.txt") && said.contains("new.txt"), "{said}");
    assert_eq!(std::fs::read_to_string(here.join("a.txt")).unwrap(), "one\nTWO\nthree\n");
    assert_eq!(std::fs::read_to_string(here.join("new.txt")).unwrap(), "new\n");
    assert_eq!(git(&here, &["rev-parse", "HEAD"]), head, "nothing is committed");
    // A later worker starts from the staged changes, as `scratchcrew delegate` makes its work tree,
    // and only its own changes come back.
    let tree = git(&here, &["write-tree"]);
    let start = git(&here, &["commit-tree", tree.trim(), "-p", "HEAD", "-m", "scratchcrew: staged changes"]);
    let later = root.join("later");
    git(&here, &["worktree", "add", "-q", "-b", "scratchcrew/later", later.to_str().unwrap(), start.trim()]);
    git(&here, &["config", "branch.scratchcrew/later.crewbase", start.trim()]);
    assert_eq!(std::fs::read_to_string(later.join("new.txt")).unwrap(), "new\n");
    std::fs::write(later.join("new.txt"), "newer\n").unwrap();
    let said = take(&here, &later).unwrap();
    assert!(said.contains("new.txt") && !said.contains("a.txt"), "{said}");
    assert_eq!(std::fs::read_to_string(here.join("new.txt")).unwrap(), "newer\n");
    assert_eq!(git(&here, &["rev-parse", "HEAD"]), head);
    // Work trees of another repository are refused, and so is the folder itself.
    assert!(take(&here, &other).is_err());
    assert!(take(&here, &here).is_err());
    std::fs::remove_dir_all(root).unwrap();
}
