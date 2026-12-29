//! What one Lua file can cost the reader. Everyone can write a rockspec, and a few lines of it can double a
//! text again and again, or try a pattern without end. So each step, each byte that the reader copies and
//! each level of nesting counts here, and nothing else limits the reader.

use anyhow::{Result, bail};

use super::data::Value;

/// The steps and the copied bytes that every file has.
const FOR_EACH_FILE: usize = 5_000_000;
/// How many more it has for each of its bytes.
const FOR_EACH_BYTE: usize = 50;
/// How deep tables, brackets and calls can lie in one another. The reader needs its own stack for them.
const DEEPEST: usize = 100;

pub(super) struct Budget {
    work: usize,
    depth: usize,
}

impl Budget {
    /// The budget to read this file.
    pub(super) fn of(text: &str) -> Budget {
        Budget { work: FOR_EACH_FILE.saturating_add(text.len().saturating_mul(FOR_EACH_BYTE)), depth: 0 }
    }

    /// Counts steps, or bytes that the reader is about to copy.
    pub(super) fn spend(&mut self, work: usize) -> Result<()> {
        let Some(left) = self.work.checked_sub(work) else {
            self.work = 0;
            bail!("reading it takes too many steps or too much memory");
        };
        self.work = left;
        Ok(())
    }

    pub(super) fn copy(&mut self, value: &Value) -> Result<Value> {
        self.spend(value.weight())?;
        Ok(value.clone())
    }

    /// Goes one level deeper. `leave` goes back.
    pub(super) fn enter(&mut self) -> Result<()> {
        if self.depth == DEEPEST {
            bail!("more than {DEEPEST} tables, brackets and calls lie in one another");
        }
        self.depth += 1;
        Ok(())
    }

    pub(super) fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }
}
