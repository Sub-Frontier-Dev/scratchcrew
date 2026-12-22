//! The outcome of one turn of crewhand, which `crewhand run --output json` prints (`docs/cli.md` of
//! crewhand). `delegate::turns` reads it from the standard output of crewhand, the result file of a
//! worker keeps what the model server said, and `run::service` pauses the endpoint that did not serve.

use serde::{Deserialize, Serialize};

/// What the model server did when it did not serve a turn: no answer in all tries, or a refusal for
/// reasons of the account.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Server {
    /// The name of the endpoint in the config of crewhand (`crewhand::endpoint_name`).
    pub endpoint: String,
    /// The status of the last answer. None if no answer came.
    pub http_status: Option<u16>,
    pub message: String,
    /// The wait that the server asked for.
    pub retry_after_secs: Option<u64>,
}

/// The fields of the outcome that scratchcrew reads. crewhand may add more.
#[derive(Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Outcome {
    pub report: String,
    pub error: Option<String>,
    pub session_id: Option<String>,
    pub server: Option<Server>,
}

/// The outcome in the standard output of crewhand. None for an output without one, as after a
/// crash, a stop that left nothing or a wrong config.
pub fn read(output: &str) -> Option<Outcome> {
    let text = output.trim();
    if text.is_empty() {
        return None;
    }
    match serde_json::from_str(text) {
        Ok(outcome) => Some(outcome),
        Err(e) => {
            eprintln!("warning: the harness printed no outcome of crewhand, so its turn has no report: {e}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_outcome_of_crewhand_is_read_with_its_server_and_without_fields_it_does_not_need() {
        let refused = r#"{"status":"refused","report":"","error":"the model server answered 402 Payment Required: x","session_id":"session-1","usage":{"requests":3,"input_tokens":9,"cached_tokens":0,"output_tokens":2},"server":{"endpoint":"paid","http_status":402,"message":"Insufficient credits","retry_after_secs":null}}"#;
        let server = Server { endpoint: "paid".into(), http_status: Some(402), message: "Insufficient credits".into(), retry_after_secs: None };
        let want =
            Outcome { report: String::new(), error: Some("the model server answered 402 Payment Required: x".into()), session_id: Some("session-1".into()), server: Some(server) };
        assert_eq!(read(refused), Some(want));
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
}
