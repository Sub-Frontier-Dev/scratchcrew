//! Lua files that hold data: rockspecs, lock files, manifests and settings of LuaRocks. This reader
//! never runs them. It reads the literal values that a file assigns to its global names or returns, and
//! works out what follows from constant values alone, as in `"v" .. version:match("^(.-)-")`. Any other
//! value, and a name that a function or a loop of the file can change, is [`Value::Computed`], so that no
//! wrong value looks like a real one.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::{Result, bail};

use super::budget::Budget;
use super::pattern;
use super::tokens::{Token, tokens};

/// The most branches of `if` that the reader follows in a file. Each one reads the file again.
const MOST_BRANCHES: usize = 50;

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

    /// How much a copy of it costs.
    pub(super) fn weight(&self) -> usize {
        match self {
            Value::Text(text) | Value::Number(text) => 1 + text.len(),
            Value::Table(table) => 1 + table.list.iter().map(Value::weight).sum::<usize>() + table.named.iter().map(|(name, value)| name.len() + value.weight()).sum::<usize>(),
            Value::Flag(_) | Value::Nil | Value::Computed => 1,
        }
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
    let (mut tokens, mut budget) = (tokens(text)?, Budget::of(text));
    for _ in 0..MOST_BRANCHES {
        match pass(&tokens, true, &mut budget)? {
            Pass::Done(file) => return Ok(file),
            Pass::Shorter(rest) => tokens = rest,
        }
    }
    match pass(&tokens, false, &mut budget)? {
        Pass::Done(file) => Ok(file),
        Pass::Shorter(_) => bail!("the file has too many branches"),
    }
}

enum Pass {
    Done(File),
    /// The file without an `if` whose condition is constant: only the branch that Lua takes is left.
    Shorter(Vec<(Token, usize)>),
}

fn pass(tokens: &[(Token, usize)], follow_branches: bool, budget: &mut Budget) -> Result<Pass> {
    budget.spend(tokens.len())?;
    let mut parser = Parser { tokens, around: surroundings(tokens), places: places(tokens), at: 0, open: Vec::new(), known: BTreeMap::new(), has_more: false, budget };
    let (mut returned, mut globals, mut locals) = (None, BTreeSet::new(), BTreeSet::new());
    while let Some(token) = parser.peek(0) {
        match token {
            Token::Name(word) if parser.open.is_empty() && word == "local" => {
                let names = parser.local_names();
                parser.assign_locals(&names)?;
                locals.extend(names.into_iter().map(|(name, _)| name));
            }
            Token::Name(word) if parser.open.is_empty() && word == "return" => {
                parser.at += 1;
                returned = Some(parser.value()?);
            }
            Token::Name(word) if parser.open.is_empty() && word == "if" && follow_branches => match parser.taken_branch()? {
                Some(rest) => return Ok(Pass::Shorter(rest)),
                None => parser.step()?,
            },
            Token::Name(name) if parser.open.is_empty() && parser.starts_assignment() => {
                let at = parser.at;
                parser.at += 2;
                let value = parser.value()?;
                parser.known.insert(name, Known { value, at, seen: 0 });
                if !locals.contains(name) {
                    globals.insert(name);
                }
            }
            Token::Name(name) if parser.open.is_empty() && parser.starts_field() => {
                parser.assign_field(name)?;
            }
            Token::Name(_) | Token::Text(_) | Token::Number(_) | Token::Mark(_) => parser.step()?,
        }
    }
    if let Some((mark, line)) = parser.open.last() {
        bail!("line {line}: `{mark}` has no end");
    }
    // A local name of the same text hides the global one, and `known` has only one of them.
    let mut found = BTreeMap::new();
    for name in globals {
        let value = if locals.contains(name) { None } else { parser.now(name)? };
        found.insert(name.clone(), value.unwrap_or(Value::Computed));
    }
    Ok(Pass::Done(File { globals: found, returned }))
}

/// What is around a token.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Around {
    /// The statements of the file itself, which run once and in their order.
    Top,
    /// The code of a function, a loop or a branch.
    Code,
    Table,
    Brackets,
}

/// What is around each token.
fn surroundings(tokens: &[(Token, usize)]) -> Vec<Around> {
    let (mut found, mut open) = (Vec::new(), Vec::new());
    // With a label, `goto` can run a statement again.
    let base = if tokens.iter().any(|(token, _)| *token == Token::Mark("::")) { Around::Code } else { Around::Top };
    for (token, _) in tokens {
        found.push(open.last().copied().unwrap_or(base));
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

/// Where each name stands.
fn places(tokens: &[(Token, usize)]) -> HashMap<&str, Vec<usize>> {
    let mut found: HashMap<&str, Vec<usize>> = HashMap::new();
    for (at, (token, _)) in tokens.iter().enumerate() {
        if let Token::Name(name) = token {
            found.entry(name).or_default().push(at);
        }
    }
    found
}

/// The words that open a block. `while` and `for` open theirs with `do`.
const BLOCKS: [&str; 4] = ["function", "if", "do", "repeat"];

struct Parser<'a, 'b> {
    tokens: &'a [(Token, usize)],
    around: Vec<Around>,
    places: HashMap<&'a str, Vec<usize>>,
    budget: &'b mut Budget,
    at: usize,
    /// The brackets and blocks around the current token, each with its line.
    open: Vec<(&'a str, usize)>,
    known: BTreeMap<&'a str, Known>,
    /// True if the last value is the result of a call, which can have more results.
    has_more: bool,
}

/// The value that a statement at the top of the file gave to a name.
struct Known {
    value: Value,
    /// The place of the name in that statement.
    at: usize,
    /// Up to this token, `value` is without what other code can change.
    seen: usize,
}

/// What code can change of a value after the file assigned it.
enum Changes {
    Everything,
    /// Only these fields, through `name.field = value`.
    Fields(BTreeSet<String>),
}

impl<'a> Parser<'a, '_> {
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

    /// `name.field =` as a statement of its own.
    fn starts_field(&self) -> bool {
        self.is(1, ".") && self.is(3, "=") && !matches!(self.before(self.at), Some(Token::Mark("." | ":" | ",")))
    }

    /// Reads the values of `local a, b = 'x', 'y'`. The names stay unknown if a value has no name or a
    /// name has no value.
    fn assign_locals(&mut self, names: &[(&'a String, usize)]) -> Result<()> {
        let mut values = Vec::new();
        while self.open.is_empty() && self.before(self.at) == Some(&Token::Mark(if values.is_empty() { "=" } else { "," })) {
            values.push(self.value()?);
            if self.is(0, ",") {
                self.at += 1;
            }
        }
        for (name, _) in names {
            self.known.remove(name.as_str());
        }
        if values.len() == names.len() {
            self.known.extend(names.iter().zip(values).map(|((name, at), value)| (name.as_str(), Known { value, at: *at, seen: 0 })));
        }
        Ok(())
    }

    /// Reads `name.field = value`.
    fn assign_field(&mut self, name: &'a str) -> Result<()> {
        let (at, field, table) = (self.at, self.peek(2), self.now(name)?);
        self.at += 4;
        let value = match self.value()? {
            // The table could change later through its other name.
            Value::Table(_) => Value::Computed,
            value @ (Value::Text(_) | Value::Number(_) | Value::Flag(_) | Value::Nil | Value::Computed) => value,
        };
        if let (Some(Value::Table(mut table)), Some(Token::Name(field))) = (table, field) {
            table.named.insert(field.clone(), value);
            self.known.insert(name, Known { value: Value::Table(table), at, seen: 0 });
        }
        Ok(())
    }

    /// The tokens of the file without the `if` that starts here, but with the branch that Lua takes. None
    /// if the condition is not constant, or if the branch has names of its own or ends the file.
    fn taken_branch(&mut self) -> Result<Option<Vec<(Token, usize)>>> {
        let start = self.at;
        self.at += 1;
        let condition = self.either()?;
        let (body, then) = (self.at + 1, matches!(self.peek(0), Some(Token::Name(word)) if word == "then"));
        self.at = start;
        self.open.clear();
        let (Some(condition), true) = (condition, then) else { return Ok(None) };
        let (mut depth, mut next, mut end) = (0_usize, None, None);
        for (at, (token, _)) in self.tokens.iter().enumerate().skip(body) {
            let Token::Name(word) = token else { continue };
            match word.as_str() {
                "end" | "until" if depth > 0 => depth -= 1,
                "end" => {
                    end = Some(at);
                    break;
                }
                "else" | "elseif" if depth == 0 => next = next.or(Some((at, word == "elseif"))),
                word if BLOCKS.contains(&word) => depth += 1,
                _ => {}
            }
        }
        let Some(end) = end else { return Ok(None) };
        let part = |from: usize, to: usize| self.tokens.get(from..to).unwrap_or_default();
        let (first, taken) = match (is_true(&condition), next) {
            (true, next) => (None, part(body, next.map_or(end, |(at, _)| at))),
            (false, Some((at, true))) => (part(start, start + 1).first(), part(at + 1, end + 1)),
            (false, Some((at, false))) => (None, part(at + 1, end)),
            (false, None) => (None, part(end, end)),
        };
        if first.is_none() && taken.iter().any(|(token, _)| matches!(token, Token::Name(word) if word == "local" || word == "return")) {
            return Ok(None);
        }
        Ok(Some(part(0, start).iter().chain(first).chain(taken).chain(part(end + 1, self.tokens.len())).cloned().collect()))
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

    /// The value that starts here. After a computed value, the caller passes the rest of its tokens.
    fn value(&mut self) -> Result<Value> {
        Ok(self.either()?.filter(|_| !self.goes_on()).unwrap_or(Value::Computed))
    }

    /// The value of a table that starts here. It ends before the next `,`, `;` or `}`.
    fn table_value(&mut self) -> Result<Value> {
        let around = self.open.len();
        let value = self.value()?;
        while self.open.len() > around || !(self.is(0, ",") || self.is(0, ";") || self.is(0, "}")) {
            self.step()?;
        }
        Ok(value)
    }

    /// Reads what lies in a table, in brackets or in a call.
    fn inside<T>(&mut self, read: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if let Err(e) = self.budget.enter() {
            bail!("line {}: {e}", self.line());
        }
        let found = read(self);
        self.budget.leave();
        found
    }

    fn is_word(&self, wanted: &str) -> bool {
        matches!(self.peek(0), Some(Token::Name(word)) if word == wanted)
    }

    /// Values with `or` between them. This and the functions below give None if only running the file
    /// would give the value, and then stop somewhere in it.
    fn either(&mut self) -> Result<Option<Value>> {
        let mut left = self.both()?;
        while self.is_word("or") {
            self.at += 1;
            let right = self.both()?;
            left = left.zip(right).map(|(left, right)| if is_true(&left) { left } else { right });
        }
        Ok(left)
    }

    /// Values with `and` between them.
    fn both(&mut self) -> Result<Option<Value>> {
        let mut left = self.compared()?;
        while self.is_word("and") {
            self.at += 1;
            let right = self.compared()?;
            left = left.zip(right).map(|(left, right)| if is_true(&left) { right } else { left });
        }
        Ok(left)
    }

    fn compared(&mut self) -> Result<Option<Value>> {
        let left = self.joined()?;
        let is_equal = self.is(0, "==");
        if !is_equal && !self.is(0, "~=") {
            return Ok(left);
        }
        self.at += 1;
        let right = self.joined()?;
        Ok(match left.zip(right) {
            // `1` and `1.0` are equal, and each table is equal only to itself.
            Some((Value::Number(left), Value::Number(right))) if left != right => None,
            Some((Value::Table(_), _) | (_, Value::Table(_))) | None => None,
            Some((left, right)) => Some(Value::Flag((left == right) == is_equal)),
        })
    }

    /// Texts with `..` between them. A whole number becomes the text that the file has for it.
    fn joined(&mut self) -> Result<Option<Value>> {
        let first = self.part()?;
        if !self.is(0, "..") {
            return Ok(first);
        }
        let as_text = |value: Option<Value>| match value {
            Some(Value::Text(text)) => Some(text),
            Some(Value::Number(number)) if number.len() < 16 && number.bytes().all(|b| b.is_ascii_digit()) && (number == "0" || !number.starts_with('0')) => Some(number),
            _ => None,
        };
        let mut joined = as_text(first);
        while self.is(0, "..") {
            self.at += 1;
            let next = as_text(self.part()?);
            joined = joined.zip(next).map(|(joined, next)| joined + &next);
        }
        Ok(joined.map(Value::Text))
    }

    /// One value without an operator, with the fields and the methods that follow it.
    fn part(&mut self) -> Result<Option<Value>> {
        self.has_more = false;
        self.budget.spend(1)?;
        let mut value = match self.peek(0) {
            None => bail!("line {}: the file ends too early", self.line()),
            Some(Token::Text(text)) => {
                self.budget.spend(text.len())?;
                Value::Text(text.clone())
            }
            Some(Token::Number(number)) => Value::Number(number.clone()),
            Some(Token::Mark("{")) => return self.inside(Self::fields).map(|table| Some(table).filter(|table| *table != Value::Computed)),
            Some(Token::Mark("(")) => {
                self.step()?;
                let inner = self.inside(Self::either)?;
                let (Some(inner), true) = (inner, self.is(0, ")")) else { return Ok(None) };
                self.open.pop();
                self.has_more = false;
                inner
            }
            Some(Token::Mark(_)) => return Ok(None),
            Some(Token::Name(word)) => match word.as_str() {
                "true" => Value::Flag(true),
                "false" => Value::Flag(false),
                "nil" => Value::Nil,
                name => match self.now(name)? {
                    Some(value) => value,
                    None => return Ok(None),
                },
            },
        };
        self.at += 1;
        loop {
            let next = match (&value, self.peek(0), self.peek(1)) {
                (Value::Table(table), Some(Token::Mark(".")), Some(Token::Name(field))) => {
                    self.at += 2;
                    table.named.get(field).map_or(Ok(Value::Nil), |value| self.budget.copy(value))?
                }
                (Value::Text(text), Some(Token::Mark(":")), Some(Token::Name(method))) => match self.inside(|me| me.method(text, method))? {
                    Some(value) => value,
                    None => return Ok(None),
                },
                // A table with two names can change through either of them.
                _ => return Ok(Some(value).filter(|value| !matches!(value, Value::Computed | Value::Table(_)))),
            };
            value = next;
        }
    }

    /// The first result of a method of a text, such as `version:gsub("%-1$", "")`.
    fn method(&mut self, text: &str, name: &str) -> Result<Option<Value>> {
        self.at += 2;
        if !self.is(0, "(") {
            return Ok(None);
        }
        self.step()?;
        let mut given = Vec::new();
        while !self.is(0, ")") {
            let Some(Value::Text(value)) = self.either()?.filter(|_| !self.has_more) else { return Ok(None) };
            given.push(value);
            if self.is(0, ",") {
                self.at += 1;
            } else if !self.is(0, ")") {
                return Ok(None);
            }
        }
        self.step()?;
        self.has_more = true;
        Ok(match (name, given.as_slice()) {
            ("gsub", [pattern, with]) => pattern::replace(text, pattern, with, self.budget)?.map(Value::Text),
            ("match", [pattern]) => pattern::first(text, pattern, self.budget)?.map(|found| found.map_or(Value::Nil, Value::Text)),
            _ => None,
        })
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
    fn fields(&mut self) -> Result<Value> {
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
            self.has_more = false;
            let value = self.table_value()?;
            match key {
                Some(name) => {
                    table.named.insert(name, value);
                }
                // All results of a call at the end of a table become its values.
                None if self.has_more => table.list.push(Value::Computed),
                None => table.list.push(value),
            }
            if !self.is(0, "}") {
                self.at += 1;
            }
        }
        self.step()?;
        Ok(if is_known { Value::Table(table) } else { Value::Computed })
    }

    /// The value that `name` has at this place, without what code before this place can change. Code
    /// after it did not run yet.
    fn now(&mut self, name: &str) -> Result<Option<Value>> {
        let Some(known) = self.known.get(name) else { return Ok(None) };
        let steps = self.uses(name, known.seen).len();
        let changes = self.changes(self.uses(name, known.seen), known);
        self.budget.spend(steps)?;
        let at = self.at;
        let Some(known) = self.known.get_mut(name) else { return Ok(None) };
        known.seen = at;
        match (changes, &mut known.value) {
            (Changes::Everything, value) => *value = Value::Computed,
            (Changes::Fields(fields), Value::Table(table)) => table.named.extend(fields.into_iter().map(|field| (field, Value::Computed))),
            (Changes::Fields(_), _) => {}
        }
        self.budget.copy(&known.value).map(Some)
    }

    /// Where `name` stands between the token `from` and this place.
    fn uses(&self, name: &str, from: usize) -> &[usize] {
        let all = self.places.get(name).map(Vec::as_slice).unwrap_or_default();
        let place = |limit: usize| all.partition_point(|at| *at < limit);
        all.get(place(from)..place(self.at)).unwrap_or_default()
    }

    /// What other code before this place can change of a name with these `uses`. The reader follows the assignments at the
    /// top of the file, so what ran there before the last one counts no more. The other assignments
    /// count, and for a table each use that could give it another name.
    fn changes(&self, uses: &[usize], known: &Known) -> Changes {
        let table = known.value.table();
        let mut fields = BTreeSet::new();
        for (other, around) in uses.iter().filter_map(|at| Some((*at, self.around.get(*at)?))) {
            let before = self.before(other);
            let has_run = *around == Around::Top && other <= known.at;
            if has_run || matches!(before, Some(Token::Mark("." | ":"))) {
                continue;
            }
            let next = |ahead: usize| self.tokens.get(other + ahead).map(|(token, _)| token);
            let is_declared = matches!(before, Some(Token::Name(word)) if word == "local" || word == "function");
            let is_statement = matches!(around, Around::Top | Around::Code);
            if is_statement && (is_declared || before == Some(&Token::Mark(",")) || next(1) == Some(&Token::Mark(","))) {
                return Changes::Everything;
            }
            match (around, next(1), table) {
                (Around::Top | Around::Table, Some(Token::Mark("=")), _) => {}
                (_, Some(Token::Mark("=")), _) => return Changes::Everything,
                (_, Some(Token::Mark(".")), Some(table)) => match (next(2), next(3)) {
                    (Some(Token::Name(_)), Some(Token::Mark("="))) if *around == Around::Top => {}
                    (Some(Token::Name(field)), Some(Token::Mark("="))) if *around == Around::Code => drop(fields.insert(field.clone())),
                    (Some(Token::Name(field)), Some(Token::Mark(":"))) if table.text(field).is_some() => {}
                    (Some(Token::Name(_)), Some(Token::Mark("." | "[" | "(" | "{" | ":" | "=" | ",") | Token::Text(_))) if is_statement => return Changes::Everything,
                    (Some(Token::Name(_)), Some(Token::Mark("." | "[" | "(" | "{" | ":") | Token::Text(_))) => return Changes::Everything,
                    (Some(Token::Name(field)), _) if table.table(field).is_none() => {}
                    _ => return Changes::Everything,
                },
                (_, _, Some(_)) => return Changes::Everything,
                (_, _, None) => {}
            }
        }
        Changes::Fields(fields)
    }
}

/// In Lua, all values but `nil` and `false` count as true.
fn is_true(value: &Value) -> bool {
    !matches!(value, Value::Nil | Value::Flag(false))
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
        assert_eq!(read("return [[\r\na\r\nb]]").unwrap().returned, Some(text("a\nb")));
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
            "x = 'a' .. 'b'()",
            "x = y y = 'a'",
            "local y = 'a' local y x = y",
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
            "x = ('a'):rep(3)",
            "x = -1",
            "x = 'a' .. 1.5",
            "x = 'a' .. 007",
            "x = 'a' .. ('b' .. y)",
            "x = 1 == 1.0",
            "x = {} == {}",
            "x = 'a' and y",
            "x = 'a' or y",
            "x = not 'a'",
            "local y = 'a' x = y:gsub('a', { a = 'b' })",
            "local y = 'a' x = y:gsub('a', 'b', 0)",
            "local y = 'a' x = y:gsub('()', 'b')",
            "local z = 'a' local y, x = z:gsub(1, 2)",
            "local y = 'a' x = y:match('a').b",
            "function f() x = 'b' end x = 'a' f()",
            "x = 'a' ::again:: x = 'b' goto again",
            "if 'a' == 'b' then local y = 'a' else local y = 'b' x = y end",
            "local y = { b = 'a' } f(y) x = y.b",
            "local y = { b = 'a' } function f() y.b = 'c' end x = y.b",
            "local y = { b = { 'a' } } local z = y.b x = y.b",
            "local y = { b = 'a' } y.b = f() x = y.b",
            "local y = { b = 'a' } y.b.c = 1 x = y.b",
            "local y = { b = 'a' } local z = y x = y.b",
            "local y = { b = 'a' } y['b'] = 'c' x = y.b",
            "x = 'a'; if y then x = 'b' end",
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
        assert_eq!((&source.named["branch"], &source.named["tag"]), (&Value::Computed, &text("v1.0")), "the branch of the code that Lua takes");
        assert_eq!(file.table("list").unwrap().list, [text("a1.0"), text("1.0")]);
        assert_eq!(read("return 'a' .. 'b'").unwrap().returned, Some(text("ab")));
    }

    #[test]
    fn values_that_follow_from_constant_values_are_worked_out() {
        for (code, wanted) in [
            ("x = 'a' .. 1 .. ('b')", text("a1b")),
            ("x = 'a' x = 'b'", text("b")),
            ("local y = 'a' local y = 'b' x = y", text("b")),
            ("local y = 'a' y = 'b' x = y", text("b")),
            ("x = 'a' .. 'b' == 'ab'", Value::Flag(true)),
            ("local y = 'scm' x = (y == 'scm') and 'main' or nil", text("main")),
            ("local y = '1.0' x = y ~= 'scm' and 'v' .. y or 'main'", text("v1.0")),
            ("local y = '1.0' x = y == 'scm' and 'main' or nil", Value::Nil),
            ("version = '1.0-2' x = 'v' .. version:match('^(.-)-')", text("v1.0")),
            ("version = '1.0-2' local y = version:gsub('^(.*)-.-$', '%1') x = y .. '.zip'", text("1.0.zip")),
            ("local y = 'CTAN-1' x = (y:gsub('.*%-', '')):gsub('1', '2')", text("2")),
            ("local y = { user = 'u', repo = 1 } x = y.user .. '/' .. y.repo", text("u/1")),
            ("local y = { user = 'u' } y.user = 'w' x = y.user", text("w")),
            ("local y = { user = 'U' } x = y.user:gsub('U', 'u')", text("u")),
            ("local y, z = '1.0', '2' x = y .. '-' .. z", text("1.0-2")),
            ("x = 'a' if x == 'a' then x = 'b' end", text("b")),
            ("x = 'a' if x == 'b' then x = 'c' elseif x == 'a' then if x then x = 'd' end else x = 'e' end", text("d")),
            ("x = 'a' if x == 'b' then for i = 1, 2 do x = 'c' end elseif not_known then y = 'd' end", text("a")),
        ] {
            let found = read(code).unwrap_or_else(|e| panic!("{code}: {e}"));
            assert_eq!(found.globals.get("x"), Some(&wanted), "{code}");
        }
        let file =
            read("local ref = 'scm' source = { url = 'https://a.b/c', dir = 'c' } if ref == 'scm' then source = { url = source.url:gsub('https', 'git') } end source.branch = ref")
                .unwrap();
        let source = file.table("source").unwrap();
        assert_eq!((source.text("url"), source.text("dir"), source.text("branch")), (Some("git://a.b/c"), None, Some("scm")));
        let list = read("local y = 'a' x = { y:gsub('a', 'b') }").unwrap();
        assert_eq!(list.table("x").unwrap().list, [Value::Computed], "a call gives the table more than one value");
        assert_eq!(read(&"if nil then end ".repeat(3 * MOST_BRANCHES)).unwrap(), File::default());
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

    /// The steps grow with the file, and not with the square of its names.
    #[test]
    fn a_file_with_very_many_names_is_read_within_its_budget() {
        let text: String = (0..20_000).map(|at| format!("a{at} = 'x'\nb{at} = a{at} .. 'y'\n")).collect();
        let file = read(&text).unwrap();
        assert_eq!((file.globals.len(), file.text("b19999")), (40_000, Some("xy")));
    }
}
