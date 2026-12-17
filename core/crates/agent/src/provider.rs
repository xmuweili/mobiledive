//! Model providers. Each turn is one stateless request: a system prompt and one
//! user message holding the screenshot (JPEG) and the text observation.
//!
//! - `anthropic`: Claude Messages API (raw HTTP; Rust has no official SDK).
//! - `openai`: any OpenAI-compatible Chat Completions endpoint (OpenAI,
//!   OpenRouter, Ollama, LM Studio, vLLM) via `--base-url`.

use std::process::Command;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use serde_json::{json, Value};

/// Haiku 5.5: on phone tasks it matched Opus 5.5 in accuracy, answered in
/// ~0.9 s per step, and costs about 1/40 as much. Pick another with --model.
pub const DEFAULT_ANTHROPIC_MODEL: &str = "claude-haiku-5-5";
/// Models that accept fast mode (`speed: "fast"`).
pub const FAST_MODE_MODELS: &[&str] = &["claude-opus-5-5", "claude-fable-5-2", "claude-mythos-5-2"];
const ANTHROPIC_VERSION: &str = "2026-10-21";
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";
/// Models that accept server-side refusal fallbacks (`fallbacks: "default"`).
const FALLBACK_MODELS: &[&str] = &["claude-fable-5-2", "claude-fable-5-1", "claude-opus-5-5", "claude-opus-5", "claude-sonnet-5-5"];

/// Largest image a model takes without resizing it: (max long edge, max visual tokens).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageLimits {
    pub max_edge: u32,
    pub max_tokens: u32,
}

pub const STANDARD_LIMITS: ImageLimits = ImageLimits { max_edge: 1568, max_tokens: 1568 };
pub const HIGH_RES_LIMITS: ImageLimits = ImageLimits { max_edge: 2576, max_tokens: 4784 };

pub trait Model {
    fn describe(&self) -> String;
    fn image_limits(&self) -> ImageLimits {
        STANDARD_LIMITS
    }
    fn complete(&self, system: &str, text: &str, jpeg: &[u8]) -> Result<String>;
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout(Duration::from_secs(600))
        .build()
}

fn http_error(e: ureq::Error) -> anyhow::Error {
    match e {
        ureq::Error::Status(code, resp) => {
            let body = resp.into_string().unwrap_or_default();
            anyhow!("HTTP {code}: {}", body.chars().take(600).collect::<String>())
        }
        other => anyhow!(other),
    }
}

// ---------------------------------------------------------------- Anthropic

enum AnthropicAuth {
    ApiKey(String),
    Bearer(String),
}

pub struct Anthropic {
    model: String,
    effort: String,
    base_url: String,
    auth: AnthropicAuth,
    http: ureq::Agent,
    fast: bool,
}

impl Anthropic {
    /// Credentials: `ANTHROPIC_API_KEY`, then `ANTHROPIC_AUTH_TOKEN`, then the
    /// profile from `ant auth login` (via `ant auth print-credentials`).
    pub fn from_env(model: Option<&str>, effort: &str, base_url: Option<&str>) -> Result<Self> {
        let auth = if let Some(k) = env_nonempty("ANTHROPIC_API_KEY") {
            AnthropicAuth::ApiKey(k)
        } else if let Some(t) = env_nonempty("ANTHROPIC_AUTH_TOKEN") {
            AnthropicAuth::Bearer(t)
        } else if let Some(t) = ant_access_token() {
            AnthropicAuth::Bearer(t)
        } else {
            bail!("no Claude credentials: run `ant auth login` (or set ANTHROPIC_API_KEY)");
        };
        Ok(Anthropic {
            model: model.unwrap_or(DEFAULT_ANTHROPIC_MODEL).to_string(),
            effort: effort.to_string(),
            base_url: base_url
                .map(str::to_string)
                .or_else(|| env_nonempty("ANTHROPIC_BASE_URL"))
                .unwrap_or_else(|| "https://api.anthropic.com".into())
                .trim_end_matches('/')
                .to_string(),
            auth,
            http: agent(),
            fast: false,
        })
    }

    /// Fast mode (`speed: "fast"`): faster output at a higher price.
    pub fn fast(mut self, on: bool) -> Result<Self> {
        if on && !FAST_MODE_MODELS.contains(&self.model.as_str()) {
            bail!(
                "--fast works only with {}; {} has no fast mode",
                FAST_MODE_MODELS.join(", "),
                self.model
            );
        }
        self.fast = on;
        Ok(self)
    }
}

fn env_nonempty(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.trim().is_empty())
}

fn ant_access_token() -> Option<String> {
    let out = Command::new("ant").args(["auth", "print-credentials", "--access-token"]).output().ok()?;
    let t = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (out.status.success() && !t.is_empty()).then_some(t)
}

/// Claude 4.7 and later see images at higher resolution.
fn claude_high_res(model: &str) -> bool {
    let m = model.trim_start_matches("claude-");
    let family_end = m.find('-').unwrap_or(m.len());
    let ver: Vec<u32> = m[family_end..].split('-').filter_map(|p| p.parse().ok()).collect();
    match ver.as_slice() {
        [major, ..] if *major >= 5 => true,
        [4, minor, ..] => *minor >= 7,
        _ => false,
    }
}

impl Model for Anthropic {
    fn describe(&self) -> String {
        let fast = if self.fast { ", fast" } else { "" };
        format!("anthropic:{} (effort {}{fast})", self.model, self.effort)
    }

    fn image_limits(&self) -> ImageLimits {
        if claude_high_res(&self.model) {
            HIGH_RES_LIMITS
        } else {
            STANDARD_LIMITS
        }
    }

    fn complete(&self, system: &str, text: &str, jpeg: &[u8]) -> Result<String> {
        let data = base64::engine::general_purpose::STANDARD.encode(jpeg);
        let fallback = FALLBACK_MODELS.contains(&self.model.as_str());
        let mut body = json!({
            "model": self.model,
            "max_tokens": 16000,
            "system": system,
            "output_config": { "effort": self.effort },
            "messages": [{
                "role": "user",
                "content": [
                    { "type": "image", "source": { "type": "base64", "media_type": "image/jpeg", "data": data } },
                    { "type": "text", "text": text }
                ]
            }]
        });
        if fallback {
            body["fallbacks"] = json!("default");
        }
        if self.fast {
            body["speed"] = json!("fast");
        }
        let mut req = self
            .http
            .post(&format!("{}/v1/messages", self.base_url))
            .set("anthropic-version", ANTHROPIC_VERSION)
            .set("content-type", "application/json");
        if fallback {
            req = req.set("anthropic-beta", FALLBACK_BETA);
        }
        req = match &self.auth {
            AnthropicAuth::ApiKey(k) => req.set("x-api-key", k),
            AnthropicAuth::Bearer(t) => req.set("authorization", &format!("Bearer {t}")),
        };
        let resp: Value = req.send_json(body).map_err(http_error)?.into_json().context("reading Claude response")?;
        parse_anthropic(&resp)
    }
}

fn parse_anthropic(resp: &Value) -> Result<String> {
    if resp["stop_reason"] == "refusal" {
        let cat = resp["stop_details"]["category"].as_str().unwrap_or("unspecified");
        bail!("the model declined this step (refusal, category {cat})");
    }
    let text: Vec<&str> = resp["content"]
        .as_array()
        .map(|blocks| {
            blocks
                .iter()
                .filter(|b| b["type"] == "text")
                .filter_map(|b| b["text"].as_str())
                .collect()
        })
        .unwrap_or_default();
    if text.is_empty() {
        bail!("no text in Claude response (stop_reason {})", resp["stop_reason"]);
    }
    Ok(text.join("\n"))
}

// ---------------------------------------------------------- OpenAI-compatible

pub struct OpenAiCompatible {
    model: String,
    base_url: String,
    key: Option<String>,
    http: ureq::Agent,
}

impl OpenAiCompatible {
    /// Key from `MOBILEDIVE_API_KEY`, then `OPENROUTER_API_KEY` for OpenRouter
    /// URLs, then `OPENAI_API_KEY`. Local servers may need none.
    pub fn from_env(model: &str, base_url: Option<&str>) -> Result<Self> {
        let base_url = base_url
            .map(str::to_string)
            .or_else(|| env_nonempty("MOBILEDIVE_BASE_URL"))
            .unwrap_or_else(|| "https://api.openai.com/v1".into())
            .trim_end_matches('/')
            .to_string();
        let key = env_nonempty("MOBILEDIVE_API_KEY")
            .or_else(|| base_url.contains("openrouter").then(|| env_nonempty("OPENROUTER_API_KEY")).flatten())
            .or_else(|| env_nonempty("OPENAI_API_KEY"));
        let local = base_url.contains("localhost") || base_url.contains("127.0.0.1");
        if key.is_none() && !local {
            bail!("no API key for {base_url}: set MOBILEDIVE_API_KEY (or OPENAI_API_KEY / OPENROUTER_API_KEY)");
        }
        Ok(OpenAiCompatible { model: model.to_string(), base_url, key, http: agent() })
    }
}

impl Model for OpenAiCompatible {
    fn describe(&self) -> String {
        format!("openai-compatible:{} at {}", self.model, self.base_url)
    }

    fn complete(&self, system: &str, text: &str, jpeg: &[u8]) -> Result<String> {
        let data = base64::engine::general_purpose::STANDARD.encode(jpeg);
        let body = json!({
            "model": self.model,
            "messages": [
                { "role": "system", "content": system },
                { "role": "user", "content": [
                    { "type": "text", "text": text },
                    { "type": "image_url", "image_url": { "url": format!("data:image/jpeg;base64,{data}") } }
                ]}
            ]
        });
        let mut req = self.http.post(&format!("{}/chat/completions", self.base_url));
        if let Some(k) = &self.key {
            req = req.set("authorization", &format!("Bearer {k}"));
        }
        let resp: Value = req.send_json(body).map_err(http_error)?.into_json().context("reading model response")?;
        let msg = &resp["choices"][0]["message"];
        if let Some(r) = msg["refusal"].as_str().filter(|r| !r.is_empty()) {
            bail!("the model declined this step: {r}");
        }
        msg["content"]
            .as_str()
            .map(str::to_string)
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| anyhow!("no text in model response: {}", resp.to_string().chars().take(400).collect::<String>()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn high_res_detection() {
        assert!(claude_high_res("claude-opus-5-5"));
        assert!(claude_high_res("claude-haiku-5-5"));
        assert!(claude_high_res("claude-sonnet-5-5"));
        assert!(claude_high_res("claude-opus-4-7"));
        assert!(!claude_high_res("claude-sonnet-4-6"));
        assert!(!claude_high_res("claude-haiku-4-5"));
        assert!(claude_high_res("claude-fable-5-2"));
    }

    #[test]
    fn parses_claude_response() {
        let ok = json!({"stop_reason": "end_turn", "content": [
            {"type": "thinking", "thinking": ""},
            {"type": "text", "text": "tap #3"}
        ]});
        assert_eq!(parse_anthropic(&ok).unwrap(), "tap #3");
        let refused = json!({"stop_reason": "refusal", "stop_details": {"category": "cyber"}, "content": []});
        assert!(parse_anthropic(&refused).unwrap_err().to_string().contains("cyber"));
    }
}
