//! The output of `javap` as Java files. `javap` prints forms that are no Java, such as a constructor without a body or
//! a parameter without a name. A parser loses such a line, and often the members around it too.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

/// Raise it when the files get another text, so that the index writes an older copy again.
pub(super) const FORM: &str = "java 3";
const HEAD: &str = "// Signatures of a compiled class. The bodies and the names of the parameters are not known.\n";
/// The words that `javap` itself writes into a line. The other keywords are always names there.
const OF_JAVAP: [&str; 31] = [
    "abstract",
    "boolean",
    "byte",
    "char",
    "class",
    "default",
    "double",
    "enum",
    "extends",
    "final",
    "float",
    "implements",
    "int",
    "interface",
    "long",
    "native",
    "package",
    "private",
    "protected",
    "public",
    "short",
    "static",
    "strictfp",
    "super",
    "synchronized",
    "this",
    "throws",
    "transient",
    "void",
    "volatile",
    "import",
];
/// Other languages of the JVM and programs that shorten names use these words as names.
const KEYWORDS: [&str; 53] = [
    "abstract",
    "assert",
    "boolean",
    "break",
    "byte",
    "case",
    "catch",
    "char",
    "class",
    "const",
    "continue",
    "default",
    "do",
    "double",
    "else",
    "enum",
    "extends",
    "false",
    "final",
    "finally",
    "float",
    "for",
    "goto",
    "if",
    "implements",
    "import",
    "instanceof",
    "int",
    "interface",
    "long",
    "native",
    "new",
    "null",
    "package",
    "private",
    "protected",
    "public",
    "return",
    "short",
    "static",
    "strictfp",
    "super",
    "switch",
    "synchronized",
    "this",
    "throw",
    "throws",
    "transient",
    "true",
    "try",
    "void",
    "volatile",
    "while",
];

/// The output of `javap` as one file for each class, with its path.
pub(super) fn files(text: &str) -> Vec<(PathBuf, String)> {
    static CLASS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:class|interface|enum)\s+([^\s<{]+)").expect("the pattern is valid"));
    static END: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^\}(?:\n|\z)").expect("the pattern is valid"));
    let mut found = Vec::new();
    for block in END.split(text) {
        let mut lines = block.lines().filter(|line| !line.starts_with("Compiled from"));
        let Some((head, full)) = lines.by_ref().find_map(|line| CLASS.captures(line).map(|class| (line, class[1].to_string()))) else { continue };
        let (package, simple) = full.rsplit_once('.').unwrap_or(("", &full));
        // The comments of a package have no members.
        if simple == "package-info" {
            continue;
        }
        let mut file = HEAD.to_string();
        if !package.is_empty() {
            file += &format!("package {};\n\n", as_java(package));
        }
        file += &with_names(&head.replacen(&full, simple, 1), simple);
        file.push('\n');
        for member in lines.filter_map(|line| member(line, &full, simple)) {
            file += &member;
            file.push('\n');
        }
        file += "}\n";
        found.push((Path::new(&package.replace('.', "/")).join(format!("{simple}.java")), file));
    }
    found
}

/// A line of `javap` with a member of the class `full` as Java. None for a block that has no name.
fn member(line: &str, full: &str, simple: &str) -> Option<String> {
    if line.ends_with("static {};") {
        return None;
    }
    let constructor = format!(" {full}(");
    let is_constructor = line.contains(&constructor);
    let own = line.replacen(&constructor, &format!(" {simple}("), 1);
    let Some((start, (parameters, end))) = own.split_once('(').and_then(|(start, rest)| Some((start, rest.rsplit_once(')')?))) else {
        return Some(with_names(&own, own.trim_end_matches(';').rsplit(' ').next().unwrap_or_default()));
    };
    let end = if is_constructor { format!("{} {{ /* compiled code */ }}", end.trim_end_matches(';')) } else { end.to_string() };
    let name = start.rsplit(' ').next().unwrap_or_default();
    Some(with_names(&format!("{start}({}){end}", named(parameters)), name))
}

/// The types of parameters, each with a name behind it.
fn named(parameters: &str) -> String {
    if parameters.is_empty() {
        return String::new();
    }
    let (mut named, mut depth, mut count) = (String::new(), 0_usize, 1_usize);
    for c in parameters.chars() {
        match c {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                named += &format!(" p{count}");
                count += 1;
            }
            _ => {}
        }
        named.push(c);
    }
    format!("{named} p{count}")
}

/// The line with names that Java accepts. If `name`, which the line declares, gets another form, a comment has the
/// real one: Kotlin has names such as `delay-VtjQ1oo`, and Scala has the class `package` beside `package$`.
fn with_names(line: &str, name: &str) -> String {
    let java = if KEYWORDS.contains(&name) { format!("{name}_") } else { name.replace('-', "$") };
    if java == name {
        return as_java(line);
    }
    // The name stands before the parameters or at the end, and a type before it can be the same word.
    let at = line.find('(').or_else(|| line.find(" {")).unwrap_or(line.len());
    let at = line.get(..at).and_then(|start| start.rfind(name)).unwrap_or(0);
    let (before, after) = (line.get(..at).unwrap_or_default(), line.get(at + name.len()..).unwrap_or_default());
    format!("{}{java}{} // {name}", as_java(before), as_java(after))
}

/// `text` with types that Java accepts. `javap` writes the types behind a `throws` with slashes if one of them is
/// a type parameter.
fn as_java(text: &str) -> String {
    static TYPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\w$][\w$./-]*").expect("the pattern is valid"));
    let valid = |found: &regex::Captures<'_>| {
        let path = found[0].replace('-', "$").replace('/', ".");
        let is_name = |part: &str| KEYWORDS.contains(&part) && (path.contains('.') || !OF_JAVAP.contains(&part));
        path.split('.').map(|part| if is_name(part) { format!("{part}_") } else { part.to_string() }).collect::<Vec<_>>().join(".")
    };
    TYPE.replace_all(text, valid).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_class_becomes_a_file_of_its_package() {
        let text = "Compiled from \"Core.java\"\npublic class io.demo.Core {\n  public io.demo.Core(int);\n  static {};\n  public static {};\n  public void run();\n}\ninterface io.demo.package-info {\n}\npublic interface Top {\n}\n";
        let of = |start: &str, body: &str| format!("{HEAD}{start}{body}");
        let core = of("package io.demo;\n\n", "public class Core {\n  public Core(int p1) { /* compiled code */ }\n  public void run();\n}\n");
        assert_eq!(files(text), [(PathBuf::from("io/demo/Core.java"), core), (PathBuf::from("Top.java"), of("", "public interface Top {\n}\n"))]);
    }

    #[test]
    fn each_member_is_java_and_keeps_its_types() {
        for (line, java) in [
            ("  public a.Core();", "  public Core() { /* compiled code */ }"),
            ("  protected a.Core(int, java.util.Map<K, V>) throws a.Bad;", "  protected Core(int p1, java.util.Map<K, V> p2) throws a.Bad { /* compiled code */ }"),
            ("  public <T> a.Core(T);", "  public <T> Core(T p1) { /* compiled code */ }"),
            ("  public default int area(int);", "  public default int area(int p1);"),
            ("  public a.Core with(a.Core, long[], java.lang.Object...);", "  public a.Core with(a.Core p1, long[] p2, java.lang.Object... p3);"),
            ("  public static final a.Core MOST;", "  public static final a.Core MOST;"),
            // Kotlin and Scala.
            ("  public static final long delay-VtjQ1oo(long);", "  public static final long delay$VtjQ1oo(long p1); // delay-VtjQ1oo"),
            ("  public <A$> F void(F);", "  public <A$> F void_(F p1); // void"),
            ("  public void void();", "  public void void_(); // void"),
            ("  public final a.X-Part in(a.X-Part);", "  public final a.X$Part in(a.X$Part p1);"),
            ("  public static final int new;", "  public static final int new_; // new"),
            // A type parameter behind `throws`, and types with short names.
            (
                "  public static <X extends java.lang.Throwable> void run() throws java/io/IOException, X;",
                "  public static <X extends java.lang.Throwable> void run() throws java.io.IOException, X;",
            ),
            ("  public <X> a.Core(int) throws X, a/b/Bad;", "  public <X> Core(int p1) throws X, a.b.Bad { /* compiled code */ }"),
            ("  public internal.if j;", "  public internal.if_ j;"),
            ("  final do.int a(java.util.List<x.new>, if...) throws a.for;", "  final do_.int_ a(java.util.List<x.new_> p1, if_... p2) throws a.for_;"),
            ("  if if(if);", "  if_ if_(if_ p1); // if"),
        ] {
            assert_eq!(member(line, "a.Core", "Core").as_deref(), Some(java), "{line}");
        }
        let class = files("public final class okio.-Util {\n  public okio.-Util();\n}\n");
        let text = format!("{HEAD}package okio;\n\npublic final class $Util {{ // -Util\n  public $Util() {{ /* compiled code */ }} // -Util\n}}\n");
        assert_eq!(class, [(PathBuf::from("okio/-Util.java"), text)]);
    }
}
