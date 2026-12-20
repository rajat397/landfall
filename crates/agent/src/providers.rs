//! Resolve an OpenAI-compatible endpoint from opencode's own credentials.
//!
//! opencode keeps provider keys in `auth.json` and gets base URLs from the
//! models.dev catalog. This module carries the small subset we use, so Landfall
//! can run on the same models opencode already has - including the one serving
//! the current session - without exporting anything by hand.
//!
//! The key is only ever held in memory and never printed.

use serde_json::Value;

/// Provider id -> OpenAI-compatible base URL (as published by models.dev).
pub const PROVIDERS: &[(&str, &str)] = &[
    ("opencode", "https://opencode.ai/inference/openai/v1"),
    ("opencode-go", "https://opencode.ai/inference/go/openai/v1"),
    ("openrouter", "https://openrouter.ai/api/v1"),
    ("nvidia", "https://integrate.api.nvidia.com/v1"),
    ("google", "https://generativelanguage.googleapis.com/v1beta/openai"),
];

#[derive(Clone, PartialEq, Eq)]
pub struct ProviderConfig {
    pub base_url: String,
    pub api_key: String,
}

impl std::fmt::Debug for ProviderConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderConfig")
            .field("base_url", &self.base_url)
            .field("api_key", &"<redacted>")
            .finish()
    }
}

/// Base URL for a provider id, if we know it.
pub fn base_url(provider: &str) -> Option<&'static str> {
    PROVIDERS.iter().find(|(id, _)| *id == provider).map(|(_, url)| *url)
}

/// Read the key for `provider` out of an `auth.json` document.
pub fn resolve(provider: &str, auth_json: &str) -> Result<ProviderConfig, String> {
    let url = base_url(provider)
        .ok_or_else(|| format!("unknown provider {provider:?}; known: {:?}", known()))?;
    let doc: Value =
        serde_json::from_str(auth_json).map_err(|e| format!("auth.json is not JSON: {e}"))?;
    let key = doc
        .get(provider)
        .and_then(|entry| entry.get("key"))
        .and_then(Value::as_str)
        .filter(|key| !key.is_empty())
        .ok_or_else(|| format!("no key for provider {provider:?} in auth.json"))?;
    Ok(ProviderConfig { base_url: url.to_string(), api_key: key.to_string() })
}

fn known() -> Vec<&'static str> {
    PROVIDERS.iter().map(|(id, _)| *id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const AUTH: &str = r#"{
        "opencode": {"type": "api", "key": "sk-opencode"},
        "google": {"type": "api", "key": "sk-google"},
        "broken": {"type": "api"}
    }"#;

    #[test]
    fn resolves_each_known_provider() {
        let config = resolve("opencode", AUTH).unwrap();
        assert_eq!(config.base_url, "https://opencode.ai/inference/openai/v1");
        assert_eq!(config.api_key, "sk-opencode");
        assert_eq!(resolve("google", AUTH).unwrap().base_url, "https://generativelanguage.googleapis.com/v1beta/openai");
    }

    #[test]
    fn unknown_provider_is_an_error() {
        assert!(resolve("does-not-exist", AUTH).is_err());
    }

    #[test]
    fn missing_or_empty_key_is_an_error() {
        assert!(resolve("broken", AUTH).is_err());
        assert!(resolve("openrouter", AUTH).is_err());
        assert!(resolve("opencode", r#"{"opencode": {"key": ""}}"#).is_err());
    }

    #[test]
    fn bad_json_is_an_error() {
        assert!(resolve("opencode", "not json").is_err());
    }

    #[test]
    fn debug_redacts_the_key() {
        let config = resolve("opencode", AUTH).unwrap();
        let text = format!("{config:?}");
        assert!(!text.contains("sk-opencode"));
        assert!(text.contains("<redacted>"));
    }
}
