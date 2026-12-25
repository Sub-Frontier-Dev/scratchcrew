//! The paths of a call of a file tool of a worker, for the fence. The file tools run outside the
//! sandbox of the commands, so each path that a call names must be visible in the sandbox view.
//! This module owns the rule of which arguments are paths, and the decision of the fence for a
//! whole call. It fails closed: a string counts as a path unless its key names a text, and a call
//! nested too deep is refused.

use std::path::{Path, PathBuf};

use serde_json::Value;

/// Keys whose strings are text, such as the content of a file or a search pattern, not paths.
const TEXT_KEYS: [&str; 16] = [
    "content",
    "old_string",
    "new_string",
    "command",
    "description",
    "pattern",
    "query",
    "question",
    "text",
    "justification",
    "prompt",
    "include",
    "exclude",
    "sandbox_permissions",
    "regex",
    "replacement",
];

/// The deepest nesting of arguments that the fence reads. A deeper call is refused.
const MOST_DEPTH: usize = 12;

/// Keys whose strings are paths, also when they do not look like one.
fn path_key(key: &str) -> bool {
    let key = key.to_lowercase();
    ["path", "paths", "file", "files", "filename", "dir", "directory", "folder", "cwd", "workdir", "root", "dest", "destination", "target", "source", "src", "location", "uri"]
        .iter()
        .any(|end| key.ends_with(end))
        || key == "to"
        || key == "from"
}

fn looks_like_path(text: &str) -> bool {
    text.starts_with(['/', '~']) || text.starts_with("./") || text.starts_with("../") || text.starts_with("file://") || text.contains("/../")
}

/// A path as the tool reads it: `~` is the home folder, `file://` is dropped, and a relative path
/// starts in `cwd`.
fn full(path: &str, cwd: &Path, home: &Path) -> PathBuf {
    let path = path.strip_prefix("file://").unwrap_or(path);
    let named = if path == "~" {
        home.to_path_buf()
    } else if let Some(rest) = path.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(path)
    };
    if named.is_absolute() { named } else { cwd.join(named) }
}

fn collect(value: &Value, key: Option<&str>, depth: usize, found: &mut Vec<String>) -> Result<(), String> {
    if depth > MOST_DEPTH {
        return Err(format!("The call nests its arguments deeper than {MOST_DEPTH} levels, so the harness cannot check its paths."));
    }
    match value {
        Value::String(text) if !text.is_empty() => {
            let text_key = key.is_some_and(|k| TEXT_KEYS.contains(&k));
            if key.is_some_and(path_key) || (!text_key && looks_like_path(text)) {
                found.push(text.clone());
            }
        }
        // A list holds what its key names, such as paths: [...].
        Value::Array(items) => {
            for item in items {
                collect(item, key, depth + 1, found)?;
            }
        }
        Value::Object(map) => {
            for (name, item) in map {
                collect(item, Some(name), depth + 1, found)?;
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
    Ok(())
}

/// Why a call of `tool` must not run, or None if it may run. The tools of MCP servers are not
/// fenced: scratchcrew serve, which serves them, keeps each tool to the projects of the task.
pub fn refusal(tool: &str, arguments: &Value, cwd: &Path, home: &Path, visible: impl Fn(&Path) -> bool) -> Option<String> {
    if tool.starts_with("mcp__") {
        return None;
    }
    match paths_of(tool, arguments, cwd, home) {
        Err(reason) => Some(reason),
        Ok(paths) => paths
            .iter()
            .find(|p| !visible(p))
            .map(|hidden| format!("The path {} is outside the folders of this task, so the harness does not open it. Work in your work tree.", hidden.display())),
    }
}

pub fn paths_of(tool: &str, arguments: &Value, cwd: &Path, home: &Path) -> Result<Vec<PathBuf>, String> {
    let mut found = Vec::new();
    collect(arguments, None, 0, &mut found)?;
    if tool == "glob"
        && let Some(pattern) = arguments.get("pattern").and_then(Value::as_str).filter(|p| p.starts_with(['/', '~']))
    {
        // The fixed start of a pattern such as /home/x/.ssh/* is a folder that the tool reads.
        found.push(pattern.split(['*', '?', '[', '{']).next().filter(|s| !s.is_empty()).unwrap_or("/").to_string());
    }
    if tool == "apply_patch"
        && let Some(input) = arguments.get("input").and_then(Value::as_str)
    {
        for line in input.lines() {
            for head in ["*** Add File: ", "*** Update File: ", "*** Delete File: ", "*** Move to: "] {
                if let Some(path) = line.strip_prefix(head) {
                    found.push(path.trim().to_string());
                }
            }
        }
    }
    Ok(found.iter().map(|p| full(p, cwd, home)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn paths(tool: &str, arguments: Value) -> Vec<String> {
        paths_of(tool, &arguments, Path::new("/w"), Path::new("/h")).unwrap().iter().map(|p| p.display().to_string()).collect()
    }

    #[test]
    fn the_paths_of_the_file_tools() {
        assert_eq!(paths("read", json!({"file_path": "src/a.kt"})), ["/w/src/a.kt"]);
        assert_eq!(paths("read", json!({"file_path": "~/.ssh/id"})), ["/h/.ssh/id"]);
        assert_eq!(paths("grep", json!({"pattern": "x", "path": "/h/other"})), ["/h/other"]);
        assert!(paths("grep", json!({"pattern": "/h/x", "include": "*.kt"})).is_empty(), "a pattern is no path");
        assert_eq!(paths("glob", json!({"pattern": "/h/.ssh/*"})), ["/h/.ssh/"]);
        assert!(paths("glob", json!({"pattern": "**/*.kt"})).is_empty());
        let patch = "*** Begin Patch\n*** Update File: src/a.kt\n*** Move to: /h/.bashrc\n@@\n-a\n+b\n*** End Patch";
        assert_eq!(paths("apply_patch", json!({"input": patch})), ["/w/src/a.kt", "/h/.bashrc"]);
        assert_eq!(paths("edit", json!({"file_path": "a.kt", "old_string": "/h/.ssh/id", "new_string": "x"})), ["/w/a.kt"], "the text to replace is no path");
        assert!(paths("bash", json!({"command": "cat /h/.ssh/id", "description": "read"})).is_empty(), "a command runs in the sandbox");
    }

    #[test]
    fn a_call_runs_only_if_each_of_its_paths_is_visible() {
        let visible = |p: &Path| p.starts_with("/w");
        let refused = |tool: &str, arguments: Value| refusal(tool, &arguments, Path::new("/w"), Path::new("/h"), visible);
        assert_eq!(refused("read", json!({"file_path": "src/a.kt"})), None);
        let hidden = refused("read", json!({"paths": ["src/a.kt", "~/.ssh/id"]})).unwrap();
        assert!(hidden.contains("/h/.ssh/id") && hidden.contains("outside the folders"), "{hidden}");
        assert!(refused("x", json!({"a": {"b": {"c": {"d": {"e": {"f": {"g": {"h": {"i": {"j": {"k": {"l": {"m": "/w"}}}}}}}}}}}}})).is_some(), "too deep");
        assert_eq!(refused("mcp__web__get_code_snippet", json!({"path": "/h/.ssh/id"})), None, "scratchcrew serve checks its own tools");
        assert!(refused("mcp_web", json!({"path": "/h/x"})).is_some(), "only the prefix of MCP tools passes");
    }

    #[test]
    fn the_fence_fails_closed_for_unknown_keys_and_deep_calls() {
        // Keys that no tool of the harness uses, in the forms of other tools.
        assert_eq!(paths("x", json!({"files": [{"path": "src/a.kt"}, {"path": "~/.ssh/id"}]})), ["/w/src/a.kt", "/h/.ssh/id"]);
        assert_eq!(paths("x", json!({"from": "a.txt", "to": "/h/.bashrc"})), ["/w/a.txt", "/h/.bashrc"]);
        assert_eq!(paths("x", json!({"location": "/h/.ssh"})), ["/h/.ssh"]);
        assert_eq!(paths("x", json!({"options": {"deep": {"target_file": "/etc/shadow"}}})), ["/etc/shadow"]);
        assert_eq!(paths("x", json!({"dirs": ["/h/a"], "sources": ["/h/b"], "targets": ["/h/c"]})), ["/h/a", "/h/b", "/h/c"]);
        assert_eq!(paths("x", json!({"uri": "file:///h/.ssh/id_ed25519"})), ["/h/.ssh/id_ed25519"]);
        assert_eq!(paths("x", json!({"input": "/h/.scratchcrew/token"})), ["/h/.scratchcrew/token"], "any key that does not name a text");
        assert_eq!(paths("x", json!({"name": "src/../../h/x"})), ["/w/src/../../h/x"]);
        assert!(paths("x", json!({"name": "a name", "count": 3})).is_empty());
        let mut deep = json!({"path": "/h/.ssh/id"});
        for _ in 0..13 {
            deep = json!({"inner": deep});
        }
        assert!(paths_of("x", &deep, Path::new("/w"), Path::new("/h")).is_err(), "too deep to read is refused");
    }
}
