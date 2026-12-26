//! Puts the sections of a corrected answer of the planner in place of the old sections of its
//! plan. A section is a `## ` heading up to the next one, as `plan::sections` reads it. A task
//! section replaces the section of the same number, another section the one of the same heading.
//! A task section with the title `removed` deletes the task of its number. Every other section
//! stays byte for byte. An answer that holds every section of the plan is a whole plan, and it
//! replaces the plan. A partial answer that puts another ticket at the number of a task, or
//! copies a ticket to a new number while the old one stays, is refused: the planner sees only
//! its own sections, so such a change would lose or double a ticket without a word. The title of
//! a ticket is its identity.

use crate::texts::Texts;
use std::collections::{BTreeMap, BTreeSet};

use super::{Heading, Section, sections};

/// The key that a corrected section replaces: a task number or a heading. The lines before the
/// first heading have none.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Task(u64),
    Other(String),
}

fn key(heading: Heading) -> Option<Key> {
    match heading {
        Heading::Start => None,
        Heading::Task(number, _) => Some(Key::Task(number)),
        Heading::Other(text) => Some(Key::Other(text.to_lowercase())),
    }
}

fn identity(title: &str) -> String {
    title.trim().trim_end_matches('.').trim_end().to_lowercase()
}

const REMOVED: &str = "removed";

fn removes(section: &Section) -> bool {
    matches!(section.heading, Heading::Task(_, title) if identity(title) == REMOVED)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Conflict {
    /// The answer writes another ticket at the number of a task, and the old ticket is nowhere
    /// else in the answer.
    Overwritten { number: u64, old: String, new: String },
    /// The answer writes a ticket of the plan at a new number, and its old number stays.
    Copied { number: u64, from: u64, title: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal(pub(crate) Vec<Conflict>);

impl Refusal {
    pub fn lines(&self, texts: &Texts) -> String {
        self.0
            .iter()
            .map(|c| match c {
                Conflict::Overwritten { number, old, new } => texts.say("splice-task-in-the-plan-in", &[("NUMBER", &number), ("OLD", &old), ("NEW", &new)]) + "\n",
                Conflict::Copied { number, from, title } => texts.say("splice-task-which-is-still-task", &[("NUMBER", &number), ("TITLE", &title), ("FROM", &from)]) + "\n",
            })
            .collect()
    }
}

impl Refusal {
    /// The numbers of the tickets of the answer that the refusal names.
    pub fn numbers(&self) -> BTreeSet<u64> {
        self.0
            .iter()
            .map(|c| match c {
                Conflict::Overwritten { number, .. } | Conflict::Copied { number, .. } => *number,
            })
            .collect()
    }
}

/// What a partial answer did: the plan with its sections, and the tickets that were left out
/// because they would lose or double a ticket. Without a plan, the answer changed nothing.
#[derive(Debug, PartialEq, Eq)]
pub struct Applied {
    pub plan: Option<String>,
    pub left_out: Option<Refusal>,
}

/// Puts the answer into the plan as `splice` does. The tickets of a refusal stay out, and the
/// rest of the answer goes in, so that the planner writes only those tickets again.
pub fn apply(plan: &str, answer: &str) -> Applied {
    match splice(plan, answer) {
        Ok(plan) => Applied { plan, left_out: None },
        Err(refusal) => {
            let left = refusal.numbers();
            let rest: String = sections(answer).iter().filter(|s| !matches!(s.heading, Heading::Task(n, _) if left.contains(&n))).map(|s| s.text).collect();
            Applied { plan: splice(plan, &rest).ok().flatten(), left_out: Some(refusal) }
        }
    }
}

/// True if no two task sections of the plan have one number, so that each corrected ticket has
/// one place.
pub(crate) fn numbers_are_unique(plan: &str) -> bool {
    let mut seen = BTreeSet::new();
    sections(plan).iter().all(|s| match s.heading {
        Heading::Task(number, _) => seen.insert(number),
        Heading::Start | Heading::Other(_) => true,
    })
}

fn replaced(new: &str, old: &str) -> String {
    let tail = old.strip_prefix(old.trim_end()).unwrap_or_default();
    format!("{}{}", new.trim_end(), if tail.is_empty() { "\n" } else { tail })
}

fn push_new(out: &mut String, section: &Section) {
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(section.text.trim_end());
    out.push_str("\n\n");
}

fn take(added: &mut Vec<(&Key, &Section)>, out: &mut String, fits: impl Fn(u64) -> bool) {
    added.retain(|(k, s)| {
        let here = matches!(k, Key::Task(m) if fits(*m));
        if here {
            push_new(out, s);
        }
        !here
    });
}

/// The task titles of sections by number, as identities with their text, or None for a removal.
/// The first section of a number counts.
fn titles<'a>(sections: &[&Section<'a>]) -> BTreeMap<u64, Option<(String, &'a str)>> {
    let mut out = BTreeMap::new();
    for section in sections {
        if let Heading::Task(number, title) = section.heading {
            out.entry(number).or_insert_with(|| (!removes(section)).then(|| (identity(title), title.trim())));
        }
    }
    out
}

/// The conflicts of a partial answer with its plan. A ticket keeps its number and title, a new
/// ticket takes a free number, and a ticket that moves leaves its old number with a new ticket
/// or a removal.
fn conflicts(old: &[&Section], fresh: &[&Section]) -> Vec<Conflict> {
    let (before, after) = (titles(old), titles(fresh));
    let written = |title: &str| after.values().flatten().any(|(t, _)| t == title);
    let mut out = Vec::new();
    for (&number, new) in &after {
        let Some((new, text)) = new else { continue };
        if let Some(Some((old, old_text))) = before.get(&number)
            && old != new
            && !written(old)
        {
            out.push(Conflict::Overwritten { number, old: old_text.to_string(), new: text.to_string() });
        }
        for (&from, _) in before.iter().filter(|(m, t)| **m != number && t.as_ref().is_some_and(|(t, _)| t == new) && !after.contains_key(m)) {
            out.push(Conflict::Copied { number, from, title: text.to_string() });
        }
    }
    out
}

pub(crate) fn whole(answer: &str) -> Option<String> {
    let answered = sections(answer);
    answered.iter().any(|s| key(s.heading).is_some()).then(|| answered.iter().filter(|s| !removes(s)).map(|s| s.text).collect())
}

/// The plan with the sections of the answer in place of its own, or the answer itself without
/// its removals if it holds every section of the plan. None if the answer has no section. A
/// refusal if a partial answer would lose or double a ticket.
pub fn splice(plan: &str, answer: &str) -> Result<Option<String>, Refusal> {
    let answered = sections(answer);
    let fresh: Vec<(Key, &Section)> = answered.iter().filter_map(|s| key(s.heading).map(|k| (k, s))).collect();
    if fresh.is_empty() {
        return Ok(None);
    }
    let old = sections(plan);
    let old_keys: BTreeSet<Key> = old.iter().filter_map(|s| key(s.heading)).collect();
    if old_keys.iter().all(|k| fresh.iter().any(|(f, _)| f == k)) {
        return Ok(whole(answer));
    }
    let found = conflicts(&old.iter().collect::<Vec<_>>(), &fresh.iter().map(|(_, s)| *s).collect::<Vec<_>>());
    if !found.is_empty() {
        return Err(Refusal(found));
    }
    let first = |k: &Key| fresh.iter().find(|(f, _)| f == k).map(|(_, s)| *s);
    let mut added: Vec<(&Key, &Section)> = Vec::new();
    for (k, s) in &fresh {
        if !old_keys.contains(k) && !added.iter().any(|(a, _)| *a == k) && first(k).is_some_and(|f| !removes(f)) {
            added.push((k, s));
        }
    }
    let tasks: Vec<u64> = old.iter().filter_map(|s| if let Heading::Task(n, _) = s.heading { Some(n) } else { None }).collect();
    let mut out = String::new();
    for section in &old {
        let Some(k) = key(section.heading) else {
            out.push_str(section.text);
            continue;
        };
        // A new task goes before the first task of the plan if its number is lower, else after the
        // task of the plan that it follows.
        if let Key::Task(number) = k
            && tasks.first() == Some(&number)
        {
            take(&mut added, &mut out, |m| m < number);
        }
        match first(&k) {
            Some(s) if removes(s) => {}
            Some(s) => out.push_str(&replaced(s.text, section.text)),
            None => out.push_str(section.text),
        }
        if let Key::Task(number) = k {
            let next = tasks.iter().skip_while(|n| **n != number).nth(1).copied();
            take(&mut added, &mut out, |m| m > number && next.is_none_or(|n| m < n));
        }
    }
    for (_, s) in added {
        push_new(&mut out, s);
    }
    Ok(Some(out))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::texts::tests::shipped;

    pub(crate) const PLAN: &str = include_str!("../../../../tests/data/plan-tickets.md");
    pub(crate) const ANSWER: &str = include_str!("../../../../tests/data/plan-tickets-answer.md");
    pub(crate) const CHECKLIST: &str = "- C14 sessions parse\n- C15 movies\n- C16 episodes\n- C18 one record per session\n";

    fn without(text: &str, from: &str, to: &str) -> String {
        let start = text.find(from).unwrap();
        let (before, rest) = text.split_at(start);
        format!("{before}{}", rest.get(rest.find(to).unwrap()..).unwrap())
    }

    pub(crate) fn broken() -> String {
        let plan = without(PLAN, "Use: the base interfaces `PlaybackResolver`/", "Change:");
        let plan = without(&plan, "Steps:\n1. Write the extractor as", "Example:");
        let plan = without(&plan, "Use: base interfaces from", "Change:");
        without(&plan, "Steps:\n1. Write `@ApplicationScoped class EpisodeIdExtractor", "Example:")
    }

    #[test]
    fn the_corrected_tickets_go_in_place_of_the_old_ones_and_the_rest_stays_byte_for_byte() {
        let broken = broken();
        let found = crate::plan_check::check(&broken, Some(CHECKLIST), &shipped());
        assert_eq!(found.tickets, BTreeSet::from([5, 6]), "{:?}", found.errors);
        assert_eq!(found.errors.len(), 4, "{:?}", found.errors);
        let spliced = splice(&broken, ANSWER).unwrap().unwrap();
        assert_eq!(spliced, PLAN, "the corrected tickets and every other section, as they were");
        assert!(crate::plan_check::check(&spliced, Some(CHECKLIST), &shipped()).errors.is_empty());
    }

    #[test]
    fn a_whole_plan_as_the_answer_replaces_the_plan() {
        let whole = format!("Status: done\n\nThe whole plan again.\n\n{}", PLAN.trim_start_matches("Status: done\n\n"));
        assert_eq!(splice(&broken(), &whole), Ok(Some(whole.clone())));
    }

    #[test]
    fn an_answer_without_a_section_gives_nothing() {
        for answer in ["Status: blocked\n\nI cannot.", "", &format!("Status: done\n\n```markdown\n{ANSWER}```\n")] {
            assert_eq!(splice(PLAN, answer), Ok(None), "{answer}");
        }
    }

    #[test]
    fn a_new_task_goes_between_its_neighbours_and_another_new_section_to_the_end() {
        let plan = "Status: done\n\n## Conventions\n\nOne.\n\n## Task 2: b\n\nRole: coder\n\n## Task 4: d\n\nRole: coder\n\n## Risks\n\nNone.";
        let answer = "Status: done\n\n## Task 3: c\n\nRole: senior\n## Data model\n\nRows.\n## Task 1: a\n\nRole: coder\n\n## task 9: x\n\n## risks\n\nSome.\n\n## Task 4: d\n\nRole: senior\n\n## Task 4: d\n\nLater.\n";
        let expected = "Status: done\n\n## Conventions\n\nOne.\n\n## Task 1: a\n\nRole: coder\n\n## Task 2: b\n\nRole: coder\n\n## Task 3: c\n\nRole: senior\n\n\
            ## Task 4: d\n\nRole: senior\n\n## risks\n\nSome.\n## Data model\n\nRows.\n\n## task 9: x\n\n";
        assert_eq!(splice(plan, answer), Ok(Some(expected.to_string())), "`## risks` replaces `## Risks`, and `## task 9` is no task");
    }

    #[test]
    fn two_tasks_with_one_number_have_no_one_place() {
        assert!(numbers_are_unique(PLAN));
        assert!(!numbers_are_unique("## Task 1: a\n\n## Task 2: b\n\n## Task 1: c\n"));
        assert!(numbers_are_unique("## Task 1: a\n\n```\n## Task 1: in a block\n```\n"));
    }

    const SMALL: &str = "Status: done\n\n## Conventions\n\nOne.\n\n## Task 1: a\n\nRole: coder\n\n## Task 2: b\n\nRole: coder\n\n\
        ## Task 3: c\n\nRole: coder\n\n## Task 4: d\n\nRole: coder\nDepends on: Task 3\n\n## Risks\n\nNone.\n";

    fn by_heading(text: &str) -> BTreeMap<String, String> {
        sections(text).iter().map(|s| (s.text.lines().next().unwrap_or_default().to_string(), s.text.to_string())).collect()
    }

    #[test]
    fn a_removed_task_goes_and_every_other_section_stays_byte_for_byte() {
        let removed = |answer: &str| splice(SMALL, answer).unwrap().unwrap();
        let cases = [
            ("Status: done\n\n## Task 3: removed\n\nMerged into task 1.\n", vec![], vec!["## Task 3: c"]),
            ("## Task 3: Removed.\n## Task 9: removed\n", vec![], vec!["## Task 3: c"]),
            ("Status: done\n\n## Task 1: a\n\nRole: senior\nAlso c.\n\n## Task 3: removed\n\nMerged into task 1.\n", vec!["## Task 1: a"], vec!["## Task 3: c"]),
        ];
        for (answer, changed, gone) in cases {
            let spliced = removed(answer);
            let (before, after) = (by_heading(SMALL), by_heading(&spliced));
            for (heading, text) in &before {
                match (changed.contains(&heading.as_str()), gone.contains(&heading.as_str())) {
                    (_, true) => assert!(!after.contains_key(heading), "{heading} is removed: {spliced}"),
                    (true, false) => assert_ne!(after.get(heading), Some(text), "{heading} changes: {spliced}"),
                    (false, false) => assert_eq!(after.get(heading), Some(text), "{heading} stays byte for byte: {spliced}"),
                }
            }
            assert!(!spliced.contains("removed") && !spliced.contains("Task 9"), "{spliced}");
            let found = crate::plan_check::check(&spliced, None, &shipped());
            assert!(found.errors.iter().any(|e| e == "Task 4: `Depends on` names task 3, which does not exist."), "{:?}", found.errors);
        }
    }

    #[test]
    fn a_whole_plan_as_the_answer_drops_its_removed_tasks() {
        let whole = SMALL.replace("## Task 3: c\n\nRole: coder\n", "## Task 3: removed\n\nMerged into task 2.\n");
        assert_eq!(splice(SMALL, &whole), Ok(Some(SMALL.replace("## Task 3: c\n\nRole: coder\n\n", ""))));
    }

    #[test]
    fn a_ticket_that_would_take_the_number_of_another_or_double_it_is_refused() {
        let overwritten = |number, old: &str, new: &str| Conflict::Overwritten { number, old: old.into(), new: new.into() };
        let copied = |number, from, title: &str| Conflict::Copied { number, from, title: title.into() };
        for (answer, expected) in [
            ("## Task 2: b one\n\nRole: coder\n\n## Task 3: b two\n\nRole: coder\n", vec![overwritten(2, "b", "b one"), overwritten(3, "c", "b two")]),
            ("## Task 1: a and c together\n\nRole: coder\n\n## Task 3: removed\n", vec![overwritten(1, "a", "a and c together")]),
            ("## Task 5: c\n\nRole: coder\n", vec![copied(5, 3, "c")]),
            ("## Task 3: d\n\nRole: coder\n", vec![overwritten(3, "c", "d"), copied(3, 4, "d")]),
        ] {
            assert_eq!(splice(SMALL, answer), Err(Refusal(expected)), "{answer}");
        }
        let lines = Refusal(vec![overwritten(3, "c", "b two"), copied(5, 3, "c")]).lines(&shipped());
        assert_eq!(lines, "- Task 3: `c` in the plan, `b two` in the answer\n- Task 5: `c`, which is still task 3 of the plan\n");
    }

    #[test]
    fn the_rest_of_a_refused_answer_goes_into_the_plan() {
        // Task 2 gets a new title, which could lose the old ticket. Task 4 only changes.
        let answer = "## Task 2: b in two parts\n\nRole: senior\n\n## Task 4: d\n\nRole: senior\nDepends on: Task 3\n";
        let applied = apply(SMALL, answer);
        assert_eq!(applied.left_out.as_ref().map(Refusal::numbers), Some(BTreeSet::from([2])));
        let plan = applied.plan.unwrap();
        assert_eq!(by_heading(&plan).get("## Task 2: b"), by_heading(SMALL).get("## Task 2: b"), "the old ticket stays");
        assert!(by_heading(&plan).get("## Task 4: d").is_some_and(|t| t.contains("Role: senior")), "{plan}");
        // An answer of only such tickets changes nothing, and an answer without a conflict goes in whole.
        assert_eq!(apply(SMALL, "## Task 2: b in two parts\n\nRole: senior\n"), Applied { plan: None, left_out: applied.left_out });
        assert_eq!(apply(SMALL, "## Task 4: d\n\nRole: senior\n").left_out, None);
        assert_eq!(apply(SMALL, "No section."), Applied { plan: None, left_out: None });
    }

    #[test]
    fn a_split_takes_a_free_number_or_moves_the_old_ticket_on() {
        let free = splice(SMALL, "## Task 2: B.\n\nRole: senior\n\n## Task 5: b two\n\nRole: coder\n").unwrap().unwrap();
        assert_eq!(free, SMALL.replace("## Task 2: b\n\nRole: coder", "## Task 2: B.\n\nRole: senior").replace("Task 3\n\n", "Task 3\n\n## Task 5: b two\n\nRole: coder\n\n"));
        let moved = "## Task 3: b two\n\nRole: coder\n\n## Task 4: c\n\nRole: coder\n\n## Task 5: d\n\nRole: coder\nDepends on: Task 4\n";
        let spliced = splice(SMALL, moved).unwrap().unwrap();
        assert!(spliced.contains("## Task 3: b two") && spliced.contains("## Task 4: c\n") && spliced.contains("## Task 5: d"), "{spliced}");
        assert_eq!(by_heading(&spliced).get("## Task 1: a"), by_heading(SMALL).get("## Task 1: a"));
    }
}
