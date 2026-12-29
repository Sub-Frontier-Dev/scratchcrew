//! Rocks from a server of LuaRocks.

use std::io::Write;

use scratchcrew_testing::Folder;

use super::{Registry, call, resolve};

#[test]
fn lua_gets_a_source_rock_from_a_server_of_luarocks() {
    let (tree, cache, server) = (Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"));
    let url = server.url();
    let resolve = |arguments: &[&str]| resolve("lua", &tree, &cache, arguments, &[("SCRATCHCREW_LUAROCKS_URL", &url), ("HOME", server.0.to_str().unwrap())]);
    tree.file("app-1.0-1.rockspec", "dependencies = { \"lua == 5.4\", \"zz-plain < 2\" }");
    let list = r#"{"commands": {}, "modules": {}, "repository": {"zz-plain": {"1.2-1": [{"arch": "src"}], "1.2-3": [{"arch": "src"}], "1.10-1": [], "1.11rc1-1": [], "2.0-1": [], "scm-1": []}, "zz-bare": {"1.0-1": [{"arch": "rockspec"}]}}}"#;
    // LuaRocks reads the list of its version of Lua. The whole list says which rocks are public.
    server.file("manifest-5.4.json", list);
    server.file("manifest.json", list);
    server.file("manifests/somebody/manifest-5.4.json", r#"{"repository": {"zz-plain": {"7.0-1": []}}}"#);
    let spec = |name: &str| format!("package = \"{name}\"\nsource = {{ url = \"git+https://127.0.0.1/somebody/{name}\", tag = \"v1\" }}\n");
    let plain = spec("zz-plain");
    // A path that leaves the folder never gets out of it.
    server.zip("zz-plain-1.10-1.src.rock", &[("zz-plain-1.10-1.rockspec", &plain), ("zz-plain/src/plain.lua", "-- 1.10"), ("../../escaped.lua", "-- out")]);
    server.zip("zz-plain-1.2-3.src.rock", &[("zz-plain-1.2-3.rockspec", &plain), ("zz-plain/src/plain.lua", "-- 1.2-3")]);
    server.zip("manifests/somebody/zz-plain-7.0-1.src.rock", &[("zz-plain/plain.lua", "-- somebody")]);
    server.file("zz-bare-1.0-1.rockspec", &spec("zz-bare"));

    let newest = resolve(&["ZZ-Plain"]);
    assert_eq!(
        (&newest.one()["name"], &newest.one()["version"], &newest.one()["ecosystem"]),
        (&"zz-plain".into(), &"1.10-1".into(), &"luarocks".into()),
        "the newest release that fits the rockspec"
    );
    assert_eq!(newest.read("zz-plain/src/plain.lua"), "-- 1.10");
    assert!(!cache.0.join("cache/escaped.lua").exists() && !cache.0.join("escaped.lua").exists());
    let given = resolve(&["zz-plain@1.2"]);
    assert_eq!((&given.one()["version"], given.read("zz-plain/src/plain.lua")), (&"1.2-3".into(), "-- 1.2-3".into()), "without a revision, the newest one");
    assert_eq!(resolve(&["zz-plain", "1.2-3"]).one()["version"], "1.2-3");
    assert_eq!(resolve(&["somebody/zz-plain@7.0"]).read("zz-plain/plain.lua"), "-- somebody");

    // An archive inside of the source rock.
    let inner = std::fs::read(cache.tgz("inner.tar.gz", "nested-1.0", &[("nested.lua", "-- nested")])).unwrap();
    let mut rock = zip::ZipWriter::new(std::fs::File::create(server.0.join("zz-nested-1.0-1.src.rock")).unwrap());
    rock.start_file("v1.0.tar.gz", zip::write::SimpleFileOptions::default()).unwrap();
    rock.write_all(&inner).unwrap();
    rock.finish().unwrap();
    assert_eq!(resolve(&["zz-nested@1.0-1"]).read("nested-1.0/nested.lua"), "-- nested");

    // Another project of the repository needs a version that this one excludes.
    tree.file("other/other-1.0-1.rockspec", "dependencies = { \"zz-plain >= 2\" }");
    assert_eq!(resolve(&["zz-plain"]).one()["version"], "1.10-1", "the first project counts");

    // An archive of a kind that `registry::unpack` does not read, and a rock without any code.
    for (name, held) in [("zz-bz", "v1.tar.bz2"), ("zz-xz", "v1.tar.xz"), ("zz-seven", "v1.7z"), ("zz-data", "data.bin")] {
        server.zip(&format!("{name}-1.0-1.src.rock"), &[(&format!("{name}-1.0-1.rockspec"), &spec(name)), (held, "x")]);
        let answer = resolve(&[&format!("{name}@1.0-1")]);
        let rock = answer.one();
        let why = rock["missing"].as_str().unwrap();
        assert!(why.contains(&format!("only: {held}, and refused: 127.0.0.1 is a private or local address")) && rock["source"].is_null(), "{rock}");
        assert_eq!(rock["download"], format!("whose code is at git+https://127.0.0.1/somebody/{name} at v1"));
    }

    let bare = resolve(&["zz-bare"]);
    assert_eq!(bare.one()["missing"], "luarocks.org has only its rockspec, and refused: 127.0.0.1 is a private or local address");
    assert_eq!(bare.one()["download"], "whose code is at git+https://127.0.0.1/somebody/zz-bare at v1");
    server.zip("zz-bare-1.0-1.src.rock", &[("zz-bare/bare.lua", "-- bare")]);
    assert_eq!(resolve(&["zz-bare"]).read("zz-bare/bare.lua"), "-- bare", "the code came to the server later");
    for (name, part) in [
        ("zz-none", "has no zz-none for Lua 5.4"),
        ("zz-plain@9", "the newest one is 2.0-1"),
        ("zz-plain@9.0-1", "has no zz-plain 9.0-1"),
        ("zz-plain@../x", "give a version of zz-plain"),
    ] {
        let answer = resolve(&[name]);
        assert!(!answer.ok && answer.errors.contains(part), "{name}: {}", answer.errors);
    }
    assert!(resolve(&["../zz-plain"]).lines.is_empty(), "no name of a rock");
}

/// The server has only the rockspec, and another host has the code.
#[test]
fn lua_gets_the_code_from_the_address_in_a_rockspec() {
    let (tree, cache, server) = (Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"));
    let code = std::sync::Arc::new(std::sync::Mutex::new("-- one"));
    let served = code.clone();
    let archives = Folder::new("scratchcrew-registry");
    let host = scratchcrew_testing::http_server(move |path| {
        let code = *served.lock().unwrap();
        match path {
            "/tool-1.0.tar.gz" => ("200 OK", std::fs::read(archives.tgz("a.tgz", "tool-1.0", &[("tool.lua", code)])).unwrap()),
            "/tool.lua?raw=1" => ("200 OK", code.into()),
            "/page" => ("200 OK", b"<html>".to_vec()),
            "/login.zip" => ("401 Unauthorized", Vec::new()),
            _ => ("404 Not Found", Vec::new()),
        }
    });
    let (url, allowed) = (server.url(), format!("[\"{host}\"]"));
    let get = |name: &str, path: &str, allowed: &str| {
        server.file(&format!("{}.rockspec", name.replace('@', "-")), &format!("source = {{ url = 'http://{host}/{path}' }}"));
        resolve("lua", &tree, &cache, &[name], &[("SCRATCHCREW_LUAROCKS_URL", &url), ("HOME", server.0.to_str().unwrap()), ("SCRATCHCREW_ALLOW_HOSTS", allowed)])
    };
    for (name, path, why) in [("no-login@1-1", "login.zip", "asks for a login"), ("no-file@1-1", "none.zip", "is not there"), ("no-code@1-1", "page", "cannot unpack")] {
        assert!(get(name, path, &allowed).one()["missing"].as_str().unwrap().contains(why), "{path}");
    }
    // The address can lead to a service of this computer, so a private one needs the permission of the user.
    assert!(get("tool@1.0-1", "tool-1.0.tar.gz", "[]").one()["missing"].as_str().unwrap().contains("private or local address"));
    let release = get("tool@1.0-1", "tool-1.0.tar.gz", &allowed);
    let file = get("tool@2.0-1", "tool.lua?raw=1", &allowed);
    let moving = get("tool@scm-1", "tool.lua?raw=1", &allowed);
    assert_eq!([release.read("tool-1.0/tool.lua"), file.read("tool.lua"), moving.read("tool.lua")], ["-- one", "-- one", "-- one"]);
    // The host can change the file. The cache keeps that of a release, and the version names the content.
    *code.lock().unwrap() = "-- two";
    assert_eq!(get("tool@1.0-1", "tool-1.0.tar.gz", "[]").one()["version"], release.one()["version"]);
    let moved = get("tool@scm-1", "tool.lua?raw=1", &allowed);
    assert_eq!((moved.read("tool.lua"), moving.read("tool.lua")), ("-- two".into(), "-- one".into()));
    assert!(moved.one()["version"].as_str().unwrap().starts_with("scm-1#") && moved.one()["version"] != moving.one()["version"]);
    let origin = call(
        "lua",
        "origin",
        &tree,
        &cache,
        &[&format!("tool@{}", release.one()["version"].as_str().unwrap())],
        &[("SCRATCHCREW_LUAROCKS_URL", &url), ("HOME", server.0.to_str().unwrap())],
    );
    assert!(origin.ok, "{}", origin.errors);
}

#[test]
fn lua_takes_no_code_that_does_not_fit_the_checksum_in_a_rockspec() {
    const MD5: &str = "'186620053fd9cfde876bd3f6e59a9315'";
    let [tree, cache, server] = std::array::from_fn(|_| Folder::new("scratchcrew-registry"));
    let host = scratchcrew_testing::http_server(|_| ("200 OK", b"-- one".to_vec()));
    let (url, allowed) = (server.url(), format!("[\"{host}\"]"));
    let get = |name: &str, md5: &str| {
        server.file(&format!("{}.rockspec", name.replace('@', "-")), &format!("source = {{ url = 'http://{host}/tool.lua', md5 = {md5} }}"));
        resolve("lua", &tree, &cache, &[name], &[("SCRATCHCREW_LUAROCKS_URL", &url), ("HOME", server.0.to_str().unwrap()), ("SCRATCHCREW_ALLOW_HOSTS", &allowed)]).one().clone()
    };
    for (name, md5) in [("right@1.0-1", MD5.to_string()), ("large@1.0-1", MD5.to_uppercase()), ("none@1.0-1", "nil".into())] {
        assert!(get(name, &md5)["source"].is_string(), "{name}");
    }
    let wrong = "'00000000000000000000000000000000'";
    for (name, md5, why) in [
        ("wrong@1.0-1", wrong, "does not have the checksum of its rockspec"),
        ("wrong@scm-1", wrong, "does not have the checksum of its rockspec"),
        ("short@1.0-1", "''", "does not have the checksum of its rockspec"),
        ("computed@1.0-1", "io.read()", "computes the address, the version or the checksum"),
    ] {
        let found = get(name, md5);
        assert!(found["source"].is_null() && found["missing"].as_str().unwrap().contains(why), "{name}: {found}");
    }
}

/// The code of a version in development moves on, and the index keeps one copy of each version.
#[test]
fn lua_names_the_content_of_a_version_in_development() {
    let (tree, cache, server) = (Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"));
    let url = server.url();
    let asked = |arguments: &[&str]| resolve("lua", &tree, &cache, arguments, &[("SCRATCHCREW_LUAROCKS_URL", &url), ("HOME", server.0.to_str().unwrap())]);
    for version in ["scm-1", "dev-1", "2.0dev-1"] {
        let name = format!("zz-moving@{version}");
        let upload = |code: &str| server.zip(&format!("zz-moving-{version}.src.rock"), &[(&format!("zz-moving-{version}.rockspec"), "source = {}"), ("moving.lua", code)]);
        upload("-- one");
        let one = asked(&[&name]);
        let again = asked(&[&name]);
        assert_eq!((&again.one()["version"], again.read("moving.lua")), (&one.one()["version"], "-- one".into()));
        upload("-- two");
        let two = asked(&[&name]);
        assert_eq!((one.read("moving.lua"), two.read("moving.lua")), ("-- one".into(), "-- two".into()), "{name}");
        for answer in [&one, &two] {
            assert!(answer.one()["version"].as_str().unwrap().starts_with(&format!("{version}#")), "{:?}", answer.lines);
        }
        assert_ne!(one.one()["version"], two.one()["version"]);
        let marked = format!("zz-moving@{}", two.one()["version"].as_str().unwrap());
        assert_eq!(asked(&[&marked]).one()["version"], two.one()["version"], "the version of an answer is a version to ask for");
    }
}

/// Many systems have no program with the plain name `lua`.
#[test]
fn a_range_of_versions_takes_the_lua_of_the_computer_by_each_name_of_its_program() {
    for (name, version) in [("lua", "5.2"), ("lua5.3", "5.3"), ("lua53", "5.3"), ("lua-5.1", "5.1")] {
        let [tree, cache, programs] = std::array::from_fn(|_| Folder::new("scratchcrew-registry"));
        tree.file("shop-1.0-1.rockspec", "package = 'shop'\nversion = '1.0-1'\ndependencies = { 'lua >= 5.1' }\n");
        programs.program(name, &format!("#!/bin/sh\necho 'Lua {version}'\n"));
        let answer = call("lua", "list", &tree, &cache, &[], &[("PATH", programs.0.to_str().unwrap())]);
        assert!(answer.ok, "{}", answer.errors);
        let found = answer.lines.iter().find(|line| line["name"] == "std").unwrap();
        assert_eq!(found["version"], version, "{name}");
    }
}
