//! The web tools of an agent. This crate owns the web search through the search server
//! (`search`), the fetch of a page as text (`fetch`), the browser slots (`browser`), and what
//! scratchcrew knows of a way to the web that is closed for a reason that no argument of a call
//! changes (`reach`).
//!
//! It uses the base, with its rule of which address is public, and the settings, for the browser
//! slots and the address of the search server. The MCP server of `scratchcrew serve` offers these
//! tools, and the code index and the docs ask `reach` before they go to the web.

// The limit of AGENTS.md for a function. clippy.toml holds the number. A test may be longer.
#![cfg_attr(not(test), deny(clippy::too_many_lines))]
#![deny(unreachable_pub)]

pub mod browser;
pub mod fetch;
pub mod reach;
pub mod search;
