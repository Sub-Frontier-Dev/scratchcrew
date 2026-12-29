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
        let last = name.rsplit(['/', ':']).next().unwrap().to_lowercase();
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
        "jvm" => (vec!["io.demo:lib", "io.demo:deep"], Some("io.demo:release")),
        "php" => (vec!["fork/lib", "a/shop"], Some("shop/release")),
        "lua" => (vec!["tool", "absent", "shop"], None),
        "ruby" => (vec!["pay", "deep"], Some("release")),
        "go" => (vec!["a.org/lib", "b.org/fork", "a.org/folder", "a.org/own", "a.org/deep", "a.org/shop"], Some("a.org/release")),
        "c" => (vec!["shop/release"], None),
        other => panic!("the provider {other} needs its names here"),
    }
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
