//! The programs that a provider starts: compilers, build tools and decompilers.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use scratchcrew_base::child_text::plain;
use scratchcrew_index::index::source::servers_only;

/// A build can download many archives. The index gives a provider a little longer.
const LONGEST: Duration = Duration::from_secs(1500);

/// The full path of a program on `PATH`.
pub(crate) fn which(name: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let runs = |p: &Path| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    if name.contains('/') {
        return Some(PathBuf::from(name)).filter(|p| runs(p));
    }
    std::env::split_paths(&std::env::var_os("PATH")?).map(|folder| folder.join(name)).find(|p| runs(p))
}

/// What a program prints, started outside the repository. Nothing if it fails.
pub(crate) fn ask(program: &Path, arguments: &[&str], variables: &[(&str, &str)]) -> String {
    let done = Command::new(program).args(arguments).envs(variables.iter().copied()).current_dir("/").stdin(Stdio::null()).output();
    done.ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default()
}

/// Run a program to its end, with a time limit, and give its output.
pub(crate) fn run(command: &mut Command) -> Result<Output> {
    run_within(command, LONGEST)
}

/// Run a program to its end, but not longer than `limit`, and give its output.
pub(crate) fn run_within(command: &mut Command, limit: Duration) -> Result<Output> {
    let name = command.get_program().to_string_lossy().into_owned();
    let mut child = command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().with_context(|| format!("cannot run {name}"))?;
    let (out, errors) = (reader(child.stdout.take()), reader(child.stderr.take()));
    let status = wait_within(&mut child, &name, limit)?;
    Ok(Output { status, stdout: out.join().unwrap_or_default(), stderr: errors.join().unwrap_or_default() })
}

/// Wait for a child, but not longer than `limit`. After that it is killed and reaped, and the wait fails.
pub(super) fn wait_within(child: &mut Child, name: &str, limit: Duration) -> Result<ExitStatus> {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().with_context(|| format!("cannot wait for {name}"))? {
            return Ok(status);
        }
        if start.elapsed() > limit {
            #[expect(clippy::let_underscore_must_use, reason = "the program can have ended between the two calls")]
            let _ = child.kill();
            child.wait().with_context(|| format!("cannot wait for {name}"))?;
            bail!("{name} took longer than {limit:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Both streams must be read while the program runs, else it stops at a full pipe.
pub(super) fn reader(stream: Option<impl std::io::Read + Send + 'static>) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut text = Vec::new();
        if let Some(mut stream) = stream {
            #[expect(clippy::let_underscore_must_use, reason = "what was read before an error is still the output")]
            let _ = stream.read_to_end(&mut text);
        }
        text
    })
}

/// The output of a tool as a text for people. Only the hosts of its addresses stay, before anybody cuts the text: the
/// rest of an address that was cut looks like none.
pub(crate) fn said(output: &[u8]) -> String {
    servers_only(&plain(output)).into_owned()
}

/// The lines of an output that are not empty: errors first, then the rest.
pub(crate) fn lines(output: &Output) -> Vec<String> {
    [&output.stderr, &output.stdout].iter().flat_map(|text| said(text).lines().filter(|l| !l.trim().is_empty()).map(String::from).collect::<Vec<_>>()).collect()
}

/// The reason in the lines of a tool that failed: at most `most` lines from the first one with one of the
/// `marks` that the tool gives its errors. A tool writes warnings before it, and without a mark the
/// last lines stand for the reason.
pub(crate) fn reason(lines: &[String], marks: &[&str], most: usize) -> String {
    let at = lines.iter().position(|line| marks.iter().any(|mark| line.contains(mark))).unwrap_or(lines.len().saturating_sub(most));
    lines.iter().skip(at).take(most).cloned().collect::<Vec<_>>().join("\n")
}

/// The words of a line as a shell splits them, with quotes and backslashes.
pub(crate) fn words(line: &str) -> Vec<String> {
    let (mut words, mut word, mut quote) = (Vec::new(), None::<String>, None);
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        // In double quotes, a backslash before another character stands for itself.
        let escapes = c == '\\' && quote != Some('\'') && (quote.is_none() || chars.peek().is_some_and(|next| "\"\\$`".contains(*next)));
        match quote {
            _ if escapes => word.get_or_insert_default().extend(chars.next()),
            Some(q) if c == q => quote = None,
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            None if c.is_whitespace() => words.extend(word.take()),
            _ => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lines_of_an_output_have_no_login() {
        use std::os::unix::process::ExitStatusExt;
        let output = |errors: &str, text: &str| Output { status: ExitStatus::from_raw(256), stderr: errors.into(), stdout: text.into() };
        let said = lines(&output("no https://user:ZZZ@one.example/a\n\nand ZZZ-free", "git+ssh://ZZZ@two.example/b"));
        assert_eq!(said, ["no https://one.example", "and ZZZ-free", "git+ssh://two.example"]);
    }

    #[test]
    fn quotes_keep_a_word_together() {
        assert_eq!(words("-B '-Dmaven.repo.local=/a b' -q"), ["-B", "-Dmaven.repo.local=/a b", "-q"]);
        assert_eq!(words(r#"-DA=\"x\" "-DB=\"y z\"" a\ b '\n' "\n" '' c\"#), [r#"-DA="x""#, r#"-DB="y z""#, "a b", r"\n", r"\n", "", "c"]);
    }

    #[test]
    fn a_reason_starts_at_the_first_error_and_not_at_the_warnings_before_it() {
        let of = |text: &str, marks: &[&str]| reason(&text.lines().filter(|l| !l.is_empty()).map(String::from).collect::<Vec<_>>(), marks, 4);
        let warnings = "warning: this setting is old\nan old error handling\n".repeat(10);
        let gradle = "FAILURE: Build failed with an exception.\n\n* What went wrong:\nthe property is not set\n\n* Try:\n> Run with --info\n";
        assert_eq!(of(&format!("{warnings}{gradle}"), &["FAILURE:"]), "FAILURE: Build failed with an exception.\n* What went wrong:\nthe property is not set\n* Try:");
        let cmake = "CMake Error at CMakeLists.txt:8 (message):\n  the option is not set\n\n-- Configuring incomplete, errors occurred!\n";
        assert_eq!(of(&format!("{warnings}{cmake}"), &["CMake Error"]), cmake.replace("\n\n", "\n").trim_end());
        let dotnet = "shop.csproj : error NU1101: Unable to find package left.\n  Failed to restore shop.csproj (in 1 s).";
        assert_eq!(of(&format!("{warnings}{dotnet}"), &[": error "]), dotnet);
        assert_eq!(of(&format!("{warnings}a\nb\nc\nthe end"), &["ERROR"]), "a\nb\nc\nthe end", "without a mark, the end counts");
        assert_eq!(of("", &["ERROR"]), "");
    }

    #[test]
    fn the_lines_of_a_tool_have_no_color_codes_and_its_errors_come_first() {
        let done = Output { status: ExitStatus::default(), stdout: b"\x1b[32mout\x1b[0m\n".into(), stderr: b"\n\x1b[1m\x1b[91merror\x1b[0m: no package\n".into() };
        assert_eq!(lines(&done), ["error: no package", "out"]);
    }
}
