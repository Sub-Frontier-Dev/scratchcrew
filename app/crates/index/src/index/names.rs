//! The questions to the graph program which definitions have a name. The program gives one page of the names that
//! match, in an order that does not put the name itself first. So the name itself and the names that only contain it
//! are two questions, and an answer can never lose the first among the others.

use std::path::Path;
use std::sync::Arc;

use anyhow::Result;
use serde::Deserialize;
use serde_json::{Value, json};

use super::lookup::{Row, Scope, any_case, rows};
use super::spelled::pattern;
pub(super) use super::spelled::{is_in, is_same, one_form, parts, stem};
use super::{AT_ONCE, Indexer};

const TOOL: &str = "search_graph";
/// The most definitions that the program gives at once.
const PAGE: usize = 500;
/// The most definitions of one project whose names only contain the one that is asked for.
const MOST_SIMILAR: usize = 40;
/// Room for a page of long rows. The program also cuts a page by its size, and its default holds about 50 rows.
const OUTPUT_TOKENS: usize = 250_000;

/// The definitions in one project.
#[derive(Debug, Default)]
pub(super) struct Named {
    pub rows: Vec<Row>,
    /// The program has more definitions than these.
    pub is_cut: bool,
}

/// The pattern of the names that are `name`. Its last sign can belong to the code around it, see [`stem`].
fn whole(name: &str) -> String {
    let (plain, all) = (pattern(stem(name)), pattern(name));
    match all.strip_prefix(&plain) {
        Some(last) if !last.is_empty() => format!("^{plain}({last})?$"),
        _ => format!("^{all}$"),
    }
}

/// The pattern of the qualified names of `name` in its class or module, if `raw` has one in front of it.
fn in_owner(raw: &str, name: &str) -> Option<String> {
    let parts = parts(raw);
    let owner = parts.len().checked_sub(2).and_then(|at| parts.get(at))?;
    let owner = any_case(owner);
    // The parameters of a template are a part of its name, and a mark such as `#macro` follows some names.
    let name = whole(name);
    Some(format!("(^|[.]){owner}(<.*>)?[.]{}(#.*)?$", name.trim_start_matches('^').trim_end_matches('$')))
}

/// True if the program has more than it gave in this answer.
pub(super) fn is_cut(answer: &Value) -> bool {
    #[derive(Deserialize)]
    struct Page {
        #[serde(default)]
        has_more: bool,
    }
    Page::deserialize(answer).is_ok_and(|page| page.has_more)
}

impl Indexer {
    async fn page(&self, project: &str, mut input: Value, most: usize) -> Named {
        if let Value::Object(fields) = &mut input {
            fields.extend([("project".into(), json!(project)), ("limit".into(), json!(most)), ("max_output_tokens".into(), json!(OUTPUT_TOKENS))]);
        }
        let answer = self.graph(TOOL, input).await.unwrap_or_default();
        Named { rows: rows(&answer, project), is_cut: is_cut(&answer) }
    }

    /// The definitions with exactly this name, in any case of its letters. Those in the class or module that `raw`
    /// has in front of the name are there also if the name has more definitions than a page.
    async fn exactly(&self, project: &str, name: &str, raw: &str) -> Named {
        let pattern = whole(name);
        let all = self.page(project, json!({"name_pattern": pattern}), PAGE).await;
        let Some(owner) = in_owner(raw, name).filter(|_| all.is_cut) else { return all };
        let mut found = self.page(project, json!({"name_pattern": pattern, "qn_pattern": owner}), PAGE).await;
        found.is_cut = true;
        add(&mut found.rows, all.rows);
        found
    }

    /// The definitions of `name` in each scope, by the index of the scope. `raw` is the name as the caller wrote it.
    /// With `similar`, the definitions follow whose names only contain it.
    pub(super) async fn named(self: &Arc<Self>, scopes: &[Scope], name: &str, raw: &str, similar: bool) -> Vec<(usize, Named)> {
        let limit = Arc::new(tokio::sync::Semaphore::new(AT_ONCE * 2));
        let mut running = tokio::task::JoinSet::new();
        for (at, scope) in scopes.iter().enumerate() {
            let (me, limit, project, name, raw) = (self.clone(), limit.clone(), scope.project.clone(), name.to_string(), raw.to_string());
            running.spawn(async move {
                let _turn = limit.acquire().await;
                if !similar {
                    return (at, me.exactly(&project, &name, &raw).await);
                }
                let input = json!({"name_pattern": pattern(stem(&name))});
                let (mut found, others) = tokio::join!(me.exactly(&project, &name, &raw), me.page(&project, input, MOST_SIMILAR));
                found.is_cut |= others.is_cut;
                add(&mut found.rows, others.rows);
                (at, found)
            });
        }
        let mut answers = running.join_all().await;
        answers.sort_by_key(|(at, _)| *at);
        answers
    }

    /// The definitions in one project whose names contain `name`, as the text of the graph program. If they are more
    /// than `most`, those with exactly this name come first.
    pub async fn named_text(self: &Arc<Self>, tree: Option<&Path>, project: &str, name: &str, most: usize) -> Result<String> {
        let ask = |pattern: String| json!({"project": project, "name_pattern": pattern, "limit": most, "fields": ["signature", "return_type"]});
        let all = self.graph_text_in(tree, TOOL, ask(pattern(stem(name)))).await?;
        let has = |text: &str, line: &str| text.lines().any(|other| other.trim() == line);
        if !has(&all, "has_more: true") {
            return Ok(all);
        }
        let exact = self.graph_text_in(tree, TOOL, ask(whole(name))).await?;
        Ok(if has(&exact, "total: 0") { all } else { format!("{}\n\n{all}", exact.trim_end()) })
    }
}

fn add(found: &mut Vec<Row>, others: Vec<Row>) {
    for row in others {
        if !found.contains(&row) {
            found.push(row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A graph program with very many names, in no useful order, as the real one gives them. It cuts a page by a
    /// limit of rows and by a limit of its size.
    const LARGE: &str = r##"#!/usr/bin/env python3
import json, re, sys
names = [("p.a", f"BandMatrix{n}", "Class") for n in range(1000)] + [("p.a", "matrix", "Method")] * 60
names += [(f"p.c{n}", "get", "Method") for n in range(600)] + [("p.Late<A.B>", "get", "Method")]
names += [("p.a", "OTHER", "Class")] * 20 + [("p.a", "Matrix", "Class"), ("p.a", "Other", "Class"), ("p.a", "ROWS#macro", "Macro"), ("p.a", "rowsOf", "Class")]
names += [("p.z", "version", "Class"), ("p.a", "VERSION#macro", "Macro"), ("p.a.HashTable", "fill", "Method"), ("p.a.HashTable<A>", "fill", "Method"), ("p.z.Table", "fill", "Method")]
names += [("p.z.Money", "saver", "Method"), ("p.z.Money", "save!", "Method"), ("p.z.Money", "save", "Method"), ("p.z.Money", "saved?", "Method"), ("p.z.Money", "size=", "Method"), ("p.z", "Size", "Class"), ("p.z", "dialog", "Class"), ("p.z", "log", "Macro")]
names += [("p.z", "operator<<", "Function"), ("p.z.Table", "operator()", "Method"), ("p.z", "operator <=", "Function"), ("p.z", "Kind", "Class"), ("p.z.Money", "[]=", "Method"), ("p.z", "$store", "Variable"), ("p.z", "`a b`", "Function"), ("p.z", "r#type", "Function")]
def plain(name):
    return name if name.startswith("r#") else name.split("#")[0]
def answer(asked):
    # Such a sign with a backslash is no plain sign for the real program.
    assert not re.search(r"\\[^.^$|()\[\]{}*+?\\]", asked.get("name_pattern", "") + asked.get("qn_pattern", ""))
    fits = lambda prefix, name: re.search(asked.get("name_pattern", ""), plain(name)) and re.search(asked.get("qn_pattern", ""), f"{prefix}.{name}")
    found = [(at, *name) for at, name in enumerate(names) if fits(name[0], name[1])]
    most = min(asked["limit"], 500, asked.get("max_output_tokens", 3200) // 60)
    shown = found[:most]
    if asked.get("format") == "json":
        groups = [{"qn_prefix": prefix, "file": f"{at}.h", "rows": [[name, kind]]} for at, prefix, name, kind in shown]
        return json.dumps({"cols": ["name", "label"], "groups": groups, "total": len(found), "has_more": len(found) > most})
    return "".join(f"  {name} {kind}\n" for _, _, name, kind in shown) + f"total: {len(found)}\nhas_more: {str(len(found) > most).lower()}\n"
for line in sys.stdin:
    message = json.loads(line)
    if "id" not in message:
        continue
    results = {"initialize": {"protocolVersion": "2025-03-26"}, "tools/list": {"tools": []}}
    result = results.get(message["method"]) or {"content": [{"type": "text", "text": answer(message["params"]["arguments"])}]}
    print(json.dumps({"jsonrpc": "2.0", "id": message["id"], "result": result}), flush=True)
"##;

    fn large() -> (scratchcrew_testing::Folder, Arc<Indexer>) {
        let dir = scratchcrew_testing::Folder::new("lookup-many");
        let tool = dir.join("graph");
        scratchcrew_testing::script(&tool, LARGE).unwrap();
        let indexer = Arc::new(Indexer::plain(tool, dir.join("cache")));
        (dir, indexer)
    }

    #[tokio::test]
    async fn the_name_itself_comes_first_also_among_very_many_others() {
        let (_dir, indexer) = large();
        let catalog = super::super::Catalog { project: "p".into(), ..Default::default() };
        for (asked, first, count) in [
            ("Matrix", "  a.Matrix (Class) in p: ", "at least "),
            ("matrix", "  a.Matrix (Class) in p: ", "at least "),
            ("BandMatrix999", "  a.BandMatrix999 (Class) in p: ", ": 1 definitions"),
            ("other", "  a.OTHER (Class) in p: ", ": 21 definitions"),
            ("Other", "  a.Other (Class) in p: ", ": 21 definitions"),
            ("Rows", "  a.ROWS#macro (Macro) in p: ", ": 2 definitions"),
            ("Late::get()", "  Late<A.B>.get (Method) in p: ", "at least "),
            ("c599.get", "  c599.get (Method) in p: ", "at least "),
            // A name with a capital letter is meant as it is written.
            ("VERSION", "  a.VERSION#macro (Macro) in p: ", ": 2 definitions"),
            ("version", "  z.version (Class) in p: ", ": 2 definitions"),
            // An owner is a whole name.
            ("Table::fill", "  z.Table.fill (Method) in p: ", ": 3 definitions"),
            ("Table<int>::fill()", "  z.Table.fill (Method) in p: ", ": 3 definitions"),
            ("operator<<", "  z.operator<< (Function) in p: ", ": 1 definitions"),
            ("operator<=", "  z.operator <= (Function) in p: ", ": 1 definitions"),
            ("std::operator <=(A, B)", "  z.operator <= (Function) in p: ", ": 1 definitions"),
            ("const Matrix&", "  a.Matrix (Class) in p: ", "at least "),
            ("z::Table::operator()(int)", "  z.Table.operator() (Method) in p: ", ": 1 definitions"),
            ("Money#save!", "  z.Money.save! (Method) in p: ", ": 4 definitions"),
            ("save", "  z.Money.save (Method) in p: ", ": 4 definitions"),
            ("size=", "  z.Money.size= (Method) in p: ", ": 2 definitions"),
            ("log!(1)", "  z.log (Macro) in p: ", ": 2 definitions"),
            ("Kind?", "  z.Kind (Class) in p: ", ": 1 definitions"),
            ("[]=", "  z.Money.[]= (Method) in p: ", ": 1 definitions"),
            ("$store", "  z.$store (Variable) in p: ", ": 1 definitions"),
            ("`a b`", "  z.`a b` (Function) in p: ", ": 1 definitions"),
            ("type", "  z.r#type (Function) in p: ", ": 1 definitions"),
        ] {
            let said = indexer.lookup(std::slice::from_ref(&catalog), None, asked).await.unwrap().text;
            assert!(said.lines().next().unwrap().contains(count) && said.lines().nth(1).unwrap().starts_with(first), "{asked}: {said}");
        }
    }

    #[tokio::test]
    async fn the_text_for_an_agent_has_the_name_itself_first_if_the_others_do_not_fit() {
        let (_dir, indexer) = large();
        for (name, first, blocks) in
            [("BandMatrix7", "  BandMatrix7 Class", 2), ("Matrix", "  matrix Method", 2), ("Absent", "total: 0", 1), ("andMatri", "  BandMatrix0 Class", 1)]
        {
            let text = indexer.named_text(None, "p", name, 20).await.unwrap();
            assert_eq!((text.lines().next(), text.matches("total: ").count()), (Some(first), blocks), "{name}: {text}");
        }
    }
}
