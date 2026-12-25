//! The outcome of one turn of crewhand, which `crewhand run --output json` prints (`docs/cli.md` of
//! crewhand). `delegate::turns` reads it from the standard output of crewhand, the result file of a
//! worker keeps what the model server said, and `run::service` pauses the endpoint that did not serve.

use crewhand_protocol::run::{Exit, Status};
pub use crewhand_protocol::run::{Outcome, ReplaySummary, ReplayVerdict, Server};

/// The outcome in the standard output of crewhand. None for an output without one, as after a
/// crash, a stop that left nothing or a wrong config.
pub fn read(output: &str) -> Option<Outcome> {
    let text = output.trim();
    if text.is_empty() {
        return None;
    }
    match serde_json::from_str::<Outcome>(text) {
        Ok(outcome) => {
            if outcome.status == Status::Unknown {
                eprintln!(
                    "warning: crewhand reported a status of its turn that this version of scratchcrew does not know, so the turn counts as failed. Use a crewhand and a scratchcrew of matching versions."
                );
            }
            Some(outcome)
        }
        Err(e) => {
            eprintln!("warning: the harness printed no outcome of crewhand, so its turn has no report: {e}");
            None
        }
    }
}

/// The exit status of a turn for scratchcrew. crewhand can end with 0 after a turn whose status word
/// this version does not know. Such a turn counts as failed, as its outcome says.
pub fn status_with(exit: i32, outcome: Option<&Outcome>) -> i32 {
    match outcome {
        Some(outcome) if outcome.status == Status::Unknown && exit == Exit::Completed.code() => Exit::Failed.code(),
        _ => exit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_outcome_of_crewhand_is_read_with_its_server_and_without_fields_it_does_not_need() {
        let refused = r#"{"status":"refused","report":"","error":"the model server answered 402 Payment Required: x","session_id":"session-1","usage":{"requests":3,"input_tokens":9,"cached_tokens":0,"output_tokens":2},"server":{"endpoint":"paid","http_status":402,"message":"Insufficient credits","retry_after_secs":null}}"#;
        let server = Server { endpoint: "paid".into(), http_status: Some(402), message: "Insufficient credits".into(), retry_after_secs: None };
        let read_refused = read(refused).unwrap();
        assert_eq!((read_refused.status, read_refused.usage.requests), (Status::Refused, 3));
        assert_eq!(read_refused.error.as_deref(), Some("the model server answered 402 Payment Required: x"));
        assert_eq!((read_refused.session_id.as_deref(), read_refused.server), (Some("session-1"), Some(server)));
        let done = "{\"status\":\"completed\",\"report\":\"Status: done\",\"error\":null,\"session_id\":\"s\",\"usage\":{},\"server\":null}\n";
        assert_eq!(read(done).map(|o| (o.report, o.server)), Some(("Status: done".into(), None)));
        let gone = r#"{"status":"no_service","report":"","error":"e","session_id":null,"server":{"endpoint":"router","http_status":null,"message":"cannot reach the model server","retry_after_secs":120}}"#;
        assert_eq!(read(gone).and_then(|o| o.server).map(|s| (s.http_status, s.retry_after_secs)), Some((None, Some(120))));
        let older = r#"{"status":"failed","report":"","error":"x","session_id":"s","usage":{}}"#;
        assert_eq!(read(older).map(|o| o.server), Some(None), "an outcome without the field server");
        for nothing in ["", " \n", "Status: done\nplain text", "{\"report\": 3}"] {
            assert_eq!(read(nothing), None, "{nothing:?}");
        }
    }

    #[test]
    fn a_status_that_this_version_does_not_know_is_a_failed_turn_that_keeps_its_report() {
        for word in ["paused", "COMPLETED", ""] {
            let outcome = read(&format!(r#"{{"status":"{word}","report":"half a report","error":null,"session_id":"s","usage":{{}}}}"#)).unwrap();
            assert_eq!((outcome.status, outcome.report.as_str()), (Status::Unknown, "half a report"), "{word:?}");
            assert_eq!(status_with(0, Some(&outcome)), 1, "{word:?}: an end with 0 counts as failed");
            assert_eq!(status_with(7, Some(&outcome)), 7, "{word:?}: an end with another status keeps it");
        }
        let done = read(r#"{"status":"completed","report":"Status: done"}"#).unwrap();
        assert_eq!((status_with(0, Some(&done)), status_with(0, None), status_with(124, None)), (0, 0, 124));
    }
}
