//! The programs that a provider starts: compilers, build tools and decompilers.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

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

/// The lines of an output that are not empty: errors first, then the rest.
pub(crate) fn lines(output: &Output) -> Vec<String> {
    [&output.stderr, &output.stdout].iter().flat_map(|text| String::from_utf8_lossy(text).lines().filter(|l| !l.trim().is_empty()).map(String::from).collect::<Vec<_>>()).collect()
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
    fn quotes_keep_a_word_together() {
        assert_eq!(words("-B '-Dmaven.repo.local=/a b' -q"), ["-B", "-Dmaven.repo.local=/a b", "-q"]);
        assert_eq!(words(r#"-DA=\"x\" "-DB=\"y z\"" a\ b '\n' "\n" '' c\"#), [r#"-DA="x""#, r#"-DB="y z""#, "a b", r"\n", r"\n", "", "c"]);
    }
}
