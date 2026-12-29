//! Whether a build file builds C or C++ code. Make, SCons and qmake build other languages too, and their files name
//! C files for other reasons, such as to remove them. So a word in the text proves nothing. This module reads what a
//! file runs and what it makes. It starts no program, because a build file can do anything.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::Result;
use regex::Regex;

use super::{has_name, sources};
use crate::files;
use crate::python::code::{Part, parts};

/// The build files of Make. One with the ending `mk` is a part of another one, or stands alone as on Android.
const MAKE: [&str; 4] = ["Makefile", "makefile", "GNUmakefile", "*.mk"];
const SCONS: [&str; 2] = ["SConstruct", "SConscript"];
const QMAKE: [&str; 2] = ["*.pro", "*.pri"];
/// The build files that need a proof.
pub(super) const SHARED: [&str; 8] = [MAKE[0], MAKE[1], MAKE[2], MAKE[3], SCONS[0], SCONS[1], QMAKE[0], QMAKE[1]];

/// Words before the command itself.
const BEFORE: [&str; 18] = ["ccache", "sccache", "distcc", "env", "time", "nice", "sudo", "exec", "command", "zig", "libtool", "if", "then", "else", "do", "while", "!", "{"];
/// The start of the variables that Make itself sets to a command with a compiler, such as `COMPILE.c`.
const OF_MAKE: [&str; 3] = ["COMPILE.", "LINK.", "PREPROCESS."];
/// A value that names itself would grow without an end.
const LONGEST: usize = 100_000;

/// Files that belong to another build file. Alone, one of them only builds a library for a project in another language.
const PARTS: [&str; 2] = ["*.cmake", "*.wrap"];

/// Those of `files` that build C or C++ code. None if nothing but parts of a build is there.
pub(super) fn of_c(files: Vec<PathBuf>) -> Result<Vec<PathBuf>> {
    let found = files.into_iter().filter_map(|path| builds_c(&path).map(|builds| builds.then_some(path)).transpose()).collect::<Result<Vec<_>>>()?;
    let is_whole = found.iter().any(|path| !has_name(&PARTS, &files::name(path)));
    Ok(if is_whole { found } else { Vec::new() })
}

/// False for a build file that can be one of another language and shows no C or C++ code that it builds.
fn builds_c(path: &Path) -> Result<bool> {
    let name = files::name(path);
    if !has_name(&SHARED, &name) {
        return Ok(true);
    }
    let text = files::text(path)?;
    Ok(if has_name(&MAKE, &name) {
        Makefile::read(path, &text).builds_c()
    } else if has_name(&SCONS, &name) {
        of_scons(&text)
    } else {
        of_qmake(&text)
    })
}

/// SCons has a function for each kind of result. The function for Java, for one, has another name.
fn of_scons(text: &str) -> bool {
    static BUILDER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b(?:Program|(?:Static|Shared)?Library|LoadableModule|(?:Static|Shared)?Object)\s*\(").expect("the pattern is valid"));
    // A text stays apart from the code around it.
    let code: String = parts(text).iter().map(|part| if let Part::Code(code) = part { code } else { "''" }).collect();
    BUILDER.is_match(&code)
}

/// A file with this ending can also be one of ProGuard, Prolog or IDL. A program in Python has one for its translations.
fn of_qmake(text: &str) -> bool {
    static TEMPLATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^\s*TEMPLATE\s*=\s*(?:app|lib)\b").expect("the pattern is valid"));
    static FILES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^\s*(?:SOURCES|HEADERS)\s*[+*]?=(.*)$").expect("the pattern is valid"));
    let text = joined(text);
    TEMPLATE.is_match(&text) || FILES.captures_iter(&text).any(|found| words(&found[1]).any(sources::is_source))
}

/// The text with each command in one line.
fn joined(text: &str) -> String {
    text.replace("\r\n", "\n").replace("\\\n", " ")
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| c.is_whitespace() || "()=,;'\"".contains(c)).filter(|word| !word.is_empty())
}

/// What a file for Make says, with the files that it includes.
#[derive(Default)]
struct Makefile {
    /// The folder in which Make runs.
    folder: PathBuf,
    values: BTreeMap<String, String>,
    rules: Vec<Rule>,
}

#[derive(Default)]
struct Rule {
    targets: String,
    needs: String,
    commands: Vec<String>,
}

impl Makefile {
    fn read(path: &Path, text: &str) -> Makefile {
        let mut file = Makefile { folder: path.parent().map(Path::to_path_buf).unwrap_or_default(), ..Makefile::default() };
        let mut done = vec![path.to_path_buf()];
        file.add(text, &mut done);
        file
    }

    fn add(&mut self, text: &str, done: &mut Vec<PathBuf>) {
        static VALUE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(?:export\s+|override\s+)*([\w.-]+)\s*(\+|\?|!|:{1,3})?=\s*(.*)$").expect("the pattern is valid"));
        static INCLUDE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*[-s]?include\s+(.+)$").expect("the pattern is valid"));
        static RULE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([^\t#=:][^#=:]*?)\s*&?::?(?:([^=;].*?)?(?:;(.*))?)?$").expect("the pattern is valid"));
        for line in joined(text).lines() {
            if let Some(command) = line.strip_prefix('\t') {
                if let Some(rule) = self.rules.last_mut() {
                    rule.commands.push(command.to_string());
                }
                continue;
            }
            let line = line.split(" #").next().filter(|line| !line.trim_start().starts_with('#')).unwrap_or_default().trim_end();
            if let Some(found) = VALUE.captures(line) {
                let value = self.values.entry(found[1].to_string()).or_default();
                match found.get(2).map(|kind| kind.as_str()) {
                    Some("+") => *value = format!("{value} {}", &found[3]),
                    _ => *value = found[3].to_string(),
                }
            } else if let Some(found) = INCLUDE.captures(line) {
                for name in words(&self.expanded(&found[1])).map(str::to_string).collect::<Vec<_>>() {
                    self.include(&name, done);
                }
            } else if let Some(found) = RULE.captures(line) {
                let part = |at: usize| found.get(at).map_or("", |part| part.as_str()).to_string();
                self.rules.push(Rule { targets: part(1), needs: part(2), commands: Some(part(3)).filter(|command| !command.is_empty()).into_iter().collect() });
            }
        }
    }

    fn include(&mut self, name: &str, done: &mut Vec<PathBuf>) {
        for path in self.matches(name) {
            if !done.contains(&path)
                && let Ok(text) = files::text(&path)
            {
                done.push(path);
                self.add(&text, done);
            }
        }
    }

    /// The text with the values of its variables. A call of a function of Make keeps its arguments.
    fn expanded(&self, text: &str) -> String {
        static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\$[({]([\w.-]+)(?::([^=(){}$]*)=([^=(){}$]*))?[)}]").expect("the pattern is valid"));
        let mut text = text.to_string();
        for _ in 0..8 {
            let new = NAME.replace_all(&text, |found: &regex::Captures| {
                let Some(value) = self.values.get(&found[1]).filter(|value| !value.is_empty()) else { return found[0].to_string() };
                match (found.get(2), found.get(3)) {
                    // What a function gives is not known here, so the new ending stands beside it.
                    (Some(_), Some(new)) if value.contains('$') => format!("{value} {}", new.as_str()),
                    (Some(old), Some(new)) => {
                        let ends = |word: &str| word.strip_suffix(old.as_str().trim_start_matches('%')).map(|start| format!("{start}{}", new.as_str().trim_start_matches('%')));
                        value.split_whitespace().map(|word| ends(word).unwrap_or_else(|| word.to_string())).collect::<Vec<_>>().join(" ")
                    }
                    _ => value.clone(),
                }
            });
            if new == text || new.len() > LONGEST {
                break;
            }
            text = new.into_owned();
        }
        text
    }

    /// The files that a word names. It can have one `*` or, in a pattern of Make, one `%`.
    fn matches(&self, word: &str) -> Vec<PathBuf> {
        let path = self.folder.join(word);
        let name = files::name(&path).replace('%', "*");
        if !name.contains('*') {
            return Some(path).filter(|path| path.is_file()).into_iter().collect();
        }
        let folder = path.parent().map(Path::to_path_buf).unwrap_or_default();
        files::entries(&folder, |own| has_name(&[&name], own)).into_iter().filter(|path| path.is_file()).collect()
    }

    fn names_code(&self, text: &str) -> bool {
        words(text).filter(|word| sources::is_source(word) && !sources::is_header(word)).any(|word| !self.matches(word).is_empty())
    }

    /// True if Make has a rule of its own that makes `target` from C or C++ code: `main.o` or `main` from `main.c`.
    fn makes_itself(&self, target: &str) -> bool {
        let path = self.folder.join(target);
        let stem = files::name(&path);
        let stem = stem.strip_suffix(".o").unwrap_or(&stem);
        let is_code =
            |name: &str| name.strip_prefix(stem).is_some_and(|end| end.starts_with('.') && end.matches('.').count() == 1 && sources::is_source(name) && !sources::is_header(name));
        !stem.is_empty() && !target.contains(['*', '%', '$']) && path.parent().is_some_and(|folder| files::entries(folder, is_code).iter().any(|path| path.is_file()))
    }

    /// The names of the variables that the rules use, also inside of another one.
    fn used(&self) -> BTreeSet<String> {
        static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\$[({]([\w.-]+)").expect("the pattern is valid"));
        let names = |text: &str| NAME.captures_iter(text).map(|found| found[1].to_string()).collect::<Vec<_>>();
        let mut open: Vec<String> = self.rules.iter().flat_map(|rule| [&rule.targets, &rule.needs].into_iter().chain(&rule.commands)).flat_map(|text| names(text)).collect();
        let mut used = BTreeSet::new();
        while let Some(name) = open.pop() {
            open.extend(self.values.get(&name).filter(|_| !used.contains(&name)).map(|value| names(value)).unwrap_or_default());
            used.insert(name);
        }
        used
    }

    fn builds_c(&self) -> bool {
        let runs = |rule: &Rule| rule.commands.iter().any(|command| is_compile(&self.expanded(command)));
        if self.rules.iter().any(runs) {
            return true;
        }
        // Make uses no rule of its own for a target with commands and for one that is no file.
        let made = |rule: &Rule| {
            let text = if rule.targets == ".PHONY" { &rule.needs } else { &rule.targets };
            let is_done = rule.targets == ".PHONY" || !rule.commands.is_empty();
            words(&self.expanded(text)).filter(|_| is_done).map(str::to_string).collect::<Vec<_>>()
        };
        let own: Vec<String> = self.rules.iter().flat_map(made).collect();
        let is_made = |text: &str| {
            let text = self.expanded(text);
            // The arguments of a function name the code, as in `$(patsubst %.c,%.o,$(wildcard *.c))`.
            text.contains("$(") && text.contains(".o") && self.names_code(&text) || words(&text).any(|word| !own.iter().any(|own| own == word) && self.makes_itself(word))
        };
        if self.rules.iter().filter(|rule| !rule.targets.starts_with('.')).any(|rule| is_made(&rule.needs) || rule.commands.is_empty() && is_made(&rule.targets)) {
            return true;
        }
        // The rules above say what happens with a list that one of them uses. Another list is for a file that is not
        // here, such as the rules of a kernel or of Android.
        let used = self.used();
        self.values.iter().filter(|(name, _)| !used.contains(*name)).map(|(_, value)| self.expanded(value)).any(|value| {
            // The build of the kernel only gets the names of the objects, as in `obj-m += main.o`.
            self.names_code(&value) || words(&value).any(|word| word.ends_with(".o") && self.makes_itself(word))
        })
    }
}

/// True if one of the commands in a line starts a compiler of C or C++.
fn is_compile(line: &str) -> bool {
    static COMPILER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:[\w.+-]*-)?(?:gcc|g\+\+|cc|c\+\+|clang|clang\+\+|icc|icpc|icx|icpx|tcc|mpicc|mpicxx|mpic\+\+|emcc|em\+\+)(?:-?\d[\d.]*)?$").expect("the pattern is valid")
    });
    static VARIABLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\$[({]([\w.]+)[)}]$").expect("the pattern is valid"));
    static ASSIGNS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\w+=").expect("the pattern is valid"));
    line.split(['&', '|', ';', '\n', '`']).any(|command| {
        let command = command.trim_start().trim_start_matches(['@', '-', '+', '(']);
        // An option of a program such as `libtool` or `nice` stands before the command too.
        let words = command.split_whitespace().skip_while(|word| ASSIGNS.is_match(word) || word.starts_with('-') || BEFORE.contains(word));
        let is_compiler = |name: &str| name.ends_with("CC") || name.ends_with("CXX") || OF_MAKE.iter().any(|start| name.starts_with(start));
        // A variable without a value here can hold nothing, as in `$(Q)$(CC)`, or a prefix, as in `$(CROSS)gcc`.
        words
            .map(|word| match VARIABLE.captures(word) {
                Some(found) => is_compiler(&found[1]).then_some(true),
                None => Some(COMPILER.is_match(word.rsplit(['/', ')', '}']).next().unwrap_or(word))),
            })
            .find_map(|is_compiler| is_compiler)
            .unwrap_or(false)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const C: &str = "a.c";

    /// The build file with its text, the other files beside it, and whether it builds C or C++ code.
    #[test]
    fn a_build_file_counts_only_if_it_builds_c_code() {
        let cases: &[(&str, &str, &[&str], bool)] = &[
            // A compiler in a command.
            ("Makefile", "all:\n\tgcc -o prog *.c\n", &[C], true),
            ("makefile", "all:\n\t@g++ -o prog main.C -lz\n", &["main.C"], true),
            ("Makefile", "shop: src/main.o\n\t$(CXX) -o $@ $^\n", &[C], true),
            ("Makefile", "%.o: %.c\n\tmkdir -p out && ${CC} -c $<\n", &[C], true),
            ("Makefile", "x.o:; ccache clang-18 -c x.c\n", &[C], true),
            ("Makefile", "TOOL = $(CROSS)gcc\nall:\n\tFLAGS=1 $(TOOL) \\\n\t  -c a.c\n", &[C], true),
            ("Makefile", "all:\n\t/opt/bin/x86_64-w64-mingw32-gcc-13 a.c\n", &[C], true),
            // The rules that Make has itself.
            ("Makefile", "CC=gcc\nall: a.o\n", &[C], true),
            ("Makefile", "all: prog\nprog: main util\n", &["main.c"], true),
            ("Makefile", "OBJS := main.o \\\n  util.o\nprog: $(OBJS)\n\t$(LD) -o $@ $^\n", &["main.cpp"], true),
            ("GNUmakefile", "SRC = $(wildcard src/*.c)\nprog: $(SRC:.c=.o)\n\t./link.sh\n", &["src/a.c"], true),
            ("Makefile", "prog: $(patsubst %.c,%.o,$(wildcard *.c))\n\t./link.sh\n", &[C], true),
            ("Makefile", "obj-m += main.o\nall:\n\t$(MAKE) -C /lib/modules/x/build M=$(PWD) modules\n", &["main.c"], true),
            ("Makefile", "all:\n\t$(Q)$(HOSTCC) -c a.c\n", &[C], true),
            ("Makefile", "all:\n\t$(QUIET) $(COMPILE.c) a.c\n", &[C], true),
            ("Makefile", "define rule\n$(1): $(2)\n\t$(Q) gcc -o $(1) $(2)\nendef\n$(eval $(call rule,a,a.c))\n", &[C], true),
            // A part in another file.
            ("Makefile", "include rules.mk\n", &["src/main.c", "rules.mk:SRC=$(wildcard src/*.c)\n"], true),
            ("Makefile", "D = mk\n-include $(D)/*.mk\n", &[C, "mk/a.mk:all:\n\tcc a.c\n"], true),
            ("Makefile", "include Makefile\ninclude nowhere.mk\nA = $(A) $(A)\n", &[C], false),
            ("Android.mk", "LOCAL_SRC_FILES := a.c\ninclude $(BUILD_SHARED_LIBRARY)\n", &[C], true),
            // Python, PHP, Go and others with C files beside the build file.
            ("Makefile", "test:\n\tpytest\nclean:\n\trm -rf build *.so *.o x.c\n", &["x.c"], false),
            ("Makefile", "test: x.so\nx.so: x.c\n\tpython setup.py build_ext --inplace\n", &["x.c"], false),
            ("Makefile", "CODE_C := $(wildcard *.c)\nCODE = $(CODE_C) a.py\nall: $(CODE)\n\tpython setup.py build\n", &[C], false),
            ("Makefile", "x.c: x.pyx\n\tcython $<\n", &["x.c"], false),
            ("Makefile", "CODE = $(wildcard *.c)\nformat:\n\tclang-format -i $(CODE)\n", &[C], false),
            ("Makefile", "deploy:\n\trsync a.php host.cc:\n", &["conf.inc"], false),
            ("Makefile", "build:\n\tCGO_ENABLED=1 CC=gcc go build ./...\n", &["shim.c"], false),
            ("Makefile", "build:\n\tgo build -ldflags \"-X main.url=example.c\" ./...\n", &["shim.c"], false),
            ("Makefile", "# all: a.o\nhtml: # a.o\n\t# gcc a.c\n\tsphinx-build\n", &[C], false),
            ("Makefile", "a:\n\tnode build.js\n", &[C], false),
            ("Makefile", ".PHONY: all a\nall: a\n\techo gcc\na:\nOLD = a.o\nclean:\n\trm -f $(OLD)\n", &[C], false),
            // SCons.
            ("SConstruct", "Program(\"a.c\")\n", &[C], true),
            ("SConscript", "env.SharedLibrary('x', Glob('*.c'))\n", &[C], true),
            ("SConstruct", "SConscript('src/SConscript')\n# Program('a.c')\nJava('classes', 'src')\n", &[C], false),
            ("SConstruct", "\"\"\"Program('a.c')\"\"\"\nprint('Library(1)')\nJava('classes', 'src')\n", &[C], false),
            ("SConstruct", "print('# built by') or Program('a.c')\n", &[C], true),
            // qmake, and other files with its ending.
            ("shop.pro", "SOURCES += \\\n  a.cpp\n", &["a.cpp"], true),
            ("shop.pro", "TEMPLATE = app\ninclude(a.pri)\n", &["a.cpp"], true),
            ("app.pro", "SOURCES += app.py\nTRANSLATIONS = app_de.ts\n", &[C], false),
            ("proguard.pro", "-keep class a.c { *; }\n", &[C], false),
            // The tool of the other build files is one for C.
            ("CMakeLists.txt", "", &[], true),
            ("fribidi.cmake", "", &[C], false),
        ];
        for (name, text, others, expected) in cases {
            let root = scratchcrew_testing::Folder::new("c-proof");
            root.file(name, text);
            for other in *others {
                let (path, text) = other.split_once(':').unwrap_or((other, ""));
                root.file(path, text);
            }
            assert_eq!(!of_c(vec![root.0.join(name)]).unwrap().is_empty(), *expected, "{name}:\n{text}");
        }
    }
}
