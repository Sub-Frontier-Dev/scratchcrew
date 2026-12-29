//! The programs that can run containers, and which of them counts. This module owns the order: if both Podman and
//! Docker can do a job, Podman does it. `scratchcrew up`, `scratchcrew doctor` and the provider for images use it.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    Podman,
    Docker,
}

impl Engine {
    pub const ORDER: [Engine; 2] = [Engine::Podman, Engine::Docker];

    pub fn program(self) -> &'static str {
        match self {
            Engine::Podman => "podman",
            Engine::Docker => "docker",
        }
    }

    /// The first program for which `find` has an answer, with this answer.
    pub fn first<T>(find: impl Fn(Engine) -> Option<T>) -> Option<(Engine, T)> {
        Engine::ORDER.into_iter().find_map(|engine| find(engine).map(|found| (engine, found)))
    }
}
