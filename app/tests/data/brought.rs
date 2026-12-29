//! A repository whose libraries bring others, with a made-up provider and graph program.

use std::sync::Arc;

use scratchcrew_index::index::provider::Providers;
use scratchcrew_index::index::{Catalog, Indexer};
use scratchcrew_testing::Folder;
use serde_json::{Value, json};

/// It prints the file `list` or `related` beside it. For each owner in its call it prints the file `used-NAME`
/// in place of `related`. It waits with that while there is a file `slow`, and with the list of a build while there is
/// a file `building`. It reads the folder `user` beside `answers`, which it does not find when it runs for workers. The
/// key of a `fetch` is a file, or JSON with the file as its `archive`.
const PROVIDER: &str = r#"#!/bin/sh
here=$(dirname "$0")/../answers
case "$1" in
list)
  while [ -n "$SCRATCHCREW_BUILD_IN" ] && [ -e "$here/building" ]; do sleep 0.05; done
  cat "$here/list" ;;
related)
  shift 2
  while [ -e "$here/slow" ]; do sleep 0.05; done
  [ $# = 0 ] && exec cat "$here/related"
  for owner in "$@"; do
    name=$(printf '%s' "$owner" | sed 's/.*"name":"\([^"]*\)".*/\1/')
    [ ! -e "$here/used-$name" ] || cat "$here/used-$name"
  done ;;
caches) (cd "$here/../user" 2>/dev/null && [ -z "$SCRATCHCREW_TMP" ] && pwd) ;;
fetch) [ -z "$SCRATCHCREW_TMP" ] && cp "$(printf '%s' "$2" | sed 's/^{"archive":"\(.*\)"}$/\1/')" "$3/" ;;
esac
"#;

/// The sentences of a catalog, as the project ships them.
pub(crate) fn texts() -> scratchcrew_base::prompts::Parts {
    scratchcrew_base::prompts::Parts::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../worker"), Catalog::TEXTS).unwrap()
}

pub(crate) struct Bed {
    pub(crate) repo: Folder,
    pub(crate) home: Folder,
    pub(crate) indexer: Arc<Indexer>,
}

impl Bed {
    pub(crate) fn new() -> Bed {
        // SAFETY: every test sets the same value, and no test reads it in another thread before.
        unsafe { std::env::set_var("SCRATCHCREW_INDEX_MEMORY_MB", "0") };
        let (repo, home) = (Folder::new("scratchcrew-brought"), Folder::new("scratchcrew-brought"));
        std::fs::create_dir(repo.join(".git")).unwrap();
        for folder in ["providers", "graph", "answers"] {
            std::fs::create_dir_all(home.join(folder)).unwrap();
        }
        home.program("providers/x", PROVIDER);
        home.file("answers/related", "");
        let graph = home.program("graph/program", include_str!("graph.py"));
        let providers = Providers { built_in: Vec::new(), folders: vec![home.join("providers")] };
        let indexer = Arc::new(Indexer { providers, ..Indexer::plain(graph, home.join("cache")) });
        Bed { repo, home, indexer }
    }

    /// A library whose only file has this text.
    pub(crate) fn library(&self, name: &str, text: &str, more: Value) -> Value {
        let file = self.home.file(&format!("cache/shared/fixtures/{name}/code.x"), text);
        let mut library = json!({"ecosystem": "x", "name": name, "version": "1", "source": file.parent().unwrap()});
        library.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        library
    }

    pub(crate) fn answer(&self, call: &str, libraries: &[Value]) {
        self.home.file(&format!("answers/{call}"), &libraries.iter().map(|library| format!("{library}\n")).collect::<String>());
    }
}
