//! Which container program `scratchcrew up` and `scratchcrew down` use. This module owns the rule, and
//! `scratchcrew doctor` shows its answer. `scratchcrew_base::engine` owns the order of the programs.

use scratchcrew_base::engine::Engine;

use super::doctor::{Run, run};

/// A container program, with the runs of its `--version` and of its `compose version`.
pub(crate) struct ContainerProgram {
    pub(crate) engine: Engine,
    pub(crate) version: Run,
    pub(crate) compose: Run,
}

impl ContainerProgram {
    pub(crate) fn has_compose(&self) -> bool {
        matches!(self.compose, Run::Output(_))
    }
}

pub(crate) async fn look() -> Vec<ContainerProgram> {
    let mut found = Vec::new();
    for engine in Engine::ORDER {
        let version = run(engine.program(), &["--version"]).await;
        let compose = run(engine.program(), &["compose", "version"]).await;
        found.push(ContainerProgram { engine, version, compose });
    }
    found
}

/// The first installed program with `compose`, else the first installed one.
pub(crate) fn pick(programs: &[ContainerProgram]) -> Option<&ContainerProgram> {
    let installed = || programs.iter().filter(|program| matches!(program.version, Run::Output(_)));
    installed().find(|program| program.has_compose()).or_else(|| installed().next())
}
