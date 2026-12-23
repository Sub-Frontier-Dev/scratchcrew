//! The runner of the commands of the agent of a skill test, `skill-eval sandbox`. crewhand gives it
//! the arguments of bwrap. It adds the folders to hide, the home folder and this repository, and
//! shows again only the work folder and the stand-in. So a command finds no scenario, no reply of a
//! later phase and no file of the user.

use std::os::unix::process::CommandExt;

use anyhow::{Result, bail};

/// The options of this runner, before the arguments of bwrap.
pub(crate) const HIDE: &str = "--hide=";
pub(crate) const SHOW: &str = "--show=";
pub(crate) const SHOW_READ_ONLY: &str = "--show-read-only=";

/// The arguments of bwrap: those of crewhand, with the hidden and the shown folders before the
/// command. They come after the folders of crewhand, as a later mount covers an earlier one.
fn bwrap_args(args: &[String]) -> Result<Vec<String>> {
    let own = args.iter().take_while(|a| a.starts_with(HIDE) || a.starts_with(SHOW) || a.starts_with(SHOW_READ_ONLY)).count();
    let (options, rest) = args.split_at(own);
    let Some(end) = rest.iter().position(|a| a == "--") else { bail!("the arguments of bwrap have no `--` before the command") };
    let (profile, command) = rest.split_at(end);
    let mut mounts = Vec::new();
    for (prefix, mount) in [(HIDE, "--tmpfs"), (SHOW, "--bind"), (SHOW_READ_ONLY, "--ro-bind")] {
        for path in options.iter().filter_map(|o| o.strip_prefix(prefix)) {
            mounts.push(mount.to_string());
            mounts.push(path.to_string());
            if mount != "--tmpfs" {
                mounts.push(path.to_string());
            }
        }
    }
    Ok([profile, &mounts, command].concat())
}

pub(crate) fn main(args: &[String]) -> i32 {
    match bwrap_args(args) {
        Ok(args) => {
            let error = std::process::Command::new("bwrap").args(args).exec();
            eprintln!("skill-eval sandbox: cannot start bwrap: {error}");
            1
        }
        Err(error) => {
            eprintln!("skill-eval sandbox: {error:#}");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hidden_folders_come_after_those_of_crewhand_and_the_shown_ones_after_them() {
        let words = |line: &str| line.split(' ').map(String::from).chain(["ls --hide=x".to_string()]).collect::<Vec<_>>();
        let args = words("--hide=/u --show=/u/t/work --show-read-only=/u/t/bin --ro-bind / / --bind /u/t/work /u/t/work -- bash -c");
        let want = words("--ro-bind / / --bind /u/t/work /u/t/work --tmpfs /u --bind /u/t/work /u/t/work --ro-bind /u/t/bin /u/t/bin -- bash -c");
        assert_eq!(bwrap_args(&args).unwrap(), want, "the command keeps its words, also one that looks like an option");
        assert!(bwrap_args(&["--hide=/h".to_string(), "bash".to_string()]).is_err(), "no command separator");
    }
}
