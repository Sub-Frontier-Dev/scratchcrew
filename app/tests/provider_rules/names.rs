//! The name of a library that is not known to be public goes to no public registry. A server that takes the place
//! of each registry writes down what a provider asks for.

use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex};

use super::beds::{Bed, REGISTRIES, beds};

/// The address of the server, and the paths of the calls since the last look.
struct Registry {
    address: String,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Registry {
    /// It knows the public names of rubygems.org and of luarocks.org, and else it has nothing.
    fn new() -> Registry {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let paths = asked.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut lines = std::io::BufReader::new(&stream).lines().map_while(Result::ok);
                let path = lines.next().and_then(|line| line.split(' ').nth(1).map(String::from)).unwrap_or_default();
                lines.find(|line| line.is_empty());
                let (status, body) = match path.as_str() {
                    "/names" => ("200 OK", "---\nrelease\n"),
                    "/manifest.json" | "/manifest-5.4.json" => ("200 OK", r#"{"repository": {"unused": {"9.9.9-1": []}}}"#),
                    _ => ("404 Not Found", ""),
                };
                paths.lock().unwrap().push(path);
                write!(&stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        Registry { address, asked }
    }

    fn take_the_place_of_all(&self, bed: Bed) -> Bed {
        REGISTRIES.into_iter().chain(["GOPROXY"]).fold(bed, |bed, variable| bed.with(variable, &self.address))
    }

    /// The calls since the last look that name the library.
    fn learned(&self, name: &str) -> Vec<String> {
        let last = name.rsplit(['/', ':', '.']).next().unwrap().to_lowercase();
        assert!(last.chars().all(|c| c.is_ascii_alphanumeric()), "no word of a path can be {last}");
        let calls = std::mem::take(&mut *self.asked.lock().unwrap());
        calls.into_iter().filter(|path| path.to_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).any(|word| word == last)).collect()
    }
}

/// The names of a project that must stay on this computer, and one that a proof shows to be public.
fn names(provider: &str, bed: &Bed) -> (Vec<&'static str>, Option<&'static str>) {
    match provider {
        "node" if bed.tree.join("pnpm-lock.yaml").is_file() => (vec!["lib", "deep"], Some("release")),
        "node" => (vec!["lib", "absent"], Some("release")),
        "python" => (vec!["lib", "deep", "absent"], Some("release")),
        "rust" => (vec!["lib", "deep", "app"], Some("release")),
        "dotnet" => (vec!["Lib", "App"], Some("Release")),
        "jvm" => (vec!["io.demo:lib", "io.demo:deep", "io.demo:compiled"], Some("io.demo:release")),
        "php" => (vec!["fork/lib", "a/shop"], Some("shop/release")),
        "lua" => (vec!["tool", "absent", "shop"], None),
        "ruby" => (vec!["pay", "deep"], Some("release")),
        "go" => (vec!["a.org/lib", "b.org/fork", "a.org/folder", "a.org/own", "a.org/deep", "a.org/shop"], Some("a.org/release")),
        "c" => (vec!["shop/release"], None),
        other => panic!("the provider {other} needs its names here"),
    }
}

/// A project with the build files of each language, before any build, and the private names in them.
fn mixed() -> (Bed, Vec<&'static str>) {
    let bed = Bed::new("none", str::to_string);
    let files = [
        ("package.json", r#"{"name": "ownnode", "dependencies": {"corpnode": "1"}}"#),
        ("requirements.txt", "corppython\n"),
        ("Cargo.toml", "[package]\nname = \"ownrust\"\nversion = \"0.1.0\"\n[dependencies]\ncorprust = \"1\"\n"),
        ("src/main.rs", "fn main() {}\n"),
        (
            "app.csproj",
            r#"<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup><TargetFramework>net9.0</TargetFramework></PropertyGroup><ItemGroup><PackageReference Include="Corp.Corpdotnet" Version="1.0.0" /></ItemGroup></Project>"#,
        ),
        ("settings.gradle", ""),
        ("build.gradle", "plugins { id 'java' }\ndependencies { implementation 'corp.jvm:corpjvm:1.0' }\n"),
        ("composer.json", r#"{"name": "own/ownphp", "require": {"corp/corpphp": "1.0"}}"#),
        ("app-1.0-1.rockspec", "package = \"ownlua\"\nversion = \"1.0-1\"\ndependencies = { \"corplua\" }\n"),
        ("Gemfile", "source 'https://rubygems.org'\ngem 'corpruby'\n"),
        ("go.mod", "module corp.example/owngo\n\ngo 1.23\n\nrequire corp.example/corpgo v1.0.0\n"),
        ("main.go", "package main\n"),
        ("src/main.cpp", "int main() {}\n"),
        ("CMakeLists.txt", "project(owncmake)\nFetchContent_Declare(corpcmake GIT_REPOSITORY https://git.example/team/corpfetch.git)\nfind_package(corpfound)\n"),
        ("meson.build", "project('ownmeson', 'cpp')\ndependency('corpmeson')\n"),
        ("subprojects/corpwrap.wrap", "[provide]\n"),
        ("xmake.lua", "add_requires(\"corpxmake 1.0\")\n"),
        ("conanfile.txt", "[requires]\ncorpconan/1.0\n[tool_requires]\ncorptool/1.0\n"),
        ("vcpkg.json", r#"{"name": "ownvcpkg", "dependencies": ["corpvcpkg", {"name": "corpport"}]}"#),
    ];
    for (path, text) in files {
        bed.tree.file(path, text);
    }
    let of_c = ["owncmake", "corpcmake", "corpfetch", "corpfound", "ownmeson", "corpmeson", "corpwrap", "corpxmake", "corpconan", "corptool", "ownvcpkg", "corpvcpkg", "corpport"];
    let of_others = [
        "ownnode",
        "corpnode",
        "corppython",
        "ownrust",
        "corprust",
        "Corp.Corpdotnet",
        "corp.jvm:corpjvm",
        "own/ownphp",
        "corp/corpphp",
        "ownlua",
        "corplua",
        "corpruby",
        "corp.example/owngo",
        "corp.example/corpgo",
    ];
    (bed, of_c.into_iter().chain(of_others).collect())
}

#[test]
fn no_registry_learns_a_name_in_the_build_files_of_another_language() {
    let registry = Registry::new();
    let (bed, private) = mixed();
    let bed = registry.take_the_place_of_all(bed);
    let mut learned = Vec::new();
    for name in private {
        let answer = bed.ask_index(name);
        assert!(!answer.is_empty(), "{name}");
        learned.extend(registry.learned(name).into_iter().map(|path| format!("{name}: {path}")));
    }
    assert_eq!(learned, Vec::<String>::new());
    let answer = bed.ask_index("unused");
    assert!(registry.learned("unused").len() > 1, "the registries hear of a name that no file has: {answer}");
}

#[test]
fn no_public_registry_learns_a_name_that_is_not_known_to_be_public() {
    let registry = Registry::new();
    for (provider, bed) in beds() {
        let bed = registry.take_the_place_of_all(bed);
        let (private, public) = names(provider, &bed);
        for name in &private {
            for call in [&["resolve", name][..], &["resolve", name, "9.9.9"], &["origin", name], &["origin", name, "9.9.9"], &["list"], &["related"], &["origins"]] {
                let answer = bed.call(provider, call);
                assert_eq!(registry.learned(name), Vec::<String>::new(), "{provider} {call:?}: {answer:?}");
            }
        }
        // The rule holds back no name without a reason.
        let unused = if provider == "jvm" { "io.demo:unused" } else { "a.org/unused" };
        let unused = if ["node", "python", "rust", "dotnet", "lua", "ruby"].contains(&provider) { "unused" } else { unused };
        for name in public.into_iter().chain((provider != "c").then_some(unused)) {
            let answer = bed.call(provider, &["resolve", name, "9.9.9"]);
            assert!(!registry.learned(name).is_empty(), "{provider} {name}: {answer:?}");
        }
    }
}
