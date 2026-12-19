//! The answer of a `before_tool` hook, as crewhand reads it (`docs/hooks.md` of crewhand). Each
//! hook of scratchcrew that decides a tool call writes this one form.

use serde::Serialize;

#[derive(Serialize, Debug, PartialEq)]
pub struct Decision {
    decision: Verdict,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Verdict {
    Allow,
    Deny,
}

impl Decision {
    pub fn allow() -> Decision {
        Decision { decision: Verdict::Allow, reason: None }
    }

    pub fn deny(reason: String) -> Decision {
        Decision { decision: Verdict::Deny, reason: Some(reason) }
    }

    /// A refusal with its reason, or the consent if there is none.
    pub fn of(refusal: Option<String>) -> Decision {
        refusal.map_or_else(Decision::allow, Decision::deny)
    }

    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }
}
