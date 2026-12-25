//! The `.gitignore` of a project, made from the templates of
//! [github/gitignore](https://github.com/github/gitignore). The harness keeps a copy of them in
//! `worker/gitignore`, so that a worker in its sandbox needs no download. scratchcrew knows no language:
//! the caller names the templates, and scratchcrew only joins them. The file `global` in that folder
//! names the templates of editors and systems that every project gets.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

pub fn folder(worker_dir: &Path) -> PathBuf {
    worker_dir.join("gitignore")
}

/// The name of each template, such as `Kotlin`, `Global/Vim` or `community/JavaScript/Vue`.
pub fn names(dir: &Path) -> Result<Vec<String>> {
    let mut found = Vec::new();
    collect(dir, dir, &mut found)?;
    found.sort_by_key(|n| (n.contains('/'), n.to_lowercase()));
    Ok(found)
}

fn collect(root: &Path, dir: &Path, found: &mut Vec<String>) -> Result<()> {
    for entry in std::fs::read_dir(dir).with_context(|| format!("cannot read the templates in {}", dir.display()))? {
        let path = entry?.path();
        if path.is_dir() {
            collect(root, &path, found)?;
        } else if let Some(name) = path.strip_prefix(root).ok().and_then(|p| p.to_str()).and_then(|p| p.strip_suffix(".gitignore")) {
            found.push(name.to_string());
        }
    }
    Ok(())
}

fn find(all: &[String], wanted: &str) -> Result<String> {
    let wanted = wanted.trim().trim_end_matches(".gitignore");
    let last = |n: &str| n.rsplit('/').next().unwrap_or(n).to_lowercase();
    if let Some(full) = all.iter().find(|n| n.eq_ignore_ascii_case(wanted)) {
        return Ok(full.clone());
    }
    let matches: Vec<&String> = all.iter().filter(|n| last(n) == wanted.to_lowercase()).collect();
    match matches.as_slice() {
        [one] => Ok((*one).clone()),
        [] => {
            let near: Vec<&str> = all.iter().filter(|n| last(n).contains(&wanted.to_lowercase())).map(String::as_str).take(8).collect();
            let hint = if near.is_empty() { "scratchcrew gitignore --list names all templates".to_string() } else { format!("close names: {}", near.join(", ")) };
            bail!("no template {wanted}: {hint}")
        }
        many => bail!("{wanted} names several templates: {}", many.iter().map(|n| n.as_str()).collect::<Vec<_>>().join(", ")),
    }
}

/// The `.gitignore` of the templates `wanted`, in their order, then those of the file `global` unless
/// `global` is false. A later template can take back a rule of an earlier one with a line that
/// starts with `!`, so the order matters.
pub fn compose(dir: &Path, wanted: &[String], global: bool) -> Result<String> {
    let all = names(dir)?;
    let globals = if global { std::fs::read_to_string(dir.join("global")).with_context(|| format!("cannot read {}", dir.join("global").display()))? } else { String::new() };
    let mut chosen: Vec<String> = Vec::new();
    for name in wanted.iter().map(String::as_str).chain(globals.lines().map(str::trim).filter(|l| !l.is_empty())) {
        let full = find(&all, name)?;
        if !chosen.contains(&full) {
            chosen.push(full);
        }
    }
    let commit = std::fs::read_to_string(dir.join("COMMIT")).unwrap_or_default();
    let mut out = format!("# From the templates of github/gitignore at {} (CC0): {}.\n# The rules of this project go at the end.\n", commit.trim(), chosen.join(", "));
    for name in &chosen {
        let text = std::fs::read_to_string(dir.join(format!("{name}.gitignore"))).with_context(|| format!("cannot read the template {name}"))?;
        out += &format!("\n# --- {name} ---\n{}\n", text.trim_end());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shipped() -> PathBuf {
        folder(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker"))
    }

    #[test]
    fn templates_are_found_by_name_in_any_case_and_keep_their_order() {
        let dir = shipped();
        let all = names(&dir).unwrap();
        assert!(all.len() > 300, "{}", all.len());
        assert_eq!(find(&all, "kotlin").unwrap(), "Kotlin");
        assert_eq!(find(&all, "vim").unwrap(), "Global/Vim");
        assert_eq!(find(&all, "Global/macOS.gitignore").unwrap(), "Global/macOS");
        assert!(find(&all, "Kotlinn").unwrap_err().to_string().contains("no template Kotlinn"));
        let text = compose(&dir, &["Kotlin".into(), "Gradle".into()], true).unwrap();
        let (kotlin, gradle, vim) = (text.find("# --- Kotlin ---").unwrap(), text.find("# --- Gradle ---").unwrap(), text.find("# --- Global/Vim ---").unwrap());
        assert!(kotlin < gradle && gradle < vim, "the named templates come first, in their order");
        // The Gradle template takes back the wrapper jar that the Kotlin template ignores.
        assert!(text.get(kotlin..gradle).unwrap().contains("*.jar") && text.get(gradle..).unwrap().contains("!gradle-wrapper.jar"));
        assert!(text.contains(".kotlin/"));
        let plain = compose(&dir, &["Rust".into()], false).unwrap();
        assert!(!plain.contains("# --- Global/"), "{plain}");
        assert_eq!(compose(&dir, &["Linux".into(), "Global/Linux".into()], false).unwrap().matches("# --- Global/Linux ---").count(), 1);
    }
}
