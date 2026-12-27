//! What scratchcrew says about the reviews and the tests that the settings turn on: the lines of
//! `scratchcrew status`, and the line at the end of a run that names the next step. This module owns
//! these texts. Users: `scratchcrew run` at its end and `scratchcrew status`.

use scratchcrew_config::config::Config;

/// The lines of `scratchcrew status` that the settings of `config` decide alone.
pub fn lines(config: &Config) -> [String; 5] {
    [
        format!("plan review  {}", plan_review(&config.plan)),
        format!("tests  {}", tests(config.plan.tests)),
        format!("iteration review  {}", iteration_review_line(&config.review)),
        format!("task reviews  {}{}", task_reviews(&config.review), wait_for_review(&config.review)),
        format!("final review  {}", final_review(&config.review)),
    ]
}

pub fn tests(tests: scratchcrew_config::config::Tests) -> &'static str {
    match tests {
        scratchcrew_config::config::Tests::Full => "full: the planner and the reviewers ask for the tests that the specification needs",
        scratchcrew_config::config::Tests::Lean => {
            "lean: the tests of the changed behavior, as the project writes its tests, and no new test tooling unless the specification demands it"
        }
    }
}

pub fn task_reviews(review: &scratchcrew_config::config::ReviewSettings) -> &'static str {
    if review.task_reviews {
        "on: scratchcrew run has a task-reviewer review the change of each task after its check"
    } else {
        "off: a task is done when its check passes, and the review of the iteration is the first review of its change"
    }
}

/// Which tasks wait for the reviews of their dependencies, as the end of the line of the task reviews.
pub fn wait_for_review(review: &scratchcrew_config::config::ReviewSettings) -> &'static str {
    use scratchcrew_config::config::WaitForReview;
    if !review.task_reviews {
        return "";
    }
    match review.wait_for_review {
        WaitForReview::Joins => ". A join starts when each task that it depends on is reviewed, and each other task when its dependencies are merged",
        WaitForReview::All => ". Each task starts when the tasks that it depends on are merged and reviewed",
        WaitForReview::None => ". Each task starts when its dependencies are merged, before their reviews are done",
    }
}

pub fn final_review(review: &scratchcrew_config::config::ReviewSettings) -> &'static str {
    if review.final_review {
        "on: start one final-reviewer after the last iteration"
    } else {
        "off: the run ends after the review of its last iteration, and no final-reviewer starts"
    }
}

/// What the review of an iteration does, for the line of `scratchcrew status` and the last line of `scratchcrew
/// run`. `scratchcrew delegate` tells the reviewer itself.
pub fn iteration_review(review: &scratchcrew_config::config::ReviewSettings) -> &'static str {
    match (review.iteration_runs_product, review.final_review) {
        (true, _) => "runs the product too: the acceptance tests, the commands of the checklist and scenarios of its own",
        (false, true) => "reads the merged change against the plan and the specification and runs nothing. The final review runs the product",
        (false, false) => "reads the merged change against the plan and the specification and runs nothing. The final review is off, so no review runs the product",
    }
}

/// When the review of an iteration runs and what it does, for the line of `scratchcrew status`.
pub fn iteration_review_line(review: &scratchcrew_config::config::ReviewSettings) -> String {
    use scratchcrew_config::config::IterationReview;
    let does = iteration_review(review);
    let small = scratchcrew_plan::skeleton::SMALL_PLAN_TASKS;
    match (review.iteration_review, review.final_review) {
        (IterationReview::Never, true) => "off: no reviewer reads the merged change of an iteration, and the final review is the review of the whole change".to_string(),
        (IterationReview::Never, false) => {
            "off: no reviewer reads the merged change of an iteration. The final review is off too, so only the task reviews read a change".to_string()
        }
        (IterationReview::Auto, true) => format!("left out for a plan of at most {small} tasks, which goes to the final review. For a larger plan it {does}"),
        (IterationReview::Always, _) | (IterationReview::Auto, false) => does.to_string(),
    }
}

/// The step after the tasks of a plan of this many tasks are merged, for the last line of `scratchcrew run`.
pub fn after_tasks(review: &scratchcrew_config::config::ReviewSettings, tasks: usize) -> String {
    if review.reviews_iteration(tasks) {
        return format!("Next: the review of the iteration, with the plan and the staged change. It {}.", iteration_review(review));
    }
    let left_out = format!("The review of the iteration is left out for this plan of {tasks} tasks (setting iteration_review of [review])");
    if review.final_review {
        format!("Next: the final review, unless it already ran on this work. {left_out}.")
    } else {
        format!("Next: your report. {left_out}, and the final review is off.")
    }
}

fn plan_review(plan: &scratchcrew_config::config::PlanSettings) -> String {
    let alternative = scratchcrew_config::roles::SECOND_REVIEWER;
    let who = match (plan.second_reviewer, plan.second_reviewer_every_round) {
        (true, true) => format!("plan-reviewer and {alternative} at the same time in every round"),
        (true, false) => format!("plan-reviewer and {alternative} at the same time in the first round, then the plan-reviewer alone"),
        (false, true) => "plan-reviewer only, as second_reviewer_every_round needs second_reviewer".to_string(),
        (false, false) => "plan-reviewer only".to_string(),
    };
    format!("{who}, at most {} rounds of review and revision of one plan", plan.review_rounds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_status_says_which_tasks_wait_for_the_reviews_of_their_dependencies() {
        let config = |text: &str| -> scratchcrew_config::config::Config { toml::from_str(text).unwrap() };
        let line = |text: &str| lines(&config(text))[3].clone();
        assert!(
            line("").ends_with("after its check. A join starts when each task that it depends on is reviewed, and each other task when its dependencies are merged"),
            "{}",
            line("")
        );
        assert!(line("[review]\nwait_for_review = \"all\"\n").ends_with(". Each task starts when the tasks that it depends on are merged and reviewed"));
        assert!(line("[review]\nwait_for_review = \"none\"\n").ends_with(". Each task starts when its dependencies are merged, before their reviews are done"));
        assert!(line("[review]\ntask_reviews = false\nwait_for_review = \"all\"\n").ends_with("is the first review of its change"), "no review, no wait");
        let review = |text: &str| config(text).review;
        let waits = |text: &str| (review(text).waits_for_review(true), review(text).waits_for_review(false));
        assert_eq!(waits(""), (true, false), "by default a join waits and a part does not");
        assert_eq!(waits("[review]\nwait_for_review = \"all\"\n"), (true, true));
        assert_eq!(waits("[review]\nwait_for_review = \"none\"\n"), (false, false));
        assert_eq!(waits("[review]\ntask_reviews = false\nwait_for_review = \"all\"\n"), (false, false), "without task reviews no task waits for one");
        assert!(toml::from_str::<scratchcrew_config::config::Config>("[review]\nwait_for_review = \"some\"\n").is_err(), "an unknown word is an error");
    }

    #[test]
    fn the_status_names_the_reviewers_of_a_plan_and_its_rounds() {
        let mut plan = scratchcrew_config::config::PlanSettings::default();
        assert_eq!(plan_review(&plan), "plan-reviewer only, at most 5 rounds of review and revision of one plan");
        plan.second_reviewer_every_round = true;
        assert!(plan_review(&plan).starts_with("plan-reviewer only, as second_reviewer_every_round needs second_reviewer"));
        (plan.second_reviewer, plan.second_reviewer_every_round, plan.review_rounds) = (true, false, 2);
        assert_eq!(
            plan_review(&plan),
            "plan-reviewer and reviewer-alternative at the same time in the first round, then the plan-reviewer alone, at most 2 rounds of review and revision of one plan"
        );
        plan.second_reviewer_every_round = true;
        assert!(plan_review(&plan).starts_with("plan-reviewer and reviewer-alternative at the same time in every round,"));
        let config: scratchcrew_config::config::Config = toml::from_str("[plan]\nsecond_reviewer = true\nsecond_reviewer_every_round = true\n").unwrap();
        assert!(config.plan.second_reviewer_every_round, "the table of scratchcrew.toml sets it");
        assert!(!scratchcrew_config::config::PlanSettings::default().second_reviewer_every_round, "off by default");
    }

    #[test]
    fn the_status_says_which_reviews_are_on() {
        let mut review = scratchcrew_config::config::ReviewSettings::default();
        assert!(task_reviews(&review).starts_with("on:") && final_review(&review).starts_with("on:"), "on by default");
        (review.task_reviews, review.final_review) = (false, false);
        assert!(task_reviews(&review).starts_with("off:") && final_review(&review).starts_with("off:"));
        let config: scratchcrew_config::config::Config = toml::from_str("[review]\ntask_reviews = false\nfinal_review = false\n").unwrap();
        assert!(!config.review.task_reviews && !config.review.final_review, "the table of scratchcrew.toml sets them");
    }

    #[test]
    fn the_tests_are_full_unless_the_setting_asks_for_lean_ones() {
        let config = scratchcrew_config::config::Config::default();
        assert_eq!(config.plan.tests, scratchcrew_config::config::Tests::Full);
        assert!(tests(config.plan.tests).starts_with("full:"));
        let config: scratchcrew_config::config::Config = toml::from_str("[plan]\ntests = \"lean\"\n").unwrap();
        assert!(tests(config.plan.tests).starts_with("lean:"), "the table of scratchcrew.toml sets it");
        assert!(toml::from_str::<scratchcrew_config::config::Config>("[plan]\ntests = \"none\"\n").is_err(), "an unknown word is an error");
    }

    #[test]
    fn a_small_plan_goes_to_the_final_review_without_a_review_of_its_iteration() {
        use scratchcrew_config::config::{IterationReview, ReviewSettings};
        let small = scratchcrew_plan::skeleton::SMALL_PLAN_TASKS;
        let review = ReviewSettings::default();
        let cases = [(1, false), (small, false), (small + 1, true), (40, true)];
        for (tasks, expected) in cases {
            assert_eq!(review.reviews_iteration(tasks), expected, "auto, {tasks} tasks");
        }
        assert!(
            after_tasks(&review, 4).starts_with("Next: the final review, unless it already ran on this work. The review of the iteration is left out for this plan of 4 tasks")
        );
        assert!(after_tasks(&review, small + 1).starts_with("Next: the review of the iteration"));
        assert!(iteration_review_line(&review).starts_with(&format!("left out for a plan of at most {small} tasks")), "{}", iteration_review_line(&review));

        let no_final = ReviewSettings { final_review: false, ..ReviewSettings::default() };
        assert!(no_final.reviews_iteration(1), "without a final review, a reviewer still reads the whole change");
        assert!(iteration_review_line(&no_final).starts_with("reads the merged change"));

        let always = ReviewSettings { iteration_review: IterationReview::Always, ..ReviewSettings::default() };
        assert!(always.reviews_iteration(1) && iteration_review_line(&always).starts_with("reads the merged change"));

        let never = ReviewSettings { iteration_review: IterationReview::Never, ..ReviewSettings::default() };
        assert!(!never.reviews_iteration(40) && iteration_review_line(&never).starts_with("off:"));
        let alone = ReviewSettings { final_review: false, ..never };
        assert!(after_tasks(&alone, 40).starts_with("Next: your report."), "{}", after_tasks(&alone, 40));

        let config: scratchcrew_config::config::Config = toml::from_str("[review]\niteration_review = \"always\"\n").unwrap();
        assert_eq!(config.review.iteration_review, IterationReview::Always, "the table of scratchcrew.toml sets it");
        assert!(toml::from_str::<scratchcrew_config::config::Config>("[review]\niteration_review = \"sometimes\"\n").is_err(), "an unknown word is an error");
    }

    #[test]
    fn the_review_of_an_iteration_runs_the_product_only_when_the_setting_asks() {
        let mut review = scratchcrew_config::config::ReviewSettings::default();
        assert!(iteration_review(&review).contains("runs nothing"), "off by default");
        review.iteration_runs_product = true;
        assert!(iteration_review(&review).starts_with("runs the product"));
        review.final_review = false;
        assert!(iteration_review(&review).starts_with("runs the product"));
        review.iteration_runs_product = false;
        assert!(iteration_review(&review).contains("no review runs the product"), "{}", iteration_review(&review));
        let config: scratchcrew_config::config::Config = toml::from_str("[review]\niteration_runs_product = true\n").unwrap();
        assert!(config.review.iteration_runs_product, "the table of scratchcrew.toml sets it");
    }
}
