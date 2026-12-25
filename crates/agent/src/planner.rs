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

    /// `next` with parse-failure recovery: on error, append the error to
    /// the history the model sees and ask again (twice). Free/weak models
    /// regularly wrap or break the JSON contract; one bad reply must not
    /// kill a run. Transport errors are NOT retried blindly beyond this —
    /// they return through the same path once, which is still bounded.
    fn next_with_retry(&mut self, context: &PlanContext) -> Result<PlanStep, String> {
        let mut ctx = context.clone();
        let mut result = self.next(&ctx);
        for _ in 0..2 {
            match &result {
                Ok(step) => return Ok(step.clone()),
                Err(err) => {
                    ctx.history.push(format!(
                        "Your previous reply could not be used: {err}. Reply with exactly one JSON object and nothing else."
                    ));
                    result = self.next(&ctx);
                }
            }
        }
        result
    }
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
{\"kind\":\"open_url\",\"url\":\"https://example.com\"}\n\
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
        let user = user_text(context);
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
        parse_step_text(content)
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

fn user_text(context: &PlanContext) -> String {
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
    user
}

/// The first `{...}` span in `text`, for models that wrap JSON in prose or a
/// markdown fence.
fn extract_json(text: &str) -> Option<&str> {
    // Balanced-brace scan from the first '{', string/escape aware. The
    // naive first-'{'..last-'}' span breaks whenever the model adds a
    // sentence containing braces after its JSON object.
    let start = text.find('{')?;
    let mut depth: i32 = 0;
    let mut in_str = false;
    let mut esc = false;
    for (i, c) in text[start..].char_indices() {
        if in_str {
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&text[start..start + i + 1]);
                }
            }
            _ => {}
        }
    }
    None
}

/// Shared by every adapter: the model's text must contain one step object.
///
/// Strict JSON is preferred; otherwise the first object is extracted, because
/// chat agents often add a sentence around their answer.
fn parse_step_text(text: &str) -> Result<PlanStep, String> {
    let step: Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(first) => {
            let candidate = extract_json(text)
                .ok_or_else(|| format!("content is not JSON: {first}"))?;
            serde_json::from_str(candidate).map_err(|e| format!("content is not JSON: {e}"))?
        }
    };
    match step["step"].as_str() {
        Some("act") => {
            let dtos: Vec<ActionDto> = serde_json::from_value(step["actions"].clone())
                .map_err(|e| format!("bad actions: {e}"))?;
            let actions =
                dtos.iter().map(ActionDto::to_core).collect::<Result<Vec<_>, _>>()?;
            if actions.is_empty() {
                return Err("an act step needs at least one action".to_string());
            }
            Ok(PlanStep::Act(actions))
        }
        Some("ask") => Ok(PlanStep::Ask(step["text"].as_str().unwrap_or_default().to_string())),
        Some("done") => Ok(PlanStep::Done(step["text"].as_str().unwrap_or_default().to_string())),
        other => Err(format!("unknown step {other:?}")),
    }
}

/// Gemini's native `generateContent` adapter.
///
/// Needed because opencode's Google route (and Google itself) speaks the
/// native API: `x-goog-api-key` plus `inlineData`, not OpenAI chat.
pub struct Gemini<T: Transport> {
    transport: T,
    base_url: String,
    model: String,
    api_key: String,
}

impl<T: Transport> Gemini<T> {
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
        format!(
            "{}/models/{}:generateContent",
            self.base_url.trim_end_matches('/'),
            self.model
        )
    }

    pub fn request_body(&self, context: &PlanContext) -> String {
        let mut parts = vec![json!({"text": user_text(context)})];
        if let Some(image) = &context.image {
            parts.push(json!({"inlineData": {"mimeType": "image/jpeg", "data": image}}));
        }
        json!({
            "systemInstruction": {"parts": [{"text": SYSTEM}]},
            "contents": [{"role": "user", "parts": parts}],
            "generationConfig": {"temperature": 0, "responseMimeType": "application/json"},
        })
        .to_string()
    }

    pub fn parse_response(&self, body: &str) -> Result<PlanStep, String> {
        let response: Value =
            serde_json::from_str(body).map_err(|e| format!("response is not JSON: {e}"))?;
        let parts = response["candidates"][0]["content"]["parts"]
            .as_array()
            .ok_or_else(|| "response has no candidates".to_string())?;
        let text: String = parts.iter().filter_map(|part| part["text"].as_str()).collect();
        if text.is_empty() {
            return Err("candidate has no text".to_string());
        }
        parse_step_text(&text)
    }
}

impl<T: Transport> Planner for Gemini<T> {
    fn next(&mut self, context: &PlanContext) -> Result<PlanStep, String> {
        let body = self.request_body(context);
        let headers = vec![
            ("x-goog-api-key".to_string(), self.api_key.clone()),
            ("Content-Type".to_string(), "application/json".to_string()),
        ];
        let response = self.transport.post_json(&self.endpoint(), &headers, &body)?;
        self.parse_response(&response)
    }
}

impl<T: Transport> std::fmt::Debug for Gemini<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Gemini")
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("api_key", &"<redacted>")
            .finish()
    }
}

/// OpenAI's Responses API adapter (`/responses`), used by the Muse models.
pub struct OpenAiResponses<T: Transport> {
    transport: T,
    base_url: String,
    model: String,
    api_key: String,
}

impl<T: Transport> OpenAiResponses<T> {
    pub fn new(
        transport: T,
        base_url: impl Into<String>,
        model: impl Into<String>,
        api_key: impl Into<String>,
    ) -> Self {
        Self { transport, base_url: base_url.into(), model: model.into(), api_key: api_key.into() }
    }

    fn endpoint(&self) -> String {
        format!("{}/responses", self.base_url.trim_end_matches('/'))
    }

    pub fn request_body(&self, context: &PlanContext) -> String {
        let mut content = vec![json!({"type": "input_text", "text": user_text(context)})];
        if let Some(image) = &context.image {
            content.push(json!({
                "type": "input_image",
                "image_url": format!("data:image/jpeg;base64,{image}"),
            }));
        }
        json!({
            "model": self.model,
            "temperature": 0,
            "input": [
                {"role": "system", "content": SYSTEM},
                {"role": "user", "content": content},
            ],
        })
        .to_string()
    }

    pub fn parse_response(&self, body: &str) -> Result<PlanStep, String> {
        let response: Value =
            serde_json::from_str(body).map_err(|e| format!("response is not JSON: {e}"))?;
        let output = response["output"]
            .as_array()
            .ok_or_else(|| "response has no output".to_string())?;
        let mut text = String::new();
        for item in output {
            if let Some(parts) = item["content"].as_array() {
                for part in parts {
                    if part["type"] == "output_text" {
                        if let Some(chunk) = part["text"].as_str() {
                            text.push_str(chunk);
                        }
                    }
                }
            }
        }
        if text.is_empty() {
            return Err("response has no output text".to_string());
        }
        parse_step_text(&text)
    }
}

impl<T: Transport> Planner for OpenAiResponses<T> {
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

impl<T: Transport> std::fmt::Debug for OpenAiResponses<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenAiResponses")
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("api_key", &"<redacted>")
            .finish()
    }
}

/// Planner that drives a local `opencode serve` instance.
///
/// This reuses opencode's own model access: it creates one session and sends
/// each prompt to it, so the model, key and quota are whatever the server has.
/// No credential passes through Landfall.
pub struct OpenCodeServer<T: Transport> {
    transport: T,
    base_url: String,
    model: Option<(String, String)>,
    session: Option<String>,
}

impl<T: Transport> OpenCodeServer<T> {
    pub fn new(transport: T, base_url: impl Into<String>) -> Self {
        Self { transport, base_url: base_url.into(), model: None, session: None }
    }

    /// Ask the server for a specific model instead of its default.
    pub fn with_model(mut self, provider: impl Into<String>, model: impl Into<String>) -> Self {
        self.model = Some((provider.into(), model.into()));
        self
    }

    fn post(&mut self, path: &str, body: &str) -> Result<String, String> {
        let url = format!("{}{}", self.base_url.trim_end_matches('/'), path);
        let headers = vec![("Content-Type".to_string(), "application/json".to_string())];
        self.transport.post_json(&url, &headers, body)
    }

    pub fn request_body(&self, context: &PlanContext) -> String {
        let mut body = json!({
            "system": SYSTEM,
            "parts": [{"type": "text", "text": user_text(context)}],
        });
        if let Some((provider, model)) = &self.model {
            body["model"] = json!({"providerID": provider, "modelID": model});
        }
        body.to_string()
    }

    pub fn parse_response(body: &str) -> Result<PlanStep, String> {
        let response: Value =
            serde_json::from_str(body).map_err(|e| format!("response is not JSON: {e}"))?;
        let parts = response["parts"]
            .as_array()
            .ok_or_else(|| "response has no parts".to_string())?;
        let text: String = parts
            .iter()
            .filter(|part| part["type"] == "text")
            .filter_map(|part| part["text"].as_str())
            .collect();
        if text.is_empty() {
            return Err("response has no text part".to_string());
        }
        parse_step_text(&text)
    }
}

impl<T: Transport> OpenCodeServer<T> {
    fn ensure_session(&mut self) -> Result<String, String> {
        if let Some(id) = &self.session {
            return Ok(id.clone());
        }
        let response = self.post("/session", "{}")?;
        let created: Value =
            serde_json::from_str(&response).map_err(|e| format!("session create is not JSON: {e}"))?;
        let id = created["id"]
            .as_str()
            .ok_or_else(|| "session create returned no id".to_string())?
            .to_string();
        self.session = Some(id.clone());
        Ok(id)
    }

    /// Transcribe base64 WAV audio with the server's model.
    ///
    /// The audio travels as a file part (a data URL), so the model, key and
    /// quota are opencode's, exactly as for planning.
    pub fn transcribe(&mut self, wav_base64: &str) -> Result<String, String> {
        let mut body = json!({
            "parts": [
                {"type": "text", "text": "Transcribe the speech in this audio. Reply with the transcript only, no commentary."},
                {"type": "file", "mime": "audio/wav", "filename": "speech.wav",
                 "url": format!("data:audio/wav;base64,{wav_base64}")},
            ],
        });
        if let Some((provider, model)) = &self.model {
            body["model"] = json!({"providerID": provider, "modelID": model});
        }
        let id = self.ensure_session()?;
        let response = self.post(&format!("/session/{id}/message"), &body.to_string())?;
        let value: Value =
            serde_json::from_str(&response).map_err(|e| format!("response is not JSON: {e}"))?;
        let parts = value["parts"]
            .as_array()
            .ok_or_else(|| "response has no parts".to_string())?;
        let text: String = parts
            .iter()
            .filter(|part| part["type"] == "text")
            .filter_map(|part| part["text"].as_str())
            .collect();
        let text = text.trim().to_string();
        if text.is_empty() {
            return Err("empty transcript".to_string());
        }
        Ok(text)
    }
}

impl<T: Transport> Planner for OpenCodeServer<T> {
    fn next(&mut self, context: &PlanContext) -> Result<PlanStep, String> {
        let id = self.ensure_session()?;
        let body = self.request_body(context);
        let response = self.post(&format!("/session/{id}/message"), &body)?;
        Self::parse_response(&response)
    }
}

impl<T: Transport> std::fmt::Debug for OpenCodeServer<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenCodeServer")
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("session", &self.session)
            .finish()
    }
}

/// Anthropic Messages API adapter (`/messages`, `x-api-key`).
pub struct AnthropicMessages<T: Transport> {
    transport: T,
    base_url: String,
    model: String,
    api_key: String,
}

impl<T: Transport> AnthropicMessages<T> {
    pub fn new(
        transport: T,
        base_url: impl Into<String>,
        model: impl Into<String>,
        api_key: impl Into<String>,
    ) -> Self {
        Self { transport, base_url: base_url.into(), model: model.into(), api_key: api_key.into() }
    }

    fn endpoint(&self) -> String {
        format!("{}/messages", self.base_url.trim_end_matches('/'))
    }

    pub fn request_body(&self, context: &PlanContext) -> String {
        let mut content = vec![json!({"type": "text", "text": user_text(context)})];
        if let Some(image) = &context.image {
            content.push(json!({
                "type": "image",
                "source": {"type": "base64", "media_type": "image/jpeg", "data": image},
            }));
        }
        json!({
            "model": self.model,
            "max_tokens": 1024,
            "temperature": 0,
            "system": SYSTEM,
            "messages": [{"role": "user", "content": content}],
        })
        .to_string()
    }

    pub fn parse_response(&self, body: &str) -> Result<PlanStep, String> {
        let response: Value =
            serde_json::from_str(body).map_err(|e| format!("response is not JSON: {e}"))?;
        let blocks = response["content"]
            .as_array()
            .ok_or_else(|| "response has no content".to_string())?;
        let text: String = blocks
            .iter()
            .filter(|block| block["type"] == "text")
            .filter_map(|block| block["text"].as_str())
            .collect();
        if text.is_empty() {
            return Err("response has no text block".to_string());
        }
        parse_step_text(&text)
    }
}

impl<T: Transport> Planner for AnthropicMessages<T> {
    fn next(&mut self, context: &PlanContext) -> Result<PlanStep, String> {
        let body = self.request_body(context);
        let headers = vec![
            ("x-api-key".to_string(), self.api_key.clone()),
            ("anthropic-version".to_string(), "2023-06-01".to_string()),
            ("Content-Type".to_string(), "application/json".to_string()),
        ];
        let response = self.transport.post_json(&self.endpoint(), &headers, &body)?;
        self.parse_response(&response)
    }
}

impl<T: Transport> std::fmt::Debug for AnthropicMessages<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnthropicMessages")
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("api_key", &"<redacted>")
            .finish()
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
    fn step_json_is_extracted_from_surrounding_prose() {
        let wrapped = "Here is my plan:\n```json\n{\"step\":\"done\",\"text\":\"ok\"}\n```\nThat's all.";
        assert_eq!(parse_step_text(wrapped).unwrap(), PlanStep::Done("ok".into()));
        assert!(parse_step_text("no object here").is_err());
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

    fn gemini(response: &str) -> Gemini<FakeTransport> {
        Gemini::new(
            FakeTransport { response: response.to_string(), seen: Vec::new() },
            "https://g.test/v1beta",
            "gemini-test",
            "g-key",
        )
    }

    #[test]
    fn gemini_request_uses_the_native_shape() {
        let p = gemini("");
        let body = p.request_body(&PlanContext {
            goal: "look".into(),
            image: Some("QUJD".into()),
            ..PlanContext::default()
        });
        let value: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(value["contents"][0]["parts"][1]["inlineData"]["mimeType"], "image/jpeg");
        assert_eq!(value["contents"][0]["parts"][1]["inlineData"]["data"], "QUJD");
        assert!(value["systemInstruction"]["parts"][0]["text"].as_str().unwrap().contains("Linux desktop"));
        assert!(!body.contains("g-key"));
    }

    #[test]
    fn gemini_response_is_parsed() {
        let p = gemini("");
        let good = json!({"candidates":[{"content":{"parts":[{"text":"{\"step\":\"done\",\"text\":\"ok\"}"}]}}]}).to_string();
        assert_eq!(p.parse_response(&good).unwrap(), PlanStep::Done("ok".into()));
        assert!(p.parse_response("{}").is_err());
        let empty = json!({"candidates":[{"content":{"parts":[]}}]}).to_string();
        assert!(p.parse_response(&empty).is_err());
    }

    #[test]
    fn gemini_next_targets_generate_content_with_the_key_header() {
        let response = json!({"candidates":[{"content":{"parts":[{"text":"{\"step\":\"ask\",\"text\":\"q\"}"}]}}]}).to_string();
        let mut p = gemini(&response);
        assert_eq!(
            p.next(&PlanContext { goal: "x".into(), ..PlanContext::default() }).unwrap(),
            PlanStep::Ask("q".into())
        );
        let (url, headers, _) = &p.transport.seen[0];
        assert!(url.ends_with("/models/gemini-test:generateContent"), "{url}");
        assert!(headers.iter().any(|(k, v)| k == "x-goog-api-key" && v == "g-key"));
    }

    #[test]
    fn gemini_debug_redacts_the_key() {
        let text = format!("{:?}", gemini(""));
        assert!(!text.contains("g-key"));
        assert!(text.contains("<redacted>"));
    }

    fn responses(response: &str) -> OpenAiResponses<FakeTransport> {
        OpenAiResponses::new(
            FakeTransport { response: response.to_string(), seen: Vec::new() },
            "https://r.test/v1",
            "muse-test",
            "r-key",
        )
    }

    #[test]
    fn responses_request_uses_input_parts() {
        let body = responses("").request_body(&PlanContext {
            goal: "look".into(),
            image: Some("QUJD".into()),
            ..PlanContext::default()
        });
        let value: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(value["input"][1]["content"][1]["type"], "input_image");
        assert_eq!(
            value["input"][1]["content"][1]["image_url"],
            "data:image/jpeg;base64,QUJD"
        );
        assert!(!body.contains("r-key"));
    }

    #[test]
    fn responses_output_text_is_parsed() {
        let p = responses("");
        let good = json!({"output":[{"type":"message","content":[{"type":"output_text","text":"{\"step\":\"done\",\"text\":\"ok\"}"}]}]}).to_string();
        assert_eq!(p.parse_response(&good).unwrap(), PlanStep::Done("ok".into()));
        assert!(p.parse_response("{}").is_err());
        let empty = json!({"output":[{"content":[]}]}).to_string();
        assert!(p.parse_response(&empty).is_err());
    }

    #[test]
    fn responses_next_targets_the_responses_endpoint() {
        let answer = json!({"output":[{"content":[{"type":"output_text","text":"{\"step\":\"ask\",\"text\":\"q\"}"}]}]}).to_string();
        let mut p = responses(&answer);
        assert_eq!(
            p.next(&PlanContext { goal: "x".into(), ..PlanContext::default() }).unwrap(),
            PlanStep::Ask("q".into())
        );
        let (url, headers, _) = &p.transport.seen[0];
        assert_eq!(url, "https://r.test/v1/responses");
        assert!(headers.iter().any(|(k, v)| k == "Authorization" && v == "Bearer r-key"));
    }

    #[test]
    fn responses_debug_redacts_the_key() {
        let text = format!("{:?}", responses(""));
        assert!(!text.contains("r-key"));
        assert!(text.contains("<redacted>"));
    }

    struct ScriptedTransport {
        responses: std::collections::VecDeque<String>,
        seen: Vec<(String, Vec<(String, String)>, String)>,
    }

    impl Transport for ScriptedTransport {
        fn post_json(
            &mut self,
            url: &str,
            headers: &[(String, String)],
            body: &str,
        ) -> Result<String, String> {
            self.seen.push((url.to_string(), headers.to_vec(), body.to_string()));
            self.responses.pop_front().ok_or_else(|| "no scripted response".to_string())
        }
    }

    fn opencode_server(responses: Vec<String>) -> OpenCodeServer<ScriptedTransport> {
        OpenCodeServer::new(
            ScriptedTransport { responses: responses.into(), seen: Vec::new() },
            "http://127.0.0.1:9",
        )
    }

    fn context() -> PlanContext {
        PlanContext { goal: "do it".into(), ..PlanContext::default() }
    }

    #[test]
    fn opencode_server_creates_one_session_and_reuses_it() {
        let session = json!({"id": "ses_1"}).to_string();
        let answer = json!({
            "info": {},
            "parts": [{"type": "text", "text": "{\"step\":\"done\",\"text\":\"ok\"}"}]
        })
        .to_string();
        let mut p = opencode_server(vec![session, answer.clone(), answer]);
        assert_eq!(p.next(&context()).unwrap(), PlanStep::Done("ok".into()));
        assert_eq!(p.next(&context()).unwrap(), PlanStep::Done("ok".into()));
        let urls: Vec<&str> = p.transport.seen.iter().map(|(u, _, _)| u.as_str()).collect();
        assert_eq!(
            urls,
            [
                "http://127.0.0.1:9/session",
                "http://127.0.0.1:9/session/ses_1/message",
                "http://127.0.0.1:9/session/ses_1/message",
            ]
        );
    }

    #[test]
    fn opencode_server_body_carries_the_model_when_set() {
        let p = opencode_server(vec![]).with_model("opencode", "muse-ember-1.1-free");
        let body: Value = serde_json::from_str(&p.request_body(&context())).unwrap();
        assert_eq!(body["model"]["providerID"], "opencode");
        assert_eq!(body["model"]["modelID"], "muse-ember-1.1-free");
        assert_eq!(body["parts"][0]["type"], "text");
    }

    fn anthropic(response: &str) -> AnthropicMessages<FakeTransport> {
        AnthropicMessages::new(
            FakeTransport { response: response.to_string(), seen: Vec::new() },
            "https://a.test/v1",
            "claude-test",
            "a-key",
        )
    }

    #[test]
    fn anthropic_request_uses_messages_shape() {
        let body = anthropic("").request_body(&PlanContext {
            goal: "look".into(),
            image: Some("QUJD".into()),
            ..PlanContext::default()
        });
        let value: Value = serde_json::from_str(&body).unwrap();
        assert!(value["system"].as_str().unwrap().contains("Linux desktop"));
        assert_eq!(value["messages"][0]["content"][1]["type"], "image");
        assert_eq!(value["messages"][0]["content"][1]["source"]["data"], "QUJD");
        assert!(!body.contains("a-key"));
    }

    #[test]
    fn anthropic_text_blocks_are_parsed() {
        let p = anthropic("");
        let good = json!({"content":[{"type":"text","text":"{\"step\":\"done\",\"text\":\"ok\"}"}]}).to_string();
        assert_eq!(p.parse_response(&good).unwrap(), PlanStep::Done("ok".into()));
        assert!(p.parse_response("{}").is_err());
        let empty = json!({"content":[{"type":"tool_use"}]}).to_string();
        assert!(p.parse_response(&empty).is_err());
    }

    #[test]
    fn anthropic_next_sends_the_key_and_version_headers() {
        let answer = json!({"content":[{"type":"text","text":"{\"step\":\"ask\",\"text\":\"q\"}"}]}).to_string();
        let mut p = anthropic(&answer);
        assert_eq!(
            p.next(&PlanContext { goal: "x".into(), ..PlanContext::default() }).unwrap(),
            PlanStep::Ask("q".into())
        );
        let (url, headers, _) = &p.transport.seen[0];
        assert_eq!(url, "https://a.test/v1/messages");
        assert!(headers.iter().any(|(k, v)| k == "x-api-key" && v == "a-key"));
        assert!(headers.iter().any(|(k, _)| k == "anthropic-version"));
    }

    #[test]
    fn anthropic_debug_redacts_the_key() {
        let text = format!("{:?}", anthropic(""));
        assert!(!text.contains("a-key"));
        assert!(text.contains("<redacted>"));
    }

    #[test]
    fn opencode_server_sends_audio_as_a_file_part() {
        let session = json!({"id": "ses_9"}).to_string();
        let answer = json!({"parts": [{"type": "text", "text": " hello there "}]}).to_string();
        let mut p = opencode_server(vec![session, answer]).with_model("opencode", "gemini-3.8-flash");
        assert_eq!(p.transcribe("QUJD").unwrap(), "hello there");
        let (url, _, body) = &p.transport.seen[1];
        assert_eq!(url, "http://127.0.0.1:9/session/ses_9/message");
        let value: Value = serde_json::from_str(body).unwrap();
        assert_eq!(value["parts"][1]["type"], "file");
        assert_eq!(value["parts"][1]["mime"], "audio/wav");
        assert_eq!(value["parts"][1]["url"], "data:audio/wav;base64,QUJD");
        assert_eq!(value["model"]["modelID"], "gemini-3.8-flash");
    }

    #[test]
    fn opencode_server_rejects_bad_responses() {
        assert!(OpenCodeServer::<ScriptedTransport>::parse_response("{}").is_err());
        let empty = json!({"parts": [{"type": "tool"}]}).to_string();
        assert!(OpenCodeServer::<ScriptedTransport>::parse_response(&empty).is_err());
        let mut p = opencode_server(vec![json!({}).to_string()]);
        assert!(p.next(&context()).is_err(), "a session without an id must error");
    }

    #[test]
    fn parse_step_text_ignores_trailing_brace_prose() {
        let t = "{\"step\":\"ask\",\"text\":\"hi\"} (see {notes})";
        assert_eq!(parse_step_text(t).unwrap(), PlanStep::Ask("hi".into()));
    }

    #[test]
    fn parse_step_text_handles_braces_inside_strings() {
        let t = "{\"step\":\"done\",\"text\":\"a {b} c\"}";
        assert_eq!(parse_step_text(t).unwrap(), PlanStep::Done("a {b} c".into()));
    }

    struct SeqTransport {
        responses: std::collections::VecDeque<String>,
        seen: usize,
    }

    impl Transport for SeqTransport {
        fn post_json(
            &mut self,
            _url: &str,
            _headers: &[(String, String)],
            _body: &str,
        ) -> Result<String, String> {
            self.seen += 1;
            Ok(self.responses.pop_front().unwrap_or_default())
        }
    }

    #[test]
    fn anthropic_retry_recovers_from_unparseable_reply() {
        let bad = "{\"content\":[{\"type\":\"text\",\"text\":\"sure! {{{ not json\"}]}";
        let good = "{\"content\":[{\"type\":\"text\",\"text\":\"{\\\"step\\\":\\\"done\\\",\\\"text\\\":\\\"ok\\\"}\"}]}";
        let seq = SeqTransport {
            responses: [bad.to_string(), good.to_string()].into_iter().collect(),
            seen: 0,
        };
        let mut p = AnthropicMessages::new(seq, "https://a.test/v1", "m", "k");
        let step = p.next_with_retry(&context()).unwrap();
        assert_eq!(step, PlanStep::Done("ok".into()));
        assert_eq!(p.transport.seen, 2);
    }
}
