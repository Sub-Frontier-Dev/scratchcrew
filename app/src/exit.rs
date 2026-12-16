//! The exit status of `scratchcrew` for an answer of no: a check that finds a problem, such as a plan with
//! errors, a hidden path or a run with escalations. Scripts tell it from a failure of the program,
//! which ends with 1. This module owns the number.

pub const NO: i32 = 3;
