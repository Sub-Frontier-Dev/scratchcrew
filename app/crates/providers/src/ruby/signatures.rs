//! Ruby code from RBS files, the signatures that come with Ruby. The classes that Ruby has built in,
//! such as `String`, are compiled, and their signatures with their comments are the only text about them
//! that an installation holds. The graph reads no RBS. So each class, module and method becomes
//! the same declaration in Ruby, and the types of a method become a comment in its body.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use super::super::files;
use super::installed::Ruby;
use super::rbs;

/// What the call `fetch` turns into Ruby code. The key of the library holds it as JSON.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Signatures {
    /// Each folder with RBS files, and its name below the target.
    folders: Vec<(String, PathBuf)>,
}

/// Signatures of RubyGems and of RBS itself, which are no part of the language.
const NOT_CORE: [&str; 2] = ["rubygems", "rbs"];

impl Signatures {
    /// The signatures in the folder of the gem `rbs`: those of the language, and those of the libraries that
    /// this Ruby has as compiled code. The other libraries are Ruby code, which the standard library shows
    /// itself.
    pub(super) fn of(gem: &Path, ruby: &Ruby) -> Option<Signatures> {
        let core = gem.join("core");
        if !core.is_dir() {
            return None;
        }
        let is_native = |file: String| ruby.compiled.as_ref().is_some_and(|folder| folder.join(file).is_file());
        // A file of JRuby that starts the Java code of a library does it with this call.
        let is_java = |file: String| files::text(&ruby.library.join(file)).is_ok_and(|text| text.contains("load_ext("));
        let is_compiled = |library: &str| {
            let path = library.replace('-', "/");
            is_native(format!("{path}.so")) || is_native(format!("{library}_core.so")) || is_java(format!("{path}.rb")) || is_java(format!("{path}/loader.rb"))
        };
        let libraries = files::entries(&gem.join("stdlib"), is_compiled).into_iter().map(|folder| (format!("stdlib/{}", files::name(&folder)), folder));
        Some(Signatures { folders: std::iter::once(("core".to_string(), core)).chain(libraries).collect() })
    }

    pub(super) fn key(&self) -> Result<String> {
        serde_json::to_string(self).context("cannot write the key of the signatures")
    }

    /// Each file with its place below the target.
    fn files(&self) -> Result<Vec<(PathBuf, PathBuf)>> {
        let mut found = Vec::new();
        for (name, folder) in &self.folders {
            for file in files::find(folder, &NOT_CORE, files::DEPTH, &|file| file.ends_with(".rbs"))? {
                let to = Path::new(name).join(file.strip_prefix(folder).unwrap_or(&file)).with_extension("rb");
                found.push((file, to));
            }
        }
        Ok(found)
    }

    /// Why files do not come out whole, each with its name. `write` leaves these out.
    pub(super) fn unreadable(&self) -> Result<Vec<String>> {
        let why = |(file, to): (PathBuf, PathBuf)| files::text(&file).and_then(|text| to_ruby(&text)).err().map(|e| format!("{}: {e:#}", to.with_extension("rbs").display()));
        Ok(self.files()?.into_iter().filter_map(why).collect())
    }

    pub(super) fn write(key: &str, target: &Path) -> Result<()> {
        let signatures: Signatures = serde_json::from_str(key).context("the key names no signatures")?;
        for (file, to) in signatures.files()? {
            let Ok(ruby) = files::text(&file).and_then(|text| to_ruby(&text)) else { continue };
            let to = target.join(to);
            std::fs::create_dir_all(to.parent().unwrap_or(target)).with_context(|| format!("cannot make the folder of {}", to.display()))?;
            std::fs::write(&to, ruby).with_context(|| format!("cannot write {}", to.display()))?;
        }
        Ok(())
    }
}

/// One declaration can go over several lines: until its brackets are closed, and further while a
/// line starts with the `|` of an overload. A file whose brackets or blocks do not fit together is an error, as
/// a part of its methods would be missing.
fn to_ruby(rbs: &str) -> Result<String> {
    let mut lines = rbs::lines(rbs)?.into_iter().filter(|line| !line.is_annotation).peekable();
    let mut out = String::new();
    // The declarations of an interface are no methods of a class.
    let mut in_interface = false;
    let mut blocks = 0;
    while let Some(line) = lines.next() {
        if line.text.is_empty() || line.text.starts_with('#') {
            out += &format!("{}{}\n", line.indent, line.text);
            continue;
        }
        let first_word = line.text.split(' ').next().unwrap_or_default();
        let code = line.without_comment();
        let has_types = !["class", "module", "interface", "end", "alias", "include", "extend", "prepend"].contains(&first_word);
        let (mut depth, mut whole) = (line.depth, vec![if has_types { &line.text } else { code }]);
        let mut more = Vec::new();
        while let Some(next) = lines.next_if(|next| depth > 0 || next.text.starts_with('|')) {
            depth += next.depth;
            more.push(next.text);
        }
        if depth != 0 {
            bail!("line {}: the brackets of this declaration do not fit together", line.number);
        }
        whole.extend(more.iter().map(String::as_str));
        let opens = first_word == "interface" || ["class", "module"].contains(&first_word) && !without_parameters(code).contains(" = ");
        let closes = code == "end" || opens && code.ends_with(" end");
        blocks += i32::from(opens) - i32::from(closes);
        if blocks < 0 {
            bail!("line {}: this `end` closes nothing", line.number);
        }
        in_interface |= first_word == "interface";
        let written = if in_interface { commented(&whole) } else { declaration(&whole) };
        in_interface &= !closes;
        for text in written {
            out += &format!("{}{text}\n", line.indent);
        }
    }
    if blocks > 0 {
        bail!("{blocks} classes or modules have no `end`");
    }
    Ok(out)
}

fn commented(lines: &[&str]) -> Vec<String> {
    lines.iter().map(|line| format!("# {line}")).collect()
}

/// `text` without the parts in square brackets, which are type parameters.
fn without_parameters(text: &str) -> String {
    let mut depth = 0;
    let keep = |c: &char| {
        depth += i32::from(*c == '[');
        let outside = depth == 0;
        depth -= i32::from(*c == ']');
        outside
    };
    text.chars().filter(keep).collect::<String>().trim_end().to_string()
}

/// The Ruby lines of a declaration. One that Ruby has no form for stays as a comment.
fn declaration(lines: &[&str]) -> Vec<String> {
    let Some((first, more)) = lines.split_first() else { return Vec::new() };
    let (word, rest) = first.split_once(' ').unwrap_or((first, ""));
    match word {
        "end" | "private" | "public" if rest.is_empty() => vec![word.into()],
        "private" | "public" if rest.starts_with("def ") => method(&format!("{word} def"), rest.get(4..).unwrap_or_default(), more),
        "def" => method("def", rest, more),
        "class" | "module" => {
            let plain = without_parameters(rest);
            match plain.split_once(" = ") {
                Some((name, other)) => vec![format!("{name} = {other}")],
                None => vec![format!("{word} {}", without_needs(&plain))],
            }
        }
        "alias" => match rest.split_once(' ') {
            Some((new, old)) if new.starts_with("self.") => method("def", &format!("{new}: alias of {}", old.trim()), &[]),
            Some((new, old)) => vec![format!("alias {} {}", unquoted(new), unquoted(old.trim()))],
            None => vec![(*first).into()],
        },
        "include" | "extend" | "prepend" if !rest.rsplit("::").next().unwrap_or(rest).starts_with('_') => vec![format!("{word} {}", without_parameters(rest))],
        "attr_reader" | "attr_writer" | "attr_accessor" if !rest.starts_with("self.") => match rest.split_once(':') {
            Some((name, kind)) => vec![format!("{word} :{} # {}", name.split(['(', ' ']).next().unwrap_or(name), kind.trim())],
            None => commented(lines),
        },
        _ => match first.split_once(": ") {
            Some((name, kind)) if name.starts_with(|c: char| c.is_ascii_uppercase()) && more.is_empty() => vec![format!("{name} = _ # {kind}")],
            _ => commented(lines),
        },
    }
}

/// The name of a module without the types that it needs. They follow a colon, and `::` is part of a name.
fn without_needs(name: &str) -> &str {
    let is_alone = |at: &usize| !name.get(..*at).is_some_and(|before| before.ends_with(':')) && !name.get(at + 1..).is_some_and(|after| after.starts_with(':'));
    let end = name.match_indices(':').map(|(at, _)| at).find(is_alone).unwrap_or(name.len());
    name.get(..end).unwrap_or(name).trim_end()
}

/// A name without the backquotes that can stand around it, as for a word of RBS. Alone, one is the name of a method.
fn unquoted(name: &str) -> String {
    if name.matches('`').count() == 2 { name.replace('`', "") } else { name.into() }
}

/// A method with its types as a comment. `rest` is its name, a colon and its first type.
fn method(word: &str, rest: &str, more: &[&str]) -> Vec<String> {
    // The name ends at a colon with a space or a line end after it: `self?.exist?: (path) -> bool`.
    let (name, kind) = rest.split_once(": ").or_else(|| rest.strip_suffix(':').map(|name| (name, ""))).unwrap_or((rest, ""));
    // `self?.` stands for a method of the module and of each object that includes it.
    let name = name.trim().replacen("self?.", "self.", 1);
    let name = unquoted(&name);
    let types = std::iter::once(kind.trim()).chain(more.iter().copied()).filter(|line| !line.is_empty());
    let mut lines = vec![format!("{word} {name}(*)")];
    lines.extend(types.map(|line| format!("  # {line}")));
    lines.push("end".into());
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn each_declaration_becomes_the_same_one_in_ruby() {
        let rbs = r##"# A list.
%a{annotate:rdoc:source:from=array.c}
class Array[unchecked out Elem] < Object
  include Enumerable[Elem]
  include Array::_Rand

  # Calls the block.
  def each_slice: (Integer n) { (::Array[Elem]) -> void } -> self
                | (Integer n) -> ::Enumerator[::Array[Elem], self]

  %a{pure} def []: (int index) -> Elem
  def self?.open: (
      String name, # with a ) in it
      ?mode: "(" | string
    ) -> Integer
  private def <=>: (untyped) -> Integer?
  def `class`: () -> Class
  def self?.`: (String) -> String
  alias map collect
  alias self.create self.open
  alias modulo `%`
  alias `slice` `[]`
  alias ` map
  attr_reader size (@n): Integer
  attr_accessor self.shared: bool

  type index = Integer
             | Range[Integer]
  interface _Rand
    def rand: (Integer max) -> Integer
  end
  private
  def last: () -> Elem
  MAX: Integer
  @hidden: String
end
module Comparable : _WithSpaceship
end
module Enumerable[unchecked out Elem]: _Each[Elem]
end
module Net::HTTP::Parts:Net::HTTP
end
class Thread::Queue[E = untyped] < Object
end
class Mutex = Thread::Mutex
$stdout: IO
"##;
        let ruby = r##"# A list.
class Array < Object
  include Enumerable
  # include Array::_Rand

  # Calls the block.
  def each_slice(*)
    # (Integer n) { (::Array[Elem]) -> void } -> self
    # | (Integer n) -> ::Enumerator[::Array[Elem], self]
  end

  def [](*)
    # (int index) -> Elem
  end
  def self.open(*)
    # (
    # String name, # with a ) in it
    # ?mode: "(" | string
    # ) -> Integer
  end
  private def <=>(*)
    # (untyped) -> Integer?
  end
  def class(*)
    # () -> Class
  end
  def self.`(*)
    # (String) -> String
  end
  alias map collect
  def self.create(*)
    # alias of self.open
  end
  alias modulo %
  alias slice []
  alias ` map
  attr_reader :size # Integer
  # attr_accessor self.shared: bool

  # type index = Integer
  # | Range[Integer]
  # interface _Rand
    # def rand: (Integer max) -> Integer
  # end
  private
  def last(*)
    # () -> Elem
  end
  MAX = _ # Integer
  # @hidden: String
end
module Comparable
end
module Enumerable
end
module Net::HTTP::Parts
end
class Thread::Queue < Object
end
Mutex = Thread::Mutex
# $stdout: IO
"##;
        assert_eq!(to_ruby(rbs).unwrap(), ruby);
    }

    /// A `#`, a quote or a bracket in a name, a text or an annotation is no comment and no bracket of RBS.
    #[test]
    fn no_form_of_rbs_hides_the_methods_after_it() {
        for form in [
            "%a{deprecated: Use #min_version= and #max_version= instead}",
            "%a{see a #b} %a(or ( #c) %a[d [ #e] %a|f #} g| %a<h #( i>",
            "%a{over\n  two # lines\n}",
            "def one: %a{implicitly returns # nil} (\n    String a) -> void",
            "def one: (\" # (\" | ' # [' | \"\\\" # {\") -> void",
            "def one: (:\" # (\" | :' # [' | :[] | :[]= | :$\" | :a?) -> void",
            "def `one # (`: () -> void",
            "def `: (String) -> void",
            "def %: (untyped) -> void",
            "def []: (Integer) -> void",
            "$\": Array[String]",
            "$': String?",
            "$`: String?",
            "class Two = One # a comment ( with {",
            "class Three < One end # end",
            "module Four # = five (\n  end # four [",
            "# a comment (\n  #with {",
        ] {
            for before in ["", "  # A comment \" with '\n"] {
                let ruby = to_ruby(&format!("class A # = B\n{before}  {form}\n  def last: () -> void # it's (\nend\n")).unwrap_or_else(|e| panic!("{form}: {e:#}"));
                assert!(ruby.starts_with("class A\n") && ruby.contains("\n  def last(*)\n    # () -> void # it's (\n  end\nend\n"), "{form}: {ruby}");
            }
        }
    }

    #[test]
    fn a_file_that_does_not_come_out_whole_is_named() {
        for (text, why) in [
            ("class A\n  def x: (\n  def y: () -> void\nend\n", "line 2: the brackets"),
            ("class A\n  def x: () -> [String\nend\n", "line 2: the brackets"),
            ("]}", "line 1: the brackets"),
            ("class A\n", "no `end`"),
            ("end", "line 1: this `end`"),
            ("\n%a{never closed", "line 2: %a{ has no end"),
            ("\n\ndef x: (\"a) -> void", "line 3: \" has no end"),
        ] {
            assert!(format!("{:#}", to_ruby(text).unwrap_err()).contains(why), "{text}");
        }
        // Text of another language does not stop the program.
        for text in ["alias a", "é: é\n| ü", "\r\n", "%"] {
            to_ruby(text).unwrap();
        }
        let at = Folder::new("scratchcrew-ruby-rbs");
        at.file("rbs/core/good.rbs", "class A\nend\n");
        at.file("rbs/core/io/bad.rbs", "class B\n  def x: (\nend\n");
        let signatures = Signatures::of(&at.join("rbs"), &Ruby::default()).unwrap();
        let named = signatures.unreadable().unwrap();
        assert!(named.len() == 1 && named[0].starts_with("core/io/bad.rbs: line 2"), "{named:?}");
        Signatures::write(&signatures.key().unwrap(), &at.join("out")).unwrap();
        assert!(at.join("out/core/good.rb").is_file() && !at.join("out/core/io/bad.rb").exists());
    }

    #[test]
    fn the_signatures_are_those_of_the_language_and_of_compiled_libraries() {
        let at = Folder::new("scratchcrew-ruby-rbs");
        for file in
            ["core/array.rbs", "core/io/wait.rbs", "core/rubygems/version.rbs", "stdlib/date/0/date.rbs", "stdlib/io-console/0/console.rbs", "stdlib/optparse/0/optparse.rbs"]
        {
            at.file(&format!("rbs/{file}"), "class A\nend\n");
        }
        for file in ["date_core.so", "io/console.so"] {
            at.file(&format!("compiled/{file}"), "");
        }
        // Another program of the language starts the compiled part from a file of its library.
        at.file("rbs/stdlib/strscan/0/strscan.rbs", "class A\nend\n");
        at.file("library/strscan.rb", "require 'strscan.jar'\nJRuby::Util.load_ext('x')\n");
        at.file("library/optparse.rb", "class OptionParser\nend\n");
        let ruby = Ruby { library: at.join("library"), compiled: Some(at.join("compiled")), ..Default::default() };
        let signatures = Signatures::of(&at.join("rbs"), &ruby).unwrap();
        Signatures::write(&signatures.key().unwrap(), &at.join("out")).unwrap();
        let mut found: Vec<String> =
            files::find(&at.join("out"), &[], 6, &|_| true).unwrap().iter().map(|f| f.strip_prefix(at.join("out")).unwrap().display().to_string()).collect();
        found.sort();
        assert_eq!(found, ["core/array.rb", "core/io/wait.rb", "stdlib/date/0/date.rb", "stdlib/io-console/0/console.rb", "stdlib/strscan/0/strscan.rb"]);
        assert_eq!(Signatures::of(&at.join("none"), &ruby), None);
        assert!(Signatures::write("no key", &at.join("out")).is_err());
    }
}
