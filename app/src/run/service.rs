//! The pause of `scratchcrew run` after a worker found no model server. A worker whose harness got
//! no answer in all its tries ends with `delegate::NO_SERVICE`. Then no new worker starts for a
//! while, so that an outage of the network does not use up the tries of each task. The pause is
//! the rule of this module. The count of such ends for one task is in `state`.

/// The pause after the first worker without a model server, in seconds.
const FIRST: f64 = 60.0;
/// The longest pause. Each pause that follows another doubles up to it.
const MOST: f64 = 900.0;

#[derive(Debug, Default)]
pub(super) struct Service {
    pause: f64,
    until: f64,
}

impl Service {
    /// A worker ended without a model server at the time `at`. Some: a new pause of that many
    /// seconds starts. None: a pause runs already, and this worker started before it.
    pub fn gone(&mut self, at: f64) -> Option<f64> {
        if self.waits(at) {
            return None;
        }
        self.pause = if self.pause == 0.0 { FIRST } else { (self.pause * 2.0).min(MOST) };
        self.until = at + self.pause;
        Some(self.pause)
    }

    /// A worker ended well, so the model server serves again.
    pub fn answered(&mut self) {
        *self = Service::default();
    }

    pub fn waits(&self, at: f64) -> bool {
        at < self.until
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_pause_after_another_doubles_up_to_the_longest_and_an_answer_ends_it() {
        let mut service = Service::default();
        assert!(!service.waits(0.0));
        assert_eq!(service.gone(1000.0), Some(60.0));
        assert!(service.waits(1059.0) && !service.waits(1060.0));
        assert_eq!(service.gone(1010.0), None, "a second worker of the same outage starts no new pause");
        assert!(!service.waits(1060.0), "and it does not make the pause longer");
        assert_eq!(service.gone(1060.0), Some(120.0));
        let mut at = 1180.0;
        let mut pauses = Vec::new();
        for _ in 0..5 {
            let pause = service.gone(at).unwrap();
            pauses.push(pause);
            at += pause;
        }
        assert_eq!(pauses, [240.0, 480.0, 900.0, 900.0, 900.0]);
        service.answered();
        assert!(!service.waits(at - 1.0), "an answer ends the pause at once");
        assert_eq!(service.gone(at), Some(60.0), "and the next outage starts small");
    }
}
