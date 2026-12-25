//! The web cache: a proxy that the commands of workers reach the web through. It keeps what they
//! download, so that the next worker gets it without the web (`webcache`), and it owns the rule of
//! which downloads of sources it refuses, because the code index has them (`source_fetch`).
//!
//! It works from its own `Options`. The settings matter in three functions alone, which fill the
//! options and the variables of a worker from them. `scratchcrew serve` runs the proxy, the start
//! of a worker sets its variables, and the dashboard reads its counts.

// The limit of AGENTS.md for a function. clippy.toml holds the number. A test may be longer.
#![cfg_attr(not(test), deny(clippy::too_many_lines))]
#![deny(unreachable_pub)]

pub mod source_fetch;
pub mod webcache;
