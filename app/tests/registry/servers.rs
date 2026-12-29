//! Two servers of one registry can have different code under one name and version.

use scratchcrew_testing::Folder;

use super::{Registry, resolve};

const CODE: &str = "left/code";

/// Puts the version 1.0.0 of a package `left` on a server, with `text` as its code, and gives the path of the
/// file with the code.
type Publish = fn(&Folder, &str) -> &'static str;

fn npm(server: &Folder, text: &str) -> &'static str {
    let archive = server.tgz("left-1.0.0.tgz", "package", &[("package.json", "{}"), (CODE, text)]);
    server.file("left/1.0.0", &serde_json::json!({"version": "1.0.0", "dist": {"tarball": format!("file://{}", archive.display())}}).to_string());
    CODE
}

fn pypi(server: &Folder, text: &str) -> &'static str {
    let archive = server.tgz("left-1.0.0.tar.gz", "left-1.0.0", &[(CODE, text)]);
    let file = serde_json::json!({"filename": "left-1.0.0.tar.gz", "url": format!("file://{}", archive.display()), "packagetype": "sdist"});
    server.file("pypi/left/1.0.0/json", &serde_json::json!({"info": {"version": "1.0.0"}, "urls": [file]}).to_string());
    CODE
}

fn crates(server: &Folder, text: &str) -> &'static str {
    server.file("config.json", &serde_json::json!({"dl": server.url()}).to_string());
    server.file("le/ft/left", r#"{"name":"left","vers":"1.0.0","yanked":false}"#);
    server.tgz("left/1.0.0/download", "left-1.0.0", &[(CODE, text)]);
    CODE
}

fn go(server: &Folder, text: &str) -> &'static str {
    server.file("example.org/left/@v/v1.0.0.info", r#"{"Version":"v1.0.0"}"#);
    server.zip("example.org/left/@v/v1.0.0.zip", &[("example.org/left@v1.0.0/left/code", text)]);
    CODE
}

fn nuget(server: &Folder, text: &str) -> &'static str {
    server.zip("left/1.0.0/left.1.0.0.nupkg", &[("contentFiles/left/code.cs", text)]);
    "contentFiles/left/code.cs"
}

fn rubygems(server: &Folder, text: &str) -> &'static str {
    let sha = scratchcrew_testing::gem(&server.0.join("gems/left-1.0.0.gem"), &[("lib/left.rb", text)]).unwrap();
    server.file("names", "---\nleft\n");
    server.file("api/v2/rubygems/left/versions/1.0.0.json", &serde_json::json!({"version": "1.0.0", "platform": "ruby", "sha": sha}).to_string());
    "lib/left.rb"
}

fn luarocks(server: &Folder, text: &str) -> &'static str {
    server.file("manifest.json", r#"{"repository": {"left": {"1.0.0-1": []}}}"#);
    server.zip("left-1.0.0-1.src.rock", &[("left.lua", text)]);
    "left.lua"
}

fn packagist(server: &Folder, text: &str) -> &'static str {
    let archive = server.zip("left.zip", &[("left-1/composer.json", "{}"), ("left-1/left.php", text)]);
    let dist = serde_json::json!({"type": "zip", "url": format!("file://{}", archive.display()), "shasum": ""});
    let release = serde_json::json!({"name": "left/left", "version": "1.0.0", "version_normalized": "1.0.0.0", "dist": dist});
    server.file("p2/left/left.json", &serde_json::json!({"packages": {"left/left": [release]}}).to_string());
    "left.php"
}

fn maven(server: &Folder, text: &str) -> &'static str {
    server.zip("io/left/left/1.0.0/left-1.0.0-sources.jar", &[("io/left/Left.java", text)]);
    "io/left/Left.java"
}

const SERVERS: [(&str, &str, &str, Publish); 9] = [
    ("node", "SCRATCHCREW_NPM_REGISTRY", "left@1.0.0", npm),
    ("python", "SCRATCHCREW_PYPI_URL", "left==1.0.0", pypi),
    ("rust", "SCRATCHCREW_CRATES_INDEX", "left@1.0.0", crates),
    ("go", "GOPROXY", "example.org/left@v1.0.0", go),
    ("dotnet", "SCRATCHCREW_NUGET_URL", "left/1.0.0", nuget),
    ("ruby", "SCRATCHCREW_RUBYGEMS_URL", "left@1.0.0", rubygems),
    ("lua", "SCRATCHCREW_LUAROCKS_URL", "left@1.0.0-1", luarocks),
    ("php", "SCRATCHCREW_PACKAGIST_URL", "left/left@1.0.0", packagist),
    ("jvm", "SCRATCHCREW_MAVEN_REPOSITORIES", "io.left:left:1.0.0", maven),
];

/// The code of a company under the name of a public package stays its own: no call that asks the public registry
/// gets it, and its version names its content.
#[test]
fn the_code_of_one_server_is_never_the_code_of_another_one() {
    for (provider, variable, name, publish) in SERVERS {
        let [tree, cache, home, company, other, public] = std::array::from_fn(|_| Folder::new("scratchcrew-registry"));
        let own = home.0.to_str().unwrap();
        let ask = |server: &Folder, text: &str, are_public: &str| {
            let file = publish(server, text);
            let url = server.url();
            let environment = [
                (variable, url.as_str()),
                ("SCRATCHCREW_REGISTRIES_ARE_PUBLIC", are_public),
                ("HOME", own),
                ("CARGO_HOME", own),
                ("NUGET_PACKAGES", own),
                ("GOMODCACHE", own),
                ("GEM_HOME", own),
                ("SCRATCHCREW_RUBY", "/nonexistent/ruby"),
            ];
            let answer = resolve(provider, &tree, &cache, &[name], &environment);
            assert!(answer.ok && answer.lines.len() == 1, "{provider}: {}", answer.errors);
            let version = answer.one()["version"].as_str().unwrap().to_string();
            assert_eq!(answer.read(file), text, "{provider}: the code of another server");
            version
        };
        let of_company = ask(&company, "code of a company", "no");
        let of_other = ask(&other, "code of another company", "no");
        let of_all = ask(&public, "code of the public registry", "1");
        assert!(of_company.contains('#') && of_other.contains('#') && of_company != of_other, "{provider}: {of_company} {of_other}");
        // A proxy for Go often has private modules too, so the word of the user does not count for it.
        assert_eq!(of_all.contains('#'), provider == "go", "{provider}: {of_all}");
        assert_eq!(ask(&company, "code of a company", "no"), of_company, "{provider}");
    }
}
