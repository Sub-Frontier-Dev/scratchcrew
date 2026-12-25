//! The care of a scratchcrew on one computer. This crate owns the control of the local services
//! (`ctl`: `scratchcrew up`, `down` and `status`), the check of what a run needs (`doctor`), and
//! the dashboard that shows the workers and the runs (`dash`).
//!
//! It reads what the other crates know and changes none of it: the settings, the index of the
//! settings, the sandbox, the workers and the state of a run. Its one user is the command line.

// The limit of AGENTS.md for a function. clippy.toml holds the number. A test may be longer.
#![cfg_attr(not(test), deny(clippy::too_many_lines))]
#![deny(unreachable_pub)]

pub mod ctl;
pub mod dash;
pub mod doctor;
