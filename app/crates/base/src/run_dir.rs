//! The layout of the run folder of one worker: the files that `scratchcrew delegate` writes, and that crewhand and
//! the hooks of the worker read.

use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;

use anyhow::{Context, Result};

pub struct RunDir(pub PathBuf);

impl RunDir {
    /// Makes a new run folder, which only the user can read.
    #[expect(clippy::disallowed_methods, reason = "the guard of the worker removes the folder at the end")]
    pub fn make() -> Result<RunDir> {
        let folder = std::env::temp_dir().join(format!("scratchcrew-run-{}", crate::paths::random_hex(6)));
        std::fs::DirBuilder::new().mode(0o700).create(&folder).with_context(|| format!("cannot make the run folder {}", folder.display()))?;
        Ok(RunDir(folder))
    }

    pub fn name(&self) -> String {
        self.0.file_name().map_or(String::new(), |name| name.to_string_lossy().into_owned())
    }

    /// The part of the plan that is the task of the worker.
    pub fn task_part(&self) -> PathBuf {
        self.0.join("task-part.md")
    }
    /// What crewhand reads in its current turn, and what it prints: the report.
    pub fn input(&self) -> PathBuf {
        self.0.join("input")
    }
    pub fn report(&self) -> PathBuf {
        self.0.join("report")
    }
    /// The change of the worker, for the checks in worker/checks.
    pub fn change(&self) -> PathBuf {
        self.0.join("change.json")
    }
    pub fn review_task(&self) -> PathBuf {
        self.0.join("review-task.md")
    }
    /// The part of the config of crewhand that names the models, prompts and helpers.
    pub fn crewhand_models(&self) -> PathBuf {
        self.0.join("crewhand-models.json")
    }
    /// The rest of the config of crewhand.
    pub fn crewhand_config(&self) -> PathBuf {
        self.0.join(CREWHAND_CONFIG)
    }
    /// The connections of the worker, from its role and helpers.
    pub fn code_tools(&self) -> PathBuf {
        self.0.join("code-tools")
    }
    pub fn sandbox_settings(&self) -> PathBuf {
        self.0.join("sandbox.json")
    }
    /// A note of the orchestrator that ends the turn of the worker. The session goes on with it.
    pub fn stop_note(&self) -> PathBuf {
        self.0.join("stop-note")
    }
    pub fn take_stop_note(&self) -> Option<String> {
        let note = std::fs::read_to_string(self.stop_note()).ok()?;
        #[expect(clippy::let_underscore_must_use, reason = "a note that stays is sent again at most as often as a session resumes")]
        let _ = std::fs::remove_file(self.stop_note());
        Some(note.trim_end_matches('\n').to_string()).filter(|note| !note.is_empty())
    }
    pub fn index_counts(&self) -> PathBuf {
        self.0.join("index-counts.json")
    }
    /// The state of the code index notes between two tool calls, for `scratchcrew hook after-tool`.
    pub fn index_state(&self) -> PathBuf {
        self.0.join("index-state.json")
    }
    /// The output of a program of the code index notes that runs on after its hook, by a name of the caller.
    pub fn index_later(&self, name: &str) -> PathBuf {
        self.0.join(format!("index-later-{name}.out"))
    }
    /// What the start of the worker took over for its code index (`index::takeover::Start`).
    pub fn index_start(&self) -> PathBuf {
        self.0.join("index-start.json")
    }
    /// The lock of a build of the index by the code index notes: one build at a time.
    pub fn index_build_lock(&self) -> PathBuf {
        self.0.join("index-build.lock")
    }
    /// The runs of lookups of the agents of the worker, for `scratchcrew hook lookups`.
    pub fn lookups_state(&self) -> PathBuf {
        self.0.join("lookups.json")
    }

    /// The lock of the runs of lookups. The state file is replaced at each save, so the lock has a
    /// file of its own.
    pub fn lookups_lock(&self) -> PathBuf {
        self.0.join("lookups.lock")
    }

    /// How many answers of the planner the worker has seen: those of its input and of its notes.
    pub fn answers_seen(&self) -> PathBuf {
        self.0.join("answers-seen")
    }
    pub fn answers_seen_lock(&self) -> PathBuf {
        self.0.join("answers-seen.lock")
    }

    pub fn ask_count(&self) -> PathBuf {
        self.0.join("ask-count")
    }
    pub fn ask_count_lock(&self) -> PathBuf {
        self.0.join("ask-count.lock")
    }
    /// The lock of the state of the code index notes. The state file is replaced at each save, so
    /// the lock has a file of its own.
    pub fn index_state_lock(&self) -> PathBuf {
        self.0.join("index-state.lock")
    }
}

/// The file name of the config of crewhand without its models. `inspect` knows the
/// harness of a worker of crewhand by it.
pub const CREWHAND_CONFIG: &str = "crewhand.json";
