//! The answer of a `before_tool` hook, as crewhand reads it (`docs/hooks.md` of crewhand). Each
//! hook of scratchcrew that decides a tool call writes this one form.

pub use crewhand_protocol::hooks::Decision;
use crewhand_protocol::hooks::Verdict;

pub fn allow() -> Decision {
    Decision { decision: Verdict::Allow, reason: None, arguments: None }
}

pub fn deny(reason: String) -> Decision {
    Decision { decision: Verdict::Deny, reason: Some(reason), arguments: None }
}

/// A refusal with its reason, or the consent if there is none.
pub fn of(refusal: Option<String>) -> Decision {
    refusal.map_or_else(allow, deny)
}
