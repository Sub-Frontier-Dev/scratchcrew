//! What the graph program says to scratchcrew, as types: the answer of a tool, and the fields that the
//! index reads from an answer or from an input. The graph program owns these formats, so each
//! reader passes over a field that it does not know, and a field that is missing or has another
//! shape is empty.

use crewhand_protocol::Lenient;
use serde::Deserialize;
use serde_json::Value;

/// The answer of a tool of the graph program, in the form of an MCP tool result. The program owns
/// the format, so a field that this reader does not know is passed over, and one that is missing
/// or has another shape is empty.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct ToolAnswer {
    #[serde(rename = "isError")]
    is_error: Lenient<bool>,
    content: Lenient<Vec<Lenient<TextPart>>>,
    #[serde(rename = "structuredContent")]
    pub(super) structured: Option<Value>,
}

#[derive(Deserialize)]
struct TextPart {
    #[serde(default)]
    text: Lenient<String>,
}

impl ToolAnswer {
    /// The answer in a JSON value. A value of another shape than an object is an empty answer.
    pub(super) fn of(answer: Value) -> ToolAnswer {
        serde_json::from_value(answer).unwrap_or_default()
    }

    pub(super) fn refused(&self) -> bool {
        self.is_error.0 == Some(true)
    }

    /// The text of the first part of the answer.
    pub(super) fn text(&self) -> &str {
        let first = self.content.0.as_deref().and_then(|parts| parts.first()).and_then(|part| part.0.as_ref());
        first.and_then(|part| part.text.0.as_deref()).unwrap_or_default()
    }
}

/// The answer of the graph program to `index_repository`.
#[derive(Deserialize)]
pub(super) struct Made {
    #[serde(default)]
    pub(super) project: Lenient<String>,
}

/// The work folder that the input of a tool names, for a message.
#[derive(Default, Deserialize)]
pub(super) struct Named {
    #[serde(default)]
    pub(super) repo_path: Lenient<String>,
}
