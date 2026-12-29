//! How people and compilers write the name of a definition: with its owner in front, with parameters behind, and
//! with the signs that a language allows in a name. This module owns the rule which part of such a text is the name.

use std::borrow::Cow;

use super::lookup::any_case;

/// What can stand between an owner and its member. The longer ones come first.
const SEPARATORS: [&str; 11] = ["::", "->", "?.", "&.", "!!.", ".", ":", "/", "\\", "#", "@"];
/// The characters of a name that has no letters, such as `==` and `[]=`.
const SIGNS: &str = "+-*/%<=>!~^&|?:@[].";
/// The last sign of a method of Ruby, Elixir or Clojure. Other languages write the first two behind a type or a
/// macro, and there they are no part of the name.
const LAST: [char; 3] = ['!', '?', '='];
/// The word in front of the signs of an operator in C++ and C#.
const OPERATOR: &str = "operator";
/// Words that languages write in front of the name of a type, a function or a variable.
const IN_FRONT: [&str; 21] = [
    "class",
    "const",
    "constexpr",
    "def",
    "enum",
    "extern",
    "final",
    "fn",
    "fun",
    "func",
    "function",
    "inline",
    "interface",
    "mut",
    "new",
    "static",
    "struct",
    "typename",
    "union",
    "virtual",
    "volatile",
];
/// The characters that make a text a regular expression.
const OF_PATTERNS: [char; 10] = ['^', '$', '|', '(', '[', '*', '+', '?', '{', '\\'];

/// The parts of a name as an agent writes it, such as `pkg`, `Type` and `name` of `pkg::Type::name()`.
pub(super) fn parts(raw: &str) -> Vec<String> {
    read(raw).0
}

/// The name without a last sign that can belong to the code around it.
pub(super) fn stem(name: &str) -> &str {
    let stem = name.strip_suffix(LAST).unwrap_or(name);
    if stem.ends_with(is_of_word) && !stem.starts_with(OPERATOR) { stem } else { name }
}

/// True if a definition with the name `own` is the one that `name` asks for, in any case of the letters.
pub(super) fn is_same(own: &str, name: &str) -> bool {
    let own = one_form(own);
    own.eq_ignore_ascii_case(name) || own.eq_ignore_ascii_case(stem(name))
}

/// The name of a definition as [`parts`] gives it. The graph program keeps the spaces of the code, as in `operator <<`.
pub(super) fn one_form(own: &str) -> Cow<'_, str> {
    let operator = own.strip_prefix(OPERATOR).filter(|signs| signs.contains(' ')).and_then(operator);
    operator.map_or(Cow::Borrowed(own), |(name, _)| Cow::Owned(name))
}

/// The regular expression of `name` in any case of its letters. An operator can have spaces around its signs.
pub(super) fn pattern(name: &str) -> String {
    let Some(signs) = name.strip_prefix(OPERATOR).filter(|signs| signs.starts_with(|c| !is_of_word(c))) else { return any_case(name) };
    let mut pattern = any_case(OPERATOR);
    let mut before = 'r';
    for c in signs.chars() {
        if is_of_word(before) != is_of_word(c) && c != ' ' && before != ' ' {
            pattern.push_str(" *");
        }
        pattern.push_str(&any_case(c.encode_utf8(&mut [0; 4])));
        before = c;
    }
    pattern
}

/// True if `line` of a file holds `name` as a whole word, or as the same operator.
pub(super) fn is_in(line: &str, name: &str) -> bool {
    let is_operator = one_form(name).strip_prefix(OPERATOR).is_some_and(|signs| signs.starts_with(|c| !is_of_word(c)));
    let word = if is_operator { OPERATOR } else { name };
    !word.is_empty()
        && line.match_indices(word).any(|(at, _)| {
            let (before, after) = (line.get(..at).unwrap_or_default(), line.get(at + word.len()..).unwrap_or_default());
            let goes_on = |edge: Option<char>, next: Option<char>| edge.is_some_and(is_of_word) && next.is_some_and(is_of_word);
            !goes_on(word.chars().next(), before.chars().next_back())
                && !goes_on(word.chars().next_back(), after.chars().next())
                && (!is_operator || operator(after).is_some_and(|(found, _)| found == name))
        })
}

/// `text` without the words in front of a name, as in `const Name&`.
fn without_words_in_front(mut text: &str) -> &str {
    while let Some((word, name)) = text.split_once(' ')
        && IN_FRONT.contains(&word)
        && name.trim_start().starts_with(is_of_word)
    {
        text = name.trim_start();
    }
    text
}

/// True if `raw` is a regular expression and no name.
pub fn is_pattern(raw: &str) -> bool {
    let has_wildcard = [".*", ".+", ".?", "\\"].iter().any(|part| raw.contains(part));
    let is_name = || read(raw).1 && !has_wildcard && (raw.starts_with('$') || !raw.ends_with('$'));
    raw.contains(OF_PATTERNS) && !is_name()
}

fn is_of_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// The parts, and whether nothing else is in the text.
fn read(raw: &str) -> (Vec<String>, bool) {
    let (mut parts, mut is_whole) = (Vec::new(), true);
    let mut rest = raw.trim();
    for quote in ['"', '\''] {
        rest = rest.strip_prefix(quote).and_then(|text| text.strip_suffix(quote)).unwrap_or(rest);
    }
    rest = without_words_in_front(rest);
    // Haskell and F# put an operator into brackets.
    rest = rest.strip_prefix('(').and_then(|text| text.strip_suffix(')')).filter(|text| only_signs(text).is_some()).unwrap_or(rest);
    loop {
        if let Some((name, after)) = only_signs(rest) {
            parts.push(name.to_string());
            return (parts, is_whole && is_end(after));
        }
        let start = rest.find(|c| is_of_word(c) || c == '`' || c == '~').unwrap_or(rest.len());
        let (skipped, from) = rest.split_at(start);
        is_whole &= skipped.chars().all(|c| SEPARATORS.iter().any(|sign| sign.chars().eq([c])));
        let Some((name, after)) = part(from) else { return (parts, is_whole && from.is_empty()) };
        parts.push(name);
        let after = without_parameters(after);
        let Some(next) = SEPARATORS.iter().find_map(|sign| after.strip_prefix(sign)) else { return (parts, is_whole && is_end(after)) };
        rest = next;
    }
}

/// True if only the parameters of a call, or the brackets of an array, follow the name.
fn is_end(after: &str) -> bool {
    let after = after.trim_start_matches("[]");
    after.is_empty() || after.starts_with('(') && after.ends_with(')')
}

/// The name in front of `text` if it has no letters, with the text behind it.
fn only_signs(text: &str) -> Option<(&str, &str)> {
    let end = text.find(['(', ' ']).unwrap_or(text.len());
    let (name, after) = text.split_at(end);
    (name.chars().any(|c| c != '.') && name.chars().all(|c| SIGNS.contains(c))).then_some((name, after))
}

/// The part of a name in front of `text`, with the text behind it.
fn part(text: &str) -> Option<(String, &str)> {
    if let Some((name, after)) = text.strip_prefix('`').and_then(|quoted| quoted.split_once('`')) {
        // Kotlin, Scala and F# write a name with other characters this way, and the graph program keeps the marks.
        return Some((if name.chars().all(is_of_word) { name.into() } else { format!("`{name}`") }, after));
    }
    if let Some(found) = text.strip_prefix(OPERATOR).and_then(operator) {
        return Some(found);
    }
    // The destructor of a class in C++ and C#.
    let start = text.len() - text.strip_prefix('~').unwrap_or(text).len();
    let end = end_of_word(text, start);
    let (name, after) = text.split_at(end);
    (end > start).then(|| (name.to_string(), after))
}

fn end_of_word(text: &str, start: usize) -> usize {
    let mut end = start;
    let mut left = text.get(start..).unwrap_or_default().chars().peekable();
    while let Some(c) = left.next() {
        let is_followed = left.peek().is_some_and(|next| is_of_word(*next));
        // A `-` joins the words of a name in Lisp and in a shell, and a `'` can end one in Haskell.
        let is_last = LAST.contains(&c) && end > start && left.peek().is_none_or(|next| "( ".contains(*next));
        if !(is_of_word(c) || end > start && (c == '-' && is_followed || c == '\'') || is_last) {
            break;
        }
        end += c.len_utf8();
    }
    end
}

/// The name of an operator, from the text behind the word `operator`. None if the word is a name of its own.
fn operator(text: &str) -> Option<(String, &str)> {
    let signs = text.trim_start();
    if let Some(after) = signs.strip_prefix("\"\"") {
        let after = after.trim_start();
        let (suffix, after) = after.split_at(end_of_word(after, 0));
        return Some((format!("{OPERATOR}\"\"{suffix}"), after));
    }
    if let Some((brackets, after)) = ["()", "[]"].iter().find_map(|brackets| Some((brackets, signs.strip_prefix(brackets)?))) {
        return Some((format!("{OPERATOR}{brackets}"), after));
    }
    let is_type = signs.len() < text.len() && signs.starts_with(is_of_word);
    if is_type {
        // The type of a conversion, or `new` and `delete`.
        let (name, after) = signs.split_at(signs.find('(').unwrap_or(signs.len()));
        return Some((format!("{OPERATOR} {}", name.split_whitespace().collect::<Vec<_>>().join(" ")), after));
    }
    let end = signs.find(|c| !"+-*/%^&|~!=<>,".contains(c)).unwrap_or(signs.len());
    let (name, after) = signs.split_at(end);
    (end > 0).then(|| (format!("{OPERATOR}{name}"), after))
}

/// The text behind the parameters of a type, such as `::get` of `<A, B>::get`.
fn without_parameters(text: &str) -> &str {
    let mut depth = 0_usize;
    let mut before = ' ';
    for (at, c) in text.char_indices() {
        match c {
            '<' => depth += 1,
            // The arrow of a function type closes nothing.
            '>' if before != '-' => depth = depth.saturating_sub(1),
            _ => {}
        }
        if depth == 0 {
            return if c == '>' { text.get(at + 1..).unwrap_or_default() } else { text };
        }
        before = c;
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_language_writes_its_names_with_other_signs() {
        for (raw, found) in [
            // Types and members.
            ("pkg::Type::name()", &["pkg", "Type", "name"][..]),
            ("vector<int>::push_back", &["vector", "push_back"]),
            ("std::map<std::string, std::vector<int>>::at(const K& key)", &["std", "map", "at"]),
            ("Fn<A -> B>.call", &["Fn", "call"]),
            ("List<String>", &["List"]),
            ("  Foo[] ", &["Foo"]),
            ("Foo?", &["Foo?"]),
            ("foo?.bar", &["foo", "bar"]),
            ("this->repo", &["this", "repo"]),
            ("App\\Models\\User", &["App", "Models", "User"]),
            ("@Name", &["Name"]),
            ("@scope/pkg", &["scope", "pkg"]),
            ("Outer#inner", &["Outer", "inner"]),
            ("P.#own", &["P", "own"]),
            ("$store", &["$store"]),
            ("$(a)", &["$"]),
            ("'name'", &["name"]),
            ("*args", &["args"]),
            ("Type::", &["Type"]),
            ("const Foo&", &["Foo"]),
            ("static const ns::Foo<const T>& x", &["ns", "Foo"]),
            ("struct tm", &["tm"]),
            ("fn run(&self)", &["run"]),
            ("const char", &["char"]),
            ("class", &["class"]),
            ("new", &["new"]),
            ("inline operator<<", &["operator<<"]),
            ("constant Foo", &["constant"]),
            ("a.b.c d", &["a", "b", "c"]),
            // C++ and C#.
            ("operator<<", &["operator<<"]),
            ("std::operator <<(std::ostream&, int)", &["std", "operator<<"]),
            ("Eigen::Matrix<T, 3>::operator()", &["Eigen", "Matrix", "operator()"]),
            ("X::operator()(int) const", &["X", "operator()"]),
            ("operator[]", &["operator[]"]),
            ("X::operator->", &["X", "operator->"]),
            ("operator<=>", &["operator<=>"]),
            ("operator/=", &["operator/="]),
            ("operator+", &["operator+"]),
            ("operator,", &["operator,"]),
            ("operator bool", &["operator bool"]),
            ("X::operator  const char*()", &["X", "operator const char*"]),
            ("X::operator std::string", &["X", "operator std::string"]),
            ("operator new[]", &["operator new[]"]),
            ("operator\"\"_km", &["operator\"\"_km"]),
            ("operator\"\" _km(long double)", &["operator\"\"_km"]),
            ("operator.add", &["operator", "add"]),
            ("operator", &["operator"]),
            ("operators", &["operators"]),
            ("ns::X::~X()", &["ns", "X", "~X"]),
            // Ruby, Elixir, Rust.
            ("==", &["=="]),
            ("Money#==(other)", &["Money", "=="]),
            ("Hash#[]=", &["Hash", "[]="]),
            ("[]", &["[]"]),
            ("Money.<=>", &["Money", "<=>"]),
            ("-@", &["-@"]),
            ("save!", &["save!"]),
            ("Money#valid?", &["Money", "valid?"]),
            ("Money#name=", &["Money", "name="]),
            ("println!(\"a\")", &["println!"]),
            // Scala, Haskell, Kotlin, F#, Lisp.
            ("+", &["+"]),
            ("List.::", &["List", "::"]),
            ("(<+>)", &["<+>"]),
            ("foldl'", &["foldl'"]),
            ("`a b`", &["`a b`"]),
            ("Spec.`it's [1] a.b`()", &["Spec", "`it's [1] a.b`"]),
            ("`name`", &["name"]),
            ("swap-it!", &["swap-it!"]),
            ("grüße.Straße", &["grüße", "Straße"]),
            ("", &[]),
            ("()", &[]),
            ("...", &[]),
        ] {
            assert_eq!(parts(raw), found, "{raw}");
        }
    }

    #[test]
    fn the_last_sign_belongs_to_the_name_or_to_the_code_around_it() {
        for (name, plain) in
            [("save!", "save"), ("Foo?", "Foo"), ("name=", "name"), ("==", "=="), ("[]=", "[]="), ("operator bool", "operator bool"), ("operator!", "operator!"), ("a", "a")]
        {
            assert_eq!(stem(name), plain);
            assert!(is_same(plain, name) && is_same(&name.to_uppercase(), name), "{name}");
        }
        assert!(!is_same("save!", "save"));
    }

    #[test]
    fn an_operator_is_the_same_with_and_without_spaces() {
        for (own, name) in [
            ("operator <<", "operator<<"),
            ("operator<<", "operator<<"),
            ("operator ()", "operator()"),
            ("operator\"\" _km", "operator\"\"_km"),
            ("operator  bool", "operator bool"),
        ] {
            assert!(is_same(own, name), "{own}");
        }
        assert!(!is_same("operator <", "operator<<") && !is_same("operators", "operator"));
        assert_eq!(pattern("operator<<"), format!("{} *<<", any_case("operator")));
        assert_eq!(pattern("operator bool"), any_case("operator bool"));
        assert_eq!(pattern("operator\"\"_k"), format!("{} *\"\" *_[kK]", any_case("operator")));
        assert_eq!(pattern("operators"), any_case("operators"));
    }

    #[test]
    fn a_line_holds_a_name_only_as_a_whole_word() {
        for (line, name) in [
            ("n = size-1;", "size"),
            ("Matrix<T>& x", "Matrix"),
            ("operator << (std::ostream& s, int)", "operator<<"),
            ("bool operator<(A, B); bool operator <=(A, B);", "operator<="),
            ("explicit operator bool() const", "operator bool"),
            ("~Matrix() {}", "~Matrix"),
            ("def save!(x)", "save!"),
            ("def ==(other)", "=="),
            ("Straße", "Straße"),
        ] {
            assert!(is_in(line, name), "{line}");
        }
        for (line, name) in
            [("resize(1)", "size"), ("size_t n", "size"), ("a << b", "operator<<"), ("bool operator<=(A, B)", "operator<"), ("my_operator<<", "operator<<"), ("x", ""), ("", "x")]
        {
            assert!(!is_in(line, name), "{line}");
        }
    }

    #[test]
    fn a_name_with_signs_is_no_regular_expression() {
        for raw in ["operator()", "operator[]", "operator+", "operator||", "operator^", "[]=", "+", "valid?", "$store", "foo()", "Foo[]", "Hash#[]", "f(a, b)"] {
            assert!(!is_pattern(raw), "{raw}");
        }
        for raw in ["^get", "Service$", "get.*Name", ".*", "a|b", "operator<<|x", "[A-Z]+Foo", "x+", "foo.+", "(a|b)c", "a{2}", "operator\\(\\)", "App\\\\Foo", "Foo[ab]"] {
            assert!(is_pattern(raw), "{raw}");
        }
        assert!(!is_pattern("plain") && !is_pattern("a::b"));
    }
}
