//! How a file writes the name of a library: the one form for comparisons, the escapes of the formats, and what can
//! follow a name, such as a version. This module owns these rules for all languages. If a text has two readings,
//! both count.

/// The marks that stand between the parts of a name.
const MARKS: [char; 3] = ['-', '_', '.'];

/// The endings of archives, packages and compiled files.
const FILES: &[&str] = &[
    "7z", "a", "aar", "asc", "br", "bz2", "conda", "crate", "deb", "dll", "dylib", "ear", "egg", "exe", "gem", "git", "gz", "jar", "json", "lib", "lock", "lz4", "md5", "module",
    "msi", "nupkg", "nuspec", "phar", "pom", "rock", "rockspec", "rpm", "sha1", "sha256", "sha512", "sig", "snupkg", "so", "tar", "tbz", "tgz", "toml", "txz", "war", "whl", "xml",
    "xz", "yaml", "yml", "z", "zip", "zst",
];
/// What a linker and its files write in front of the name of a library, as in `-lname` and `libname.so`.
const LINKED: [&str; 2] = ["-l", "lib"];
/// The endings of files with code.
const CODE: &[&str] = &["cjs", "cs", "css", "go", "h", "hpp", "java", "js", "jsx", "kt", "lua", "mjs", "php", "py", "rb", "rs", "ts", "tsx"];
/// A word that names a release and no library.
const RELEASES: &[&str] = &["latest", "snapshot"];
/// A word that can be a part of a name too, such as in `github-release`.
const DETAILS: &[&str] = &[
    "aarch64",
    "all",
    "alpha",
    "amd64",
    "any",
    "arm64",
    "beta",
    "bin",
    "canary",
    "classes",
    "darwin",
    "dev",
    "dist",
    "final",
    "gnu",
    "i686",
    "javadoc",
    "linux",
    "macos",
    "min",
    "musl",
    "next",
    "nightly",
    "noarch",
    "none",
    "osx",
    "post",
    "pre",
    "preview",
    "rc",
    "release",
    "sources",
    "src",
    "stable",
    "tests",
    "universal",
    "win",
    "windows",
    "x64",
    "x86",
];

/// What a part of a name says beside the name.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Extra {
    Version,
    /// The ending of a file.
    File,
    Release,
    Detail,
}

impl Extra {
    fn of(part: &str) -> Option<Extra> {
        let part = part.to_ascii_lowercase();
        let digits = |text: &str| text.starts_with(|c: char| c.is_ascii_digit());
        // `rc1` and `win32`.
        let word = part.trim_end_matches(|c: char| c.is_ascii_digit());
        let is = |list: &[&str]| list.contains(&part.as_str());
        if digits(&part) && !is(FILES) || part.strip_prefix('v').is_some_and(digits) {
            Some(Extra::Version)
        } else if is(FILES) || is(CODE) {
            Some(Extra::File)
        } else if RELEASES.contains(&word) {
            Some(Extra::Release)
        } else {
            (is(DETAILS) || DETAILS.contains(&word) || matches!(word, "py" | "cp")).then_some(Extra::Detail)
        }
    }
}

/// The names that a caller can mean with `name`: the text itself, and the text without a version, the ending of a file
/// or a tag, such as `Acme.Secret` for `Acme.Secret.1.0.0.nupkg`. A name can have a number itself, so each number
/// can start the version.
pub(super) fn bare(name: &str) -> Vec<&str> {
    let version = |at: &usize| name.get(at + 1..).is_some_and(|rest| Extra::of(rest.split(MARKS).next().unwrap_or_default()) == Some(Extra::Version));
    let before_versions = name.match_indices(MARKS).map(|(at, _)| at).filter(|at| *at > 0).filter(version).filter_map(|at| Some((name.get(..at)?, true)));
    let mut found = vec![name];
    for (start, is_sure) in std::iter::once((name, false)).chain(before_versions) {
        let short = without_extras(start, is_sure);
        if !found.contains(&short) {
            found.push(short);
        }
    }
    // `libname.so` is the file of the library `name`. A name of two letters would be in each text.
    let of_files: Vec<&str> = found.iter().filter_map(|name| name.strip_prefix("lib")).filter(|name| name.len() > 2).collect();
    found.extend(of_files);
    found
}

/// `is_sure` says that something followed the name that is no part of it. Else a word such as `release` stays.
fn without_extras(name: &str, mut is_sure: bool) -> &str {
    let mut rest = name;
    while let Some((at, mark)) = rest.rmatch_indices(MARKS).next().filter(|(at, _)| *at > 0) {
        match rest.get(at + 1..).and_then(Extra::of) {
            Some(Extra::File) if mark == "." => is_sure = true,
            Some(Extra::Release) => {}
            Some(Extra::Detail | Extra::Version) if is_sure => {}
            _ => break,
        }
        rest = rest.get(..at).unwrap_or_default();
    }
    rest
}

/// True if a name can start after the folded text `before`.
pub(super) fn starts_after(before: &str) -> bool {
    is_free(before) || LINKED.iter().any(|linked| before.strip_suffix(linked).is_some_and(is_free))
}

fn is_free(before: &str) -> bool {
    let is_part = |c: char| c.is_ascii_alphanumeric();
    let mut last = before.chars().rev();
    match (last.next(), last.next()) {
        (Some('-'), before) => !before.is_some_and(is_part),
        // The scope of a package is no name of a package.
        (Some('@'), before) => before.is_some_and(is_part),
        (last, _) => !last.is_some_and(is_part),
    }
}

/// True if a name can end before `after`, a part of a folded text: another name does not go on there.
pub(super) fn ends_before(after: &str) -> bool {
    let Some(rest) = after.strip_prefix('-') else { return !after.starts_with(|c: char| c.is_ascii_alphanumeric()) };
    let end = rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '-').unwrap_or(rest.len());
    let run = rest.get(..end).unwrap_or_default();
    // What follows a version belongs to it.
    let told = run.split('-').map(Extra::of).find(|extra| matches!(extra, None | Some(Extra::Version)));
    run.is_empty() || told != Some(None)
}

/// A name or a text in the one form in which registries and build tools compare names: letters of any case, and
/// each run of `-`, `_` and `.` is one mark.
pub(super) fn fold(text: &str) -> String {
    let mut folded = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        // JSON can write `\/`, and an address `%2F` and `%40`.
        let code = |from: &str| rest.get(..3).is_some_and(|start| start.eq_ignore_ascii_case(from));
        let (c, length) = match c {
            '\\' if rest.starts_with("\\/") => ('/', 2),
            '%' if code("%2f") => ('/', 3),
            '%' if code("%40") => ('@', 3),
            '_' | '.' => ('-', 1),
            // The dashes that a text program puts in the place of `-`.
            '\u{2010}'..='\u{2015}' | '\u{2212}' | '\u{fe63}' | '\u{ff0d}' => ('-', c.len_utf8()),
            c => (c.to_ascii_lowercase(), c.len_utf8()),
        };
        if c != '-' || !folded.ends_with('-') {
            folded.push(c);
        }
        rest = rest.get(length..).unwrap_or_default();
    }
    folded
}

/// The text after its escapes, such as `\n`, `\u002d`, `%2D` and `&#45;`, and with the two halves of a word that a line
/// break cuts. None if it has none that `fold` does not read itself.
pub(super) fn unescaped(text: &str) -> Option<String> {
    let mut found = String::new();
    let mut done = 0;
    let mut at = 0;
    while let Some(next) = text.get(at..).and_then(|rest| rest.find(['\\', '%', '&'])).map(|next| at + next) {
        let rest = text.get(next..).unwrap_or_default();
        let read = match rest.as_bytes().first() {
            Some(b'\\') => backslash(rest),
            Some(b'%') => percent(rest),
            _ => entity(rest),
        };
        let Some((meant, length)) = read else {
            at = next + 1;
            continue;
        };
        found.push_str(text.get(done..next).unwrap_or_default());
        found.extend(meant);
        at = next + length;
        done = at;
    }
    if done == 0 {
        return None;
    }
    found.push_str(text.get(done..).unwrap_or_default());
    Some(found)
}

/// The text with the halves of a word that code puts together, such as `"acme-" "secret"` or `'acme-' + 'secret'`, also
/// in two lines. None if it has none.
pub(super) fn joined(text: &str) -> Option<String> {
    let is_quote = |c: char| matches!(c, '"' | '\'' | '`');
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '/' || c == '@' || MARKS.contains(&c);
    let mut found = String::new();
    let mut done = 0;
    for (at, _) in text.match_indices(is_quote) {
        let (Some(before), Some(after)) = (text.get(done..at), text.get(at + 1..)) else { continue };
        let between = after.trim_start();
        let Some(next) = between.trim_start_matches(|c: char| ['+', '.', '\\', '&', '(', ')'].contains(&c) || c.is_whitespace()).strip_prefix(is_quote) else { continue };
        if before.ends_with(is_word) && next.starts_with(is_word) {
            found.push_str(before);
            done = text.len() - next.len();
        }
    }
    (done > 0).then(|| found + text.get(done..).unwrap_or_default())
}

/// A text inside of another one can have more than one backslash. A letter whose meaning is not known separates
/// two words, as `\n` does. The second value is the length of the escape.
fn backslash(text: &str) -> Option<(Option<char>, usize)> {
    let rest = text.trim_start_matches('\\');
    let start = text.len() - rest.len();
    let after = |body: &str| start + (rest.len() - body.len());
    let mut chars = rest.chars();
    let first = chars.next()?;
    if let Some(next) = rest.strip_prefix("\r\n").or(rest.strip_prefix('\n')) {
        return Some((None, after(next.trim_start())));
    }
    let digits = match first {
        // `fold` reads it, and the lock files of Composer are full of it.
        '/' if start == 1 => return None,
        'N' if rest.starts_with("N{") => return named(rest).map(|(c, length)| (Some(c), start + length)),
        'u' => 4,
        'U' => 8,
        'x' => 2,
        '0'..='7' => return number(rest, 3, 8).map(|(c, length)| (Some(c), start + length)),
        c if c.is_ascii_alphabetic() => return Some((Some('\n'), start + 1)),
        c => return Some((Some(c), start + c.len_utf8())),
    };
    let body = chars.as_str();
    let read = match body.strip_prefix('{').and_then(|inner| inner.split_once('}')) {
        Some((code, rest)) => number(code, 8, 16).map(|(c, _)| (Some(c), after(rest))),
        None => number(body, digits, 16).map(|(c, length)| (Some(c), start + 1 + length)),
    };
    read.or(Some((Some('\n'), start + 1)))
}

/// `N{HYPHEN-MINUS}`, as Python writes a sign by its name. Another sign than those of a name separates two words.
fn named(text: &str) -> Option<(char, usize)> {
    let (name, _) = text.strip_prefix("N{")?.split_once('}')?;
    let of_letter =
        || name.to_ascii_uppercase().strip_prefix("LATIN SMALL LETTER ").or(name.to_ascii_uppercase().strip_prefix("LATIN CAPITAL LETTER ")).and_then(|letter| letter.parse().ok());
    let c = SIGNS.iter().find(|(sign, _)| name.eq_ignore_ascii_case(sign)).map(|(_, c)| *c).or_else(of_letter).unwrap_or('\n');
    Some((c, "N{}".len() + name.len()))
}

/// The names that Unicode gives the signs and the digits in a name of a library.
const SIGNS: [(&str, char); 17] = [
    ("HYPHEN-MINUS", '-'),
    ("LOW LINE", '_'),
    ("FULL STOP", '.'),
    ("SOLIDUS", '/'),
    ("COLON", ':'),
    ("COMMERCIAL AT", '@'),
    ("NUMBER SIGN", '#'),
    ("DIGIT ZERO", '0'),
    ("DIGIT ONE", '1'),
    ("DIGIT TWO", '2'),
    ("DIGIT THREE", '3'),
    ("DIGIT FOUR", '4'),
    ("DIGIT FIVE", '5'),
    ("DIGIT SIX", '6'),
    ("DIGIT SEVEN", '7'),
    ("DIGIT EIGHT", '8'),
    ("DIGIT NINE", '9'),
];

/// `%2D`, and `%252D` in an address inside of another one.
fn percent(text: &str) -> Option<(Option<char>, usize)> {
    let mut rest = text.strip_prefix('%')?;
    while let Some(inner) = rest.strip_prefix("25") {
        rest = inner;
    }
    let code = rest.get(..2).filter(|code| code.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let (c, _) = number(code, 2, 16)?;
    let length = text.len() - rest.len() + 2;
    // `fold` reads these two.
    (length > 3 || !matches!(c, '/' | '@')).then_some((Some(c), length))
}

/// `&#45;`, `&#x2d;` and the names of the marks, also after `&amp;`.
fn entity(text: &str) -> Option<(Option<char>, usize)> {
    let mut rest = text.strip_prefix('&')?;
    while let Some(inner) = rest.strip_prefix("amp;") {
        rest = inner;
    }
    let end = rest.bytes().take(12).position(|b| b == b';')?;
    let name = rest.get(..end)?;
    let meant = match name.strip_prefix('#') {
        Some(code) => match code.strip_prefix(['x', 'X']) {
            Some(code) => number(code, 8, 16)?.0,
            None => number(code, 8, 10)?.0,
        },
        None if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric()) => return None,
        None => match name {
            "hyphen" | "dash" => '-',
            "lowbar" => '_',
            "period" => '.',
            "sol" => '/',
            "colon" => ':',
            "commat" => '@',
            _ => '\n',
        },
    };
    Some((Some(meant), text.len() - rest.len() + end + 1))
}

/// The character of a number at the start of a text, with at most `most` digits, and how many it has.
fn number(text: &str, most: usize, base: u32) -> Option<(char, usize)> {
    let length = text.chars().take(most).take_while(|c| c.is_digit(base)).count();
    let code = u32::from_str_radix(text.get(..length)?, base).ok()?;
    Some((char::from_u32(code)?, length))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_without_an_escape_has_one_reading() {
        for text in ["acme-secret==1", "\"acme\\/secret\"", "@acme%2fsecret", "a && b & c", "100% & more", "end\\"] {
            assert_eq!(unescaped(text), None, "{text}");
        }
    }

    #[test]
    fn each_escape_is_read_as_its_format_does() {
        for (text, meant) in [
            ("a\\nb\\tc", "a\nb\nc"),
            ("a\\\\nb", "a\nb"),
            ("a\\u002db\\u{2d}c\\x2dd\\055e\\U0000002df", "a-b-c-d-e-f"),
            ("a\\-b\\.c", "a-b.c"),
            ("a-\\\n    b-\\\r\n\tc", "a-b-c"),
            ("a%2Db%252Dc%5Fd", "a-b-c_d"),
            ("a&#45;b&#x2D;c&amp;#45;d&hyphen;e&quot;f", "a-b-c-d-e\nf"),
            ("ö%2D%2Dö", "ö--ö"),
            ("a\\u00zz", "a\0zz"),
            ("acme\\N{HYPHEN-MINUS}x\\N{low line}\\N{LATIN SMALL LETTER B}\\N{DIGIT TWO}\\N{EM DASH}y", "acme-x_B2\ny"),
        ] {
            assert_eq!(unescaped(text).as_deref(), Some(meant), "{text}");
        }
    }

    #[test]
    fn code_can_put_a_name_together() {
        for text in [
            "\"acme-\" + (\"secret\")",
            "('acme-') +\n ('secret')",
            "\"acme-\" \"secret\"",
            "'acme-'\n    'secret'",
            "\"acme-\" + \"secret\"",
            "\"acme-\" ..\n\"secret\"",
            "'acme-' . 'secret'",
            "\"acme-\" \\\n \"secret\"",
        ] {
            assert!(joined(text).is_some_and(|whole| whole.contains("acme-secret")), "{text}: {:?}", joined(text));
        }
        for text in ["[\"acme-\", \"secret\"]", "{\"acme\": \"secret\"}", "\"\"", "a \"\" b", "it's"] {
            assert_eq!(joined(text), None, "{text}");
        }
    }

    #[test]
    fn a_version_an_ending_and_a_tag_are_no_part_of_a_name() {
        for (name, short) in [
            ("Acme.Secret.1.0.0", "Acme.Secret"),
            ("acme.secret.1.0.0-beta.2.nupkg", "acme.secret"),
            ("Acme.Secret.dll", "Acme.Secret"),
            ("acme-secret-latest.tgz", "acme-secret"),
            ("acme-secret-linux-x64.tar.gz", "acme-secret"),
            ("acme_secret-1.0-py3-none-any.whl", "acme_secret"),
            ("acme-3d-secret-v2.zip", "acme-3d-secret"),
            ("acme-secret-1.0.0-SNAPSHOT-sources.jar", "acme-secret"),
        ] {
            assert!(bare(name).contains(&short), "{name}: {:?}", bare(name));
        }
        for name in ["github-release", "core-js", "semantic-release", "tar", "eslint-config-next", "socket.io"] {
            assert_eq!(bare(name), [name]);
        }
    }

    #[test]
    fn another_name_goes_on_after_a_mark() {
        for after in ["", "\"", "-1-0", "-tgz", "-latest-tgz", "-git#v1", "-v2", "-beta-1-0", "-linux-x64-zip", "-", "/x", "-0a1b2c-whatever", "-\""] {
            assert!(ends_before(after), "{after}");
        }
        for after in ["s", "-dom", "-core-1-0", "-release-notes", "-key\""] {
            assert!(!ends_before(after), "{after}");
        }
    }
}
