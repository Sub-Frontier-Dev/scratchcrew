//! Lua files that hold data: rockspecs, lock files, manifests and settings of LuaRocks. This reader
//! never runs them. It reads the literal values that a file assigns to its global names or returns, and
//! joins constant texts, as in `"https://" .. host`. A value that Lua would compute in another way, and
//! a name that other code of the file can change, is [`Value::Computed`], so that no wrong value looks
//! like a real one.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, bail};

use super::tokens::{Token, tokens};

/// Tables that lie deeper than this in one another are refused.
const DEEPEST: usize = 100;

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Value {
    Text(String),
    /// A number as the file writes it.
    Number(String),
    Flag(bool),
    Nil,
    Table(Table),
    /// Only running the file would give the value.
    Computed,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Table {
    pub(super) named: BTreeMap<String, Value>,
    pub(super) list: Vec<Value>,
}

/// What a file assigns to its global names, and what it returns.
#[derive(Debug, Default, PartialEq)]
pub(super) struct File {
    pub(super) globals: BTreeMap<String, Value>,
    pub(super) returned: Option<Value>,
}

impl Value {
    pub(super) fn text(&self) -> Option<&str> {
        if let Value::Text(text) = self { Some(text) } else { None }
    }

    pub(super) fn table(&self) -> Option<&Table> {
        if let Value::Table(table) = self { Some(table) } else { None }
    }
}

impl Table {
    /// The text of a field.
    pub(super) fn text(&self, name: &str) -> Option<&str> {
        self.named.get(name)?.text()
    }

    /// The table of a field.
    pub(super) fn table(&self, name: &str) -> Option<&Table> {
        self.named.get(name)?.table()
    }
}

impl File {
    /// The table that the file assigns to a global name.
    pub(super) fn table(&self, name: &str) -> Option<&Table> {
        self.globals.get(name)?.table()
    }

    /// The text that the file assigns to a global name.
    pub(super) fn text(&self, name: &str) -> Option<&str> {
        self.globals.get(name)?.text()
    }
}

/// Reads a file. An error names the line that is no Lua.
pub(super) fn read(text: &str) -> Result<File> {
    let tokens = tokens(text)?;
    let mut parser = Parser { tokens: &tokens, around: surroundings(&tokens), at: 0, open: Vec::new(), constants: BTreeMap::new() };
    let mut file = File::default();
    let mut locals = BTreeSet::new();
    while let Some(token) = parser.peek(0) {
        match token {
            Token::Name(word) if parser.open.is_empty() && word == "local" => {
                let names = parser.local_names();
                if let [(name, at)] = names.as_slice()
                    && parser.before(parser.at) == Some(&Token::Mark("="))
                {
                    let value = parser.value(0)?;
                    parser.keep_constant(name, *at, &value);
                }
                locals.extend(names.into_iter().map(|(name, _)| name));
            }
            Token::Name(word) if parser.open.is_empty() && word == "return" => {
                parser.at += 1;
                file.returned = Some(parser.value(0)?);
            }
            Token::Name(name) if parser.open.is_empty() && parser.starts_assignment() => {
                let at = parser.at;
                parser.at += 2;
                let value = parser.value(0)?;
                if !locals.contains(name) {
                    parser.keep_constant(name, at, &value);
                    file.globals.insert(name.clone(), parser.after_changes(name, at, value));
                }
            }
            Token::Name(_) | Token::Text(_) | Token::Number(_) | Token::Mark(_) => parser.step()?,
        }
    }
    if let Some((mark, line)) = parser.open.last() {
        bail!("line {line}: `{mark}` has no end");
    }
    Ok(file)
}

/// What is around a token.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Around {
    Code,
    Table,
    Brackets,
}

/// What is around each token.
fn surroundings(tokens: &[(Token, usize)]) -> Vec<Around> {
    let (mut found, mut open) = (Vec::new(), Vec::new());
    for (token, _) in tokens {
        found.push(open.last().copied().unwrap_or(Around::Code));
        match token {
            Token::Mark("{") => open.push(Around::Table),
            Token::Mark("(" | "[") => open.push(Around::Brackets),
            Token::Mark("}" | ")" | "]") => drop(open.pop()),
            Token::Name(word) if BLOCKS.contains(&word.as_str()) => open.push(Around::Code),
            Token::Name(word) if word == "end" || word == "until" => drop(open.pop()),
            Token::Name(_) | Token::Text(_) | Token::Number(_) | Token::Mark(_) => {}
        }
    }
    found
}

/// The words that open a block. `while` and `for` open theirs with `do`.
const BLOCKS: [&str; 4] = ["function", "if", "do", "repeat"];

struct Parser<'a> {
    tokens: &'a [(Token, usize)],
    around: Vec<Around>,
    at: usize,
    /// The brackets and blocks around the current token, each with its line.
    open: Vec<(&'a str, usize)>,
    /// The names so far that hold one text in the whole file.
    constants: BTreeMap<&'a str, String>,
}

/// What code can change of a value after the file assigned it.
enum Changes {
    Everything,
    /// Only these fields, through `name.field = value`.
    Fields(BTreeSet<String>),
}

impl<'a> Parser<'a> {
    fn peek(&self, ahead: usize) -> Option<&'a Token> {
        self.tokens.get(self.at + ahead).map(|(token, _)| token)
    }

    fn is(&self, ahead: usize, mark: &str) -> bool {
        matches!(self.peek(ahead), Some(Token::Mark(m)) if *m == mark)
    }

    fn before(&self, at: usize) -> Option<&'a Token> {
        at.checked_sub(1).and_then(|before| self.tokens.get(before)).map(|(token, _)| token)
    }

    fn line(&self) -> usize {
        self.tokens.get(self.at).or(self.tokens.last()).map_or(1, |(_, line)| *line)
    }

    /// Passes one token and keeps count of the brackets and blocks that it opens or closes.
    fn step(&mut self) -> Result<()> {
        let Some((token, line)) = self.tokens.get(self.at) else { bail!("line {}: the file ends too early", self.line()) };
        self.at += 1;
        let word = match token {
            Token::Name(word) => word.as_str(),
            Token::Mark(mark) => mark,
            Token::Text(_) | Token::Number(_) => return Ok(()),
        };
        let closes: &[&str] = match word {
            "{" | "(" | "[" => &[],
            _ if BLOCKS.contains(&word) => &[],
            "}" => &["{"],
            ")" => &["("],
            "]" => &["["],
            "until" => &["repeat"],
            "end" => &["function", "if", "do"],
            _ => return Ok(()),
        };
        if closes.is_empty() {
            self.open.push((word, *line));
            return Ok(());
        }
        match self.open.pop() {
            Some((opened, _)) if closes.contains(&opened) => Ok(()),
            _ => bail!("line {line}: `{word}` closes nothing"),
        }
    }

    /// `name =` as a statement of its own. A name after `.` is a field, and one after `,` gets its value
    /// from a place that the reader does not follow.
    fn starts_assignment(&self) -> bool {
        self.is(1, "=") && !matches!(self.before(self.at), Some(Token::Mark("." | ":" | ",")))
    }

    /// Passes `local a, b <const> =` and gives its names with their places. A local function has none
    /// that counts.
    fn local_names(&mut self) -> Vec<(&'a String, usize)> {
        let mut names = Vec::new();
        self.at += 1;
        while let Some(Token::Name(name)) = self.peek(0).filter(|t| **t != Token::Name("function".into())) {
            names.push((name, self.at));
            self.at += 1;
            if self.is(0, "<") && self.is(2, ">") {
                self.at += 3;
            }
            if !self.is(0, ",") {
                break;
            }
            self.at += 1;
        }
        if self.is(0, "=") {
            self.at += 1;
        }
        names
    }

    /// The value that starts here. After a computed value at the top of the file, the caller passes
    /// the rest of its tokens. In a table, the value ends before the next `,`, `;` or `}`.
    fn value(&mut self, depth: usize) -> Result<Value> {
        let start = self.at;
        let value = match self.peek(0) {
            Some(Token::Text(_)) => self.constant()?,
            Some(Token::Number(number)) => Value::Number(number.clone()),
            Some(Token::Name(word)) => match word.as_str() {
                "true" => Value::Flag(true),
                "false" => Value::Flag(false),
                "nil" => Value::Nil,
                _ => self.constant()?,
            },
            Some(Token::Mark("{")) => self.fields(depth)?,
            Some(Token::Mark(_)) => Value::Computed,
            None => bail!("line {}: the file ends too early", self.line()),
        };
        if value != Value::Computed && self.at == start {
            self.at += 1;
        }
        let value = if self.goes_on() { Value::Computed } else { value };
        if depth > 0 {
            let around = self.open.len();
            while self.open.len() > around || !(self.is(0, ",") || self.is(0, ";") || self.is(0, "}")) {
                self.step()?;
            }
        }
        Ok(value)
    }

    /// Texts and names of constant texts, joined with `..`. If another value is among them, it stays
    /// before that one.
    fn constant(&mut self) -> Result<Value> {
        let mut joined = String::new();
        loop {
            match self.peek(0) {
                Some(Token::Text(text)) => joined += text,
                Some(Token::Name(name)) => match self.constants.get(name.as_str()) {
                    Some(text) => joined += text,
                    None => return Ok(Value::Computed),
                },
                Some(_) => return Ok(Value::Computed),
                None => bail!("line {}: the file ends too early", self.line()),
            }
            self.at += 1;
            if !self.is(0, "..") {
                return Ok(Value::Text(joined));
            }
            self.at += 1;
        }
    }

    /// True if an operator, a call or an index follows, so that the value before it is only a part.
    fn goes_on(&self) -> bool {
        match self.peek(0) {
            Some(Token::Mark(mark)) => !matches!(*mark, "," | ";" | "}" | ")" | "]" | "::"),
            Some(Token::Name(word)) => matches!(word.as_str(), "and" | "or"),
            Some(Token::Text(_)) => true,
            Some(Token::Number(_)) | None => false,
        }
    }

    /// The fields of the table that starts here. A computed key can name any field, so it makes the
    /// whole table a computed one.
    fn fields(&mut self, depth: usize) -> Result<Value> {
        if depth > DEEPEST {
            bail!("line {}: more than {DEEPEST} tables in one another", self.line());
        }
        self.step()?;
        let (mut table, mut is_known) = (Table::default(), true);
        while !self.is(0, "}") {
            let key = match (self.peek(0), self.peek(1)) {
                (Some(Token::Name(name)), _) if self.is(1, "=") => {
                    self.at += 2;
                    Some(name.clone())
                }
                (Some(Token::Mark("[")), Some(Token::Text(name) | Token::Number(name))) if self.is(2, "]") && self.is(3, "=") => {
                    self.at += 4;
                    Some(name.clone())
                }
                (Some(Token::Mark("[")), _) => {
                    is_known = false;
                    None
                }
                _ => None,
            };
            let value = self.value(depth + 1)?;
            match key {
                Some(name) => {
                    table.named.insert(name, value);
                }
                None => table.list.push(value),
            }
            if !self.is(0, "}") {
                self.at += 1;
            }
        }
        self.step()?;
        Ok(if is_known { Value::Table(table) } else { Value::Computed })
    }

    fn keep_constant(&mut self, name: &'a str, at: usize, value: &Value) {
        if let Value::Text(text) = value
            && matches!(self.changes(name, at, false), Changes::Fields(_))
        {
            self.constants.insert(name, text.clone());
        }
    }

    /// The value of the global `name`, whose assignment stands at `at`, without what other code can change.
    fn after_changes(&self, name: &str, at: usize, value: Value) -> Value {
        match (self.changes(name, at, matches!(value, Value::Table(_))), value) {
            (Changes::Everything, _) => Value::Computed,
            (Changes::Fields(fields), Value::Table(mut table)) => {
                table.named.extend(fields.into_iter().map(|field| (field, Value::Computed)));
                Value::Table(table)
            }
            (Changes::Fields(_), value) => value,
        }
    }

    /// What other code of the file can change of `name`: all of it with a second assignment, and for a
    /// table with any other use, such as `table.insert(name, ...)`.
    fn changes(&self, name: &str, at: usize, is_table: bool) -> Changes {
        let mut fields = BTreeSet::new();
        for (other, ((token, _), around)) in self.tokens.iter().zip(&self.around).enumerate() {
            let before = self.before(other);
            if !matches!(token, Token::Name(n) if n == name) || other == at || matches!(before, Some(Token::Mark("." | ":"))) {
                continue;
            }
            let next = |ahead: usize| self.tokens.get(other + ahead).map(|(token, _)| token);
            let is_declared = matches!(before, Some(Token::Name(word)) if word == "local" || word == "function");
            match (around, next(1)) {
                (Around::Table, Some(Token::Mark("="))) => {}
                (Around::Code, Some(Token::Mark("=" | ","))) => return Changes::Everything,
                (Around::Code, _) if is_declared || before == Some(&Token::Mark(",")) => return Changes::Everything,
                (Around::Code, Some(Token::Mark("."))) if is_table => match (next(2), next(3)) {
                    (Some(Token::Name(field)), Some(Token::Mark("="))) => drop(fields.insert(field.clone())),
                    _ => return Changes::Everything,
                },
                _ if is_table => return Changes::Everything,
                _ => {}
            }
        }
        Changes::Fields(fields)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Value {
        Value::Text(text.into())
    }

    #[test]
    fn a_table_of_literals_is_read_with_its_strings_comments_and_numbers() {
        let file = read(
            "#!/usr/bin/lua\n-- a comment with \"quotes\"\n--[==[ a long\n ]] comment ]==]\nreturn {\n  dependencies = { lua = \"5.4-1\", ['two.words'] = 'it\\'s \\65\\x42\\u{43}\\z   \n   D', [\"é\"] = [[\nlong ]=] text]] };\n  1, -0x1p+4, 1e-5, true, nil,\n}",
        )
        .unwrap();
        let table = file.returned.as_ref().and_then(Value::table).unwrap();
        let dependencies = table.table("dependencies").unwrap();
        assert_eq!(dependencies.text("lua"), Some("5.4-1"));
        assert_eq!(dependencies.text("two.words"), Some("it's ABCD"));
        assert_eq!(dependencies.text("é"), Some("long ]=] text"));
        assert_eq!(table.list, [Value::Number("1".into()), Value::Computed, Value::Number("1e-5".into()), Value::Flag(true), Value::Nil]);
        assert_eq!(read("return \"5.3\"\n").unwrap().returned, Some(text("5.3")));
    }

    #[test]
    fn functions_and_loops_between_the_fields_run_never_and_hide_no_field() {
        let file = read(
            "package = \"LuaSocket\"\nlocal function make(plat)\n  local modules = { [\"socket.core\"] = { \"a.c\" }, source = { 1 } }\n  if plat == \"unix\" or plat ~= \"x\" then\n    modules[\"socket.core\"][#modules + 1] = \"b.c\"\n  elseif plat then for i = 1, 2 do i = i end else repeat local x = 1 until x end\n  while plat do break end\n  return { modules = modules }\nend\nsource = { url = \"git://x\" }\nbuild = { type = \"builtin\", platforms = { unix = make(\"unix\") }, install = function() return {} end, last = \"yes\" }\ndependencies = { \"lua >= 5.1\" }\n",
        )
        .unwrap();
        assert_eq!(file.text("package"), Some("LuaSocket"));
        assert_eq!(file.table("source").unwrap().text("url"), Some("git://x"));
        assert_eq!(file.table("dependencies").unwrap().list, [text("lua >= 5.1")]);
        let build = file.table("build").unwrap();
        assert_eq!((build.text("type"), build.text("last")), (Some("builtin"), Some("yes")));
        assert_eq!(build.table("platforms").unwrap().named["unix"], Value::Computed);
    }

    #[test]
    fn a_value_that_lua_computes_is_never_a_real_one() {
        for code in [
            "x = 'a' .. y",
            "x = 'a' .. 1",
            "x = 'a' .. ('b')",
            "x = 'a' .. 'b' == 'ab'",
            "x = 'a' .. 'b'()",
            "x = y y = 'a'",
            "local y = 'a' local y = 'b' x = y",
            "local y = 'a' local y <const> = z() x = y",
            "local y = 'a' local z, y x = y",
            "local y = 'a' function y() end x = y",
            "local y = 'a' if z then y = 'b' end x = y",
            "local y, z = f() x = y",
            "local y = 'a' x = y.z",
            "local y = 'a' x = y:rep(3)",
            "local y = { 'a' } x = y",
            "x = y",
            "x = f 'a'",
            "x = ('a')",
            "x = 'a' and 'b'",
            "x = ('a'):rep(3)",
            "x = -1",
            "x = 'a'; if y then x = 'b' end",
            "x = 'a' x = 'b'",
            "x = 'a' x, y = 'b', 'c'",
            "x = { 'a' } table.insert(x, 'b')",
            "x = { 'a' } x.b.c = 1",
            "x = { 'a' } x.b, y = 1, 2",
            "x = { 'a' } y, x.b = 1, 2",
            "x = { 'a' } local y = x y.b = 1",
            "x = { 'a' } x[1] = 'b'",
            "x = { [y] = 'a' }",
            "x = { 'a' }.b",
            "y, x = 'a', 'b'",
        ] {
            let found = read(code).unwrap_or_else(|e| panic!("{code}: {e}"));
            assert!(matches!(found.globals.get("x"), Some(Value::Computed) | None), "{code}: {found:?}");
        }
        assert_eq!(read("local x = 'a' x = 'b'").unwrap().globals.get("x"), None, "a local name is no global one");
        let part = read("x = { a = 'a' .. y, b = f { c = 1, 2 }, c = 'c', 'd' .. y, 'f' }").unwrap();
        let table = part.table("x").unwrap();
        assert_eq!((&table.named["a"], &table.named["b"], table.text("c")), (&Value::Computed, &Value::Computed, Some("c")));
        assert_eq!(table.list, [Value::Computed, text("f")]);
    }

    #[test]
    fn constant_texts_are_joined() {
        let file = read(
            "local name, other = 'shop'\nlocal account = \"somebody\"\nlocal version <const> = '1.0'\npackage = 'shop'\nsource = { url = 'git+https://github.com/' .. account .. '/' .. package .. '.git', branch = other, dir = package }\nif version == 'scm' then source.branch = 'main' else source.tag = 'v' .. version end\nlist = { 'a' .. version, version }\n",
        )
        .unwrap();
        let source = file.table("source").unwrap();
        assert_eq!((source.text("url"), source.text("dir")), (Some("git+https://github.com/somebody/shop.git"), Some("shop")));
        assert_eq!((&source.named["branch"], &source.named["tag"]), (&Value::Computed, &Value::Computed), "a branch of the code decides");
        assert_eq!(file.table("list").unwrap().list, [text("a1.0"), text("1.0")]);
        assert_eq!(read("return 'a' .. 'b'").unwrap().returned, Some(text("ab")));
    }

    #[test]
    fn a_name_that_code_only_reads_keeps_its_value() {
        let file = read("version = 'a' source = { tag = 'v' .. version, version = 'b' } print(version) y = z.version").unwrap();
        assert_eq!(file.text("version"), Some("a"));
    }

    #[test]
    fn a_file_that_is_no_lua_names_the_line() {
        for (code, part) in [
            ("x = {\n 'a',\n", "ends too early"),
            ("x = 1\ny = 'a\n'", "line 2: the text in quotes has no end"),
            ("x = [[a", "line 1: the long bracket has no end"),
            ("\n\nx = }", "line 3: `}` closes nothing"),
            ("if x then", "line 1: `if` has no end"),
            ("x = (1]", "`]` closes nothing"),
            ("x = '\\q'", "unknown escape"),
            ("x = '\\999'", "unknown escape"),
            ("x = ", "ends too early"),
            ("x = $", "the character '$' is no Lua"),
        ] {
            let error = read(code).unwrap_err().to_string();
            assert!(error.contains(part), "{code}: {error}");
        }
        assert!(read(&"x = {".repeat(500)).unwrap_err().to_string().contains("in one another"));
    }
}
