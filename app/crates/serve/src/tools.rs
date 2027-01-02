//! MCP tool schemas and client tool selection for `scratchcrew serve`.
//! Owns which tools `X-Scratchcrew-Code` exposes and the header readers for tool calls.
//! Users: `App` and `Handler` in `lib.rs`.

use std::sync::Arc;

use axum::http::request::Parts;
use rmcp::RoleServer;
use rmcp::model::{JsonObject, Tool};
use rmcp::service::RequestContext;
use serde_json::{Value, json};

use crate::Texts;

fn tool(name: &'static str, description: String, schema: Value) -> Tool {
    let schema = match schema {
        Value::Object(map) => map,
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => JsonObject::new(),
    };
    Tool::new(name, description, Arc::new(schema))
}

fn lookup_tool(name: &'static str, description: String, second: &'static str, what: String) -> Tool {
    let mut properties = serde_json::Map::new();
    properties.insert("project".into(), json!({"type": "string"}));
    properties.insert(second.into(), json!({"type": "string", "description": what}));
    tool(name, description, json!({"type": "object", "required": ["project", second], "properties": properties}))
}

fn lookup_all_tool(texts: &Texts) -> Tool {
    tool(
        "code_lookup",
        texts.say("tool-find-a-class-function-or", &[]),
        json!({"type": "object", "required": ["name"], "properties": {
            "name": {"type": "string", "description": texts.say("tool-a-name-such-as-quarkustest", &[])},
            "repo": {"type": "string", "description": texts.say("tool-full-path-of-a-folder", &[])}
        }}),
    )
}

fn docs_tool(texts: &Texts) -> Tool {
    tool(
        "docs_search",
        texts.say("tool-search-the-official-documentation-of", &[]),
        json!({"type": "object", "properties": {
            "question": {"type": "string", "description": texts.say("tool-what-you-want-to-know", &[])},
            "library": {"type": "string", "description": texts.say("tool-only-the-documentation-of-this", &[])},
            "section": {"type": "string", "description": texts.say("tool-the-id-of-a-section", &[])},
            "repo": {"type": "string", "description": texts.say("tool-full-path-of-a-folder-2", &[])}
        }}),
    )
}

fn short_tools(texts: &Texts) -> Vec<Tool> {
    vec![
        lookup_tool("code_find", texts.say("tool-find-classes-and-functions-in", &[]), "name", texts.say("tool-name-or-regular-expression", &[])),
        lookup_tool("code_show", texts.say("tool-show-the-source-of-one", &[]), "symbol", texts.say("tool-full-name-from-code-find", &[])),
        lookup_tool("code_callers", texts.say("tool-show-who-calls-a-function", &[]), "function", "function name".to_string()),
        lookup_tool("code_search", texts.say("tool-find-text-in-the-files", &[]), "text", "text to find".to_string()),
    ]
}

fn own_tools(texts: &Texts) -> Vec<Tool> {
    vec![
        tool(
            "web_search",
            texts.say("tool-search-the-web-returns-numbered", &[]),
            json!({"type": "object", "required": ["query"], "properties": {
                "query": {"type": "string"},
                "max_results": {"type": "integer", "description": texts.say("tool-to-default", &[])},
                "page": {"type": "integer"},
                "time_range": {"type": "string", "enum": ["day", "week", "month", "year"]},
                "language": {"type": "string", "description": texts.say("tool-for-example-en-or-de", &[])}
            }}),
        ),
        tool(
            "web_fetch",
            texts.say("tool-read-one-web-page-as", &[]),
            json!({"type": "object", "required": ["url"], "properties": {
                "url": {"type": "string", "description": texts.say("tool-full-address-with-http-or", &[])},
                "start": {"type": "integer", "description": texts.say("tool-character-to-start-at-for", &[])},
                "find": {"type": "string", "description": texts.say("tool-show-only-the-places-with", &[])},
                "max_chars": {"type": "integer", "description": "default 12000"},
                "offset": {"type": "integer", "description": texts.say("tool-first-line-from-the-answer", &[])},
                "limit": {"type": "integer", "description": "most lines"}
            }}),
        ),
        tool(
            "code_libraries",
            texts.say("tool-list-the-code-graph-projects", &[]),
            json!({"type": "object", "required": ["repo"], "properties": {
                "repo": {"type": "string", "description": texts.say("tool-full-path-of-a-folder-3", &[])}
            }}),
        ),
        tool(
            "code_index",
            texts.say("tool-build-the-code-graphs-of", &[]),
            json!({"type": "object", "properties": {
                "repo": {"type": "string", "description": texts.say("tool-full-path-of-a-folder-4", &[])},
                "library": {"type": "string", "description": texts.say("tool-name-as-in-its-registry", &[])},
                "source": {"type": "string", "description": texts.say("tool-https-address-of-a-public", &[])},
                "path": {"type": "string", "description": texts.say("tool-with-source-one-folder-of", &[])},
                "upgrade": {"type": "boolean", "description": texts.say("tool-with-source-the-repository-moves", &[])}
            }}),
        ),
    ]
}

/// The tools of `scratchcrew` itself for a client. The header `X-Scratchcrew-Code` picks the code tools:
/// "none", or a list of "manage", "basic" and "short". Without it, a client gets "manage".
pub(super) fn tools_for(code: Option<&str>, texts: &Texts) -> Vec<Tool> {
    let wanted = wanted_code(code);
    let mut tools = own_tools(texts);
    let builds = wanted.contains(&"manage") || wanted.contains(&"basic");
    if !builds {
        tools.retain(|t| !t.name.starts_with("code_"));
    }
    if wanted.contains(&"short") {
        tools.extend(short_tools(texts));
    }
    if builds || wanted.contains(&"short") {
        tools.push(lookup_all_tool(texts));
    }
    if builds {
        tools.push(docs_tool(texts));
    }
    tools
}

pub(super) fn wanted_code(code: Option<&str>) -> Vec<&str> {
    code.unwrap_or("manage").split(',').map(str::trim).collect()
}

/// The tools of the graph program that find and read code. The others list the graphs or query
/// their structure, which a worker with an exact task does not need.
/// True if the client gets this tool of the graph program.
pub(super) fn wants_graph_tool(code: Option<&str>, tool: &str) -> bool {
    let wanted = wanted_code(code);
    wanted.contains(&"manage") || (wanted.contains(&"basic") && scratchcrew_index::index::is_basic_tool(tool))
}

/// The code tools that a client asks for, as [`tools_for`] reads them.
pub(super) fn code_set(context: &RequestContext<RoleServer>) -> Option<&str> {
    context.extensions.get::<Parts>()?.headers.get("x-scratchcrew-code")?.to_str().ok()
}

pub(super) fn owner(context: &RequestContext<RoleServer>) -> String {
    let headers = context.extensions.get::<Parts>().map(|p| &p.headers);
    ["x-scratchcrew-agent", "mcp-session-id"].iter().find_map(|name| headers?.get(*name)?.to_str().ok()).unwrap_or("shared").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TEXTS;
    use crate::graph::GRAPH_TOOLS;

    fn texts() -> Texts {
        Texts::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker"), TEXTS).unwrap()
    }

    #[test]
    fn a_coder_gets_the_tools_that_find_and_read_code_and_no_tool_that_lists_graphs() {
        let offered = |code: &str| -> Vec<&str> { GRAPH_TOOLS.into_iter().filter(|tool| wants_graph_tool(Some(code), tool)).collect() };
        assert_eq!(offered("basic"), scratchcrew_index::index::BASIC_GRAPH_TOOLS);
        assert_eq!(offered("manage"), GRAPH_TOOLS);
        assert_eq!(offered("manage,short"), GRAPH_TOOLS);
        assert!(offered("short").is_empty() && offered("none").is_empty());
        let own = |code: &str| tools_for(Some(code), &texts()).iter().map(|tool| tool.name.to_string()).collect::<Vec<_>>();
        assert_eq!(own("basic"), own("manage"));
    }
}
