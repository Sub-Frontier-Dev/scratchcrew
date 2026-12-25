//! Properties of the path rules of a worker: which arguments of a file tool the fence takes as
//! paths, and which paths the view of the sandbox shows. They hold for each shape of a call and
//! for each way to write a path.

use std::path::{Path, PathBuf};

use proptest::prelude::*;
use scratchcrew_sandbox::fence;
use scratchcrew_sandbox::sandbox::View;
use serde_json::{Value, json};

const TEXT_KEYS: [&str; 4] = ["content", "command", "pattern", "old_string"];
const PATH_KEYS: [&str; 4] = ["file_path", "path", "cwd", "to"];
const OTHER_KEYS: [&str; 4] = ["limit", "mode", "items", "note"];
/// The levels around a string from which the fence refuses a call: its own limit of 12, less the level of the arguments.
const MOST_DEPTH: usize = 12;

fn key() -> impl Strategy<Value = &'static str> {
    prop_oneof![proptest::sample::select(&TEXT_KEYS[..]), proptest::sample::select(&PATH_KEYS[..]), proptest::sample::select(&OTHER_KEYS[..])]
}

/// Arguments whose strings name no path and look like none.
fn plain() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![Just(Value::Null), any::<bool>().prop_map(Value::from), any::<u16>().prop_map(Value::from), "[a-z ]{0,8}".prop_map(Value::from)];
    leaf.prop_recursive(3, 24, 4, |inner| {
        prop_oneof![
            proptest::collection::vec(inner.clone(), 0..4).prop_map(Value::from),
            proptest::collection::vec((prop_oneof![proptest::sample::select(&TEXT_KEYS[..]), proptest::sample::select(&OTHER_KEYS[..])], inner), 0..4)
                .prop_map(|fields| Value::Object(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())),
        ]
    })
}

/// One level around a value: a list, or an object that holds it under a key.
#[derive(Debug, Clone)]
enum Level {
    List,
    Field(&'static str),
}

fn levels(most: usize) -> impl Strategy<Value = Vec<Level>> {
    proptest::collection::vec(prop_oneof![Just(Level::List), key().prop_map(Level::Field)], 0..most)
}

/// `value` inside `levels`, the first level innermost, beside the fields of `others`.
fn nested(value: Value, levels: &[Level], top: &str, others: &Value) -> Value {
    let mut value = value;
    for level in levels {
        value = match level {
            Level::List => json!([value]),
            Level::Field(key) => json!({ *key: value }),
        };
    }
    let mut fields = others.as_object().cloned().unwrap_or_default();
    fields.insert(top.to_string(), value);
    Value::Object(fields)
}

/// The key that names what a string is: that of the nearest object around it.
fn naming_key<'a>(levels: &[Level], top: &'a str) -> &'a str {
    levels.iter().find_map(|level| if let Level::Field(key) = level { Some(*key) } else { None }).unwrap_or(top)
}

const HOME: &str = "/hidden/home";
const CWD: &str = "/hidden/home/work";

/// Ways to write a path below /hidden, with the home folder and the work folder there.
fn hidden_path() -> impl Strategy<Value = String> {
    let name = "[a-z]{1,6}";
    prop_oneof![
        name.prop_map(|n| format!("/hidden/{n}")),
        name.prop_map(|n| format!("file:///hidden/{n}")),
        name.prop_map(|n| format!("~/{n}")),
        Just("~".to_string()),
        name.prop_map(|n| format!("./{n}")),
        name.prop_map(|n| format!("../{n}")),
        name.prop_map(|n| format!("{n}/../{n}")),
    ]
}

fn refusal(tool: &str, arguments: &Value, visible: bool) -> Option<String> {
    fence::refusal(tool, arguments, Path::new(CWD), Path::new(HOME), |path| visible && !path.starts_with("/hidden"))
}

proptest! {
    #[test]
    fn a_hidden_path_is_refused_at_each_depth_and_under_each_key_but_one_that_names_a_text(path in hidden_path(), levels in levels(16), top in key(), others in plain()) {
        let arguments = nested(Value::from(path), &levels, top, &others);
        // A text, such as the content of a file, can hold a path that the tool does not open. A
        // call that nests deeper than the fence reads is refused whatever it holds.
        let text = TEXT_KEYS.contains(&naming_key(&levels, top));
        let too_deep = levels.len() >= MOST_DEPTH;
        prop_assert_eq!(refusal("read", &arguments, true).is_some(), !text || too_deep, "{}", arguments);
    }

    #[test]
    fn a_name_without_a_slash_is_a_path_only_under_a_key_that_names_one(name in "[a-z]{1,8}", levels in levels(6), top in key(), others in plain()) {
        let arguments = nested(Value::from(name), &levels, top, &others);
        let named = PATH_KEYS.contains(&naming_key(&levels, top));
        prop_assert_eq!(refusal("read", &arguments, true).is_some(), named, "{}", arguments);
    }

    #[test]
    fn a_call_without_a_path_runs_also_when_nothing_is_visible(arguments in plain(), tool in "(read|write|edit|bash|grep)") {
        prop_assert_eq!(refusal(&tool, &arguments, false), None, "{}", arguments);
    }

    #[test]
    fn a_tool_of_an_mcp_server_is_not_fenced(path in hidden_path(), levels in levels(16), top in key()) {
        let arguments = nested(Value::from(path), &levels, top, &json!({}));
        prop_assert_eq!(refusal("mcp__code__search", &arguments, false), None);
    }
}

/// A home folder with a work tree that the view shows, a folder beside it that it hides, and links
/// from the work tree: to the hidden folder, to a file in it, out of the home folder, and in a loop.
struct Home {
    root: PathBuf,
    view: View,
}

impl Home {
    fn make() -> Home {
        let root = std::env::temp_dir().join(format!("scratchcrew-path-properties-{}", scratchcrew_base::paths::random_hex(6)));
        let home = root.join("home");
        for folder in ["home/work/src", "home/secret/keys", "outside"] {
            std::fs::create_dir_all(root.join(folder)).expect("a folder of the test");
        }
        for file in ["home/work/src/a.rs", "home/secret/keys/id", "outside/o.txt"] {
            std::fs::write(root.join(file), "x").expect("a file of the test");
        }
        let link = |target: &str, name: &str| std::os::unix::fs::symlink(root.join(target), home.join("work").join(name)).expect("a link of the test");
        link("home/secret", "to-secret");
        link("home/secret/keys/id", "to-file");
        link("outside", "to-outside");
        link("home/work/loop", "loop");
        link("home/work", "back");
        let view = View { hidden: vec![home.clone()], readable: vec![home.join("work")], ..View::default() };
        Home { root, view }
    }
}

/// A path as a worker can write it: parts of the test folders, links, `..` and `.`.
fn written_path() -> impl Strategy<Value = Vec<&'static str>> {
    let part = proptest::sample::select(&["work", "secret", "keys", "id", "src", "a.rs", "to-secret", "to-file", "to-outside", "back", "loop", "..", ".", "new"][..]);
    proptest::collection::vec(part, 0..9)
}

#[test]
fn the_view_shows_a_path_exactly_if_the_place_that_the_kernel_opens_is_shown() {
    let made = Home::make();
    let home = made.root.join("home");
    let (real_home, real_work) = (std::fs::canonicalize(&home).expect("the home folder"), std::fs::canonicalize(home.join("work")).expect("the work tree"));
    proptest!(|(parts in written_path())| {
        let path = parts.iter().fold(home.clone(), |path, part| path.join(part));
        let visible = made.view.visible(&path);
        // For a path that exists, the kernel says where it leads.
        if let Ok(real) = std::fs::canonicalize(&path) {
            prop_assert_eq!(visible, !real.starts_with(&real_home) || real.starts_with(&real_work), "{} leads to {}", path.display(), real.display());
        }
        // A path through the loop of links has no end, so it is hidden.
        let before_loop: Vec<&&str> = parts.iter().take_while(|part| **part != "loop").collect();
        let reaches_loop = before_loop.len() < parts.len() && std::fs::canonicalize(before_loop.iter().fold(home.clone(), |path, part| path.join(part))).is_ok_and(|at| at == real_work);
        prop_assert!(!(reaches_loop && visible), "{} goes through a loop of links", path.display());
    });
    std::fs::remove_dir_all(&made.root).expect("the folder of the test goes away");
}
