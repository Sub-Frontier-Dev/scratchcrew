//! `scratchcrew plan check` as a program: what it prints and its exit status, which the scripts of an
//! orchestrator read. The findings themselves have their tests in the crate `plan`.

use std::process::Command;

use scratchcrew_testing::Folder;

#[test]
fn the_exit_status_of_a_plan_check_tells_a_plan_with_errors_from_a_good_one() {
    let folder = Folder::new("scratchcrew-plan-check");
    let good =
        "## Task 1: t\n\nRole: coder\nGoal: g\nRead first: r\nUse: u\nChange: create `src/a.x`.\nSteps:\n1. s\nAcceptance criteria:\n1. a\nCheck: `true`\nDepends on: none\n";
    for (name, plan, status, said) in [
        ("good.md", good.to_string(), 0, "- shape: 1 tasks"),
        ("warning.md", good.replace("Check: `true`\n", ""), 0, "warning: Task 1: no `Check:` line"),
        ("error.md", good.replace("Use: u\n", ""), 3, "Task 1: no `Use:` field"),
        ("empty.md", "# Plan\n\nNo tasks.\n".to_string(), 3, "no section `## Task N`"),
    ] {
        folder.file(name, &plan);
        let output = Command::new(env!("CARGO_BIN_EXE_scratchcrew")).args(["plan", "check"]).arg(folder.0.join(name)).output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        assert_eq!(output.status.code(), Some(status), "{name}: {text}{}", String::from_utf8_lossy(&output.stderr));
        assert!(text.contains(said), "{name}: {text}");
    }
}
