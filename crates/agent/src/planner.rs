//! The standalone planner: goal + observation -> next step.
//!
//! The model adapter is generic over [`Transport`], so nothing in this crate
//! opens a socket and every parsing path is testable offline. The API key is
//! held here but never printed.

use landfall_core::action::Action;
use landfall_protocol::ActionDto;
use serde_json::{json, Value};

/// What the planner knows at one step.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlanContext {
    pub goal: String,
    pub observation: Option<String>,
    /// Base64 PNG of the current screen, if the caller captured one.
    pub image: Option<String>,
    pub history: Vec<String>,
}

/// What the planner decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanStep {
    Act(Vec<Action>),
    Ask(String),
    Done(String),
}

pub trait Planner {
    fn next(&mut self, context: &PlanContext) -> Result<PlanStep, String>;
}

/// One HTTP POST. Implemented for a real client in the binary, faked in tests.
pub trait Transport {
    fn post_json(
        &mut self,
        url: &str,
        headers: &[(String, String)],
        body: &str,
    ) -> Result<String, String>;
}

const SYSTEM: &str = "You operate a Linux desktop through tools. Reply with exactly one JSON object and nothing else.\n\
To act: {\"step\":\"act\",\"actions\":[ ... ]}\n\
To ask the user: {\"step\":\"ask\",\"text\":\"...\"}\n\
When the goal is met: {\"step\":\"done\",\"text\":\"...\"}\n\
Each action is an object with a \"kind\":\n\
{\"kind\":\"type\",\"text\":\"hello\"}\n\
{\"kind\":\"click\",\"x\":10,\"y\":20,\"button\":\"left\",\"count\":1}\n\
{\"kind\":\"move\",\"x\":10,\"y\":20}\n\
{\"kind\":\"scroll\",\"x\":10,\"y\":20,\"dx\":0,\"dy\":-3}\n\
{\"kind\":\"key\",\"key\":\"enter\",\"ctrl\":false,\"alt\":false,\"shift\":false,\"meta\":false}\n\
{\"kind\":\"wait\",\"ms\":500}\n\
{\"kind\":\"open_app\",\"name\":\"files\"}\n\
Example reply: {\"step\":\"act\",\"actions\":[{\"kind\":\"type\",\"text\":\"landfall live test\"}]}";

/// An OpenAI-compatible chat-completions adapter.
pub struct OpenAiCompatible<T: Transport> {
    transport: T,
    base_url: String,
    model: String,
    api_key: String,
}

impl<T: Transport> OpenAiCompatible<T> {
    pub fn new(
        transport: T,
        base_url: impl Into<String>,
        model: impl Into<String>,
        api_key: impl Into<String>,
    ) -> Self {
        Self {
            transport,
            base_url: base_url.into(),
            model: model.into(),
            api_key: api_key.into(),
        }
    }

    fn endpoint(&self) -> String {
        format!("{}/chat/completions", self.base_url.trim_end_matches('/'))
    }

    /// The exact request body. Pure, so it is tested without a network.
    pub fn request_body(&self, context: &PlanContext) -> String {
        let mut user = format!("Goal: {}\n", context.goal);
        if let Some(observation) = &context.observation {
            user.push_str(&format!("Observation: {observation}\n"));
        }
        if !context.history.is_empty() {
            user.push_str("History:\n");
            for line in &context.history {
                user.push_str(&format!("- {line}\n"));
            }
        }
        // A vision model needs the frame itself; text models get plain text.
        let content = match &context.image {
            Some(image) => json!([
                {"type": "text", "text": user},
                {"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{image}")}},
            ]),
            None => Value::String(user),
        };
        json!({
            "model": self.model,
            "temperature": 0,
            "response_format": {"type": "json_object"},
            "messages": [
                {"role": "system", "content": SYSTEM},
                {"role": "user", "content": content},
            ],
        })
        .to_string()
    }

    /// Parse an OpenAI-shaped response into a step. Every failure is an error,
    /// never a silent default.
    pub fn parse_response(&self, body: &str) -> Result<PlanStep, String> {
        let response: Value =
            serde_json::from_str(body).map_err(|e| format!("response is not JSON: {e}"))?;
        let content = response["choices"][0]["message"]["content"]
            .as_str()
            .ok_or_else(|| "response has no message content".to_string())?;
        let step: Value =
            serde_json::from_str(content).map_err(|e| format!("content is not JSON: {e}"))?;
        match step["step"].as_str() {
            Some("act") => {
                let dtos: Vec<ActionDto> = serde_json::from_value(step["actions"].clone())
                    .map_err(|e| format!("bad actions: {e}"))?;
                let actions = dtos
                    .iter()
                    .map(ActionDto::to_core)
                    .collect::<Result<Vec<_>, _>>()?;
                if actions.is_empty() {
                    return Err("an act step needs at least one action".to_string());
                }
                Ok(PlanStep::Act(actions))
            }
            Some("ask") => Ok(PlanStep::Ask(
                step["text"].as_str().unwrap_or_default().to_string(),
            )),
            Some("done") => Ok(PlanStep::Done(
                step["text"].as_str().unwrap_or_default().to_string(),
            )),
            other => Err(format!("unknown step {other:?}")),
        }
    }
}

impl<T: Transport> Planner for OpenAiCompatible<T> {
    fn next(&mut self, context: &PlanContext) -> Result<PlanStep, String> {
        let body = self.request_body(context);
        let headers = vec![
            ("Authorization".to_string(), format!("Bearer {}", self.api_key)),
            ("Content-Type".to_string(), "application/json".to_string()),
        ];
        let response = self.transport.post_json(&self.endpoint(), &headers, &body)?;
        self.parse_response(&response)
    }
}

// The key must never leak into logs.
impl<T: Transport> std::fmt::Debug for OpenAiCompatible<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenAiCompatible")
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("api_key", &"<redacted>")
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeTransport {
        response: String,
        seen: Vec<(String, Vec<(String, String)>, String)>,
    }

    impl Transport for FakeTransport {
        fn post_json(
            &mut self,
            url: &str,
            headers: &[(String, String)],
            body: &str,
        ) -> Result<String, String> {
            self.seen.push((url.to_string(), headers.to_vec(), body.to_string()));
            Ok(self.response.clone())
        }
    }

    fn wrapped(content: &str) -> String {
        json!({"choices": [{"message": {"content": content}}]}).to_string()
    }

    fn planner(response: &str) -> OpenAiCompatible<FakeTransport> {
        OpenAiCompatible::new(
            FakeTransport { response: response.to_string(), seen: Vec::new() },
            "https://example.test/v1/",
            "test-model",
            "secret-key",
        )
    }

    #[test]
    fn request_contains_context_and_never_the_key() {
        let p = planner("");
        let body = p.request_body(&PlanContext {
            goal: "open settings".into(),
            observation: Some("1920x1080".into()),
            history: vec!["clicked".into()],
            ..PlanContext::default()
        });
        assert!(body.contains("open settings"));
        assert!(body.contains("1920x1080"));
        assert!(body.contains("clicked"));
        assert!(!body.contains("secret-key"));
    }

    #[test]
    fn an_image_becomes_a_data_url_part() {
        let p = planner("");
        let body = p.request_body(&PlanContext {
            goal: "look".into(),
            image: Some("QUJD".into()),
            ..PlanContext::default()
        });
        let value: Value = serde_json::from_str(&body).unwrap();
        let content = &value["messages"][1]["content"];
        assert_eq!(content[1]["type"], "image_url");
        assert_eq!(content[1]["image_url"]["url"], "data:image/png;base64,QUJD");
    }

    #[test]
    fn without_an_image_the_content_is_plain_text() {
        let p = planner("");
        let body = p.request_body(&PlanContext { goal: "look".into(), ..PlanContext::default() });
        let value: Value = serde_json::from_str(&body).unwrap();
        assert!(value["messages"][1]["content"].is_string());
    }

    #[test]
    fn act_step_decodes_to_core_actions() {
        let p = planner("");
        let step = p
            .parse_response(&wrapped(
                r#"{"step":"act","actions":[{"kind":"click","x":1,"y":2,"button":"left","count":1}]}"#,
            ))
            .unwrap();
        assert_eq!(
            step,
            PlanStep::Act(vec![Action::Click {
                x: 1,
                y: 2,
                button: landfall_core::action::Button::Left,
                count: 1
            }])
        );
    }

    #[test]
    fn ask_and_done_are_decoded() {
        let p = planner("");
        assert_eq!(p.parse_response(&wrapped(r#"{"step":"ask","text":"which app?"}"#)).unwrap(), PlanStep::Ask("which app?".into()));
        assert_eq!(p.parse_response(&wrapped(r#"{"step":"done","text":"ok"}"#)).unwrap(), PlanStep::Done("ok".into()));
    }

    #[test]
    fn malformed_responses_are_errors() {
        let p = planner("");
        assert!(p.parse_response("not json").is_err());
        assert!(p.parse_response(r#"{"choices":[]}"#).is_err());
        assert!(p.parse_response(&wrapped("not json")).is_err());
        assert!(p.parse_response(&wrapped(r#"{"step":"act","actions":[]}"#)).is_err());
        assert!(p.parse_response(&wrapped(r#"{"step":"wat"}"#)).is_err());
        assert!(p.parse_response(&wrapped(r#"{"step":"act","actions":[{"kind":"nope"}]}"#)).is_err());
    }

    #[test]
    fn next_posts_to_the_endpoint_with_the_bearer_key() {
        let mut p = planner(&wrapped(r#"{"step":"done","text":"all set"}"#));
        let step = p.next(&PlanContext { goal: "x".into(), ..PlanContext::default() }).unwrap();
        assert_eq!(step, PlanStep::Done("all set".into()));
        let (url, headers, body) = &p.transport.seen[0];
        assert_eq!(url, "https://example.test/v1/chat/completions");
        assert!(headers.iter().any(|(k, v)| k == "Authorization" && v == "Bearer secret-key"));
        assert!(body.contains("\"model\":\"test-model\""));
    }

    #[test]
    fn debug_redacts_the_key() {
        let p = planner("");
        let text = format!("{p:?}");
        assert!(!text.contains("secret-key"));
        assert!(text.contains("<redacted>"));
    }
}
