/// Tasks that make a plan larger than a small plan, which needs no task for the acceptance tests or the documents alone.
const MORE_PARTS: &str = "## Task 5: Part\n\nRole: coder\nDepends on: 1\n\n## Task 6: Part\n\nRole: coder\nDepends on: 1\n\n## Task 7: Part\n\nRole: coder\nDepends on: 1\n\n## Task 8: Part\n\nRole: coder\nDepends on: 1\n\n## Task 9: Part\n\nRole: coder\nDepends on: 1\n\n## Task 10: Part\n\nRole: coder\nDepends on: 1\n";

#[test]
fn a_check_that_only_reads_its_own_document_is_a_warning() {
    let ticket = |check: &str| format!("## Task 4: Proof\nRole: coder\nChange:\n- `docs/proof.md`: the proof.\nCheck: `{check}`\n");
    let warned = |command: &str| check(&ticket(command), None, &shipped()).warnings.iter().any(|w| w.contains("proves no behavior"));
    assert!(warned("test -f docs/proof.md && grep -qi compatibility docs/proof.md"));
    assert!(!warned("./gradlew test --tests ProofTest && grep -q x docs/proof.md"), "a test runs");
    assert!(!warned("grep -q x README.md"), "a file of another task");
    let document = "## Task 4: Readme\nRole: coder\nUser documentation: yes\nChange:\n- `README.md`: the settings.\nCheck: `grep -q poll-interval README.md`\n";
    assert!(!check(document, None, &shipped()).warnings.iter().any(|w| w.contains("proves no behavior")), "the document is the work of its task");
}

#[test]
fn a_must_fix_wins_over_a_target_of_speed_and_over_no_other_target() {
    let drift = |text: &str, speed: bool| crate::skeleton::Drift { task: None, text: text.to_string(), speed };
    let lost = || vec![drift("widest level: 3 tasks", true), drift("tasks: 8, for 5 independent parts", false)];
    let review = "1. must fix \u{2014} task 6 must depend on the join.\n2. should fix \u{2014} a name.\n";
    let plan =
        |line: &str| format!("## Task 6: End\nRole: senior\n\n## Review findings\n\n| Finding | Fixed in | Test |\n|---|---|---|\n| 1 | Task 6 | `EndTest.runs` |\n\n{line}\n");
    let (warnings, kept) = give_up(&plan("Target given up for finding 1: the join must run first."), "", review, lost(), &shipped());
    assert_eq!(warnings, ["The revision gives up a target that the plan met before its review, for must fix 1: widest level: 3 tasks"]);
    assert_eq!(kept, [drift("tasks: 8, for 5 independent parts", false)], "the size of the plan stays a target");
    let no_fix = [
        "",
        "Target given up for finding 2: a should fix.",
        "Target given up for finding 7: no such finding.",
        "Target given up: no number.",
        "Target given up for finding one, as for finding 1",
        "Target given up for the finding: see finding 1.",
    ];
    for line in no_fix {
        let (warnings, kept) = give_up(&plan(line), "", review, lost(), &shipped());
        assert!(warnings.is_empty() && kept == lost(), "{line}");
    }
    let outside = format!("{GIVEN_UP} 1: not in the section.\n\n{}", plan(""));
    assert_eq!(give_up(&outside, "", review, lost(), &shipped()).1, lost(), "the line counts only below the table of the findings");
    let old = plan("Target given up for finding 1: the join must run first.");
    assert_eq!(give_up(&old, &old, review, lost(), &shipped()).1, lost(), "a line of an earlier revision names a finding of an earlier review");
    let again = format!("{old}Target given up for finding 1: the end needs the join too.\n");
    assert_eq!(give_up(&again, &old, review, lost(), &shipped()).0.len(), 1, "a new line beside an old one");
    let only_speed = give_up(&again, &old, review, vec![drift("longest chain: 5 tasks", true), drift("busy workers: 1.6", true)], &shipped());
    assert_eq!((only_speed.0.len(), only_speed.1.len()), (2, 0), "each lost target of speed is a warning of its own");
    let notes = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker/prompts/notes.md")).unwrap();
    assert!(notes.contains(&format!("`{GIVEN_UP} N: REASON`")), "the note of a correction names the same line");
}

#[test]
fn each_must_fix_of_the_plan_review_needs_a_task_and_a_test() {
    let plan = "## Task 1: Base\nRole: senior\n\n## Task 7: Tracker\nRole: coder\n\n## Review findings\n\n| Finding | Fixed in | Test |\n|---|---|---|\n| 1 | Task 7, step 2 | `SessionTrackerTest.noDuplicateAfterCompletion` |\n| 2 | Task 9 | `X` |\n| 3 | Task 1 | none |\n";
    let review = "**1. must fix \u{2014} the dedup rule fails both directions.**\n**2. must fix \u{2014} the header.**\n**3. must fix \u{2014} the owner.**\n4. must fix \u{2014} the port.\n5. `should fix` \u{2014} a name.\n";
    let errors = check_review(plan, review, &shipped());
    assert_eq!(errors.len(), 3, "{errors:?}");
    assert!(errors[0].starts_with("Must fix 2 of the plan review: the row names no task"), "{errors:?}");
    assert!(errors[1].starts_with("Must fix 3 of the plan review: the row names no test"), "{errors:?}");
    assert!(errors[2].starts_with("Must fix 4 of the plan review has no row"), "{errors:?}");
    assert!(check_review(plan, "1. should fix \u{2014} only a name.", &shipped()).is_empty(), "a review without a must fix asks for no table");
    let row = "| 4 | Task 7 | `PortTest.fixed` |\n";
    let with_code = format!("{}\n```\n## Old table\n```\n\n{row}", plan.trim_end());
    assert_eq!(check_review(&with_code, review, &shipped()), check_review(&format!("{plan}{row}"), review, &shipped()), "a code block above a row");
    let unnumbered = check_review(plan, "- must fix: the header is wrong.\n\nVerdict: fix first\n", &shipped());
    assert!(unnumbered.len() == 1 && unnumbered[0].contains("without a number"), "{unnumbered:?}");
}

#[test]
fn the_fixed_in_cell_names_a_task_only_after_the_word_task() {
    let plan = "## Task 1: Base\nRole: senior\n\n## Task 3: Tracker\nRole: coder\n\n## Review findings\n\n| Finding | Fixed in | Test |\n|---|---|---|\n";
    let review = "1. must fix \u{2014} the header.\n";
    for (cell, named) in
        [("Task 99, step 3", false), ("step 3", false), ("plan.md:3", false), ("Task 3, step 2", true), ("**Task 3**", true), ("Tasks 2 and 3", true), ("3", true), ("`3`", true)]
    {
        let errors = check_review(&format!("{plan}| 1 | {cell} | `HeaderTest.form` |\n"), review, &shipped());
        assert_eq!(errors.is_empty(), named, "{cell}: {errors:?}");
    }
}

use super::*;
use crate::texts::tests::shipped;

const GOOD: &str = "# Plan\n\n## Design\n\nPrecedent: none, a new product\nShape: one base and its parts.\nNew: none\n\n## Chosen values\n\nnone\n\n## Task 1: Base\n\n**Role:** senior, size L.\n**Goal:** the build (C1).\n**Read first:** `SPEC.md`\n\
    **Constraints:** none\n**Acceptance criteria:**\n1. The build runs.\n**Check:** `make test`\n**Depends on:** none\n\n\
    ## Task 2: Part\n\nRole - coder, size S\nGoal: one part (C2).\nRead first: `a.txt`\nUse: nothing\nChange:\n\
    - `src/a.txt`: add a line\n- `src/b.txt` with `-x`\n```\n- `src/c.txt`\n```\nSteps:\n1. Write.\n2. Test.\n\
    Acceptance criteria:\n1. It works.\nCheck: `test -f a.txt`\nDepends on: Task 1\n";

#[test]
fn a_plan_for_a_checklist_lists_its_chosen_values() {
    let without = GOOD.replace("## Chosen values\n\nnone\n\n", "");
    let errors = check(&without, Some("- C1 the build\n| C2 | a part |\n"), &shipped()).errors;
    assert!(errors.iter().any(|e| e.contains("no section `## Chosen values`")), "{errors:?}");
    assert!(check(&without, None, &shipped()).errors.is_empty(), "a plan without a checklist needs no such section");
    let other_case = GOOD.replace("## Chosen values", "## chosen values ");
    assert!(check(&other_case, Some("- C1 the build\n| C2 | a part |\n"), &shipped()).errors.is_empty());
}

#[test]
fn a_good_plan_has_no_errors() {
    let found = check(GOOD, Some("- C1 the build\n| C2 | a part |\n"), &shipped());
    assert_eq!((found.errors.clone(), found.warnings.clone()), (vec![], vec![]), "{found:?}");
    assert!(
        found.shape.starts_with("2 tasks in 2 levels of 1, 1 tasks. Roles: coder 1, senior 1. The longest chain: tasks 1, 2. On average 1.0 workers are busy."),
        "{}",
        found.shape
    );
    assert_eq!(found.report().1, 0);
}

#[test]
fn the_findings_name_the_tickets_with_errors_and_not_the_errors_of_the_whole_plan() {
    assert!(check(GOOD, None, &shipped()).tickets.is_empty());
    let no_steps = GOOD.replace("Steps:\n1. Write.\n2. Test.\n", "");
    assert_eq!(check(&no_steps, None, &shipped()).tickets, BTreeSet::from([2]));
    let home_check = GOOD.replace("**Check:** `make test`", "**Check:** `test -f ~/notes.md`");
    assert_eq!(check(&home_check, None, &shipped()).tickets, BTreeSet::from([1]));
    let clash = GOOD.replace("Depends on: Task 1", "Depends on: none").replace("**Constraints:** none", "**Constraints:** `src/a.txt`");
    assert_eq!(check(&clash, None, &shipped()).tickets, BTreeSet::from([1, 2]), "{:?}", check(&clash, None, &shipped()).errors);
    let unnamed = check(GOOD, Some("- C1 the build\n| C2 | a part |\n- C3 more\n"), &shipped());
    assert_eq!((unnamed.errors.len(), unnamed.tickets.len()), (1, 0), "a checklist line that no task names is an error of the whole plan");
}

#[test]
fn a_bad_plan_gives_each_error() {
    let plan = "## Task 1: a\n\nRole: coder, size L\nDepends on: Task 3, Task 1\nJoins: Task 2\nAcceptance criteria: works\n\n\
                ## Task 2: b\n\nGoal: x\nDepends on: Task 9\n";
    let found = check(plan, Some("- [ ] C7 a line\n"), &shipped());
    let all = found.errors.join("\n");
    for part in [
        "Task 1: no `Goal:` field, which a coder ticket needs.",
        "Task 1: `Depends on` names task 3, which does not exist.",
        "Task 1: `Depends on` names task 1, which is not an earlier task.",
        "Task 1: `Joins` names task 2, which its `Depends on` does not name.",
        "Task 1: the acceptance criteria are not numbered.",
        "Task 2: no `Role:` line",
        "Task 2: `Depends on` names task 9",
        "Checklist line C7 is named nowhere in the plan.",
    ] {
        assert!(all.contains(part), "{part} not in {all}");
    }
    assert!(found.warnings.iter().any(|w| w.contains("Task 1: the size L. A coder ticket has at most the size M. Cut it.")), "{:?}", found.warnings);
    assert_eq!(found.report().1, ERRORS);
    assert_eq!(check("# Plan\n", None, &shipped()).errors, vec!["The plan has no section `## Task N`.".to_string()]);
    for (before, fence) in [("", "```markdown"), ("", "```"), ("Here is the plan.\n\n", "```md")] {
        let errors = check(&format!("{before}{fence}\n{GOOD}\n```\n"), None, &shipped()).errors;
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("inside a code block"), "{errors:?}");
    }
}

#[test]
fn a_change_field_counts_only_the_files_it_changes() {
    let plan = "## Task 1: t\n\nRole: coder\nChange \u{2014} create these:\n- create `src/a.x` next to `src/b.x`, built with `-Dmode=x.y`.\n\n\
                `ci/c.yml`:\n```yaml\nsteps:\n  - run: make `d/e.x`\n```\nSteps:\n1. s\nDepends on: none\n";
    let task = &parse_plan(plan)[0];
    assert_eq!(task.changed_files(), BTreeSet::from(["ci/c.yml", "src/a.x"]));
}

#[test]
fn tasks_that_run_at_the_same_time_and_change_one_file_are_an_error() {
    let ticket = |n: u64, depends: &str, file: &str| {
        format!("## Task {n}: t\n\nRole: coder.\nGoal: g\nRead first: r\nUse: u\nChange: `{file}`\nSteps:\n1. s\nAcceptance criteria:\n1. a\nDepends on: {depends}\n\n")
    };
    let plan = [ticket(1, "none", "build.x"), ticket(2, "Task 1", "src/a.x"), ticket(3, "Task 1", "src/a.x"), ticket(4, "Task 2", "src/a.x")].concat();
    let errors = check(&plan, None, &shipped()).errors;
    assert_eq!(errors.iter().filter(|e| e.contains("both change `src/a.x`")).count(), 2, "{errors:?}");
    assert!(errors.iter().any(|e| e.starts_with("Tasks 2 and 3 ")) && errors.iter().any(|e| e.starts_with("Tasks 3 and 4 ")), "{errors:?}");
    assert!(!errors.iter().any(|e| e.starts_with("Tasks 2 and 4 ")), "task 4 depends on task 2: {errors:?}");
}

#[test]
fn the_usual_time_of_a_task_follows_its_size_and_without_one_its_role() {
    let task = |role: &str, size: Option<plan::Size>| PlanTask { number: 1, role: role.into(), size, ..PlanTask::default() };
    assert_eq!(task("coder", Some(plan::Size::Small)).timebox(), 15);
    assert_eq!(task("senior", Some(plan::Size::Medium)).timebox(), 30);
    assert_eq!(task("coder", None).timebox(), 30, "a coder ticket without a size counts as M");
    assert_eq!(task("frontend", None).timebox(), 30);
    assert_eq!(task("senior", None).timebox(), 45, "a senior ticket without a size counts as L");
    assert_eq!(task("", None).timebox(), 30, "a ticket without a role counts as a coder ticket");
}

#[test]
fn a_senior_ticket_that_changes_a_file_of_a_parallel_coder_ticket_clashes() {
    let plan = "## Task 1: Base\n\nRole: senior\nGoal: g\nRead first: r\nConstraints:\n- `src/base.x`: the types\nAcceptance criteria:\n1. a\nDepends on: none\n\n\
        ## Task 2: Spike\n\nRole: senior\nGoal: g\nRead first: r\nConstraints:\n- `src/shared.x`: a probe\nAcceptance criteria:\n1. a\nDepends on: none\n\n\
        ## Task 3: Part\n\nRole: coder\nGoal: g\nRead first: r\nUse: u\nChange:\n- `src/shared.x`: add\nSteps:\n1. s\nAcceptance criteria:\n1. a\nDepends on: Task 1\n";
    let errors = check(plan, None, &shipped()).errors;
    assert!(errors.iter().any(|e| e.starts_with("Tasks 2 and 3 can run at the same time, and both change `src/shared.x`")), "{errors:?}");
}

#[test]
fn a_path_outside_the_repository_in_a_check_or_a_change_is_an_error() {
    let home = Some("/home/agent");
    // A spike that writes its notes into the folder of the orchestrator.
    assert_eq!(home_paths("test -f /home/agent/run/spike.md && grep -qi \"kotlin\" /home/agent/run/spike.md", home), vec!["/home/agent/run/spike.md"]);
    assert_eq!(home_paths("ls build/*-runner && grep -q x ~/run/native-proof.md", home), vec!["~/run/native-proof.md"]);
    assert_eq!(home_paths("cat \"$HOME/notes.md\" | grep -q a; test -d ${HOME}/x", home), vec!["$HOME/notes.md", "${HOME}/x"]);
    assert_eq!(home_paths("cd /home/agent/work/repo && make test", home), vec!["/home/agent/work/repo"]);
    // Paths of the repository, of the system and of an API are no paths outside the repository.
    assert!(home_paths("grep -q '/api/history/movies' src/Api.kt && test -x /usr/bin/env && ./gradlew test", home).is_empty());
    assert!(home_paths("test -f /home/agentx/a", home).is_empty());
    assert!(home_paths("test -f /x/a", Some("/")).is_empty());

    let plan = GOOD.replace("Check: `test -f a.txt`", "Check: `test -f ~/run/notes.md`").replace("- `src/a.txt`: add a line", "- `/home/agent/run/notes.md`: the notes");
    let mut found = Findings::default();
    for task in parse_plan(&plan) {
        check_paths(&task, home, &mut found, &shipped());
    }
    assert_eq!(found.errors.len(), 2, "{:?}", found.errors);
    assert!(found.errors[0].starts_with("Task 2: the check names `~/run/notes.md`"), "{:?}", found.errors);
    assert!(found.errors[1].contains("`/home/agent/run/notes.md`"), "{:?}", found.errors);
    let mut found = Findings::default();
    for task in parse_plan(GOOD) {
        check_paths(&task, home, &mut found, &shipped());
    }
    assert!(found.errors.is_empty(), "{:?}", found.errors);
    // A senior ticket names its files in `Constraints`. A path inside a container is no file of the task,
    // a file in /tmp or in the home folder is.
    let senior = |path: &str| {
        format!(
            "## Task 1: Images\n\nRole: senior\nGoal: g\nRead first: r\nConstraints:\n- `{path}`: the database of the startup check\nAcceptance criteria:\n1. a\nDepends on: none\n"
        )
    };
    let errors = |path: &str| {
        let mut found = Findings::default();
        parse_plan(&senior(path)).iter().for_each(|task| check_paths(task, home, &mut found, &shipped()));
        found.errors
    };
    for inside in ["/work/startup-1.db", "/var/lib/app/data.db", "/deployments/config/application.yml", "scripts/check.sh"] {
        assert!(errors(inside).is_empty(), "{inside}: {:?}", errors(inside));
    }
    for lost in ["/tmp/notes.md", "~/notes.md", "$HOME/notes.md", "/home/agent/run/notes.md"] {
        assert_eq!(errors(lost).len(), 1, "{lost}");
    }
}

#[test]
fn a_check_whose_last_command_cannot_fail_is_an_error() {
    for command in [
        "podman run --rm img sh -c 'command -v java' || echo no-java",
        "make test || true",
        "make lint && make test || :",
        "make build; ./smoke.sh || exit 0",
        "make test || printf 'skipped'",
        "build && (podman run img sh -c 'command -v java' || echo no-shell) && test -f doc.md",
    ] {
        assert!(masks_failure(command), "{command}");
    }
    for command in ["podman rm -f old || true; make test", "make test", "test -f a || test -f b", "make test || exit 1", "a && b"] {
        assert!(!masks_failure(command), "{command}");
    }
    let ticket = "## Task 2: Part\n\nRole: coder\nCheck: `make test || true`\nDepends on: none\n";
    let found = check(ticket, None, &shipped());
    assert!(found.tickets.contains(&2) && found.errors.iter().any(|e| e.contains("a fallback after `||` that always succeeds")), "{:?}", found.errors);
}

#[test]
fn a_check_that_forbids_a_text_gives_a_warning() {
    for command in [
        "! grep -rn 'Duration' src",
        "test -f a && ! rg -q orElse app/",
        "( ! /usr/bin/grep -r x . )",
        "[ $(grep -rc x src | wc -l) -eq 0 ]",
        "test -z \"$(grep -r X src)\"",
        "! git grep X",
        "if grep -q X src; then exit 1; fi",
        "grep -q X src && exit 1 || true",
    ] {
        assert!(forbids_text(command), "{command}");
    }
    for command in ["make test", "grep -q 'version = 2' build.toml", "! test -f old.txt", "cargo test && grep -c ok out.log"] {
        assert!(!forbids_text(command), "{command}");
    }
}

#[test]
fn a_plan_of_a_goal_has_a_task_for_the_user_documentation() {
    let plan = |end: &str| {
        format!(
            "## Task 1: Base\n\nRole: senior\nBase: yes\nDepends on: none\n\n## Task 2: Part\n\nRole: coder\nDepends on: 1\n\n## Task 3: Documents\n\nRole: coder\n{end}\n\n{MORE_PARTS}"
        )
    };
    let errors =
        |text: &str, checklist: Option<&str>| -> Vec<String> { check(text, checklist, &shipped()).errors.into_iter().filter(|e| e.contains("User documentation")).collect() };
    let checklist = Some("- C1 a line");
    assert!(errors(&plan("User documentation: yes\nDepends on: 2"), checklist).is_empty());
    assert!(errors(&plan("Depends on: 2. User documentation: yes."), checklist).is_empty(), "after another short field on the line");
    let none = errors(&plan("Depends on: 2"), checklist);
    assert!(none.len() == 1 && none[0].starts_with("The plan has no task with the line `User documentation: yes`."), "{none:?}");
    assert_eq!(errors(&plan("User documentation: no\nDepends on: 2"), checklist).len(), 1, "only yes counts");
    // In a small plan, the task that changes a behavior changes its document too.
    assert!(errors(&plan("Depends on: 2").replace(MORE_PARTS, ""), checklist).is_empty());
    // A plan of fixes has no base, and a check without a checklist judges no goal.
    assert!(errors(&plan("Depends on: 2").replace("Base: yes\n", ""), checklist).is_empty());
    assert!(errors(&plan("Depends on: 2"), None).is_empty());
}

#[test]
fn a_plan_of_a_goal_has_acceptance_tests_beside_the_fan_out_that_a_later_task_runs() {
    let plan = |acceptance: &str| {
        format!(
            "## Task 1: Base\n\nRole: senior\nBase: yes\nDepends on: none\n\n## Task 2: Part\n\nRole: coder\nDepends on: 1\n\n\
             ## Task 3: Acceptance\n\nRole: coder\n{acceptance}\n\n## Task 4: End\n\nRole: senior\nDepends on: 2, 3\n\n{MORE_PARTS}"
        )
    };
    let errors = |text: &str, checklist: Option<&str>| -> Vec<String> {
        check(text, checklist, &shipped()).errors.into_iter().filter(|e| e.to_lowercase().contains("acceptance tests")).collect()
    };
    let checklist = Some("- C1 a line");
    assert!(errors(&plan("Acceptance tests: yes\nDepends on: 1"), checklist).is_empty());
    let none = errors(&plan("Depends on: 1"), checklist);
    assert!(none.len() == 1 && none[0].contains("no task with the line `Acceptance tests: yes`"), "{none:?}");
    // In a small plan, each task tests its own change.
    assert!(errors(&plan("Depends on: 1").replace(MORE_PARTS, ""), checklist).is_empty());
    // On a part, the tests would repeat the view of its implementation.
    let late = errors(&plan("Acceptance tests: yes\nDepends on: 1, 2"), checklist);
    assert!(late.len() == 1 && late[0].starts_with("Task 3 has the line `Acceptance tests: yes`, but it depends on task 2"), "{late:?}");
    let unrun = errors(&plan("Acceptance tests: yes\nDepends on: 1").replace("Depends on: 2, 3", "Depends on: 2"), checklist);
    assert!(unrun.len() == 1 && unrun[0].starts_with("No task depends on task 3"), "{unrun:?}");
    // A join is the first task on the real parts, and only it can fix a scenario.
    let join = |depends: &str| plan("Acceptance tests: yes\nDepends on: 1").replace("## Task 4: End", &format!("## Task 4: Join\n\nRole: senior\n{depends}\n\n## Task 5: End"));
    assert!(errors(&join("Depends on: 2, 3\nJoins: 2, 3"), checklist).is_empty());
    for beside in ["Depends on: 2\nJoins: 2", "Depends on: 1, 2\nJoins: 2"] {
        let beside = errors(&join(beside), checklist);
        assert!(beside.len() == 1 && beside[0].starts_with("No join depends on task 3"), "the end task runs them, and no join: {beside:?}");
    }
    assert!(check(&join("Depends on: 2\nJoins: 2"), checklist, &shipped()).tickets.contains(&4), "the correction asks for the ticket of the join");
    let two = join("Depends on: 2\nJoins: 2").replace("## Task 5: End", "## Task 5: Last join\n\nRole: senior\nDepends on: 3, 4\nJoins: 3, 4\n\n## Task 6: End");
    assert!(errors(&two, checklist).is_empty(), "one join of several is enough");
    // A plan of fixes has no base, and a check without a checklist judges no goal.
    assert!(errors(&plan("Depends on: 1").replace("Base: yes\n", ""), checklist).is_empty());
    assert!(errors(&plan("Depends on: 1"), None).is_empty());
}

#[test]
fn a_ticket_reads_only_the_work_of_its_own_chain() {
    let plan = |read: &str, depends: &str| {
        format!(
            "## Task 1: Base\n\nRole: senior\nConstraints:\n- `src/base.kt`: types\nDepends on: none\n\n\
             ## Task 2: Part\n\nRole: coder\nRead first: {read}\nChange:\n- `src/part.kt`: add\nDepends on: {depends}\n\n\
             ## Task 3: Other\n\nRole: coder\nChange:\n- `src/other.kt`: add\n- `config/app.yml`: keys\nDepends on: 1\n"
        )
    };
    let reads = |text: &str| check(text, None, &shipped()).errors.into_iter().filter(|e| e.contains(" reads ")).collect::<Vec<_>>();
    let sibling = reads(&plan("`src/other.kt`", "1"));
    assert!(sibling.len() == 1 && sibling[0].starts_with("Task 2 reads `src/other.kt`, which only task 3 writes"), "{sibling:?}");
    assert!(check(&plan("`src/other.kt`", "1"), None, &shipped()).tickets.contains(&2), "the correction asks for the ticket that reads");
    assert_eq!(reads(&plan("Task 3's test and `config/app.yml`", "1")).len(), 2, "a possessive task and a file of it");
    assert_eq!(reads(&plan("the keys from task 3", "1")).len(), 1);
    let after = plan("`src/base.kt`", "1").replace("## Task 3: Other\n\nRole: coder\n", "## Task 3: Other\n\nRole: coder\nRead first: `src/part.kt` and Task 2's test\n");
    assert!(reads(&after.replace("Depends on: 1\n", "Depends on: 1, 2\n").replace("Depends on: 1, 2\n\n## Task 3", "Depends on: 1\n\n## Task 3")).is_empty());
    assert_eq!(reads(&after).len(), 2, "a later task that reads an earlier one beside it");
    for fine in [
        plan("`src/base.kt` of the base", "1"),
        plan("`src/part.kt`, which this task writes", "1"),
        plan("same as Task 3, for the pattern", "1"),
        plan("`README.md`, which no task writes", "1"),
    ] {
        assert!(reads(&fine).is_empty(), "{:?}", reads(&fine));
    }
}

#[test]
fn a_plan_for_a_goal_is_checked_as_one_without_its_marks() {
    // A plan of `scratchcrew plan make` whose planner left out `Base: yes`, `Acceptance tests: yes`,
    // the identity of its rows and the section of the specification.
    let plan = "# Plan\n\n## Data model\n\n| Column | Type |\n|---|---|\n| `id` | `BIGINT` |\n\n## Task 1: Base\n\nRole: senior, because it is the base.\n\
                Depends on: none\n\n## Task 2: Part\n\nRole: coder, size M.\nDepends on: 1\n";
    let plan = &format!("{plan}\n{MORE_PARTS}\n## Task 11: Part\n\nRole: coder\nDepends on: 1\n");
    let checklist = Some("- C1 a line");
    let goal = check_for(plan, checklist, Purpose::Goal, &shipped()).errors.join("\n");
    for part in ["No task has the line `Base: yes`.", "no task with the line `Acceptance tests: yes`", "no section `## Specification`", "has no line `Identity:`"] {
        assert!(goal.contains(part), "{part} not in {goal}");
    }
    // Any other plan without a base, such as the fix tasks of a review, is no plan for a goal.
    let any = check(plan, checklist, &shipped()).errors.join("\n");
    assert!(!any.contains("Base: yes") && !any.contains("Specification") && !any.contains("Identity"), "{any}");
    assert!(check_for(plan, None, Purpose::Goal, &shipped()).errors.iter().all(|e| !e.contains("Base: yes")), "no checklist, no goal");
}

/// The plan of one bug fix as a planner writes it in the form of one part: one task, no line
/// `Base: yes` and no data model, because the fix stores no data.
const ONE_PART: &str = "# Plan\n\n## Specification\n\n`SPEC.md`\n\n## Conventions\n\nServices: none\n\n## Design\n\nPrecedent: none, a new product\n\
    Shape: one base and its parts.\nNew: none\n\n## Chosen values\n\nnone\n\n## Task 1: Fix\n\nRole: coder, size M\nGoal: the fix (C1, C2).\n\
    Read first: `a.txt`\nUse: nothing\nChange:\n- `src/a.txt`: change a line\nSteps:\n1. Write.\nAcceptance criteria:\n1. It works.\nCheck: `make test`\nDepends on: none\n";

#[test]
fn the_form_errors_of_a_small_fix_cannot_happen_in_a_plan_of_one_part_and_stay_for_several_parts() {
    let checklist = Some("- C1 the fix\n- C2 a test\n");
    let (base, identity, cases) = ("No task has the line `Base: yes`.", "has no line `Identity:`", "does not name the cases of rule 12");
    assert_eq!(check_for(ONE_PART, checklist, Purpose::OnePart, &shipped()).errors, Vec::<String>::new());
    assert_eq!(goal_purpose(ONE_PART, checklist), Purpose::OnePart);
    // The same plan as a plan of several parts keeps the rule of the base.
    let several = check_for(ONE_PART, checklist, Purpose::Goal, &shipped()).errors.join("\n");
    assert!(several.contains(base), "{several}");
    // A change that stores data keeps the rules of its data model in the form of one part too.
    let with_model = ONE_PART.replace("## Chosen values", "## Data model\n\n| Column | Type |\n|---|---|\n| `id` | `BIGINT` |\n\n## Chosen values");
    let errors = check_for(&with_model, checklist, Purpose::OnePart, &shipped()).errors.join("\n");
    assert!(errors.contains(identity) && errors.contains(cases) && !errors.contains(base), "{errors}");
    // A plan of two tasks is no plan of one part, and a longer checklist makes a goal of several parts.
    let two = format!(
        "{ONE_PART}\n## Task 2: More\n\nRole: coder, size M\nGoal: more (C2).\nRead first: `a.txt`\nUse: nothing\nChange:\n- `src/b.txt`: add a line\n\
         Steps:\n1. Write.\nAcceptance criteria:\n1. It works.\nCheck: `make test`\nDepends on: Task 1\n"
    );
    let errors = check_for(&two, checklist, Purpose::OnePart, &shipped()).errors.join("\n");
    assert!(errors.contains("The plan has 2 tasks, and a plan for a goal of one part has one task"), "{errors}");
    assert_eq!(goal_purpose(&two, checklist), Purpose::Goal);
    assert_eq!(goal_purpose(ONE_PART, Some("- C1 a\n- C2 b\n- C3 c\n- C4 d\n- C5 e\n- C6 f\n")), Purpose::Goal);
    assert_eq!(goal_purpose(ONE_PART, None), Purpose::Goal);
}

#[test]
fn the_conventions_of_a_plan_for_a_goal_list_the_calls_to_other_services() {
    let plan = |conventions: &str| {
        format!(
            "# Plan\n\n## Specification\n\n`SPEC.md`\n\n## Conventions\n\nKotlin.\n{conventions}\n## Task 1: Base\n\nRole: senior\nBase: yes\n\
             Depends on: none\n\n## Task 2: Acceptance\n\nRole: coder\nAcceptance tests: yes\nDepends on: 1\n\n## Task 3: End\n\nRole: coder\nDepends on: 2\n"
        )
    };
    let missing = |text: &str| check(text, Some("- C1 a line"), &shipped()).errors.iter().any(|e| e.contains("has no table `Services`"));
    assert!(missing(&plan("")), "no table");
    assert!(missing(&plan("The client calls the shop with a token.\n")), "a call without the table");
    assert!(!missing(&plan("### Services\n\n| Call | Headers | Fields | Source |\n|---|---|---|---|\n| `GET /orders` | `Authorization` | `id` | `api/Orders.java:12` |\n")));
    assert!(!missing(&plan("**Services:** none, the product calls no other service.\n")));
    assert!(!missing(&plan("Services: none\n")));
    assert!(!missing(&plan("- `Services:` none\n")));
    assert!(!missing(&plan("| `Services` | Source |\n|---|---|\n| `GET /orders` | `api/Orders.java:12` |\n")));
    assert!(missing(&plan("The services of the product: none.\n")), "only a label counts");
    assert!(missing(&plan("").replace("## Conventions\n\nKotlin.\n", "")), "no section of conventions");
    assert!(!check(&plan(""), None, &shipped()).errors.iter().any(|e| e.contains("Services")), "no checklist, no goal");
}

#[test]
fn a_data_model_names_the_identity_of_its_rows() {
    let plan = |model: &str| {
        format!(
            "# Plan\n\n## Specification\n\n`SPEC.md`\n\n{model}## Task 1: Base\n\nRole: senior\nBase: yes\nDepends on: none\n\n\
             ## Task 2: Acceptance\n\nRole: coder\nAcceptance tests: yes\nDepends on: 1\n\n## Task 3: End\n\nRole: coder\nDepends on: 2\n"
        )
    };
    let missing = |text: &str, checklist: Option<&str>| check(text, checklist, &shipped()).errors.iter().any(|e| e.contains("has no line `Identity:`"));
    let checklist = Some("- C1 a line");
    let table = "## Data model\n\n| Column | Type |\n|---|---|\n| `id` | `BIGINT GENERATED BY DEFAULT AS IDENTITY` |\n| `order_no` | `TEXT UNIQUE` |\n\n";
    assert!(missing(&plan(table), checklist), "a key of the database is no identity of a record");
    assert!(!missing(&plan(&format!("{table}Identity: one order number and one customer.\n\n")), checklist));
    assert!(!missing(&plan(&format!("{table}- **Identity of `orders`:** the order number.\n\n")), checklist));
    // A label in code marks, in bold code marks, in italics or under a heading mark is the same label.
    for line in ["`Identity:` one order number.", "**`Identity:`** one order number.", "- _Identity_: one order number.", "### Identity of `orders`"] {
        assert!(!missing(&plan(&format!("{table}{line}\n\n")), checklist), "{line}");
    }
    assert!(!missing(&plan("## Data model\n\n| Table | `Identity` | New row when |\n|---|---|---|\n| `orders` | number | a new order |\n\n"), checklist));
    assert!(missing(&plan(&format!("{table}The identity of an order is its number.\n\n")), checklist), "only a label counts");
    assert!(!missing(&plan("## Data model\n\n| Table | Identity | New row when |\n|---|---|---|\n| `orders` | number | a new order |\n\n"), checklist));
    assert!(!missing(&plan("## Data model\n\nIdentity: none, the work stores no rows.\n\n"), checklist));
    assert!(!missing(&plan(""), checklist), "a plan that stores nothing has no data model");
    assert!(!missing(&plan(table).replace("Base: yes\n", ""), checklist));
    assert!(!missing(&plan(table), None));
}

#[test]
fn a_data_model_names_the_cases_of_rule_12_for_its_tables() {
    let plan = |model: &str| {
        format!(
            "# Plan\n\n## Specification\n\n`SPEC.md`\n\n## Data model\n\n{model}\n## Task 1: Base\n\nRole: senior\nBase: yes\nDepends on: none\n\n\
             ## Task 2: Acceptance\n\nRole: coder\nAcceptance tests: yes\nDepends on: 1\n\n## Task 3: End\n\nRole: coder\nDepends on: 2\n"
        )
    };
    let error = |text: &str, checklist: Option<&str>| check(text, checklist, &shipped()).errors.into_iter().find(|e| e.contains("cases of rule 12"));
    let checklist = Some("- C1 a line");
    let identity = "Identity: one order number of one customer.\n";
    let list = "Cases:\n- Shared value: two customers with one order number keep two rows, Task 4 test.\n- Repeat: a second import of \
                an order updates its row, Task 4.\n- Final state: `paid` never goes back to false, Task 5.\n- Restart: an open order \
                stays open, Task 5.\n- Existing data: the first start on a schema with other tables, Task 6.\n- Shipped configuration: \
                the test starts with the shipped file, Task 6.\n";
    assert!(error(&plan(identity), checklist).is_some_and(|e| e.contains("It has no list `Cases:`")), "an identity without cases");
    assert!(error(&plan(&format!("{identity}{list}")), checklist).is_none(), "a list that names each input");
    // The same cases as a table, with bold names, under a label with a note.
    let table = "**Cases of `orders`:**\n\n| Case | Rule | Test |\n|---|---|---|\n| **Shared value** | two rows | Task 4 |\n| Repeat | one row | Task 4 |\n\
                 | Final state | none: no field changes | - |\n| Restart | none: nothing is open | - |\n| Existing data | baseline | Task 6 |\n\
                 | Shipped configuration | shipped file | Task 6 |\n";
    assert!(error(&plan(&format!("{identity}{table}")), checklist).is_none(), "a table that names each input");
    let short = list.replace("- Restart: an open order stays open, Task 5.\n", "").replace("- Final state: `paid` never goes back to false, Task 5.\n", "");
    let missed = error(&plan(&format!("{identity}{short}")), checklist).expect("two inputs missing");
    assert!(missed.contains("misses: Final state, Restart."), "{missed}");
    assert!(error(&plan("Identity: none, the work stores no rows.\n"), checklist).is_none(), "no rows, no cases");
    assert!(error(&plan(identity), None).is_none(), "a check without a checklist judges no goal");
    // The names of the check are the names of rule 12 of the standards.
    let standards = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../worker/prompts/standards-plan.md")).unwrap();
    for name in CASES {
        assert!(standards.contains(&format!("   - {name}: ")), "rule 12 names {name}");
    }
}

#[test]
fn a_plan_of_a_goal_names_the_files_of_its_specification() {
    let plan = |spec: &str| {
        format!(
            "# Plan\n\n{spec}## Task 1: Base\n\nRole: senior\nBase: yes\nDepends on: none\n\n## Task 2: Acceptance\n\nRole: coder\n\
             Acceptance tests: yes\nDepends on: 1\n\n## Task 3: End\n\nRole: coder\nDepends on: 2\n"
        )
    };
    let missing = |text: &str, checklist: Option<&str>| check(text, checklist, &shipped()).errors.iter().any(|e| e.contains("no section `## Specification`"));
    let checklist = Some("- C1 a line");
    assert!(missing(&plan(""), checklist), "no section");
    assert!(missing(&plan("## Specification\n\nThe goal names it.\n\n"), checklist), "a section without a file");
    assert!(missing(&plan("```\n## Specification\n\n`SPEC.md`\n```\n\n"), checklist), "a heading inside a code block");
    assert!(!missing(&plan("## Specification\n\n- `SPEC.md`: the requirements.\n\n"), checklist));
    assert!(!missing(&plan("## specification \n\n`docs/a.md`, `docs/b.md`\n\n"), checklist), "any case, several files");
    assert!(!missing(&plan("").replace("Base: yes\n", ""), checklist));
    assert!(!missing(&plan(""), None));
}

/// A ticket in the form of the planning method.
fn full_ticket(n: u64, role: &str, change: &str, depends: &str) -> String {
    let made = if role.starts_with("senior") { "Constraints: c" } else { "Use: u" };
    format!(
        "## Task {n}: t\n\nRole: {role}\nGoal: g (C1, C2).\nRead first: r\n{made}\nChange: {change}\nSteps:\n1. s\nAcceptance criteria:\n1. a\nCheck: `true`\nDepends on: {depends}\n\n"
    )
}

#[test]
fn a_wide_plan_has_no_findings_and_its_shape_names_its_levels() {
    let head = GOOD.split("## Task 1").next().unwrap();
    // A code block with a key like a field name, and paths and options in a description, are no changed files.
    let change = |n: u64| format!("create `src/a{n}.x` next to `src/b.x`, built with `-Dmode=x.y`.\n\n`ci/c{n}.yml`:\n```yaml\nsteps:\n  - run: make `d/e.x`\n```");
    let parts: String = (2..=7).map(|n| full_ticket(n, "coder", &change(n), "Task 1")).collect();
    let plan = format!("{head}{}{parts}{}", full_ticket(1, "senior", &change(1), "none"), full_ticket(8, "coder", &change(8), "Tasks 2, 3, 4, 5, 6 and 7"));
    let found = check(&plan, Some("- [ ] C1 one\n- [ ] C2 two\n"), &shipped());
    assert!(found.errors.is_empty() && found.warnings.is_empty(), "{found:?}");
    assert!(found.shape.starts_with("8 tasks in 3 levels of 1, 6, 1 tasks. Roles: coder 7, senior 1."), "{}", found.shape);
}

#[test]
fn a_coder_ticket_without_use_is_an_error_and_a_senior_ticket_with_many_files_a_warning() {
    let without = full_ticket(1, "coder", "create `src/a.x`.", "none").replace("Use: u\n", "");
    let errors = check(&without, None, &shipped()).errors;
    assert!(errors.iter().any(|e| e.contains("Task 1: no `Use:` field")), "{errors:?}");
    let files = |count: u64| (1..=count).map(|n| format!("\n- `a/{n}.x`")).collect::<String>();
    let warnings = |count| check(&full_ticket(1, "senior, size L", &files(count), "none"), None, &shipped()).warnings.join("\n");
    assert!(warnings(9).contains("Task 1: a senior ticket that changes 9 files"), "{}", warnings(9));
    assert_eq!(warnings(8), "", "eight files and the size L are right for a senior ticket");
}

#[test]
fn the_example_ticket_of_the_planning_method_has_no_errors() {
    let skill = include_str!("../../../../../worker/skills/planning/SKILL.md");
    let example = skill.split("\n```text\n").nth(1).and_then(|rest| rest.split("\n```").next()).unwrap();
    // The example depends on a task 2.
    let plan = format!("{}{example}\n", full_ticket(2, "coder", "c", "none"));
    assert_eq!(parse_plan(&plan).len(), 2, "{plan}");
    let errors = check(&plan, None, &shipped()).errors;
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn a_long_chain_is_an_error_and_a_big_ticket_a_warning() {
    let mut plan = String::new();
    for n in 1..=6 {
        let depends = if n == 1 { "none".to_string() } else { format!("Task {}", n - 1) };
        plan.push_str(&format!("## Task {n}: t\n\nRole: senior\nDepends on: {depends}\n\n"));
    }
    let found = check(&plan, None, &shipped());
    assert!(found.errors.iter().any(|e| e.starts_with("The longest chain of `Depends on` has 6 of 6 tasks: 1 -> 2 -> 3 -> 4 -> 5 -> 6.")), "{found:?}");
    let big = "## Task 1: t\n\nRole: coder\nChange:\n- `a.kt`\n- `b.kt`\n- `c/d.kt`\n4. `e.kt`\nSteps:\n1. a\n2. b\n3. c\n4. d\n5. e\n6. f\nDepends on: none\n";
    let warnings = check(big, None, &shipped()).warnings.join("\n");
    assert!(warnings.contains("changes 4 files") && warnings.contains("has 6 steps") && warnings.contains("no `Check:` line"), "{warnings}");
}

fn with_cases(cases: &[&str]) -> String {
    format!("# Plan\n\n## Data model\n\nTable `plays`.\nIdentity: one row is one playback.\nCases (rule 12):\n{}\n\n## Task 1: Base\n\nRole: senior\n", cases.join("\n"))
}

#[test]
fn a_revision_keeps_each_case_line_unless_it_names_the_finding_that_changes_it() {
    // A case line that says a state never reverts, and the line that a revision puts in its place.
    let latch = "- Final state: `completed` never reverts below the last value; `played_at_ms`/`position_ms` only move forward while a play is open (C6, task 4).";
    let last_poll = "- Final state: `is_open` goes `true → false` only. `completed` and `position_ms` follow the most recent poll of an open play (C6).";
    let repeat = "- Repeat: one session polled repeatedly → one row updated (C6, task 4).";
    let restart = "- Restart: a still-active session opens a new row after a restart.";
    let before = with_cases(&[repeat, latch, restart]);

    let found = check_cases_kept(&before, &with_cases(&[repeat, last_poll, restart]), &shipped());
    assert_eq!(found.errors.len(), 1, "{found:?}");
    assert!(found.errors[0].contains("`Final state`") && found.errors[0].contains("never reverts") && found.errors[0].contains("follow the most recent poll"), "{found:?}");

    let gone = check_cases_kept(&before, &with_cases(&[repeat, restart]), &shipped());
    assert!(gone.errors.len() == 1 && gone.errors[0].contains("It is gone"), "{gone:?}");

    // A change that names its finding is a warning for the orchestrator, with both lines.
    let cited = last_poll.replace("(C6)", "(C6, finding 4)");
    let found = check_cases_kept(&before, &with_cases(&[repeat, &cited, restart]), &shipped());
    assert!(found.errors.is_empty() && found.warnings.len() == 1 && found.warnings[0].contains("never reverts") && found.warnings[0].contains("finding 4"), "{found:?}");

    // Other spaces, another order, and a new line of its own are no change of a case.
    let spaced = repeat.replace("one row", "one  row");
    let added = "- Shared value: two sessions of one item are two rows.";
    assert_eq!(check_cases_kept(&before, &with_cases(&[restart, latch, &spaced, added]), &shipped()), Findings::default());
    assert_eq!(check_cases_kept("# Plan\n", &with_cases(&[repeat]), &shipped()), Findings::default(), "a plan without cases before keeps none");
}

#[test]
fn a_check_line_that_cannot_be_read_whole_is_an_error_that_names_it() {
    let ticket = |check: &str| format!("## Task 2: Part\n\nRole: coder\nCheck: {check}\nDepends on: none\n");
    for line in ["`grep -F '`Status: done`' README.md`", "`make test && grep -q '`' out.txt`", "`make test` and then `make lint`", "`make test"] {
        let found = check(&ticket(line), None, &shipped());
        let named = format!("Task 2: the command of the line \"Check: {line}\" is not clear");
        assert!(found.tickets.contains(&2) && found.errors.iter().any(|e| e.starts_with(&named) && e.contains("two backticks")), "{line}: {:?}", found.errors);
    }
    let whole = "`` grep -F '`Status: done`' README.md ``";
    let found = check(&ticket(whole), None, &shipped());
    assert!(!found.errors.iter().any(|e| e.contains("is not clear")), "{:?}", found.errors);
    assert_eq!(plan::parse_plan(&ticket(whole))[0].check.given(), Some("grep -F '`Status: done`' README.md"));
}

#[test]
fn a_plan_of_more_lines_than_the_limit_is_an_error_that_names_the_count_and_the_way_out() {
    let head = "## Task 1: Base\nRole: senior\nDepends on: none\n";
    let padded = |lines: usize, end: &str| format!("{head}{}", "More text of the plan.\n".repeat(lines - 3).replace('\n', end));
    let too_long = |text: &str| check(text, None, &shipped()).errors.into_iter().find(|e| e.starts_with("The plan has") && e.contains("lines"));
    assert_eq!(too_long(&padded(3000, "\n")), None, "the limit itself is allowed");
    let error = too_long(&padded(3001, "\n")).expect("one line too many is an error");
    assert!(error.starts_with("The plan has 3001 lines, and a plan has at most 3000 lines."), "{error}");
    assert!(error.contains("Split the work into iterations") && error.contains("plans of their own"), "{error}");
    assert!(too_long(&padded(3001, "\r\n")).is_some(), "Windows line ends count the same");
    assert_eq!(check(&padded(3001, "\n"), None, &shipped()).report().1, ERRORS, "plan check refuses it");
    let no_tasks = check(&"text\n".repeat(4000), None, &shipped()).errors;
    assert!(no_tasks.iter().any(|e| e.starts_with("The plan has 4000 lines")) && no_tasks.iter().any(|e| e.contains("no section")), "{no_tasks:?}");
}

#[test]
fn the_planning_method_names_the_line_limit_that_the_check_holds() {
    let skill = include_str!("../../../../../worker/skills/planning/SKILL.md");
    assert!(skill.contains(&format!("The plan file has at most {} lines.", plan::MOST_PLAN_LINES)), "the planning method names another limit");
}

#[test]
fn the_planning_texts_name_the_size_of_a_small_plan_that_the_check_holds() {
    let words = ["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten"];
    let word = words.get(crate::skeleton::SMALL_PLAN_TASKS).expect("a small plan has at most ten tasks");
    let skill = include_str!("../../../../../worker/skills/planning/SKILL.md");
    let skeleton = include_str!("../../../../../worker/prompts/plan-skeleton.md");
    assert!(skill.contains(&format!("A plan of more than {word} tasks has it")), "the planning method names another size");
    assert!(skeleton.contains(&format!("A plan of at most {word} tasks needs no task for the user documentation alone")), "the skeleton step names another size");
    let review = include_str!("../../../../../worker/prompts/review-plan.md");
    assert!(review.contains(&format!("the user documentation of a plan of more than {word} tasks")), "the plan review names another size");
}
