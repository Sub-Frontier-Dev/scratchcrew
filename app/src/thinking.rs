//! The split of the output tokens of an answer into thinking and the rest. This module owns it:
//! the count that the model server reported, else an estimate from the lengths of the parts of
//! the answer. See docs/monitoring.md.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The thinking in the output of one answer. An estimate says so, because it cannot be exact.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Thinking {
    pub tokens: u64,
    pub estimated: bool,
}

/// The lengths in characters of the thinking and of the other parts of one answer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Lengths {
    pub reasoning: usize,
    pub other: usize,
}

impl Thinking {
    /// A count of the server. It is never more than the whole output.
    pub fn reported(tokens: u64, output: u64) -> Thinking {
        Thinking { tokens: tokens.min(output), estimated: false }
    }

    /// The output shared by the length of the thinking text against the length of the other parts.
    /// An answer without thinking text has no thinking, and that is not an estimate.
    pub fn estimate(output: u64, lengths: Lengths) -> Thinking {
        let whole = lengths.reasoning + lengths.other;
        if output == 0 || lengths.reasoning == 0 {
            return Thinking::default();
        }
        Thinking { tokens: (output as f64 * lengths.reasoning as f64 / whole as f64).round() as u64, estimated: true }
    }

    /// The thinking of an `assistant/message` or `compaction/summary` record of crewhand. An older
    /// crewhand writes no `reasoningTokens`, so such a record gets the estimate.
    pub fn of_record(data: &Value, output: u64) -> Thinking {
        let usage = Usage::deserialize(&data["usage"]).unwrap_or_default();
        if let Some(tokens) = usage.reasoning {
            return Thinking::reported(tokens, output);
        }
        let parts = Vec::<Part>::deserialize(&data["message"]["content"]).unwrap_or_default();
        Thinking::estimate(output, parts.iter().fold(Lengths::default(), |sum, part| part.add_to(sum)))
    }
}

impl Lengths {
    pub fn plus(self, other: Lengths) -> Lengths {
        Lengths { reasoning: self.reasoning + other.reasoning, other: self.other + other.other }
    }

    /// The lengths of the content blocks of a message of the orchestrator's own Claude session.
    /// Its usage has no count of thinking, so only this estimate is possible.
    pub fn of_claude(content: &Value) -> Lengths {
        let blocks = Vec::<Block>::deserialize(content).unwrap_or_default();
        blocks.iter().fold(Lengths::default(), |sum, block| match block {
            Block::Thinking { thinking } => Lengths { reasoning: sum.reasoning + thinking.chars().count(), ..sum },
            Block::Text { text } => Lengths { other: sum.other + text.chars().count(), ..sum },
            Block::ToolUse { name, input } => Lengths { other: sum.other + name.chars().count() + json_len(input), ..sum },
            Block::Other => sum,
        })
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Block {
    Thinking {
        #[serde(default)]
        thinking: String,
    },
    Text {
        #[serde(default)]
        text: String,
    },
    ToolUse {
        #[serde(default)]
        name: String,
        #[serde(default)]
        input: Value,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize, Default)]
struct Usage {
    #[serde(rename = "reasoningTokens")]
    reasoning: Option<u64>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
enum Part {
    Reasoning {
        #[serde(default)]
        text: String,
    },
    Text {
        #[serde(default)]
        text: String,
    },
    ToolCall {
        #[serde(default)]
        name: String,
        #[serde(default)]
        arguments: Value,
    },
    #[serde(other)]
    Other,
}

impl Part {
    fn add_to(&self, mut sum: Lengths) -> Lengths {
        match self {
            Part::Reasoning { text } => sum.reasoning += text.chars().count(),
            Part::Text { text } => sum.other += text.chars().count(),
            Part::ToolCall { name, arguments } => sum.other += name.chars().count() + json_len(arguments),
            Part::Other => {}
        }
        sum
    }
}

/// The length of the arguments of a call: crewhand writes them as the text that the model sent.
pub(crate) fn json_len(value: &Value) -> usize {
    match value {
        Value::Null => 0,
        Value::String(text) => text.chars().count(),
        other @ (Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_)) => other.to_string().chars().count(),
    }
}

/// The sums that a view of the dashboard shows beside the output: how much of it was thinking,
/// how much of that is an estimate, and how much of the output has a split at all. A worker
/// whose session is gone has an output count from its end event and no split.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Split {
    pub thinking: u64,
    pub thinking_estimated: u64,
    pub output_split: u64,
}

impl Split {
    /// For a line of text: `, of it thinking ~6000 (67%, estimated)`. A `~` marks a number that
    /// holds an estimate. Empty if no output has a split.
    pub fn phrase(&self) -> String {
        if self.output_split == 0 {
            return String::new();
        }
        let note = match (self.thinking_estimated, self.thinking) {
            (0, _) => "",
            (estimated, thinking) if estimated >= thinking => ", estimated",
            _ => ", partly estimated",
        };
        let mark = if self.thinking_estimated > 0 { "~" } else { "" };
        format!(", of it thinking {mark}{} ({}%{note})", self.thinking, (self.thinking as f64 / self.output_split as f64 * 100.0).round())
    }

    pub(crate) fn add(&mut self, output: u64, thinking: Thinking) {
        self.output_split += output;
        self.thinking += thinking.tokens;
        if thinking.estimated {
            self.thinking_estimated += thinking.tokens;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn answer(usage: Value, content: Value) -> Value {
        json!({"usage": usage, "message": {"content": content}})
    }

    #[test]
    fn a_count_of_the_server_is_used_as_it_is_and_never_exceeds_the_output() {
        let data = answer(json!({"outputTokens": 100, "reasoningTokens": 73}), json!([{"type": "reasoning", "text": "ab"}, {"type": "text", "text": "abcdefgh"}]));
        assert_eq!(Thinking::of_record(&data, 100), Thinking { tokens: 73, estimated: false });
        let zero = answer(json!({"outputTokens": 100, "reasoningTokens": 0}), json!([{"type": "reasoning", "text": "long thinking"}]));
        assert_eq!(Thinking::of_record(&zero, 100), Thinking { tokens: 0, estimated: false }, "a count of zero beats the length of the text");
        let more = answer(json!({"outputTokens": 10, "reasoningTokens": 40}), json!([]));
        assert_eq!(Thinking::of_record(&more, 10).tokens, 10);
    }

    #[test]
    fn without_a_count_the_output_is_shared_by_the_length_of_the_parts() {
        let content = json!([
            {"type": "reasoning", "text": "x".repeat(300)},
            {"type": "text", "text": "y".repeat(60)},
            {"type": "tool-call", "id": "c", "name": "write", "arguments": "z".repeat(36)},
        ]);
        let data = answer(json!({"outputTokens": 100}), content);
        assert_eq!(Thinking::of_record(&data, 100), Thinking { tokens: 75, estimated: true });
    }

    #[test]
    fn an_answer_without_thinking_has_none_and_is_no_estimate() {
        let data = answer(json!({"outputTokens": 50}), json!([{"type": "text", "text": "done"}, {"type": "tool-call", "name": "bash", "arguments": "{}"}]));
        assert_eq!(Thinking::of_record(&data, 50), Thinking::default());
        assert_eq!(Thinking::of_record(&answer(json!({"outputTokens": 50}), json!([])), 50), Thinking::default());
        assert_eq!(Thinking::of_record(&json!({}), 0), Thinking::default());
    }

    #[test]
    fn a_record_of_an_older_crewhand_or_with_odd_parts_still_reads() {
        let old = answer(
            json!({"inputTokens": 5, "outputTokens": 40, "cacheReadTokens": 1}),
            json!([{"type": "reasoning", "text": "abc"}, {"type": "future-part", "x": 1}, {"type": "text", "text": "abc"}]),
        );
        assert_eq!(Thinking::of_record(&old, 40), Thinking { tokens: 20, estimated: true });
        let odd = json!({"usage": {"outputTokens": 40}, "message": {"content": "plain text"}});
        assert_eq!(Thinking::of_record(&odd, 40), Thinking::default());
    }

    #[test]
    fn the_blocks_of_a_claude_message_give_the_lengths_of_its_parts() {
        let content = json!([{"type": "thinking", "thinking": "abcd"}, {"type": "text", "text": "ab"}, {"type": "tool_use", "name": "Bash", "input": {"a": 1}}, {"type": "redacted_thinking"}]);
        assert_eq!(Lengths::of_claude(&content), Lengths { reasoning: 4, other: 2 + 4 + 7 });
        assert_eq!(Lengths::of_claude(&json!("text")), Lengths::default());
    }

    #[test]
    fn a_split_tells_its_share_and_marks_an_estimate() {
        let phrase = |thinking, thinking_estimated, output_split| Split { thinking, thinking_estimated, output_split }.phrase();
        assert_eq!(phrase(6000, 0, 9000), ", of it thinking 6000 (67%)");
        assert_eq!(phrase(6000, 6000, 9000), ", of it thinking ~6000 (67%, estimated)");
        assert_eq!(phrase(6000, 1000, 9000), ", of it thinking ~6000 (67%, partly estimated)");
        assert_eq!(phrase(0, 0, 0), "");
    }

    #[test]
    fn a_split_sums_the_thinking_and_keeps_the_estimate_apart() {
        let mut split = Split::default();
        split.add(100, Thinking { tokens: 60, estimated: false });
        split.add(50, Thinking { tokens: 20, estimated: true });
        assert_eq!(split, Split { thinking: 80, thinking_estimated: 20, output_split: 150 });
    }
}
