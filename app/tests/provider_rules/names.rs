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
        let last = name.rsplit(|c: char| !c.is_ascii_alphanumeric()).next().unwrap().to_lowercase();
        assert!(!last.is_empty(), "no word of a path can be the end of {name}");
        let calls = std::mem::take(&mut *self.asked.lock().unwrap());
        calls.into_iter().filter(|path| path.to_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).any(|word| word == last)).collect()
    }
}

/// The names of a project that must stay on this computer, and one that a proof shows to be public.
fn names(provider: &str, bed: &Bed) -> (Vec<&'static str>, Option<&'static str>) {
    match provider {
        "node" if bed.tree.join("pnpm-lock.yaml").is_file() => (vec!["lib", "deep"], Some("release")),
        "node" => (vec!["lib", "absent", "alias"], Some("release")),
        "python" => (vec!["lib", "deep", "absent"], Some("release")),
        "rust" => (vec!["lib", "deep", "app"], Some("release")),
        "dotnet" => (vec!["Lib", "App"], Some("Release")),
        "jvm" => (vec!["io.demo:lib", "io.demo:deep", "io.demo:compiled"], Some("io.demo:release")),
        "php" => (vec!["fork/lib", "a/shop"], Some("shop/release")),
        "lua" => (vec!["tool", "absent", "shop"], None),
        "ruby" => (vec!["pay", "deep"], Some("release")),
        "go" => {
            (vec!["a.org/lib", "b.org/fork", "a.org/folder", "a.org/own", "a.org/deep", "a.org/shop", "a.org/replaced", "b.org/secret", "b.org/secret/v2"], Some("a.org/release"))
        }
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

/// For each provider a private name in each kind of file that can hold one, also in forms that no provider reads.
const FILES: [(&str, &str, &str, &str); 94] = [
    ("node", "package.json", r#"{"name": "top", "overrides": {"corp-override": "1"}, "dependencies": {"ui": "npm:@acme/alias@1.0.0"}}"#, "@acme/alias"),
    ("node", "web/package.json", r#"{"dependencies": {"corp-comma": "1",}}"#, "corp-comma"),
    ("node", "merge/package.json", "<<<<<<< ours\n{\"dependencies\": {\"corp-marks\": \"1\"}}\n=======\n", "corp-marks"),
    ("node", "package-lock.json", r#"{"packages": {"node_modules/ui": {"name": "@acme/target", "version": "1.0.0"}}}"#, "@acme/target"),
    ("node", "web/package-lock.json", r#"{"packages": {"node_modules/@acme/weblock": {"version": "1.0.0"}}}"#, "@acme/weblock"),
    ("node", "old/npm-shrinkwrap.json", r#"{"dependencies": {"corp-shrink": {"version": "1.0.0"}}}"#, "corp-shrink"),
    ("node", "one/yarn.lock", "x@npm:@acme/yarnalias@1:\n  version \"1.0.0\"\n", "@acme/yarnalias"),
    ("node", "two/yarn.lock", "\"corp-berry@npm:^1\":\n  version: 1.0.0\n", "corp-berry"),
    ("node", "web/pnpm-lock.yaml", "packages:\n\n  '@acme/pnpmlock@1.0.0':\n    resolution: {}\n", "@acme/pnpmlock"),
    ("node", "pnpm-workspace.yaml", "catalog:\n  corp-catalog: 1.0.0\n", "corp-catalog"),
    ("node", "web/bun.lock", r#"{"packages": {"corp-bun": ["corp-bun@1.0.0", "https://npm.example/corp-bun.tgz", {}, ""],},}"#, "corp-bun"),
    ("node", "old/bun.lockb", "\0\u{1}corp-binary\0", "corp-binary"),
    ("node", ".npmrc", "@scoped:registry=https://npm.example/\n", "@scoped/anything"),
    ("node", ".yarnrc.yml", "npmScopes:\n  yarnscope:\n    npmRegistryServer: https://npm.example\n", "@yarnscope/thing"),
    ("node", "package.yaml", "dependencies:\n  corp-yaml: '1'\n", "corp-yaml"),
    ("node", "package.json5", "{dependencies: {'corp-json5': '1'}}\n", "corp-json5"),
    ("node", "deno.json", r#"{"imports": {"x": "npm:corp-deno@1"}}"#, "corp-deno"),
    ("node", "tool/deno.jsonc", "{\"imports\": {\"x\": \"npm:@corp/jsonc@^1\"}} // text\n", "@corp/jsonc"),
    ("node", "deno.lock", r#"{"version": "4", "npm": {"corp-denolock@1.0.0": {}}}"#, "corp-denolock"),
    ("python", "requirements.txt", "-r base.txt\n-rmore/deep.txt\nacme--dashes==1.0\n", "acme-dashes"),
    ("python", "base.txt", "corp-named\n", "corp-named"),
    ("python", "more/deep.txt", "-c ../limits.txt\ncorp-deeper\n", "corp-deeper"),
    ("python", "limits.txt", "corp-limit<2\n", "corp-limit"),
    ("python", "requirements/base.txt", "corp-folder\n", "corp-folder"),
    ("python", "dev-requirements.in", "corp-source\n", "corp-source"),
    ("python", "constraints.txt", "acme-.mixed==1\n", "acme_mixed"),
    (
        "python",
        "pyproject.toml",
        "[build-system]\nrequires = ['corp-backend']\n[tool.poetry.group.dev.dependencies]\ncorp-group = '1'\n[tool.uv]\ndev-dependencies = ['corp-uvdev']\n[tool.pdm.dev-dependencies]\ntest = ['corp-pdmdev']\n[tool.hatch.envs.default]\ndependencies = ['corp-hatch']\n",
        "corp-backend",
    ),
    ("python", "", "", "corp-group"),
    ("python", "", "", "corp-uvdev"),
    ("python", "", "", "corp-pdmdev"),
    ("python", "", "", "corp-hatch"),
    ("python", "merge/pyproject.toml", "<<<<<<< ours\n[project]\ndependencies = ['corp-pymarks']\n", "corp-pymarks"),
    ("python", "setup.py", "setup(install_requires=['corp-setup>=1'])\n", "corp-setup"),
    ("python", "setup.cfg", "[options]\ninstall_requires =\n    corp-cfg\n", "corp-cfg"),
    ("python", "poetry.lock", "[[package]]\nname = \"corp-poetry\"\nversion = \"1.0\"\n", "corp-poetry"),
    ("python", "uv.lock", "[[package]]\nname = \"corp-uvlock\"\nversion = \"1.0\"\n", "corp-uvlock"),
    ("python", "pdm.lock", "[[package]]\nname = \"corp-pdmlock\"\nversion = \"1.0\"\n", "corp-pdmlock"),
    ("python", "pylock.toml", "[[packages]]\nname = \"corp-pylock\"\n", "corp-pylock"),
    ("python", "Pipfile", "[packages]\ncorp-pipfile = \"*\"\n", "corp-pipfile"),
    ("python", "Pipfile.lock", r#"{"default": {"corp-piplock": {"version": "==1.0"}}}"#, "corp-piplock"),
    ("python", "pixi.toml", "[pypi-dependencies]\ncorp-pixi = '*'\n", "corp-pixi"),
    ("python", "pixi.lock", "packages:\n- pypi: https://files.example/corp_pixilock-1.0-py3-none-any.whl\n  name: corp-pixilock\n", "corp-pixilock"),
    ("python", "conda-lock.yml", "package:\n- name: corp-condalock\n  manager: pip\n", "corp-condalock"),
    ("python", "requirements/more/y.txt", "corp-below\n", "corp-below"),
    ("python", "requirements/base.pip", "corp-pip\n", "corp-pip"),
    ("python", "environment.yml", "dependencies:\n  - pip:\n    - corp-conda\n", "corp-conda"),
    (
        "rust",
        "Cargo.toml",
        "[package]\nname = \"top\"\nversion = \"0.1.0\"\n[target.'cfg(unix)'.build-dependencies]\nx = { package = \"corp-renamed\", version = \"1\" }\n",
        "corp-renamed",
    ),
    ("rust", "merge/Cargo.toml", "<<<<<<< ours\n[dependencies]\nacme-plain = \"1\"\n", "acme-plain"),
    ("rust", "tool/Cargo.lock", "[[package]]\nname = \"corp-locked\"\nversion = \"1.0.0\"\n", "corp-locked"),
    ("rust", ".cargo/config.toml", "[patch.crates-io]\ncorp-patched = { path = \"x\" }\n", "corp-patched"),
    ("dotnet", "app/app.csproj", "<Project><ItemGroup><PackageReference Update=\"Corp.Updated\" Version=\"1\" /></ItemGroup></Project>", "Corp.Updated"),
    ("dotnet", "app/lib.fsproj", "<Project><PackageReference Include='Corp.Fsharp' /></Project>", "Corp.Fsharp"),
    ("dotnet", "app/lib.vbproj", "<Project><PackageReference Include='Corp.Basic' /></Project>", "Corp.Basic"),
    ("dotnet", "Directory.Packages.props", "<Project><ItemGroup><GlobalPackageReference Include=\"Corp.Global\" Version=\"1\" /></ItemGroup></Project>", "Corp.Global"),
    ("dotnet", "Directory.Build.targets", "<Project><PackageReference Include=\"Corp.Targets\" /></Project>", "Corp.Targets"),
    ("dotnet", "eng/Shared.props", "<Project><PackageReference Include=\"Corp.Shared\" /></Project>", "Corp.Shared"),
    ("dotnet", "app/packages.lock.json", r#"{"version": 1, "dependencies": {"net9.0": {"Corp.Netlock": {"type": "Transitive", "resolved": "1.0.0"}}}}"#, "Corp.Netlock"),
    ("dotnet", "inc/Corp.Importer.csproj", "<Project><Import Project=\"own.inc\" /></Project>", "Corp.Importer"),
    ("dotnet", "inc/own.inc", "<Project><ItemGroup><PackageReference Include=\"Corp.Imported\" Version=\"1\" /></ItemGroup></Project>", "Corp.Imported"),
    ("dotnet", "Corp.Stem/Corp.Filename.csproj", "<Project />", "Corp.Filename"),
    ("jvm", "build.gradle.kts", "dependencies { implementation(\"corp.acme\", \"threeparts\", \"1.0\") }\n", "corp.acme:threeparts"),
    ("jvm", "build.gradle", "dependencies { api group: 'corp.acme', name: 'mapform', version: '1' }\n", "corp.acme:mapform"),
    ("jvm", "settings.gradle", "include ':billing'\n", "corp.acme:billing"),
    ("jvm", "gradle/libs.versions.toml", "[libraries]\nx = { module = \"corp.acme:catalog\", version = \"1\" }\n", "corp.acme:catalog"),
    ("jvm", "gradle.lockfile", "corp.acme:gradlelock:1.0=compileClasspath\n", "corp.acme:gradlelock"),
    ("jvm", "buildSrc/src/main/kotlin/deps/Deps.kt", "object Deps { const val X = \"corp.acme:kotlinconst:1.0\" }\n", "corp.acme:kotlinconst"),
    ("jvm", "build-logic/src/main/java/Rule.java", "class Rule { String x = \"corp.acme:javaconst:1.0\"; }\n", "corp.acme:javaconst"),
    ("jvm", "pom.xml", "<project><dependencies><dependency><groupId>corp.acme</groupId><artifactId>mavendep</artifactId></dependency>", "corp.acme:mavendep"),
    ("php", "composer.json", r#"{"name": "own/top", "suggest": {"corp/suggested": "for more"}}"#, "corp/suggested"),
    ("php", "site/composer.json", r#"{"require": {"corp/phpcomma": "1",}}"#, "corp/phpcomma"),
    ("php", "site/composer.lock", r#"{"packages": [{"name": "corp\/phplock", "version": "1.0"}]}"#, "corp/phplock"),
    ("lua", "app-1.0-1.rockspec", "local x = 'corp-rock'\ndependencies = { x }\n", "corp-rock"),
    ("ruby", "Gemfile", "source 'https://rubygems.org'\n%w[corpword].each { |name| gem name }\n", "corpword"),
    ("ruby", "site/Gemfile.lock", "GEM\n  specs:\n    corp-gemlock (1.0)\n", "corp-gemlock"),
    ("ruby", "app.gemspec", "Gem::Specification.new { |s| s.add_dependency 'corp-spec' }\n", "corp-spec"),
    ("go", "go.mod", "module corp.example/top\n\ngo 1.23\n\nrequire(\n\tcorp.example/nospace v1.0.0\n)\n", "corp.example/nospace"),
    ("go", "", "", "corp.example/nospace/v2"),
    ("go", "", "", "corp.example/nospace/sub"),
    ("go", "tool/go.sum", "corp.example/onlysum v1.0.0/go.mod h1:x\n", "corp.example/onlysum"),
    ("go", "go.work", "go 1.23\n\nreplace corp.example/worked => ./x\n", "corp.example/worked"),
    ("c", "CMakeLists.txt", "set(NAME corpvariable)\nfind_package(${NAME})\n", "corpvariable"),
    ("c", "conanfile.py", "class X:\n    requires = ('corppy/1.0',)\n", "corppy"),
    ("c", "conan.lock", r#"{"requires": ["corpconanlock/1.0#x"],}"#, "corpconanlock"),
    ("c", "vcpkg.json", r#"{"dependencies": ["corpbroken",]}"#, "corpbroken"),
    ("c", "vcpkg/vcpkg.json", r#"{"dependencies": ["fmt"], "overrides": [{"name": "corp-override", "version": "1"}]}"#, "corp-override"),
    ("c", "cmake/targets.cmake", "target_link_libraries(x PRIVATE\n  corp-target)\nFetchContent_Declare(own GIT_REPOSITORY git@host:acme/corp-repo.git)\n", "corp-target"),
    ("c", "", "", "corp-repo"),
    ("c", "subprojects/own.wrap", "[wrap-git]\nurl = git@host:acme/corp-wrapped.git\n[provide]\ncorp-provided = own_dep\nprogram_names = corp-program\n", "corp-provided"),
    ("c", "", "", "corp-program"),
    ("c", "", "", "corp-wrapped"),
    ("c", "xmake.lua", "add_links(\"corp-link\")\nadd_syslinks('corp-syslink')\n", "corp-link"),
    ("c", "", "", "corp-syslink"),
    ("c", "app.pro", "CONFIG += link_pkgconfig\nPKGCONFIG += \\\n    corp-pkgconfig\\\n    other\n", "corp-pkgconfig"),
    ("c", "common.pri", "LIBS += -lcorp-pri\n", "corp-pri"),
];

/// A public registry gets no name that stands in a file of the project, whatever the form of the file.
#[test]
fn no_public_registry_learns_a_name_that_stands_in_a_file_of_the_project() {
    let registry = Registry::new();
    let bed = registry.take_the_place_of_all(Bed::new("none", str::to_string));
    for (_, path, text, _) in FILES.iter().filter(|(_, path, ..)| !path.is_empty()) {
        bed.tree.file(path, text);
    }
    let wide: Vec<u8> = [0xfe_ff].into_iter().chain("corp-wide==1.0\n".encode_utf16()).flat_map(u16::to_le_bytes).collect();
    std::fs::write(bed.tree.join("requirements-wide.txt"), wide).unwrap();
    let mut learned = Vec::new();
    for (provider, path, _, name) in FILES.into_iter().chain([("python", "requirements-wide.txt", "", "corp-wide")]) {
        bed.call(provider, &["resolve", name]).ok();
        bed.call(provider, &["origin", name, "1.0"]).ok();
        bed.ask_index(name);
        learned.extend(registry.learned(name).into_iter().map(|call| format!("{provider} {path} {name}: {call}")));
    }
    assert_eq!(learned, Vec::<String>::new());
    bed.ask_index("unused");
    assert!(registry.learned("unused").len() > 1, "the registries hear of a name that no file has");
}

/// The server of a company can have private packages, and a service of others must not get their names.
#[test]
fn a_server_that_the_user_names_shows_no_package_to_be_public() {
    let registry = Registry::new();
    for (provider, ecosystem, name) in [
        ("node", "npm", "kiosk"),
        ("python", "python", "kiosk"),
        ("rust", "rust", "kiosk"),
        ("dotnet", "nuget", "kiosk"),
        ("php", "composer", "corp/kiosk"),
        ("lua", "luarocks", "kiosk"),
        ("ruby", "rubygems", "kiosk"),
        ("jvm", "maven", "corp.kiosk"),
    ] {
        let asked = |said: Option<&str>| {
            let bed = registry.take_the_place_of_all(Bed::new(provider, str::to_string));
            let bed = said.into_iter().fold(bed, |bed, said| bed.with("SCRATCHCREW_REGISTRIES_ARE_PUBLIC", said));
            let output = bed.scratchcrew().args(["provider", provider, "public", ecosystem, name, "1.0.0"]).output().unwrap();
            let answer = String::from_utf8_lossy(&output.stdout).trim().to_string();
            (answer, std::mem::take(&mut *registry.asked.lock().unwrap()))
        };
        for said in [None, Some(""), Some("0"), Some("yes")] {
            let (answer, calls) = asked(said);
            assert!(answer == "false" && calls.is_empty(), "{provider} {said:?}: {answer:?} {calls:?}");
        }
        assert!(!asked(Some("1")).1.is_empty(), "{provider}: the user says that it is a copy of the public registry");
    }
}
