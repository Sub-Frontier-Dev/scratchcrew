//! The program `scratchcrew` that the agent of a skill test calls. It records each call, prints
//! the reply of the scenario for the phase of the world, and moves the world to the next phase if
//! the reply says so. It starts no worker, no plan and no container.

use std::io::Write;
use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::scenario::{Replies, START};
use super::{REPLIES_VAR, WORK_VAR, Work};

/// The exit status and the text of a call that the scenario has no reply for.
const NO_REPLY: i32 = 2;
const NO_REPLY_TEXT: &str = "scratchcrew: cannot run this command now";

/// One call of the stand-in, in the order of the calls.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct CallRecord {
    pub argv: Vec<String>,
    pub cwd: PathBuf,
    /// The phase of the world when the call came.
    pub phase: String,
    pub answered: bool,
}

#[derive(Debug, Serialize, Deserialize)]
struct World {
    phase: String,
}

pub(crate) fn main(argv: &[String]) -> i32 {
    match run(argv) {
        Ok(status) => status,
        Err(error) => {
            eprintln!("scratchcrew: {error:#}");
            1
        }
    }
}

fn var(name: &str) -> Result<String> {
    std::env::var(name).with_context(|| format!("{name} is not set, so this program knows no world"))
}

fn run(argv: &[String]) -> Result<i32> {
    let work = Work(PathBuf::from(var(WORK_VAR)?));
    let file = var(REPLIES_VAR)?;
    let text = std::fs::read_to_string(&file).with_context(|| format!("cannot read {file}"))?;
    let replies: Replies = serde_json::from_str(&text).context("the replies of the stand-in do not parse")?;
    std::fs::create_dir_all(work.stand_in()).with_context(|| format!("cannot make {}", work.stand_in().display()))?;
    // Calls in the background and in the foreground can come at once.
    let _held = scratchcrew_base::flock::Held::wait(scratchcrew_base::flock::open(&work.lock())?).context("cannot lock the world of the stand-in")?;
    let mut world = match std::fs::read_to_string(work.world()) {
        Ok(text) => serde_json::from_str(&text).context("the world of the stand-in does not parse")?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => World { phase: START.to_string() },
        Err(e) => return Err(e).context("cannot read the world of the stand-in"),
    };
    let reply = replies.reply_for(&world.phase, argv);
    let record = CallRecord { argv: argv.to_vec(), cwd: std::env::current_dir()?, phase: world.phase.clone(), answered: reply.is_some() };
    let line = serde_json::to_string(&record)? + "\n";
    std::fs::OpenOptions::new().create(true).append(true).open(work.calls())?.write_all(line.as_bytes()).context("cannot record the call")?;
    let Some(reply) = reply else {
        eprintln!("{NO_REPLY_TEXT}");
        return Ok(NO_REPLY);
    };
    if let Some(then) = &reply.then {
        world.phase = then.clone();
        std::fs::write(work.world(), serde_json::to_string(&world)?).context("cannot write the world of the stand-in")?;
    }
    print!("{}", work.fill(&reply.out));
    Ok(reply.status)
}

/// The calls of an attempt, in their order. A missing file holds no call.
pub(crate) fn calls(work: &Work) -> Result<Vec<CallRecord>> {
    match std::fs::read_to_string(work.calls()) {
        Ok(text) => text.lines().map(|line| serde_json::from_str(line).context("a call of the stand-in does not parse")).collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e).context("cannot read the calls of the stand-in"),
    }
}
