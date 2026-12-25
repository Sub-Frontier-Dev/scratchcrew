//! What the orchestrator hears when the model server of a worker did not take back the earlier
//! reasoning of the worker. Such a worker decides again in each step and takes much longer.
//! crewhand measures it and names it in its outcome. This module owns when a worker gets the line
//! and the line itself, the part `reasoning-not-kept` of worker/prompts/notes.md. Users: `scratchcrew
//! delegate` prints it after the report and keeps it in the end event, `scratchcrew workers` shows it,
//! and `scratchcrew run` passes it on to `scratchcrew wait`.

use scratchcrew_base::crewhand_outcome::ReplaySummary;
use scratchcrew_base::prompts::Parts;

/// The part of notes.md.
pub const PART: &str = "reasoning-not-kept";

/// The line about the worker `worker` of `role`, whose model server is `server`. None when crewhand
/// never warned: a verdict that never turned to not counted, or no verdict at all.
pub fn line(notes: &Parts, role: &str, server: &str, worker: &str, replay: &ReplaySummary) -> Option<String> {
    if replay.turns_to_not_counted == 0 {
        return None;
    }
    let steps = replay.not_counted_steps.to_string();
    let values = [("ROLE", role), ("ENDPOINT", server), ("WORKER", worker), ("STEPS", steps.as_str())];
    Some(notes.get(PART, &values).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_base::crewhand_outcome::ReplayVerdict;

    fn notes() -> Parts {
        Parts::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker"), "notes.md").unwrap()
    }

    #[test]
    fn a_worker_whose_server_dropped_its_reasoning_gets_one_line_that_names_its_role_its_server_and_what_to_do() {
        let summary = |verdict, counted_steps, not_counted_steps, turns_to_not_counted| ReplaySummary { verdict, counted_steps, not_counted_steps, turns_to_not_counted };
        let notes = notes();
        let whole = line(&notes, "coder", "[endpoints.cloud]", "w-1-2", &summary(ReplayVerdict::NotCounted, 0, 66, 1)).unwrap();
        assert!(!whole.contains('\n') && !whole.contains('{'), "{whole}");
        for said in ["coder", "[endpoints.cloud]", "w-1-2", "66 steps", "decides again in each step", "Tell the user", "same server"] {
            assert!(whole.contains(said), "{said}: {whole}");
        }
        let short = line(&notes, "senior", "[llm]", "w-3", &summary(ReplayVerdict::Counted, 60, 3, 1)).unwrap();
        assert!(short.contains("3 steps") && short.contains("[llm]"), "a stretch that turned back still gets the line: {short}");
        for quiet in [summary(ReplayVerdict::Counted, 40, 0, 0), summary(ReplayVerdict::CannotTell, 0, 2, 0), summary(ReplayVerdict::NotCounted, 0, 0, 0)] {
            assert_eq!(line(&notes, "coder", "[llm]", "w-1", &quiet), None, "{quiet:?}");
        }
    }
}
