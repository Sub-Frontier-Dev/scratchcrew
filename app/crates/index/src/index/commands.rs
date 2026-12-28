//! What a call of a worker says about the code index: the names that a compiler does not know, the
//! library that a command reads by hand, and whether a call uses the index. This module is the one home of
//! these patterns. The notes, the refusal of a read by hand and the counts of lookups use them.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

/// Compiler messages that name something unknown. The group is the name.
static UNKNOWN: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"[Uu]nresolved reference:? '?([A-Za-z_]\w*)",
        r"symbol:\s+(?:class|interface|method|variable)\s+([A-Za-z_]\w*)",
        r"cannot find (?:type|value|function|struct|trait|macro|derive macro)\b[^`\n]*`(?:\w+::)*([A-Za-z_]\w*)",
        r"unresolved imports? `(?:\w+::)*([A-Za-z_]\w*)",
        r"Cannot find name '([A-Za-z_]\w*)'",
        r"has no exported member (?:named )?'([A-Za-z_]\w*)'",
        r"cannot import name '([A-Za-z_]\w*)'",
        r"\bundefined: (?:\w+\.)?([A-Za-z_]\w*)",
        r"type or namespace name '([A-Za-z_]\w*)' (?:could not be found|does not exist in the namespace)",
        r"The name '([A-Za-z_]\w*)' does not exist in the current context",
        r"does not contain a definition for '([A-Za-z_]\w*)'",
        r#"(?:[Cc]lass|[Ii]nterface|[Tt]rait|[Ee]num) "?\\?(?:\w+\\)*([A-Za-z_]\w*)"? not found"#,
        r"uninitialized constant (?:\w+::)*([A-Za-z_]\w*)",
        // GCC writes its quotes in the character set of the shell. Clang always writes '.
        r"['‘](?:\w+::)*([A-Za-z_]\w*)['’](?: in namespace ['‘][\w:]+['’])? (?:does not name a|was not declared in this scope|has not been declared|undeclared\b)",
        r"has no member named ['‘]([A-Za-z_]\w*)['’]",
        r"(?:unknown type name|undeclared identifier|no (?:member|type|template) named|implicit declaration of function|undeclared function) ['‘]([A-Za-z_]\w*)['’]",
    ]
    .iter()
    .map(|p| Regex::new(p).expect("a valid pattern"))
    .collect()
});
/// A file of a package that Composer installed. Projects in other languages have a folder `vendor` too, so
/// only a path to PHP code or to the sources of a package counts. The programs in `vendor/bin` do not match.
const COMPOSER_PACKAGE: &str = r"\bvendor/([a-z0-9][a-z0-9_-]*/[a-z0-9][a-z0-9_.-]*)/(?:src\b|[^|;&\s]*\.php\b)";
static BY_HAND: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"(^|[\s;&|(])(javap|jadx|cfr|procyon|fernflower|krakatau|ilspycmd|ilspy|ildasm|monodis|dotpeek|uncompyle6|decompyle3|pycdc|wasm2wat|objdump)\b",
        r"\bstrings\s[^|;&]*\.(class|jar|dll|exe|so|dylib|node|pyc|wasm)\b",
        r"\b(unzip|jar\s+[tx]\w*|7z|bsdtar|tar)\s[^|;&]*\.(jar|aar|war|nupkg|whl|egg|crate|gem|vsix|rock)\b",
        r"(node_modules|\.gradle/caches|\.m2/repository|\.cargo/registry|go/pkg/mod|site-packages|\.nuget/packages)",
        // Not the search path of Lua, which has a `?` for the name of the module.
        r"(lua_modules|\.luarocks)/(share/lua/|lib/luarocks/rocks-)[\d.]+/\w",
        // The cache of Gradle by its own layout, also under a home of Gradle that is not ~/.gradle.
        r"caches/modules-2/files-2\.1",
        COMPOSER_PACKAGE,
        // A gem in a gem folder of RubyGems or Bundler, which many places can hold.
        r"/gems/[A-Za-z_][\w.-]*-\d",
        // A compiler call names these folders too, so only a program that reads counts.
        r"(^|[\s;&|(])(cat|head|tail|less|sed|awk|grep|egrep|rg|ag|ack|find|ls)\s[^|;&]*(/usr/(local/)?include\b|\b_deps/[\w.+-]+-src\b)",
    ]
    .iter()
    .map(|p| Regex::new(p).expect("a valid pattern"))
    .collect()
});
static USES_SCRATCHCREW: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(^|[\s;&|(])scratchcrew\s+(find|lookup|artifacts|index)\b").expect("a valid pattern"));
/// The tools of the graph program, as the web server of scratchcrew serves them.
const GRAPH: [&str; 8] = ["search_graph", "query_graph", "trace_path", "get_code_snippet", "get_graph_schema", "get_architecture", "search_code", "index_status"];

pub fn command_of(arguments: &Value) -> String {
    match arguments {
        Value::String(text) => text.clone(),
        other @ (Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_)) => {
            other["command"].as_str().map_or_else(|| other.to_string(), str::to_string)
        }
    }
}

pub fn reads_by_hand(command: &str) -> bool {
    BY_HAND.iter().any(|p| p.is_match(command))
}

/// The name of a tool of the web server of scratchcrew, as crewhand names the tools of that MCP server, or
/// None for any other tool.
pub fn mcp_tool(tool: &str) -> Option<&str> {
    tool.strip_prefix("mcp__web__")
}

/// The call uses the code index. `command` is the command of a bash call, else empty.
pub fn uses_index(tool: &str, command: &str) -> bool {
    mcp_tool(tool).is_some_and(|t| GRAPH.contains(&t) || t.starts_with("code_")) || (tool == "bash" && USES_SCRATCHCREW.is_match(command))
}

/// The names that a compiler does not know. Only types count, whose names start with a capital
/// letter in most languages: a name in small letters is a function or a common word.
pub fn unknown_names(text: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for pattern in UNKNOWN.iter() {
        for found in pattern.captures_iter(text) {
            let name = found[1].to_string();
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names.into_iter().filter(|n| n.len() > 2 && n.starts_with(|c: char| c.is_ascii_uppercase())).collect()
}

fn searched_pattern(words: &[&str]) -> Option<String> {
    static OPTION_WITH_VALUE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(-[tgABCmf]|--(type|glob|include|exclude|max-count|file|context|after-context|before-context))$").expect("a valid pattern"));
    let clean = |w: &str| w.trim_matches(|c| c == '\'' || c == '"').to_string();
    for (at, first) in words.iter().enumerate() {
        let tool = first.rsplit('/').next().unwrap_or("");
        if ["grep", "egrep", "rg", "ag", "ack"].contains(&tool) {
            let mut next = at + 1;
            while let Some(word) = words.get(next).copied().filter(|word| !word.chars().all(|c| ";&|".contains(c))) {
                if word == "-e" || word == "--regexp" {
                    return Some(clean(words.get(next + 1).unwrap_or(&"")));
                }
                next += if OPTION_WITH_VALUE.is_match(word) { 2 } else { 1 };
                if !word.starts_with('-') {
                    return Some(clean(word));
                }
            }
        } else if tool == "find"
            && let Some(name) = words.iter().skip(at + 1).position(|w| *w == "-name" || *w == "-iname")
        {
            let raw = clean(words.get(at + 2 + name).unwrap_or(&""));
            return Some(match raw.rsplit_once('.') {
                Some((stem, ext)) if ext.chars().all(|c| c.is_alphanumeric() || c == '_') => stem.to_string(),
                _ => raw,
            });
        }
    }
    None
}

/// The word that a grep or find of a command searches for, if it can be a name. In
/// "class Foo" the name is Foo: a word with a capital letter comes first.
pub fn searched_name(command: &str) -> Option<String> {
    static WORDS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"'[^']*'|"[^"]*"|[^\s;&|]+|[;&|]+"#).expect("a valid pattern"));
    static MARKS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\[bwsdWSD]|[\\^$.*+?()\[\]{}|]").expect("a valid pattern"));
    let words: Vec<&str> = WORDS.find_iter(command).map(|m| m.as_str()).collect();
    let pattern = searched_pattern(&words)?;
    let spaced = MARKS.replace_all(&pattern, " ");
    let names: Vec<&str> = spaced
        .split_whitespace()
        .filter(|w| w.len() >= 3 && w.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && w.chars().all(|c| c.is_alphanumeric() || c == '_'))
        .collect();
    names.iter().find(|w| w.starts_with(|c: char| c.is_ascii_uppercase())).or(names.first()).map(|w| w.to_string())
}

/// The names of the jar archives that a command names. The regex crate has no lookaround, so each
/// run of name characters is read by hand: a run after a `*`, or one that starts with no letter,
/// holds no name, and the name ends at the first `.jar` that no word character or `-` follows.
fn jar_names(command: &str) -> Vec<String> {
    let chars: Vec<char> = command.chars().collect();
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let in_run = |c: char| word(c) || matches!(c, '.' | '+' | '-');
    let mut names = Vec::new();
    let mut at = 0;
    while let Some(&first) = chars.get(at) {
        if !in_run(first) {
            at += 1;
            continue;
        }
        let start = at;
        at += chars.iter().skip(at).take_while(|c| in_run(**c)).count();
        let after_star = start.checked_sub(1).and_then(|before| chars.get(before)) == Some(&'*');
        if after_star || !first.is_ascii_alphabetic() {
            continue;
        }
        let end = (start + 5..=at).find(|&e| chars.get(e - 4..e) == Some(&['.', 'j', 'a', 'r']) && chars.get(e).is_none_or(|&c| !word(c) && c != '-'));
        if let Some(end) = end {
            let name: String = chars.iter().take(end - 4).skip(start).collect();
            names.push(name.strip_suffix("-sources").filter(|n| !n.is_empty()).map_or(name.clone(), str::to_string));
        }
    }
    names
}

/// The libraries that a command reads by hand: from archive names, without their versions, and
/// from folders of downloaded dependencies, in the form that `scratchcrew index --library` takes, each
/// with the provider of its kind of file. Only that provider may answer for the name: a jar names
/// no npm package, though a name such as "qc" is one in several registries. The regex crate has
/// no lookaround, so a group that must not follow a name character is a consumed character.
pub fn archives(command: &str) -> Vec<(&'static str, String)> {
    type Name = fn(&regex::Captures) -> String;
    static VERSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"-\d[\w.+-]*$").expect("a valid pattern"));
    static BANG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"!([a-z])").expect("a valid pattern"));
    static PLACES: LazyLock<Vec<(Regex, &'static str, Name)>> = LazyLock::new(|| {
        let places: [(&str, &str, Name); 16] = [
            (r"(?:^|[^\w.-])([A-Za-z][\w-]*?)-(\d+\.\d+\.\d+[\w.+-]*)\.crate\b", "rust", |m| format!("{}@{}", &m[1], &m[2])),
            (r"(?:^|[^\w.-])([A-Za-z][\w.]*?)-(\d[\w.+!]*)-[\w.-]+\.whl\b", "python", |m| format!("{}=={}", &m[1], &m[2])),
            (r"(?:^|[^\w.-])([A-Za-z][\w.-]*?)\.(\d+\.\d+\.\d+[\w-]*)\.nupkg\b", "dotnet", |m| format!("{}@{}", &m[1], &m[2])),
            (r"\.m2/repository/((?:[\w-]+/)+?)([\w.-]+)/(\d[\w.+-]*)/", "jvm", |m| format!("{}:{}:{}", m[1].trim_end_matches('/').replace('/', "."), &m[2], &m[3])),
            (r"files-2\.1/([\w.-]+)/([\w.-]+)/(\d[\w.+-]*)", "jvm", |m| format!("{}:{}:{}", &m[1], &m[2], &m[3])),
            (r"node_modules/((?:@[\w.-]+/)?[\w.-]+)", "node", |m| m[1].to_string()),
            (r"\.cargo/registry/src/[^/\s]+/([A-Za-z][\w-]*?)-(\d+\.\d+\.\d+[\w.+-]*)", "rust", |m| format!("{}@{}", &m[1], &m[2])),
            (r#"go/pkg/mod/([^@\s'"]+)@(v[\w.+-]+)"#, "go", |m| format!("{}@{}", BANG.replace_all(&m[1], |c: &regex::Captures| c[1].to_uppercase()), &m[2])),
            (r"\.nuget/packages/([\w.-]+)/(\d[\w.+-]*)", "dotnet", |m| format!("{}@{}", &m[1], &m[2])),
            (r"site-packages/([A-Za-z_]\w*)", "python", |m| m[1].to_string()),
            (COMPOSER_PACKAGE, "php", |m| m[1].to_string()),
            (r"(?:^|[^\w.-])([A-Za-z][\w.-]*?)-(\w[\w.]*-\d+)\.[\w-]+\.rock\b", "lua", |m| format!("{}@{}", &m[1], &m[2])),
            (r"lib/luarocks/rocks-[\d.]+/([\w.-]+)/(\w[\w.]*-\d+)", "lua", |m| format!("{}@{}", &m[1], &m[2])),
            // A gem for one platform has the platform after its version.
            (r"(?:^|[^\w.-])([A-Za-z_][\w.-]*?)-(\d+(?:\.\w+)+)(?:-[\w.-]+)?\.gem\b", "ruby", |m| format!("{}@{}", &m[1], &m[2])),
            (r"/gems/([A-Za-z_][\w.-]*?)-(\d+(?:\.\w+)+)(?:-[\w.-]+)?(?:[^\w.-]|$)", "ruby", |m| format!("{}@{}", &m[1], &m[2])),
            (r"\b_deps/([\w.+-]+)-src\b", "c", |m| m[1].to_string()),
        ];
        places.into_iter().map(|(p, provider, f)| (Regex::new(p).expect("a valid pattern"), provider, f)).collect()
    });
    let mut found: Vec<(&'static str, String)> = Vec::new();
    let mut add = |provider: &'static str, name: String| {
        if !found.iter().any(|(p, n)| *p == provider && *n == name) {
            found.push((provider, name));
        }
    };
    for name in jar_names(command) {
        add("jvm", VERSION.replace(&name, "").into_owned());
    }
    for (pattern, provider, name) in PLACES.iter() {
        for hit in pattern.captures_iter(command) {
            if ![".bin", ".pnpm", ".cache"].contains(&&hit[1]) {
                add(provider, name(&hit));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_a_compiler_does_not_know() {
        let text = "e: Unresolved reference: UserRepo\nerror[E0412]: cannot find type `Config` in this scope\nUnresolved reference: get\nCannot find name 'Widget'.\nundefined: pkg.Handler";
        assert_eq!(unknown_names(text), ["UserRepo", "Config", "Widget", "Handler"]);
        assert_eq!(unknown_names("Unresolved reference: get\nUnresolved reference 'then'\nUnresolved reference: QuarkusTest"), ["QuarkusTest"]);
        assert_eq!(unknown_names("app.rb:3:in '<main>': uninitialized constant Rack::Buildr (NameError)\nuninitialized constant Shop"), ["Buildr", "Shop"]);
        let csharp = "Program.cs(3,7): error CS0246: The type or namespace name 'CsvReader' could not be found (are you missing a using directive or an assembly reference?)\n\
                      Program.cs(4,7): error CS0234: The type or namespace name 'Retry' does not exist in the namespace 'Polly' (are you missing an assembly reference?)\n\
                      Program.cs(9,9): error CS0103: The name 'Log' does not exist in the current context\n\
                      Program.cs(12,18): error CS1061: 'ResiliencePipelineBuilder' does not contain a definition for 'AddRetry' and no accessible extension method 'AddRetry' accepting a first argument could be found";
        assert_eq!(unknown_names(csharp), ["CsvReader", "Retry", "Log", "AddRetry"]);
        let php = "PHP Fatal error:  Uncaught Error: Class \"Monolog\\Handler\\StreamHandler\" not found in /w/a.php:3\n\
                   Error: Interface \"LoggerInterface\" not found\n\
                   Instantiated class App\\Mailer not found.";
        assert_eq!(unknown_names(php), ["StreamHandler", "LoggerInterface", "Mailer"]);
    }

    #[test]
    fn gcc_and_clang_name_what_they_do_not_know_in_each_character_set() {
        let gcc = "e.cpp:4:1: error: ‘Foo’ does not name a type\n\
                   e.cpp:5:6: error: ‘Optional’ in namespace ‘std’ does not name a template type\n\
                   e.cpp:6:13: error: 'Bar' was not declared in this scope\n\
                   e.cpp:6:31: error: ‘struct Order’ has no member named ‘Total’\n\
                   e.cpp:6:49: error: ‘shop::Baz’ has not been declared\n\
                   f.c:1:1: error: unknown type name ‘Row’\n\
                   f.c:2:34: error: implicit declaration of function ‘Quux’ [-Wimplicit-function-declaration]\n\
                   f.c:2:50: error: ‘Nope’ undeclared (first use in this function)\n\
                   f.c:2:24: error: storage size of ‘Known’ isn’t known";
        assert_eq!(unknown_names(gcc), ["Foo", "Optional", "Bar", "Baz", "Nope", "Total", "Row", "Quux"]);
        let clang = "e.cpp:4:1: error: unknown type name 'Foo'\n\
                     e.cpp:5:6: error: no template named 'Optional' in namespace 'std'\n\
                     e.cpp:6:31: error: no member named 'Total' in 'Order'\n\
                     e.cpp:6:111: error: use of undeclared identifier 'Missing'; did you mean 'Known'?\n\
                     f.c:2:34: error: call to undeclared function 'Quux'; ISO C99 and later do not support implicit function declarations";
        assert_eq!(unknown_names(clang), ["Foo", "Optional", "Total", "Missing", "Quux"]);
    }

    #[test]
    fn a_compiler_call_with_the_folders_of_the_system_reads_nothing_by_hand() {
        for command in
            ["grep -rn EVP_Digest /usr/include/openssl", "cd /w && cat build/_deps/fmt-src/include/fmt/core.h", "find /usr/include -name zlib.h", "ls /usr/local/include/"]
        {
            assert!(reads_by_hand(command), "{command}");
        }
        for command in ["g++ -I/usr/include/glib-2.0 -c a.cpp", "cmake --build build && ls build", "cat src/a.cpp; g++ -I build/_deps/fmt-src/include a.cpp", "ls /usr/lib"] {
            assert!(!reads_by_hand(command), "{command}");
        }
        assert_eq!(archives("head build/_deps/json-src/a.hpp"), [("c", "json".to_string())]);
    }

    /// A header does not say which library it belongs to, so the note about the library must not name one.
    #[test]
    fn a_header_of_the_system_names_no_library() {
        for command in
            ["cat /usr/include/zlib.h", "grep x /usr/include/x86_64-linux-gnu/curl/curl.h", "ls /usr/include/linux", "head /usr/include/sys/epoll.h", "ls /usr/include/c++/14/"]
        {
            assert!(reads_by_hand(command) && archives(command).is_empty(), "{command}");
        }
    }

    #[test]
    fn commands_that_read_a_library_by_hand() {
        assert!(reads_by_hand("javap -c Foo.class"));
        assert!(reads_by_hand("grep -r Foo ~/.gradle/caches/modules-2"));
        for command in [
            "javap -p -c qgp/io/quarkus/gradle/QuarkusPlugin.class",
            "cd /tmp && strings oapi2/io/x/SmallRyeOpenApiProcessor.class | grep -i store",
            "unzip -l lib/quarkus-core-3.40.2.jar",
            "jar tf foo.jar",
            "ilspycmd Newtonsoft.Json.dll",
            "grep -r useState node_modules/react/",
            "find ~/.gradle/caches -name \"*.jar\"",
            "ls ~/.cargo/registry/src/",
            "tar -xzf serde-1.0.0.crate",
            "cat /tmp/gradle-home/caches/modules-2/files-2.1/io.quarkus/quarkus-core/4.0.2/ab12/quarkus-core-4.0.2.pom",
            "find \"$GRADLE_USER_HOME/caches/modules-2/files-2.1\" -name '*.jar'",
            "ls /srv/build-home/caches/modules-2/files-2.1/org.example/",
            "cat vendor/monolog/monolog/README.md vendor/monolog/monolog/lib/Logger.php",
            "grep -rn 'function push' ./vendor/laravel/framework/src/Illuminate",
            "unzip luasocket-3.1.0-1.src.rock",
            "grep -rn request lua_modules/share/lua/5.4/socket",
            "cat ~/.luarocks/share/lua/5.1/pl/init.lua",
            "cat lua_modules/lib/luarocks/rocks-5.4/luasocket/3.1.0-1/luasocket-3.1.0-1.rockspec",
            "grep -rn call ~/.rbenv/versions/3.4.1/lib/ruby/gems/3.4.0/gems/rack-3.1.8/lib",
        ] {
            assert!(reads_by_hand(command), "{command}");
        }
        for command in [
            "./gradlew build",
            "git diff HEAD~1",
            "grep -rn TODO src/",
            "ls build/libs",
            "cargo test",
            "npm test",
            "vendor/bin/phpunit tests/LoggerTest.php",
            "php vendor/composer/autoload_real.php",
            "ls vendor/zlib/contrib/minizip",
            "LUA_PATH='lua_modules/share/lua/5.4/?.lua' lua main.lua",
            "lua_modules/bin/busted",
            "~/.luarocks/bin/busted",
        ] {
            assert!(!reads_by_hand(command), "{command}");
        }
        assert_eq!(searched_name("cd x && grep -e \"class Foo\" -r .venv/lib/python3.12/site-packages").as_deref(), Some("Foo"));
        assert_eq!(searched_name("rg -i --type java SmallRyeOpenApi ~/.m2/repository").as_deref(), Some("SmallRyeOpenApi"));
        assert_eq!(searched_name("find ~/.gradle/caches -name \"OpenApiFilter*.java\"").as_deref(), Some("OpenApiFilter"));
        assert_eq!(searched_name("ls ~/.cargo/registry/src/"), None);
        assert_eq!(searched_name("grep -rn 'class QuarkusTest' ~/.m2/repository").as_deref(), Some("QuarkusTest"));
        assert_eq!(searched_name("find node_modules -name Widget.d.ts").as_deref(), Some("Widget"));
        assert_eq!(searched_name("rg -t kt UserRepo src").as_deref(), Some("UserRepo"));
        assert_eq!(searched_name("ls -la"), None);
        assert!(uses_index("bash", "scratchcrew find Foo") && uses_index("mcp__web__get_code_snippet", "") && uses_index("mcp__web__code_lookup", ""));
        assert!(!uses_index("mcp__web__list_projects", "") && !uses_index("mcp__web__web_fetch", "") && !uses_index("read", "scratchcrew find Foo"));
    }

    #[test]
    fn archive_names_of_each_ecosystem() {
        let cases: [(&str, &[&str]); 29] = [
            ("ls ~/.m2/repository/io/quarkus/quarkus-core/3.15.1/", &["io.quarkus:quarkus-core:3.15.1"]),
            ("grep -rn safe_load .venv/lib/python3.12/site-packages/yaml/", &["yaml"]),
            ("unzip -l ~/.m2/repository/io/quarkus/quarkus-core/3.40.2/quarkus-core-3.40.2.jar", &["quarkus-core", "io.quarkus:quarkus-core:3.40.2"]),
            ("jar tf build/libs/foo-sources.jar && javap -cp quarkus-arc-3.40.2.jar Foo", &["foo", "quarkus-arc"]),
            ("find ~/.gradle/caches/modules-2/files-2.1/org.testcontainers/testcontainers/2.0.5 -name \"*.jar\"", &["org.testcontainers:testcontainers:2.0.5"]),
            ("tar xzf serde-1.0.200.crate", &["serde@1.0.200"]),
            ("unzip requests-2.32.3-py3-none-any.whl", &["requests==2.32.3"]),
            ("unzip Newtonsoft.Json.13.0.3.nupkg", &["Newtonsoft.Json@13.0.3"]),
            ("grep -r Widget node_modules/@scope/pkg/dist node_modules/.bin/x node_modules/react/index.js", &["@scope/pkg", "react"]),
            ("ls ~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/tokio-1.54.1/src", &["tokio@1.54.1"]),
            ("cat ~/go/pkg/mod/github.com/!burnt!sushi/toml@v1.3.2/decode.go", &["github.com/BurntSushi/toml@v1.3.2"]),
            ("ls ~/.nuget/packages/newtonsoft.json/13.0.3/lib", &["newtonsoft.json@13.0.3"]),
            ("grep -rn Session /usr/lib/python3/site-packages/requests/sessions.py", &["requests"]),
            ("ls build/*.jar; echo x.jar-y; cp a.jar b", &["a"]),
            ("unzip lua-cjson-2.1.0.10-1.src.rock luafilesystem-1.8.0-1.linux-x86_64.rock", &["lua-cjson@2.1.0.10-1", "luafilesystem@1.8.0-1"]),
            ("ls lua_modules/lib/luarocks/rocks-5.4/penlight/1.15.0-1/doc ~/.luarocks/lib/luarocks/rocks-5.1/busted/scm-1", &["penlight@1.15.0-1", "busted@scm-1"]),
            ("ls lua_modules/lib/luarocks/rocks-5.4/", &[]),
            ("./gradlew build", &[]),
            ("javap -cp foo-1.0.jar:bar-2.0.jar Baz", &["foo", "bar"]),
            ("unzip -l a.jar b.jar", &["a", "b"]),
            ("ls x.jar-y.jar", &["x.jar-y"]),
            ("ls *x.jar 1a.jar a.jar.b", &["a"]),
            ("sed -n 1,9p vendor/monolog/monolog/lib/Logger.php; ls vendor/symfony/http-kernel/src", &["monolog/monolog", "symfony/http-kernel"]),
            ("vendor/bin/phpunit tests/LoggerTest.php; cat vendor/github.com/x/y/src/a.go", &[]),
            ("tar xf rspec-core-3.13.2.gem && tar xf nokogiri-1.16.0-x86_64-linux-gnu.gem", &["rspec-core@3.13.2", "nokogiri@1.16.0"]),
            ("grep -rn call ~/.rbenv/versions/3.4.1/lib/ruby/gems/3.4.0/gems/rack-3.1.8/lib", &["rack@3.1.8"]),
            ("ls 'vendor/bundle/ruby/3.4.0/gems/nokogiri-1.16.0-x86_64-linux-gnu' /x/gems/rails-8.0.0.rc1", &["nokogiri@1.16.0", "rails@8.0.0.rc1"]),
            ("ls vendor/bundle/ruby/3.4.0/bundler/gems/pay-0123456789ab/lib", &[]),
            ("ls /usr/local/lib/ruby/gems/3.4.0", &[]),
        ];
        for (command, expected) in cases {
            let expected: &[&str] = expected;
            let names: Vec<String> = archives(command).into_iter().map(|(_, name)| name).collect();
            assert_eq!(names, expected, "{command}");
        }
        // Each name goes only to the provider of its kind of file: a jar that a worker named "qc"
        // is no package of npm, PyPI or crates.io of that name.
        let providers = |command: &str| archives(command).into_iter().map(|(p, _)| p).collect::<Vec<_>>();
        assert_eq!(providers("curl -o qc.jar https://x/quarkus-core-4.0.2.jar && unzip -l qc.jar"), ["jvm", "jvm"]);
        assert_eq!(providers("tar xzf serde-1.0.200.crate; unzip requests-2.32.3-py3-none-any.whl"), ["rust", "python"]);
        assert_eq!(providers("tar xf rack-3.1.8.gem; ls /x/gems/rake-13.2.1/lib"), ["ruby", "ruby"]);
        assert_eq!(providers("ls node_modules/react ~/go/pkg/mod/a/b@v1.0.0 ~/.nuget/packages/x/1.0.0"), ["node", "go", "dotnet"]);
        assert_eq!(providers("unzip say-1.4.1-3.src.rock"), ["lua"]);
    }
}
