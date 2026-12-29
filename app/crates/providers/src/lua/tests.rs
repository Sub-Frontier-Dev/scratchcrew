//! The calls that read a project, on trees with the layout that LuaRocks writes.

use super::*;
use crate::downloads::Cache;
use scratchcrew_testing::Folder;

/// The provider on a computer without Lua code for all users.
const ALONE: Lua = Lua { system: &[] };
const ROCKS: &str = "lua_modules/lib/luarocks/rocks-5.4";
const MODULES: &str = "lua_modules/share/lua/5.4";

/// Installs a rock: `files` is the table of its Lua files in the `rock_manifest`.
fn install(at: &Folder, name: &str, version: &str, files: &str) {
    at.file(&format!("{ROCKS}/{name}/{version}/rock_manifest"), &format!("rock_manifest = {{\n  lua = {{ {files} }},\n  [\"{name}-{version}.rockspec\"] = \"0\"\n}}"));
}

fn place(at: &Folder) -> Place {
    Place { tree: at.0.clone(), state: at.0.join(".state"), cache: Cache::at(at.0.join(".cache")), build_in: None, at_once: false, private: None }
}

fn list(at: &Folder) -> Vec<Library> {
    ALONE.list(&place(at)).unwrap()
}

fn one<'a>(libraries: &'a [Library], name: &str) -> &'a Library {
    libraries.iter().find(|l| l.name == name).unwrap_or_else(|| panic!("no {name} in {libraries:?}"))
}

fn names(libraries: &[Library]) -> Vec<&str> {
    libraries.iter().map(|l| l.name.as_str()).collect()
}

fn parts(library: &Library) -> Vec<String> {
    library.parts.iter().map(|p| p.display().to_string()).collect()
}

fn why(library: &Library) -> &str {
    library.missing.as_deref().unwrap_or_default()
}

/// A project with a lock file: one direct rock, one that it needs, one for tests that is not installed and
/// the rock of the project itself.
fn locked() -> Folder {
    let at = Folder::new("scratchcrew-lua");
    at.file("shop-dev-1.rockspec", "package = 'Shop'\nversion = 'dev-1'\ndependencies = { 'lua >= 5.1', 'Tool ~> 1.0' }\ntest_dependencies = { 'checker' }\n");
    at.file("luarocks.lock", "return {\n   dependencies = {\n      helper = \"0.3-1\",\n      lua = \"5.4-1\",\n      shop = \"dev-1\",\n      tool = \"1.0.2-1\"\n   },\n   test_dependencies = {\n      checker = \"2.0-1\"\n   }\n}\n");
    for (name, version) in [("tool", "1.0.2-1"), ("tool", "1.0.9-1"), ("helper", "0.3-1"), ("shop", "dev-1")] {
        install(&at, name, version, &format!("[\"{name}.lua\"] = \"0\""));
        at.file(&format!("{MODULES}/{name}.lua"), "return {}");
    }
    at.file(&format!("{ROCKS}/manifest"), "dependencies = {\n  tool = { [\"1.0.2-1\"] = { { constraints = { }, name = \"lua\" }, { constraints = { }, name = \"helper\" } }, [\"1.0.9-1\"] = { } }\n}\nmodules = { }\n");
    at
}

#[test]
fn a_lock_file_gives_the_exact_versions_and_the_rockspec_the_direct_rocks() {
    let at = locked();
    let found = list(&at);
    assert_eq!(names(&found), ["std", "checker", "helper", "tool"], "neither Lua nor the project is a rock of the project");
    let std = one(&found, "std");
    assert_eq!((std.version.as_str(), std.standard, std.direct), ("5.4", true, true));
    let tool = one(&found, "tool");
    assert_eq!((tool.ecosystem.as_str(), plain(&tool.version), tool.direct), ("luarocks", "1.0.2-1", true));
    assert!(tool.of_tree, "the lock file does not name the content");
    assert_eq!((tool.source.clone(), parts(tool)), (Some(at.0.join(MODULES)), vec!["tool.lua".to_string()]));
    assert_eq!(tool.import.as_deref(), Some("require(\"{module=init}\")"));
    assert!(!one(&found, "helper").direct);
    let checker = one(&found, "checker");
    assert_eq!((checker.version.as_str(), checker.direct, why(checker)), ("2.0-1", true, "not installed"));
    let related = ALONE.related(&place(&at), &Owners::DIRECT).unwrap();
    assert_eq!(names(&related), ["helper"]);
    assert_eq!((related[0].near.as_deref(), related[0].direct), (Some("tool"), false));
}

#[test]
fn a_lock_file_can_have_any_of_its_tables_and_lack_a_rock_of_the_rockspec() {
    let at = locked();
    install(&at, "checker", "2.0-1", "[\"checker.lua\"] = \"0\"");
    at.file(&format!("{MODULES}/checker.lua"), "return {}");
    let rocks = |lock: &str| -> Vec<(String, String, bool)> {
        at.file("luarocks.lock", lock);
        list(&at).iter().skip(1).map(|l| (l.name.clone(), plain(&l.version).to_string(), l.direct)).collect()
    };
    let rock = |name: &str, version: &str, direct: bool| (name.to_string(), version.to_string(), direct);
    let (checker, tool) = (rock("checker", "2.0-1", true), rock("tool", "1.0.9-1", true));
    // `luarocks make --pin` writes no rocks for tests, and an empty lock file for a project without rocks.
    assert_eq!(rocks("return {}\n"), [checker.clone(), tool.clone()]);
    assert_eq!(rocks("return { dependencies = { tool = '1.0.2-1' } }"), [checker.clone(), rock("tool", "1.0.2-1", true)]);
    assert_eq!(rocks("return { test_dependencies = { checker = '3.0-1' } }"), [rock("checker", "3.0-1", true), tool.clone()]);
    assert_eq!(
        rocks("return { build_dependencies = { builder = '1.0-1', tool = '1.0-1' }, dependencies = { tool = '1.0.9-1' } }"),
        [rock("builder", "1.0-1", false), checker, tool]
    );
    for unknown in ["return { dependencies = make() }", "return make()", "x = 1"] {
        at.file("luarocks.lock", unknown);
        assert!(why(one(&list(&at), "dependencies")).contains("luarocks.lock"), "{unknown}");
    }
}

#[test]
fn without_a_lock_file_the_installed_rocks_are_the_truth() {
    let at = locked();
    std::fs::remove_file(at.0.join("luarocks.lock")).unwrap();
    let found = list(&at);
    assert_eq!(names(&found), ["std", "checker", "helper", "tool"]);
    assert_eq!((plain(&one(&found, "tool").version), one(&found, "helper").direct), ("1.0.9-1", false), "the newest version that fits");
    assert_eq!((one(&found, "checker").version.as_str(), why(one(&found, "checker"))), ("missing", "not installed"));
    at.file("shop-dev-1.rockspec", "package = 'shop'\ndependencies = { 'tool >= 2' }\n");
    assert!(why(one(&list(&at), "tool")).contains("1.0.9-1 does not fit"));
    // Without a rockspec, a rock that no other one needs is direct.
    std::fs::remove_file(at.0.join("shop-dev-1.rockspec")).unwrap();
    std::fs::remove_dir_all(at.0.join(ROCKS).join("tool/1.0.9-1")).unwrap();
    let found = list(&at);
    assert_eq!(found.iter().filter(|l| l.direct).map(|l| l.name.as_str()).collect::<Vec<_>>(), ["std", "shop", "tool"]);
}

/// The names in the graph of the rocks of a new tree: the version of each rock, its files, and their code.
fn projects(rocks: &[(&str, &str, &str)]) -> Vec<String> {
    let at = Folder::new("scratchcrew-lua");
    for (version, file, code) in rocks {
        // LuaRocks notes the checksum when it installs the rock, so a file that somebody changes later keeps it.
        install(&at, "helper", version, &format!("[\"{file}\"] = \"0\""));
        at.file(&format!("{MODULES}/{file}"), code);
    }
    list(&at).iter().filter(|l| l.name == "helper").map(Library::project).collect()
}

#[test]
fn a_rock_has_one_name_in_the_graph_for_each_code_and_not_for_each_version() {
    let of = |version: &str, file: &str, code: &str| projects(&[(version, file, code)]).remove(0);
    let one = of("1.0-1", "helper.lua", "-- one");
    assert_eq!(of("1.0-1", "helper.lua", "-- one"), one, "the same rock in another tree");
    for (version, file, code) in [("1.0-1", "helper.lua", "-- two"), ("1.0-1", "helped.lua", "-- one"), ("1.0-2", "helper.lua", "-- one")] {
        assert_ne!(of(version, file, code), one, "{version} {file} {code}");
    }
    assert_ne!(of("scm-1", "helper.lua", "-- one"), of("scm-1", "helper.lua", "-- two"), "a version in development");
}

#[test]
fn the_mark_of_the_content_is_no_part_of_the_version_that_people_name() {
    let at = locked();
    let found = list(&at);
    let tool = one(&found, "tool");
    for asked in ["tool", "tool@1.0.2-1", "tool@1.0.2", &format!("tool@{}", tool.version)] {
        assert_eq!(crate::resolved(&ALONE, &place(&at), asked, None).unwrap().0.unwrap().version, tool.version, "{asked}");
    }
    for asked in ["tool-1.0.2-1", "tool@1.0.2-1", "tool 1.0.2-1", &format!("tool@{}", tool.version)] {
        assert!(tool.matches(asked), "{asked}");
    }
    assert!(!tool.matches("tool@1.0.2") && !tool.matches("tool 1.0.9-1"));
}

#[test]
fn a_package_in_a_subfolder_uses_the_rocks_of_the_folders_above_it() {
    let at = Folder::new("scratchcrew-lua");
    at.file(".luarocks/default-lua-version.lua", "return '5.4'");
    for (folder, needs) in [("packages/a", "tool"), ("packages/b", "tool < 2")] {
        at.file(&format!("{folder}/x-1.0-1.rockspec"), &format!("package = 'x'\ndependencies = {{ 'lua >= 5.1', '{needs}' }}\n"));
    }
    install(&at, "tool", "2.0-1", "[\"tool.lua\"] = \"0\"");
    at.file(&format!("{MODULES}/tool.lua"), "-- top");
    at.file(&format!("packages/b/{ROCKS}/tool/1.0-1/rock_manifest"), "rock_manifest = { lua = { [\"tool.lua\"] = \"0\" } }");
    at.file(&format!("packages/b/{MODULES}/tool.lua"), "-- own");
    let found = list(&at);
    let versions: Vec<_> = found.iter().map(|l| (l.name.as_str(), plain(&l.version), l.direct, why(l))).collect();
    assert_eq!(versions, [("std", "5.4", true, "its signatures are not here"), ("tool", "1.0-1", true, ""), ("tool", "2.0-1", true, "")]);
}

#[test]
fn rocks_of_one_tree_name_only_their_own_files() {
    let at = Folder::new("scratchcrew-lua");
    install(&at, "alpha", "2.0-1", "[\"tool.lua\"] = \"0\", tool = { [\"a.lua\"] = \"0\", [\"gone.lua\"] = \"0\" }");
    install(&at, "beta", "1.0-1", "tool = { [\"a.lua\"] = \"0\", [\"b.lua\"] = \"0\", [\"..\"] = { [\"out.lua\"] = \"0\" } }");
    // LuaRocks renames the file of a rock while another rock has the same module.
    for file in ["tool.lua", "tool/a.lua", "tool/b.lua", "beta_1_0_1-tool/a.lua", "tool/of_nobody.lua", "../out.lua"] {
        at.file(&format!("{MODULES}/{file}"), "return {}");
    }
    let found = list(&at);
    assert_eq!(parts(one(&found, "alpha")), ["tool/a.lua", "tool.lua"]);
    assert_eq!(parts(one(&found, "beta")), ["beta_1_0_1-tool/a.lua", "tool/b.lua"]);
    assert_eq!((one(&found, "alpha").import.is_some(), one(&found, "beta").import.is_some()), (true, false), "a renamed file does not have the name of its module");
}

#[test]
fn a_rock_without_lua_files_or_with_a_broken_manifest_says_why_it_has_no_code() {
    let at = Folder::new("scratchcrew-lua");
    at.file(&format!("{ROCKS}/filesystem/1.8.0-1/rock_manifest"), "rock_manifest = { lib = { [\"lfs.so\"] = \"0\" } }");
    at.file(&format!("{ROCKS}/program/1.0-1/rock_manifest"), "rock_manifest = { bin = { program = \"0\" } }");
    at.file(&format!("{ROCKS}/broken/1.0-1/rock_manifest"), "rock_manifest = {");
    std::fs::create_dir_all(at.0.join(ROCKS).join("empty/1.0-1")).unwrap();
    install(&at, "good", "1.0-1", "[\"good.lua\"] = \"0\"");
    at.file(&format!("{ROCKS}/good/1.0-1/rock_namespace"), "somebody");
    at.file(&format!("{MODULES}/good.lua"), "return {}");
    let found = list(&at);
    assert_eq!(why(one(&found, "filesystem")), "only its compiled modules are installed");
    assert_eq!(why(one(&found, "program")), "it installs no modules");
    assert!(why(one(&found, "broken")).contains("line 1") && why(one(&found, "empty")).contains("rock_manifest"));
    assert!(one(&found, "somebody/good").missing.is_none());
}

#[test]
fn a_rockspec_never_runs_and_a_broken_one_gives_an_entry_with_the_reason() {
    let at = Folder::new("scratchcrew-lua");
    let proof = at.0.join("it-ran");
    let run = format!("os.execute(\"touch '{0}'\") io.open('{0}', 'w'):close()", proof.display());
    at.file("shop-1.0-1.rockspec", &format!("{run}\npackage = 'shop'\nlocal function f() {run} return {{}} end\nbuild = f()\ndependencies = {{ 'lua == 5.3', 'zz-lib' }}\n"));
    let found = list(&at);
    assert_eq!((names(&found), one(&found, "std").version.as_str()), (vec!["std", "zz-lib"], "5.3"));
    at.file("shop-1.0-1.rockspec", &format!("{run}\npackage = 'shop'\ndependencies = {{ 'zz-lib'"));
    let found = list(&at);
    let unknown = one(&found, "dependencies");
    assert!(why(unknown).contains("shop-1.0-1.rockspec") && why(unknown).contains("line 3") && unknown.direct, "{unknown:?}");
    at.file("shop-1.0-1.rockspec", "package = 'shop'\ndependencies = make()\n");
    assert!(why(one(&list(&at), "dependencies")).contains("as plain values"));
    at.file("shop-1.0-1.rockspec", "package = 'shop'\ndependencies = { 'zz-lib' }\n");
    at.file("luarocks.lock", "return os.execute()");
    let found = list(&at);
    assert!(why(one(&found, "dependencies")).contains("luarocks.lock") && found.iter().any(|l| l.name == "zz-lib"), "{found:?}");
    assert!(!proof.exists());
}

/// A file of a stranger can double a text again and again, or lie deeper than the stack is long.
#[test]
fn a_file_that_costs_too_much_is_named_and_the_rest_of_the_list_stays() {
    let doubled = |last: &str| format!("local a = 'xxxxxxxx'{} {last}", " a = a .. a".repeat(20));
    let long = "a".repeat(20_000);
    for (cost, why_not) in [
        (doubled("package = a"), "too many steps"),
        (format!("local a = 'xx'{} package = a", " a = a:gsub('x', 'xx')".repeat(25)), "too many steps"),
        (format!("package = ('{long}'):match('{}b')", ".-".repeat(100)), "too many steps"),
        (format!("package = {}'x'{}", "(".repeat(200), ")".repeat(200)), "in one another"),
        (format!("package = {}{}", "{".repeat(200), "}".repeat(200)), "in one another"),
        (format!("package = {}'x'{}", "('x'):match(".repeat(200), ")".repeat(200)), "in one another"),
    ] {
        let at = Folder::new("scratchcrew-lua");
        install(&at, "good", "1.0-1", "[\"good.lua\"] = \"0\"");
        at.file(&format!("{MODULES}/good.lua"), "return {}");
        at.file("shop-1.0-1.rockspec", &cost);
        at.file("tools-1.0-1.rockspec", "package = {");
        at.file(&format!("{ROCKS}/manifest"), &cost);
        at.file(&format!("{ROCKS}/bad/1.0-1/rock_manifest"), &cost);
        at.file(".luarc.json", r#"{"runtime.version": "Lua 5.4"}"#);
        let found = list(&at);
        assert_eq!(names(&found), ["std", "dependencies", "bad", "good"], "{cost:.80}");
        assert!(one(&found, "good").missing.is_none(), "{cost:.80}");
        let unknown = why(one(&found, "dependencies"));
        for file in ["shop-1.0-1.rockspec", "tools-1.0-1.rockspec", "rocks-5.4/manifest", why_not] {
            assert!(unknown.contains(file), "{cost:.80}: no {file} in {unknown}");
        }
        assert!(why(one(&found, "bad")).contains(why_not), "{cost:.80}");
    }
}

#[test]
fn a_repository_without_luarocks_gets_no_wrong_entry() {
    let at = Folder::new("scratchcrew-lua");
    at.file("tool.lua", "require('socket')");
    at.file("config.lua", "return {}");
    assert!(list(&at).is_empty() && ALONE.related(&place(&at), &Owners::DIRECT).unwrap().is_empty());
    at.file(".luarc.json", r#"{"runtime.version": "LuaJIT"}"#);
    let found = list(&at);
    assert_eq!((names(&found), found[0].version.as_str()), (vec!["std"], "5.1-luajit"));
}

#[test]
fn the_signatures_of_the_standard_library_come_from_the_unpacked_templates() {
    let at = Folder::new("scratchcrew-lua");
    at.file(".luarc.json", r#"{"runtime.version": "Lua 5.4"}"#);
    let without = list(&at);
    assert!(without[0].fetch.is_none() && without[0].download.as_deref().unwrap().contains("scratchcrew index --build"));
    let templates = super::signatures::unpacked(&Cache::at(at.0.join(".cache"))).join("meta/template");
    let template = |name: &str, text: &str| at.file(templates.strip_prefix(&at.0).unwrap().join(name).to_str().unwrap(), text);
    template("table.lua", "---#if VERSION >= 5.2 then\nfunction table.unpack(list) end\n---#end\n");
    template("bit32.lua", "---#if VERSION ~= 5.2 then DISABLE() end\nbit32 = {}\n");
    let target = at.0.join("out");
    std::fs::create_dir(&target).unwrap();
    ALONE.fetch(list(&at)[0].fetch.as_deref().unwrap(), &target).unwrap();
    assert_eq!(std::fs::read_to_string(target.join("table.lua")).unwrap(), "function table.unpack(list) end\n");
    assert!(!target.join("bit32.lua").exists());
}

#[test]
fn the_origin_of_a_rock_is_the_repository_or_the_page_of_its_rockspec() {
    let at = locked();
    let found = list(&at);
    let origin = |spec: &str| {
        at.file(&format!("{ROCKS}/tool/1.0.2-1/tool-1.0.2-1.rockspec"), spec);
        ALONE.origin(&place(&at), one(&found, "tool"))
    };
    let known = origin("source = { url = 'git+https://github.com/somebody/tool.git' }\ndescription = { homepage = 'https://tool.example.org' }").unwrap();
    assert_eq!((known.repository.as_deref(), known.pages.as_deref()), (Some("https://github.com/somebody/tool"), Some("https://tool.example.org")));
    assert_eq!(origin("source = { url = 'git+https://github.com/' .. user }").unwrap(), Origin::default());
    assert_eq!(origin("source = { url = 'https://example.org/tool.tar.gz' }\ndescription = { homepage = 'https://luarocks.org/modules/x/tool' }").unwrap(), Origin::default());
    assert!(origin("source = {").is_err());
}

#[test]
fn the_lua_code_of_the_system_counts_with_and_without_the_files_of_luarocks() {
    let (at, system) = (Folder::new("scratchcrew-lua"), Folder::new("scratchcrew-lua"));
    let root: &'static str = Box::leak(system.0.display().to_string().into_boxed_str());
    let here = Lua { system: Box::leak(Box::new([root])) };
    let of = |spec: &str| {
        at.file("shop-dev-1.rockspec", &format!("package = 'shop'\ndependencies = {{ 'lua == 5.4', {spec} }}\n"));
        here.list(&place(&at)).unwrap()
    };
    // A distribution can install a rock with the files of LuaRocks, and others without them.
    system.file("lib/luarocks/rocks-5.4/tool/1.0-1/rock_manifest", "rock_manifest = { lua = { [\"tool.lua\"] = \"0\" } }");
    for file in ["tool.lua", "socket/http.lua", "pl/init.lua", "luarocks/core/cfg.lua", "notes.txt"] {
        system.file(&format!("share/lua/5.4/{file}"), "return {}");
    }
    system.file("share/lua/5.3/old.lua", "return {}");
    // A distribution can link each file or a folder from the folder of another version of Lua. A link out of
    // the folders of the system and one to nothing give no module.
    at.file("mine.lua", "return {}");
    system.file("share/lua/common/cq/init.lua", "return {}");
    for (link, target) in [("cq", "../common/cq"), ("socket/again", "../socket"), ("own", at.0.to_str().unwrap())] {
        std::os::unix::fs::symlink(target, system.join("share/lua/5.4").join(link)).unwrap();
    }
    for (link, target) in
        [("ltn12.lua", "../5.3/old.lua"), ("socket/tp.lua", "../../5.3/old.lua"), ("gone.lua", "../5.3/gone.lua"), ("mine.lua", at.join("mine.lua").to_str().unwrap())]
    {
        std::os::unix::fs::symlink(target, system.join("share/lua/5.4").join(link)).unwrap();
    }
    let found = of("'tool', 'luasocket'");
    let (tool, socket, loose) = (one(&found, "tool"), one(&found, "luasocket"), &found[1..].iter().find(|l| l.ecosystem == "lua").unwrap());
    assert_eq!((plain(&tool.version), tool.source.clone()), ("1.0-1", Some(system.join("share/lua/5.4"))));
    assert_eq!(
        (parts(loose), plain(&loose.version), loose.of_tree),
        (["cq/init.lua", "ltn12.lua", "pl/init.lua", "socket/again/http.lua", "socket/again/tp.lua", "socket/http.lua", "socket/tp.lua"].map(String::from).to_vec(), "5.4", false)
    );
    assert!(why(socket).contains(&loose.name) && loose.name.starts_with("modules-of-"), "{socket:?}");
    // An update of a package of the system gives another version.
    system.file("share/lua/5.4/pl/init.lua", "return { new = true }");
    assert_ne!(of("'tool', 'luasocket'").iter().find(|l| l.name == loose.name).unwrap().version, loose.version);
    // A project that has all its rocks does not need the other files.
    assert_eq!(names(&of("'tool'")), ["std", "tool"]);
}
