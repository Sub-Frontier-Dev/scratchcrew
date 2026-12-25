use super::*;
use std::os::unix::fs::MetadataExt;

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A tool of the test, with the parts that the list of caches names for a real one.
const TOOL: OwnCache =
    OwnCache { name: "tool", variable: "TOOL_HOME", snapshot: "caches/store", fixed: "blobs", shared: &["dist", "runtimes"], files: &[("init.d/setting.txt", "no cleanup")] };

#[test]
fn a_cache_starts_from_the_snapshot_and_gives_back_the_next_one() {
    let root = std::env::temp_dir().join(format!("scratchcrew-own-cache-{}", scratchcrew_base::paths::random_hex(6)));
    let (seeds, wrapper) = (Seeds::new(&root.join("cache"), &TOOL), root.join("shared"));
    let home = |name: &str| TOOL.home(&root.join(name).join("tmp"));
    let jar = |h: &Path, name: &str| h.join(TOOL.snapshot).join(TOOL.fixed).join("g/m/1").join(name);
    let index = |h: &Path| h.join(TOOL.snapshot).join("metadata/index.bin");

    let first = home("a");
    assert_eq!(seeds.fill(&first, &wrapper).unwrap(), None);
    assert_eq!(std::fs::read_link(first.join("dist")).unwrap(), wrapper.join("dist"));
    assert_eq!(std::fs::read_link(first.join("runtimes")).unwrap(), wrapper.join("runtimes"));
    assert_eq!(std::fs::read_to_string(first.join("init.d/setting.txt")).unwrap(), "no cleanup");
    assert_eq!((TOOL.place_for_commands(), TOOL.home(Path::new("/r/tmp"))), ("/tmp/tool-home".to_string(), PathBuf::from("/r/tmp/tool-home")));
    write(&jar(&first, "a.jar"), "a");
    write(&index(&first), "index a");
    assert!(seeds.give_back(&first, None).unwrap());

    // Two homes start from it. Each has the jar, linked and read only, and its own index.
    let (second, third) = (home("b"), home("c"));
    assert_eq!(seeds.fill(&second, &wrapper).unwrap(), Some(1));
    assert_eq!(seeds.fill(&third, &wrapper).unwrap(), Some(1));
    let shared = jar(&second, "a.jar");
    assert_eq!(std::fs::metadata(&shared).unwrap().ino(), std::fs::metadata(jar(&third, "a.jar")).unwrap().ino());
    assert!(std::fs::metadata(&shared).unwrap().permissions().readonly());
    write(&index(&second), "index b");
    assert_eq!(std::fs::read_to_string(index(&third)).unwrap(), "index a", "the index is a copy of each home");

    let idle = home("idle");
    assert_eq!(seeds.fill(&idle, &wrapper).unwrap(), Some(1));
    write(&index(&idle), "index touched");
    assert!(!seeds.give_back(&idle, Some(1)).unwrap());
    assert_eq!(seeds.current(), Some(1));

    // The second gives back a snapshot with its new jar. The third started before that, so its
    // home lacks the jar of the second, and it gives back nothing.
    write(&jar(&second, "b.jar"), "b");
    assert!(seeds.give_back(&second, Some(1)).unwrap());
    write(&jar(&third, "c.jar"), "c");
    assert!(!seeds.give_back(&third, Some(1)).unwrap());
    let fourth = home("d");
    assert_eq!(seeds.fill(&fourth, &wrapper).unwrap(), Some(2));
    assert!(jar(&fourth, "a.jar").is_file() && jar(&fourth, "b.jar").is_file() && !jar(&fourth, "c.jar").exists());
    assert_eq!(std::fs::read_to_string(index(&fourth)).unwrap(), "index b");
    assert!(!seeds.snapshot(1).exists(), "an older snapshot goes");

    // A link that a command put into a home leads nowhere in the snapshot, and a home whose
    // cache is a link gives back nothing.
    let secret = root.join("secret.txt");
    write(&secret, "secret");
    std::os::unix::fs::symlink(&secret, jar(&fourth, "s.jar")).unwrap();
    write(&jar(&fourth, "d.jar"), "d");
    assert!(seeds.give_back(&fourth, Some(2)).unwrap());
    assert!(!seeds.snapshot(3).join(TOOL.fixed).join("g/m/1/s.jar").exists());
    let linked = home("e");
    assert_eq!(seeds.fill(&linked, &wrapper).unwrap(), Some(3));
    std::fs::remove_dir_all(linked.join(TOOL.snapshot)).unwrap();
    std::os::unix::fs::symlink(root.join("a/tmp/tool-home/caches/store"), linked.join(TOOL.snapshot)).unwrap();
    assert!(!seeds.give_back(&linked, Some(3)).unwrap());
    assert_eq!(seeds.current(), Some(3));
    std::fs::remove_dir_all(root).unwrap();
}
