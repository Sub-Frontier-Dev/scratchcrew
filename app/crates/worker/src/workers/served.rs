//! Who answered a worker: the model by the name that its server gives, and the provider that a
//! router names. The session of crewhand records both for each answer. `scratchcrew workers`,
//! `scratchcrew worker` and the dashboard show them next to the configured model. A served name
//! that differs from the configured one is no fault: an alias has a full name, and a router picks.

use serde::Serialize;

/// The names of the last answer that named any, with the words that show them.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Served {
    pub model: Option<String>,
    pub provider: Option<String>,
    /// For a person, such as `served as NAME by PROVIDER`.
    pub text: String,
}

impl Served {
    /// The names to show next to the model `configured`, or None when they add nothing: no
    /// provider, and the model under the configured name or under no name.
    pub(crate) fn shown(configured: &str, model: Option<&str>, provider: Option<&str>) -> Option<Served> {
        let model = model.map(str::trim).filter(|m| !m.is_empty() && *m != configured.trim());
        let provider = provider.map(str::trim).filter(|p| !p.is_empty());
        let text = match (model, provider) {
            (None, None) => return None,
            (Some(model), Some(provider)) => format!("served as {model} by {provider}"),
            (Some(model), None) => format!("served as {model}"),
            (None, Some(provider)) => format!("served by {provider}"),
        };
        Some(Served { model: model.map(str::to_string), provider: provider.map(str::to_string), text })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_served_names_show_only_when_they_add_to_the_configured_model() {
        let text = |model, provider| Served::shown("deepseek/deepseek-chat", model, provider).map(|s| s.text);
        assert_eq!(text(Some("deepseek/deepseek-chat"), Some("DeepInfra")).as_deref(), Some("served by DeepInfra"), "a router names its provider");
        assert_eq!(text(Some("deepseek/deepseek-chat-v3-0324"), Some("DeepInfra")).as_deref(), Some("served as deepseek/deepseek-chat-v3-0324 by DeepInfra"));
        assert_eq!(text(Some("deepseek-chat-v3"), None).as_deref(), Some("served as deepseek-chat-v3"), "an alias and its full name");
        assert_eq!(text(Some("deepseek/deepseek-chat"), None), None, "the same name and no provider add nothing");
        assert_eq!(text(None, None), None, "an older session names nothing");
        assert_eq!(text(Some(" "), Some("")), None, "empty names name nothing");
        let shown = Served::shown("m", Some("m-2026"), Some("p")).unwrap();
        assert_eq!((shown.model.as_deref(), shown.provider.as_deref()), (Some("m-2026"), Some("p")));
        assert_eq!(Served::shown("", Some("m"), None).map(|s| s.text).as_deref(), Some("served as m"), "a worker whose configured model is unknown");
    }

    #[test]
    fn the_names_come_from_each_answer_of_the_session() {
        let answer = |names: &str| format!(r#"{{"seq":1,"type":"assistant/message","time":2,"data":{{"usage":{{"outputTokens":3}},"message":{{"content":[]}}{names}}}}}"#);
        let text = [answer(r#","servedModel":"m-2026","servedProvider":"DeepInfra""#), answer(r#","servedModel":"m-2026""#), answer(""), answer(r#","servedModel":7"#)].join("\n");
        let names: Vec<(Option<String>, Option<String>)> = crate::workers::parse_session(&text).requests.into_iter().map(|r| (r.served_model, r.served_provider)).collect();
        let some = |s: &str| Some(s.to_string());
        assert_eq!(
            names,
            [(some("m-2026"), some("DeepInfra")), (some("m-2026"), None), (None, None)],
            "an older crewhand names nothing, and a record with a value of another shape is left out"
        );
    }
}
