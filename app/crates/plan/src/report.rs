//! The one parser of the reports and reviews that workers write: the Status line, the verdict
//! of a review, the count of findings and the must fix findings.

use std::path::Path;

use serde::{Deserialize, Serialize};

/// The result file of one worker, which `scratchcrew delegate` writes.
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq)]
pub struct Outcome {
    pub exit: Option<i32>,
    pub status: Option<Status>,
    pub done: Option<bool>,
    pub verdict: Option<Verdict>,
    pub findings: Option<u32>,
    /// Why the worker says that the check of its task is wrong, from its line `Check wrong:`.
    pub check_wrong: Option<String>,
    /// The tasks whose merge a blocked worker waits for, from its line `Waits for:`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waits_for: Vec<u64>,
    pub session: Option<String>,
    pub worktree: Option<String>,
    pub worker: Option<String>,
    /// What the model server said when it did not serve the last turn of the worker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<scratchcrew_base::crewhand_outcome::Server>,
    /// Whether the model server took back the earlier reasoning of the worker, as crewhand measured it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_replay: Option<scratchcrew_base::crewhand_outcome::ReplaySummary>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Status {
    Done,
    Partial,
    Blocked,
    Failed,
    /// The worker asks to give its task to a stronger role.
    Handover,
    Other,
}

/// The one reading of the words after `Status:`, with or without that label. A status that
/// starts with a handover is one, whatever the line says after it about what is done or what
/// blocks. A handover that a line only mentions later is none. Then the words that mean not done win
/// over "done".
impl From<String> for Status {
    fn from(word: String) -> Status {
        let word = word.to_lowercase();
        let first = crate::label::value(&word, "status").unwrap_or(&word).trim_start_matches(['*', '`', '_', ' ']);
        if ["handover", "hand over", "hand-over", "handoff", "hand off", "hand-off"].iter().any(|start| first.starts_with(start)) {
            Status::Handover
        } else if word.contains("blocked") {
            Status::Blocked
        } else if word.contains("partial") || word.contains("not done") || word.contains("n't done") {
            Status::Partial
        } else if word.contains("fail") {
            Status::Failed
        } else if word.contains("done") {
            Status::Done
        } else {
            Status::Other
        }
    }
}

impl From<Status> for String {
    fn from(status: Status) -> String {
        match status {
            Status::Done => "done",
            Status::Partial => "partial",
            Status::Blocked => "blocked",
            Status::Failed => "failed",
            Status::Handover => "handover",
            Status::Other => "other",
        }
        .to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Verdict {
    #[serde(rename = "ship")]
    Ship,
    #[serde(rename = "fix first")]
    FixFirst,
}

impl Verdict {
    pub fn name(self) -> &'static str {
        match self {
            Verdict::Ship => "ship",
            Verdict::FixFirst => "fix first",
        }
    }
}

pub struct Worker<'a> {
    pub role: &'a str,
    pub exit: i32,
    pub session: Option<&'a str>,
    pub worktree: &'a str,
    pub worker: &'a str,
    pub server: Option<&'a scratchcrew_base::crewhand_outcome::Server>,
    pub replay: Option<&'a scratchcrew_base::crewhand_outcome::ReplaySummary>,
}

/// The roles that judge a change or a plan.
const REVIEWERS: [&str; 5] = ["reviewer", "plan-reviewer", "reviewer-alternative", "task-reviewer", "final-reviewer"];

pub fn is_reviewer(role: &str) -> bool {
    REVIEWERS.contains(&role)
}

impl Outcome {
    pub fn read(path: &Path) -> Option<Outcome> {
        serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
    }

    pub fn of(report: &str, worker: &Worker) -> Outcome {
        let word = status_word(report);
        // A reviewer that failed can have left a part of its review, whose findings are not all there.
        let reviewed = is_reviewer(worker.role) && worker.exit == 0 && !report.trim().is_empty();
        Outcome {
            exit: Some(worker.exit),
            status: Some(word).filter(|w| !w.is_empty()).map(Status::from),
            done: Some(report_done(report)),
            verdict: reviewed.then(|| if needs_fix(report) { Verdict::FixFirst } else { Verdict::Ship }),
            findings: Some(findings(report)),
            check_wrong: check_wrong(report),
            waits_for: waits_for(report),
            session: worker.session.filter(|s| !s.is_empty()).map(str::to_string),
            worktree: Some(worker.worktree.to_string()),
            worker: Some(worker.worker.to_string()),
            server: worker.server.cloned(),
            reasoning_replay: worker.replay.cloned(),
        }
    }
}

/// The reason of a line `Check wrong: <reason>`. The line stands at the start of a line, or inside
/// one after the end of a sentence, with a reason of a few words.
pub fn check_wrong(text: &str) -> Option<String> {
    const LABEL: &str = "Check wrong";
    text.lines()
        .find_map(|line| crate::label::value(line, LABEL).or_else(|| crate::label::inside(line, LABEL, REASON_WORDS)))
        .map(|reason| reason.trim_matches(|c: char| c.is_whitespace() || "*`_".contains(c)).to_string())
        .filter(|reason| reason.split_whitespace().count() >= REASON_WORDS)
}

/// The tasks of the plan from the line `Waits for: Task 4`. The numbers end at the first bracket or
/// sentence end, so that a reason after them adds no number.
pub fn waits_for(text: &str) -> Vec<u64> {
    let Some(value) = text.lines().find_map(|line| crate::label::value(line, "Waits for")) else { return Vec::new() };
    let value = value.split(['(', '.', ';', ':', '\u{2014}']).next().unwrap_or_default();
    let value = value.split(" because").next().unwrap_or_default();
    crate::plan::numbers(value)
}

/// True if the first line `Not done:` of a report names no work. Its value can stand on the next line.
/// A text that is not clear counts as work, so that the task gets a new worker as usual.
pub fn nothing_left(text: &str) -> bool {
    let mut lines = text.lines();
    let Some(value) = lines.find_map(|line| crate::label::value(line, "Not done")) else { return false };
    let bare = |c: char| c.is_whitespace() || "*`_".contains(c);
    let value = value.trim_matches(bare);
    let next = || lines.map(|line| line.trim_matches(bare)).find(|line| !line.is_empty()).unwrap_or_default();
    names_no_work(if value.is_empty() { next() } else { value })
}

/// The value of `Not done:` is a word for nothing, alone or with one reason that puts what fails on
/// another task, as in "none (the failures belong to Task 3)". Each other reason can name work, and so
/// can a second sentence or an exception.
fn names_no_work(value: &str) -> bool {
    const TAKES_BACK: [&str; 14] = ["except", "exception", "excluding", "but", "besides", "apart", "aside", "however", "although", "though", "only", "unless", "until", "yet"];
    let value = value.to_lowercase();
    let value = value.strip_prefix("- ").unwrap_or(&value);
    let Some(rest) = ["none", "nothing", "n/a", "-"].iter().find_map(|word| value.strip_prefix(word)) else { return false };
    let rest = rest.trim_start_matches(['*', '`', '_']);
    let rest = rest.strip_prefix(" within this ticket").unwrap_or(rest).trim();
    if rest.is_empty() || rest == "." {
        return true;
    }
    let Some(reason) = rest.strip_prefix([',', ';', ':', '(']) else { return false };
    let reason = reason.trim().trim_end_matches(['.', ')']);
    let one_sentence = ![". ", "! ", "? ", ".) "].iter().any(|end| reason.contains(end));
    let takes_back = reason.contains("other than") || reason.split(|c: char| !c.is_alphabetic()).any(|word| TAKES_BACK.contains(&word));
    let other_task = reason.contains("other task") || reason.split("task ").skip(1).any(|after| after.starts_with(|c: char| c.is_ascii_digit()));
    other_task && one_sentence && !takes_back
}

/// The fewest words of a reason, so that "Check wrong: no." is no reason.
const REASON_WORDS: usize = 3;

#[derive(Debug, Default, PartialEq)]
struct MustFixes {
    numbers: Vec<u64>,
    unnumbered: Vec<String>,
    /// The review names a must fix or decides "fix first", but no line of it reads as a finding
    /// with a severity. A gate must not read that as "no must fix".
    unread: bool,
}

impl MustFixes {
    fn any(&self) -> bool {
        !self.numbers.is_empty() || !self.unnumbered.is_empty() || self.unread
    }

    fn numbered(self) -> anyhow::Result<Vec<u64>> {
        if let Some(line) = self.unnumbered.first() {
            anyhow::bail!("The review names must fix findings without a number. Number them. The first: {line}");
        }
        if self.unread {
            anyhow::bail!("The review asks for a fix, but no line of it reads as a numbered finding with a severity. Number each finding and mark it `must fix` or `should fix`.");
        }
        Ok(self.numbers)
    }
}

const MUST_FIX: [&str; 3] = ["must fix", "must-fix", "must_fix"];
const LESSER: [&str; 4] = ["should fix", "should-fix", "should_fix", "nit"];
const MARKS: &str = "#*->`[_+";

/// The first severity word of a lowercase text, at the start of a word: its byte range, and
/// whether it is a must fix. `nit` counts only as a word of its own, or as `nits`.
fn severity(lower: &str) -> Option<(usize, usize, bool)> {
    let bytes = lower.as_bytes();
    let starts_a_word = |i: usize| i.checked_sub(1).and_then(|before| bytes.get(before)).is_none_or(|b| !b.is_ascii_alphanumeric());
    lower.char_indices().map(|(i, _)| i).filter(|&i| starts_a_word(i)).find_map(|i| {
        let rest = lower.get(i..)?;
        if let Some(word) = MUST_FIX.iter().find(|w| rest.starts_with(*w)) {
            return Some((i, i + word.len(), true));
        }
        let word = LESSER.iter().find(|w| rest.starts_with(*w))?;
        let after = rest.strip_prefix(*word)?.trim_start_matches(|c| *word == "nit" && c == 's');
        let whole = *word != "nit" || !after.starts_with(|c: char| c.is_ascii_alphanumeric());
        whole.then_some((i, i + word.len(), false))
    })
}

/// The severity of a finding: its first severity word, unless the text before it refers to
/// another finding, as in `finding 1 (must fix)`. Gives the end of the word too.
fn own_severity(lower: &str) -> Option<(usize, bool)> {
    let (start, end, must) = severity(lower)?;
    (!lower.get(..start)?.contains("finding")).then_some((end, must))
}

/// The first word of a text after marks, dashes, colons and one note in brackets, in lowercase.
/// A word keeps its hyphens, so that `fixed-size` is not `fixed`.
fn first_word(text: &str) -> String {
    let skip = |t: &str| t.trim_start_matches(|c: char| c.is_whitespace() || MARKS.contains(c) || "\u{2014}\u{2013}:;,.)]".contains(c)).to_string();
    let mut rest = skip(text);
    if let Some(inner) = rest.strip_prefix('(') {
        rest = skip(inner.split_once(')').map_or("", |(_, after)| after));
    }
    rest.chars().take_while(|c| c.is_alphanumeric() || *c == '-').collect::<String>().to_lowercase()
}

/// True if the title of a finding ends with its state `fixed` after a colon, a dash or a bracket, as
/// in `**must fix \u{2014} the header: fixed.**`. The title is the bold part at its start, or else the
/// first sentence.
fn titled_fixed(item: &str) -> bool {
    let item = item.trim_start();
    // Without a bold title, the first sentence is the title, as in "`must fix` the header \u{2014} **fixed**. It now ...".
    let sentence = || item.split_once(". ").map_or(item, |(first, _)| first);
    let title = item.strip_prefix("**").and_then(|t| t.split_once("**")).map_or_else(sentence, |(title, _)| title);
    fn bare(text: &str) -> &str {
        text.trim_end_matches(|c: char| c.is_whitespace() || MARKS.contains(c) || ".)]".contains(c))
    }
    let title = bare(title);
    let Some((rest, word)) = title.len().checked_sub("fixed".len()).and_then(|at| title.split_at_checked(at)) else { return false };
    word.eq_ignore_ascii_case("fixed") && bare(rest).ends_with([':', '(', '-', '\u{2014}', '\u{2013}'])
}

fn numbered_item(stripped: &str) -> Option<(u64, &str)> {
    let rest = ["Finding ", "finding "].iter().find_map(|p| stripped.strip_prefix(p)).unwrap_or(stripped);
    let after = rest.trim_start_matches(|c: char| c.is_ascii_digit());
    let number = rest.strip_suffix(after)?.parse().ok()?;
    let item = after.strip_prefix(['.', ')', ':'])?;
    (!item.starts_with(|c: char| c.is_ascii_digit())).then_some((number, item))
}

/// True if a line that starts with a severity word only names a section of findings, such as
/// `**Must fixes**`, `## Must-fix findings` or `Should fix / nits (cheap ones):`.
fn section_title(trimmed: &str, after_word: &str) -> bool {
    label(trimmed)
        || after_word
            .split(|c: char| !c.is_alphabetic())
            .filter(|w| !w.is_empty())
            .all(|w| ["es", "s", "finding", "findings", "issues", "items"].contains(&w.to_lowercase().as_str()))
}

fn label(trimmed: &str) -> bool {
    trimmed.trim_end_matches(|c: char| c.is_whitespace() || "*_`".contains(c)).ends_with(':')
}

fn heading(trimmed: &str, bullet: bool) -> bool {
    let bare = trimmed.trim_end_matches(':');
    trimmed.starts_with('#') || (bare.len() > 4 && bare.starts_with("**") && bare.ends_with("**")) || (!bullet && label(trimmed))
}

/// A row of a table of findings, such as `| 1 | must fix (the header) | **fixed** |`, as the
/// line `1. must fix (the header) — **fixed**`. Other rows give None.
fn table_row(line: &str) -> Option<String> {
    let cells: Vec<&str> = line.trim().strip_prefix('|')?.trim_end_matches('|').split('|').map(str::trim).collect();
    let number: u64 = cells.first()?.trim_matches(|c: char| MARKS.contains(c)).parse().ok()?;
    Some(format!("{number}. {}", cells.get(1..).unwrap_or_default().join(" \u{2014} ")))
}

fn named_finding(text: &str) -> Option<u64> {
    let words: Vec<String> = text.split_whitespace().take(3).map(str::to_lowercase).collect();
    let at = words.iter().take(2).position(|w| w.trim_matches(|c: char| !c.is_alphanumeric()) == "finding")?;
    let digits: String = words.get(at + 1)?.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// The must fix findings of a review. A finding is a numbered line, and its severity is its first
/// severity word, or else the one of the heading above it, such as `**Must fixes**`. A finding
/// whose first word after its severity is `fixed` is settled. A list item below a must fix
/// heading takes the number of the finding that it names first. A review that asks for a fix but
/// has no finding with a severity cannot be read. One parser for the plan and the task reviews.
fn must_fixes(text: &str) -> MustFixes {
    let mut read = Reading::default();
    for line in text.lines() {
        read.line(line);
    }
    read.end_section();
    let mut found = read.found;
    let nothing = found.numbers.is_empty() && found.unnumbered.is_empty() && read.settled == 0;
    let fix_first = verdict(&text.to_lowercase()) == Some(true);
    // A review whose findings read as findings with a severity is read by them: a sentence that
    // names must fixes beside them, such as one that says that those of an earlier round are
    // fixed, is no finding. Only a review without such a line is unread when it asks for a fix.
    found.unread = read.empty_section || (nothing && !read.graded && (read.mentioned || fix_first));
    found
}

#[derive(Default)]
struct Reading {
    found: MustFixes,
    section: Option<bool>,
    items: usize,
    empty_section: bool,
    settled: usize,
    graded: bool,
    /// A line names a must fix that is no finding, and does not say that there is none. It counts
    /// only in a review without a finding with a severity.
    mentioned: bool,
}

impl Reading {
    fn end_section(&mut self) {
        self.empty_section |= self.section == Some(true) && self.items == 0;
        (self.section, self.items) = (None, 0);
    }

    fn finding(&mut self, must: bool, state: &str, number: Option<u64>, line: &str) {
        (self.graded, self.items) = (true, self.items + 1);
        match (must, state, number) {
            (false, ..) | (true, "none", None) => {}
            (true, "fixed", _) => self.settled += 1,
            (true, _, Some(n)) if !self.found.numbers.contains(&n) => self.found.numbers.push(n),
            (true, _, Some(_)) => {}
            (true, _, None) => self.found.unnumbered.push(line.to_string()),
        }
    }

    fn line(&mut self, line: &str) {
        let row = table_row(line);
        let trimmed = row.as_deref().unwrap_or(line).trim();
        let stripped = trimmed.trim_start_matches(|c: char| c.is_whitespace() || MARKS.contains(c));
        if let Some((number, item)) = numbered_item(stripped) {
            let own = own_severity(&item.to_ascii_lowercase());
            if let Some(must) = own.map(|(_, must)| must).or(self.section) {
                let state = if fixed(item) { "fixed".to_string() } else { first_word(item) };
                self.finding(must, &state, Some(number), trimmed);
            }
            return;
        }
        let lower = stripped.to_ascii_lowercase();
        let starts = severity(&lower).filter(|(start, _, _)| *start == 0);
        if let Some((_, end, must)) = starts {
            if section_title(trimmed, lower.get(end..).unwrap_or_default()) {
                self.end_section();
                (self.section, self.graded) = (Some(must), true);
            } else {
                let rest = stripped.get(end..).unwrap_or_default().trim_start_matches(|c: char| c.is_whitespace() || MARKS.contains(c) || ":\u{2014}\u{2013}".contains(c));
                self.finding(must, &first_word(rest), named_finding(rest), trimmed);
            }
            return;
        }
        let bullet = ["- ", "* ", "+ "].iter().any(|b| trimmed.starts_with(b));
        if heading(trimmed, bullet) {
            self.end_section();
        }
        let state = first_word(stripped);
        if self.section == Some(true) && (bullet || state == "none") {
            self.finding(true, &state, named_finding(stripped), trimmed);
        } else if own_severity(&lower).is_some_and(|(_, must)| must) {
            let denied = ["no must", "0 must", "zero must", "none", "no `must", "no **must"].iter().any(|w| lower.contains(w));
            self.mentioned |= !denied;
        }
    }
}

pub fn must_fix_numbers(text: &str) -> anyhow::Result<Vec<u64>> {
    must_fixes(text).numbered()
}

/// The fewest pieces of work that a finding must quote from a ticket to ask for its split.
pub const LEAST_SPLIT_QUOTES: usize = 2;

/// A finding of a plan review that asks to split a task, checked against the ticket of that task.
#[derive(Debug, PartialEq)]
pub struct Split {
    pub task: u64,
    /// Why the finding does not count, or nothing if it does.
    pub refused: Option<String>,
}

/// The pieces that a line quotes: a text in double quotes, straight or typographic, or else in
/// code marks. Reviewers write both. A code mark inside a quoted text is part of that piece, as a
/// ticket has names in code marks, and a name alone would count as a second piece. The comma or
/// the full stop that ends a quoted clause is not part of it.
fn quoted(line: &str) -> std::collections::BTreeSet<String> {
    static SPOKEN: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new("\u{201c}([^\u{201d}]{4,})\u{201d}|\"([^\"]{4,})\"").expect("the pattern is valid"));
    static MARKED: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"`([^`]{4,})`").expect("the pattern is valid"));
    let piece = |c: regex::Captures| c.iter().skip(1).flatten().next().map(|m| m.as_str().trim().trim_end_matches([',', '.', ';', ':', '\u{2026}']).trim().to_string());
    let rest = SPOKEN.replace_all(line, " ");
    SPOKEN.captures_iter(line).chain(MARKED.captures_iter(&rest)).filter_map(piece).filter(|p| !p.is_empty()).collect()
}

/// A text without its code marks and with single spaces. A quote in code marks cannot hold the
/// code marks of the ticket, so a piece is compared without them.
fn without_marks(text: &str) -> String {
    text.replace('`', "").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The findings of a plan review that ask to split a task: a must fix or a should fix that says
/// `split Task N`. A finding counts only if it quotes at least `LEAST_SPLIT_QUOTES`
/// pieces of the ticket that it wants apart, word for word. So each side that agrees to a split
/// reads the same facts, and a wish alone raises no bound. A task counts once.
pub fn splits_asked(review: &str, plan: &str) -> Vec<Split> {
    static ASK: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"(?i)\bsplit `?task (\d+)\b").expect("the pattern is valid"));
    let mut out: Vec<Split> = Vec::new();
    for line in review.lines() {
        let lower = line.to_lowercase();
        if !["must fix", "must-fix", "should fix", "should-fix"].iter().any(|w| lower.contains(w)) {
            continue;
        }
        let Some(task) = ASK.captures(line).and_then(|c| c[1].parse::<u64>().ok()) else { continue };
        if out.iter().any(|s| s.task == task) {
            continue;
        }
        let ticket = crate::plan::ticket(plan, task);
        let found = ticket.map(without_marks).map_or(0, |ticket| quoted(line).iter().filter(|q| ticket.contains(&without_marks(q))).count());
        let refused = match &ticket {
            None => Some(format!("the plan has no Task {task}")),
            Some(_) if found < LEAST_SPLIT_QUOTES => Some(format!(
                "the finding quotes {found} pieces of the ticket of Task {task}, and a split needs at least {LEAST_SPLIT_QUOTES}: the pieces of work that it wants apart, word for word and in code marks"
            )),
            Some(_) => None,
        };
        out.push(Split { task, refused });
    }
    out
}

pub fn findings(text: &str) -> u32 {
    let count = text.lines().filter(|l| {
        let l = l.to_lowercase();
        ["must fix", "must-fix", "should fix", "should-fix"].iter().any(|w| l.contains(w))
    });
    u32::try_from(count.count()).unwrap_or(u32::MAX)
}

pub fn has_must_fix(text: &str) -> bool {
    must_fixes(text).any()
}

/// The value of a Status line. `exact` asks for the capital S, as `has_status` does.
fn after_status(line: &str, exact: bool) -> Option<&str> {
    let value = crate::label::value(line, "Status")?;
    (!exact || crate::label::written(line, 6) == Some("Status")).then_some(value)
}

pub fn has_status(text: &str) -> bool {
    text.lines().any(|l| after_status(l, true).is_some())
}

pub(crate) fn status_line(text: &str) -> Option<&str> {
    text.lines().find(|l| after_status(l, false).is_some())
}

/// The status of the report, by its Status line.
pub fn report_status(text: &str) -> Option<Status> {
    status_line(text).map(|line| Status::from(line.to_string()))
}

/// The report says done, and not "not done", "partial", "blocked", "failed" or a handover.
pub fn report_done(text: &str) -> bool {
    report_status(text) == Some(Status::Done)
}

pub fn report_blocked(text: &str) -> bool {
    report_status(text) == Some(Status::Blocked)
}

pub fn status_word(text: &str) -> String {
    let Some(line) = status_line(text) else { return String::new() };
    let rest = after_status(line, false).unwrap_or_default().trim_start_matches(['*', '`', '_', ' ']);
    rest.split(['*', '`', '_']).next().unwrap_or_default().chars().take(40).collect()
}

/// The decision of a line that contains the word verdict: "fix first" or "not ship" needs a
/// fix, "ship" does not.
fn decision_in(line: &str) -> Option<bool> {
    if ["fix first", "not ship", "n't ship"].iter().any(|w| line.contains(w)) {
        return Some(true);
    }
    line.contains("ship").then_some(false)
}

/// The decision of a line below a verdict heading, such as "ship" under "## Verdict". It must
/// be the first word, so that a sentence that only mentions shipping does not count.
fn decision_at_start(line: &str) -> Option<bool> {
    let word = line.trim_start_matches(|c: char| c.is_whitespace() || "-*`_>#".contains(c));
    if ["fix first", "not ship", "do not ship", "don't ship"].iter().any(|w| word.starts_with(w)) {
        return Some(true);
    }
    word.starts_with("ship").then_some(false)
}

/// The last verdict decides. It stands on the line with the word verdict, or, below a heading
/// such as "## Verdict", at the start of the next line with text. Without a verdict, a must fix
/// or a should fix finding needs a fix.
pub fn needs_fix(text: &str) -> bool {
    let lower = text.to_lowercase();
    let names = |line: &str| ["must fix", "must-fix", "should fix", "should-fix"].iter().any(|w| line.to_lowercase().contains(w));
    verdict(&lower).unwrap_or_else(|| text.lines().any(|line| names(line) && !settled(line)))
}

/// A numbered finding of an earlier review that the line reports as fixed.
fn settled(line: &str) -> bool {
    let stripped = line.trim().trim_start_matches(|c: char| c.is_whitespace() || MARKS.contains(c));
    numbered_item(stripped).is_some_and(|(_, item)| fixed(item))
}

fn fixed(item: &str) -> bool {
    titled_fixed(item) || own_severity(&item.to_ascii_lowercase()).is_some_and(|(end, _)| item.get(end..).is_some_and(|rest| first_word(rest) == "fixed"))
}

fn verdict(lower: &str) -> Option<bool> {
    let lines: Vec<&str> = lower.lines().collect();
    let at = lines.iter().rposition(|l| l.contains("verdict"))?;
    let below = lines.iter().skip(at + 1).find(|l| !l.trim().is_empty());
    decision_in(lines.get(at)?).or_else(|| below.and_then(|l| decision_at_start(l)))
}

/// A report without the line `worktree: PATH` that `scratchcrew delegate` prints first for a worker that writes.
pub fn without_worktree_line(text: &str) -> &str {
    match text.split_once('\n') {
        Some((first, rest)) if first.starts_with("worktree: ") => rest,
        _ => text,
    }
}

#[cfg(test)]
mod must_fix_tests {
    use super::{has_must_fix, must_fix_numbers, must_fixes};

    #[test]
    fn a_split_counts_only_with_the_pieces_of_the_ticket_that_it_wants_apart() {
        let plan = "## Task 2: Other\nChange: `src/Other.kt`\n\n## Task 3: Dialects\nChange: `src/A.kt` and `src/SetupTest.kt`\nAcceptance criteria:\n1. The real container starts.\n2. The parity test passes.\n\n## Task 13: Docs\nChange: `docs/a.md`\n";
        let split = |review: &str| crate::report::splits_asked(review, plan);
        let good = split("4. should fix: split Task 3: `src/SetupTest.kt` with `The real container starts.` is the work of a second timebox, apart from `src/A.kt`\n");
        assert_eq!(good, [crate::report::Split { task: 3, refused: None }]);
        let wish = split("4. must fix: split Task 3, it is too large\n");
        assert!(wish[0].refused.as_deref().is_some_and(|why| why.contains("quotes 0 pieces") && why.contains("at least 2")), "{wish:?}");
        let other = split("4. should fix: split Task 3: `src/Other.kt` and `docs/a.md` belong elsewhere\n");
        assert!(other[0].refused.is_some(), "quotes of other tickets do not count: {other:?}");
        assert!(split("4. should fix: split Task 9: `a.kt` and `b.kt`\n")[0].refused.as_deref().is_some_and(|why| why.contains("no Task 9")));
        assert_eq!(
            split("4. nit: split Task 3: `src/A.kt` `src/SetupTest.kt`\nThe reviewer would split Task 3.\n5. must fix: the splitter of Task 3 is wrong\n"),
            [],
            "a nit, a plain sentence and another word ask for nothing"
        );
        assert_eq!(
            split("1. should fix: split Task 3: `src/A.kt` `src/SetupTest.kt`\n2. must fix: split Task 3: `src/A.kt` `The parity test passes.`\n").len(),
            1,
            "a task counts once"
        );
    }

    #[test]
    fn a_split_reads_the_pieces_in_each_way_that_reviewers_quote() {
        let plan = "## Task 1: Base\nIn `Service`, implement `plan(items)` and `write(item)`.\nCreate the shared test server in the assigned file, and the fixtures.\nAcceptance criteria:\n1. The parity test passes.\n";
        for (finding, counts, why) in [
            (
                "\u{201c}In `Service`, implement `plan(items)` and `write(item)`.\u{201d} and \u{201c}Create the shared test server in the assigned file,\u{201d}",
                true,
                "typographic quotes, one with the comma of its clause",
            ),
            ("\"The parity test passes.\" is apart from \"Create the shared test server\"", true, "straight quotes"),
            ("\u{201c}The parity test passes\u{201d} is apart from `Create the shared test server`", true, "one quote of each kind"),
            ("\u{201c}In `Service`, implement `plan(items)` and `write(item)`.\u{201d} is too much", false, "one quoted sentence is one piece, whatever names it holds"),
            ("\u{201c}Small change\u{201d} and \u{201c}a second timebox\u{201d}", false, "quotes that the ticket does not hold"),
            (
                "`In Service, implement plan(items) and write(item)` is apart from `The parity test passes.`",
                true,
                "a quote in code marks of a sentence that has code marks in the ticket",
            ),
        ] {
            let found = crate::report::splits_asked(&format!("1. must fix: split Task 1: {finding}\n"), plan);
            assert_eq!(found[0].refused.is_none(), counts, "{why}: {found:?}");
        }
    }

    #[test]
    fn the_must_fix_findings_of_a_review_are_found_by_number() {
        let review = "## Findings\n\n\
            **1. must fix \u{2014} plan.md:86, plan.md:571 (Task 8 step 2) \u{2014} the auth header form is wrong; the service would record nothing.**\n\
            Plan: \"auth header `Authorization: <api key>`\" and Task 8 sets it.\n\
            - Direction A (breaks C19): the row stays open forever.\n\
            **2. must fix \u{2014} plan.md:72, plan.md:505\u{2013}507 (Data model, Task 7) \u{2014} the session dedup rule fails both directions.**\n\
            3. `should fix` \u{2014} a name is unclear, and a must fix of task 2 depends on it.\n\
            ## Answers to the review questions\n\n\
            4. **Chosen values** \u{2014} (a) **wrong**, finding 1 (must fix): the header.\n\
            ### Finding 5: must-fix \u{2014} the port.\n\
            - 6) [must fix] the tag.\n\
            7. must fix \u{2014} fixed in rev 2.\n\
            8. **must fix (naming) \u{2014} fixed.** Every property carries the column name.\n\
            **9. must fix \u{2014} the fixed-size buffer overflows.**\n\
            **10. must fix \u{2014} the prefixed id is lost.**\n\
            11. must fix \u{2014} an unfixed suffixed name.\n\
            **12. plan.md:186-190 (Task 12, step 4) \u{2014} must fix \u{2014} the header.**\n\
            13. `nit` \u{2014} Task 13 misses a word; the must fix of finding 12 stays.\n\
            **Verdict:** `fix first: 1, 2, 3` (must-fix findings). Findings 4\u{2013}8 should be fixed in the same revision if cheap.\n";
        assert_eq!(must_fix_numbers(review).unwrap(), vec![1, 2, 5, 6, 9, 10, 11, 12]);
        assert!(must_fix_numbers("No must fix.\n1. nit \u{2014} a typo.").unwrap().is_empty());
        assert!(must_fix_numbers("1. should fix: task 7 does two jobs.\n").unwrap().is_empty());
    }

    #[test]
    fn the_findings_of_a_plan_review_with_the_severity_in_code_marks_are_found() {
        let review = "**Findings**\n\n\
            1. `must fix` \u{2014} Task 18 depends only on Task 1 but imports `RiderProfile` from Task 17. Fix: `Depends on: 1, 17`.\n\
            4. `must fix` \u{2014} Task 21 example: \"21 steps, **480 s** total\". The SPEC gives **1080 s**.\n\
            5. `must fix` \u{2014} Task 26: \"`val command: RunnerCommand?` (import `RunnerCommand` from Task 22)\".\n\
            6. `should fix` \u{2014} Task 23 imports an enum that Task 22 does not define.\n\
            12. `nit` \u{2014} Task 13 \"Do not: change `BigData.kt`; touch Tasks 11\u{2013}12 files.\"\n\n\
            **Verdict:** `fix first: 1, 2, 3, 4, 5, 6` (and ideally 7\u{2013}11 before dispatch).\n";
        assert_eq!(must_fix_numbers(review).unwrap(), vec![1, 4, 5]);
    }

    #[test]
    fn a_section_of_must_fixes_gives_its_severity_to_its_items() {
        let fixed = "Status: done\n\n**Must fixes**\n\n1. **fixed** \u{2014} Task 18, line 774: `Depends on: 1, 17.`\n\
            2. **fixed** \u{2014} resolved by the second option the finding offered.\n\n**Should fixes**\n\n6. **fixed** \u{2014} Task 23 line 950.\n\n\
            **Checklist pin (finding 11)**\n\n11. **fixed** \u{2014} Task 1 AC 10.\n\nNothing left on these 11 items.\n";
        assert_eq!(must_fix_numbers(fixed).unwrap(), Vec::<u64>::new());
        assert!(!has_must_fix(fixed));
        let open = "## Must fix\n\n1. Task 3 has no test.\n2. **fixed** \u{2014} the port.\n\n## Should fix\n\n3. A name.\n";
        assert_eq!(must_fix_numbers(open).unwrap(), vec![1]);
    }

    #[test]
    fn a_list_of_the_orchestrator_names_the_must_fix_findings_by_their_number() {
        let reasons = "# Fix tasks for iteration 1 (review round 1)\n\nTurn the findings below into fix tasks.\n\n\
            Must fix:\n- Review finding 1 (dev mode never creates a library; C59). The fix task must also PROVE dev mode at runtime.\n\
            - Review finding 2 (openapi.yaml marks optional query params required; C39), with a test assertion.\n\
            Orchestrator additions:\n- C43 runtime proof: show that a config file is loaded.\n\
            Should fix / nits (cheap, put them in the same small tasks where files match):\n\
            - finding 4 (remove a name from a code comment), finding 5 (set the project version).\n\n\
            Keep tasks small and parallel.\n";
        assert_eq!(must_fix_numbers(reasons).unwrap(), vec![1, 2]);
        assert_eq!(must_fix_numbers("- must fix: finding 3 (the header).\n").unwrap(), vec![3]);
    }

    #[test]
    fn a_must_fix_without_a_number_is_an_error_not_an_empty_list() {
        for review in [
            "- must fix: the header is wrong.\n\nVerdict: fix first\n",
            "1. must fix \u{2014} the port.\n- **must fix** \u{2014} the header.\n",
            "## Must fix\n\n- the header is wrong.\n- the port.\n",
            "**must fix \u{2014} the header is wrong**\n",
            "The header is wrong, a must fix.\n\nVerdict: fix first\n",
            "Verdict: fix first\n\nThe header is wrong.\n",
        ] {
            let error = must_fix_numbers(review).expect_err(review).to_string();
            assert!(error.contains("Number"), "{review}: {error}");
            assert!(has_must_fix(review), "a task review that cannot be read keeps its must fix: {review}");
        }
        for settled in ["Verdict: ship\n\nNo must fix.\n", "## Must fix\n\nnone\n\n## Should fix\n\n- a name.\n", "Must fix: none.\n"] {
            assert_eq!(must_fixes(settled).numbered().unwrap(), Vec::<u64>::new(), "{settled}");
            assert!(!has_must_fix(settled), "{settled}");
        }
    }

    #[test]
    fn a_sentence_that_names_must_fixes_is_no_finding_in_a_review_whose_findings_can_be_read() {
        let merged = "# Plan review round 3 \u{2014} findings\n\nSource: plan-review-3-reviewer.md. Round-2 must fixes are all resolved.\n\n\
            1. should fix: plan-v3.md:333 (Task 14) still does several jobs.\n2. should fix: Task 13 misses one sentence.\n4. nit: Task 14 greps one word.\n";
        let second = "All must fixes of the first review are fixed.\n\n1. should fix \u{2014} a name is unclear.\n\nVerdict: fix first\n";
        let section = "The must fix 2 of round 1 holds no longer.\n\n## Should fix\n\n- a name.\n\nVerdict: fix first\n";
        for review in [merged, second, section] {
            assert_eq!(must_fix_numbers(review).unwrap(), Vec::<u64>::new(), "{review}");
            assert!(!has_must_fix(review), "{review}");
        }
        let open = "Round-2 must fixes are all resolved.\n\n3. must fix: a new one.\n4. should fix: a name.\n";
        assert_eq!(must_fix_numbers(open).unwrap(), vec![3], "a numbered must fix still counts");
    }

    #[test]
    fn a_task_review_keeps_its_must_fix_when_it_says_fixed_early() {
        assert!(has_must_fix("1. must fix \u{2014} the fixed-size buffer overflows."));
        assert!(has_must_fix("must fix: x"));
        assert!(has_must_fix("1. **must fix** - the build breaks."));
        assert!(!has_must_fix("1. **must fix (naming) \u{2014} fixed.**\n2. should fix \u{2014} a name."));
        assert!(!has_must_fix("1. **`must fix` \u{2014} duplicated assertion blocks in the two parse tests: fixed.** The test now holds one helper.\n"));
        assert!(has_must_fix("1. **`must fix` \u{2014} the buffer is not fixed.**\n"));
        assert!(has_must_fix("1. **`must fix` \u{2014} the container name is fixed** and reuse breaks.\n"));
        assert!(!has_must_fix("## Earlier review findings \u{2014} all fixed\n\n1. **OpenAPI response schemas (must fix) \u{2014} fixed.** Both endpoints return pages.\n"));
        let table = "## Round-1 findings \u{2014} state\n\n| # | Finding | State | Evidence |\n|---|---|---|---|\n\
            | 1 | must fix (dropped Task 14 files + header dedup) | **fixed** | `DevServiceTest.kt` restored |\n\
            | 2 | must fix (release `test` job had no ffmpeg) | **fixed** | `release.yml:33-38` |\n";
        assert_eq!(must_fixes(table).numbered().unwrap(), Vec::<u64>::new());
        assert_eq!(must_fix_numbers(&table.replace("| **fixed** | `release", "| open | `release")).unwrap(), vec![2]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn a_blocked_worker_names_the_tasks_that_it_waits_for() {
        let report = "Status: blocked (deliverables written and verified; compilation waits on Task 4's `ResolvedPlayback`)\n\nWaits for: Task 4 (it defines `ResolvedPlayback` in commit 2026a)\n";
        assert_eq!(waits_for(report), vec![4]);
        for (line, tasks) in [
            ("- **Waits for:** Tasks 4 and 6", vec![4, 6]),
            ("Waits for: 3, 5. Task 9 is not needed.", vec![3, 5]),
            ("`Waits for`: task 12 because it writes PlaybackResolver2.kt", vec![12]),
            ("Waits for: none", vec![]),
        ] {
            assert_eq!(waits_for(line), tasks, "{line}");
        }
        assert!(waits_for("Status: blocked\nThe code waits for task 4.").is_empty(), "only the line of its own");
    }

    #[test]
    fn a_report_leaves_nothing_only_if_its_first_not_done_line_clearly_names_no_work() {
        for (value, nothing) in [
            ("none", true),
            ("none.", true),
            ("nothing", true),
            ("Nothing.", true),
            ("-", true),
            ("n/a", true),
            ("N/A.", true),
            ("`none`", true),
            ("**none**.", true),
            ("none, the failures belong to Task 3", true),
            ("none; the failures belong to Task 3.", true),
            ("none: each command of the ticket ran", false),
            ("none, criterion 2 still fails", false),
            ("none (the README is missing)", false),
            ("none; the tests still have to be written", false),
            ("nothing, I ran out of time for criterion 2", false),
            ("none, but Task 3 needs a change of mine", false),
            ("nothing (the cause is in the work of another task)", true),
            ("none (the failures above belong to other tasks)", true),
            ("none (the failures above belong to other tasks).", true),
            ("none within this ticket", true),
            ("nothing within this ticket.", true),
            ("none within this ticket (the rest is in Task 3)", true),
            ("\nnone", true),
            ("\n\n- none.", true),
            ("none. Criterion 2 still fails.", false),
            ("none, the build runs. Criterion 2 still fails.", false),
            ("none (except criterion 2)", false),
            ("none, but criterion 2 fails", false),
            ("none other than criterion 2", false),
            ("none (other than criterion 2)", false),
            ("none of the tests are written", false),
            ("nothing works yet", false),
            ("none:", false),
            ("none \u{2014} criterion 2 fails", false),
            ("criterion 2. The report still adds a repeated refund.", false),
            ("- the second command", false),
            ("\n- the second command", false),
            ("", false),
        ] {
            assert_eq!(nothing_left(&format!("Status: partial\n\nNot done: {value}")), nothing, "{value}");
        }
        assert!(nothing_left("- **Not done:** none\n- **Not checked:** the second database"));
        assert!(!nothing_left("Not done: criterion 2\n\nThe earlier report said:\n> Not done: none"), "a quoted report comes later");
        assert!(!nothing_left("Status: partial\n\nNot done:\nNot checked: none"), "the next line has a label of its own");
        assert!(!nothing_left("Status: not done"), "without the line, work can be left");
    }

    #[test]
    fn the_parsers_read_what_report_sh_reads() {
        assert!(has_status("**Status:** done"));
        assert!(!has_status("All is fine."));
        assert!(!has_status("status: done"));
        assert!(report_done("Status: done"));
        assert!(report_done("## Status: `done`"));
        assert!(report_done("intro\n- status: Done"));
        assert!(!report_done("Status: not done"));
        assert!(!report_done("Status: partial (done: 1-3)"));
        assert!(!report_done("Status: blocked"));
        assert!(!report_done("No status here, but done."));
        assert!(report_blocked("Status: blocked, the schema is missing"));
        assert!(!needs_fix("Verdict: `ship`"));
        assert!(!needs_fix("Verdict: ship (nits only)"));
        assert!(needs_fix("Verdict: `fix first: 1`"));
        assert!(needs_fix("Verdict: do not ship, fix first: 1"));
        assert!(needs_fix("No verdict. Finding 1 (must-fix): the count is wrong."));
        // A second review without a verdict line that reports each earlier finding as fixed, and has only nits left.
        let all_fixed = "## Earlier findings\n\n1. `must fix` weak assertions (`scripts/check.sh:122-132`) \u{2014} **fixed**. The body runs with a stub.\n\
                         2. `must fix` comments with numbers \u{2014} **fixed**. `grep` finds none.\n3. `should fix` hard-coded path: fixed.\n\n## Findings\n\n1. `nit`, `a.sh:3`: a count of raw text.\n";
        assert!(!needs_fix(all_fixed) && !has_must_fix(all_fixed));
        assert!(needs_fix(&all_fixed.replace("comments with numbers \u{2014} **fixed**", "comments with numbers \u{2014} still there")), "one finding stays open");
        assert!(
            needs_fix("1. `must fix`: the fixed header is wrong. It must move.") && has_must_fix("1. `must fix`: the fixed header is wrong. It must move."),
            "fixed as a word of the finding"
        );
        assert!(needs_fix("1. `should fix` the column is fixed-width. Use a list."));
        assert!(!needs_fix("Findings: none."));
        assert!(needs_fix("Verdict: fix first\n\nlater text\nVerdict: not ship"));
        assert_eq!(status_word("**Status:** `done`\n"), "done");
    }

    #[test]
    fn the_result_file_keeps_the_status_and_the_verdict_as_words() {
        let outcome = Outcome { status: Some(Status::Blocked), verdict: Some(Verdict::FixFirst), ..Outcome::default() };
        let text = serde_json::to_string(&outcome).unwrap();
        assert!(text.contains(r#""status":"blocked""#) && text.contains(r#""verdict":"fix first""#), "{text}");
        let old: Outcome = serde_json::from_str(r#"{"status": "Blocked by the schema", "verdict": "ship"}"#).unwrap();
        assert_eq!((old.status, old.verdict), (Some(Status::Blocked), Some(Verdict::Ship)));
        for (word, status) in [("done", Status::Done), ("not done", Status::Partial), ("failed", Status::Failed), ("ok", Status::Other)] {
            assert_eq!(Status::from(word.to_string()), status, "{word}");
        }
    }

    #[test]
    fn a_worker_can_say_that_its_check_is_wrong() {
        let reason = "the check forbids every default, but the poll interval has one by the spec";
        for text in [format!("Status: done\n\nCheck wrong: {reason}"), format!("- **Check wrong:** {reason}"), format!("## check wrong: {reason}")] {
            assert_eq!(check_wrong(&text).as_deref(), Some(reason), "{text}");
        }
        assert_eq!(check_wrong("Status: done\nThe check passed."), None);
        let inside = format!("3. The check passes \u{2014} pass with the corrected command. Check wrong: {reason}");
        assert_eq!(check_wrong(&inside).as_deref(), Some(reason));
        assert_eq!(check_wrong("The check wrong: no, it was right."), None, "only after the end of a sentence inside a line");
        // Other forms of the line, and lines that deny it.
        assert_eq!(check_wrong(&format!("**Check wrong**: {reason}")).as_deref(), Some(reason));
        assert_eq!(check_wrong(&format!("Check Wrong - {reason}")).as_deref(), Some(reason));
        for denial in [
            "No Check wrong: the check is right and my code now passes it.",
            "I followed the rule: write a line `Check wrong: <the reason>` only when sure.",
            "The check passed, so I wrote no `Check wrong:` line.",
            "Check wrong: no.",
        ] {
            assert_eq!(check_wrong(denial), None, "{denial}");
        }
        assert_eq!(check_wrong("Check wrong:"), None, "a reason is needed");
    }

    #[test]
    fn a_verdict_below_a_heading_decides() {
        // A review that lists the findings of the earlier round as fixed, with the verdict below
        // its heading.
        let fixed_round = "Status: done\n\n## Findings of the earlier review\n\n1. **must fix (naming) \u{2014} fixed.** Every property \
                           carries the column name.\n2. **must fix (ID strategy) \u{2014} fixed.**\n\n## Verdict\n\nship\n";
        assert!(!needs_fix(fixed_round));
        let with_reason = "1. **`nit`** \u{2014} quoting.\n\n## Verdict\n\nship\n\nThe one must-fix from the prior round is verifiably fixed.";
        assert!(!needs_fix(with_reason));
        for (text, fix) in [
            ("**Verdict**\n\n`fix first: 2`", true),
            ("### Verdict\n- Ship \u{2014} all findings fixed", false),
            ("Verdict:\n\n**do not ship**, fix 1", true),
            ("## Verdict\n\nThe change looks fine, must fix 1 first.", true),
        ] {
            assert_eq!(needs_fix(text), fix, "{text}");
        }
        assert_eq!(status_word("Status: blocked by the schema"), "blocked by the schema");
    }

    #[test]
    fn a_result_file_is_read() {
        let dir = Folder::new("scratchcrew-outcome");
        let file = dir.join("result.json");
        std::fs::write(&file, r#"{"exit":0,"status":"done","done":true,"verdict":null,"findings":0,"session":"session-1","worktree":"/w","worker":"w-1"}"#).unwrap();
        let outcome = Outcome::read(&file).unwrap();
        assert_eq!((outcome.exit, outcome.done, outcome.session.as_deref(), outcome.verdict, outcome.server), (Some(0), Some(true), Some("session-1"), None, None));
        let server =
            scratchcrew_base::crewhand_outcome::Server { endpoint: "paid".into(), http_status: Some(402), message: "Insufficient credits".into(), retry_after_secs: Some(60) };
        let refused = Outcome::of("", &Worker { role: "senior", exit: 5, session: Some("s-1"), worktree: "/w", worker: "w-2", server: Some(&server), replay: None });
        std::fs::write(&file, serde_json::to_string(&refused).unwrap()).unwrap();
        let read = Outcome::read(&file).unwrap();
        assert_eq!((read.exit, read.server), (Some(5), Some(server)), "the result file keeps what the model server said");
        assert!(Outcome::read(&dir.join("missing.json")).is_none());
    }

    #[test]
    fn the_result_of_a_worker_holds_a_verdict_only_for_a_reviewer_with_a_whole_report() {
        let ended = |role, exit, report: &str| Outcome::of(report, &Worker { role, exit, session: Some(""), worktree: "/w", worker: "w-1", server: None, replay: None });
        let of = |role, report: &str| ended(role, 0, report);
        let review = of("task-reviewer", "Status: done\n\nVerdict: `ship`\n");
        assert_eq!((review.verdict, review.done, review.session), (Some(Verdict::Ship), Some(true), None));
        assert_eq!(of("final-reviewer", "Verdict: fix first: 1").verdict, Some(Verdict::FixFirst));
        assert_eq!((of("task-reviewer", " \n").verdict, of("coder", "Verdict: ship").verdict), (None, None));
        assert_eq!(ended("task-reviewer", 3, "Status: partial\n\nVerdict: ship").verdict, None, "a reviewer that failed");
    }

    #[test]
    fn a_status_that_starts_with_a_handover_is_one_whatever_else_its_line_says() {
        // A line that also holds "done" or "blocked" went to the check and the merge, or to the orchestrator.
        for line in [
            "Status: handover",
            "Status: handover (done: steps 1-2)",
            "Status: handover, blocked by the store",
            "**Status:** hand over",
            "- status: Hand-over, the check fails",
            "status: `handover`",
            "Status: handoff to the senior",
        ] {
            assert_eq!(report_status(line), Some(Status::Handover), "{line}");
            assert!(!report_done(line) && !report_blocked(line), "{line}");
        }
        // A word of the status alone, as the result file of a worker keeps it.
        assert_eq!(Status::from("handover (done: 1)".to_string()), Status::Handover);
        assert_eq!(String::from(Status::Handover), "handover");
        // A line that only mentions a handover later keeps its own status.
        for (line, status) in [
            ("Status: done. The handover notes are below", Status::Done),
            ("Status: blocked, a handover would not help", Status::Blocked),
            ("Status: partial (no handover)", Status::Partial),
            ("Status: done", Status::Done),
        ] {
            assert_eq!(report_status(line), Some(status), "{line}");
        }
        assert_eq!(report_status("no such line, only a handover"), None);
    }
}
