//! HTTP client and fallback rule-based engine for Micro-LLM transformations.

use crate::error::CoreError;
use crate::llm::templates::LlmTransformMode;
use crate::Result;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::sync::LazyLock;
use std::time::Duration;

const MAX_LLM_RESPONSE_BYTES: u64 = 2 * 1024 * 1024;

static FILLER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:\b(?:uh|um|er|ah|you know|sort of|kind of|i mean)\b|\blike,\s*)")
        .expect("valid filler regex")
});
static MULTI_SPACE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s+").expect("valid space regex"));
static PUNCT_SPACE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s+([,.\?!;:])").expect("valid punct regex"));
static CODE_CLOSE_SPACE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s+([;)\],])").expect("valid close punct regex"));
static CODE_DOT_SPACE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s*\.\s*").expect("valid dot spacing regex"));
static CODE_OPEN_SPACE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([(\[])\s+").expect("valid open bracket regex"));
static CODE_BEFORE_CALL_PAREN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b([A-Za-z_][A-Za-z0-9_]*)\s+\(").expect("valid call paren regex")
});

static PRO_RULES: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        (r"(?i)\bgonna\b", "going to"),
        (r"(?i)\bwanna\b", "want to"),
        (r"(?i)\bkinda\b", "rather"),
        (r"(?i)\by'all\b", "you all"),
        (r"(?i)\byeah\b", "yes"),
        (r"(?i)\byep\b", "yes"),
        (r"(?i)\bnope\b", "no"),
        (r"(?i)\bcuz\b", "because"),
        (r"(?i)\bcos\b", "because"),
        (r"(?i)\basap\b", "as soon as possible"),
    ]
    .into_iter()
    .map(|(pat, rep)| (Regex::new(pat).expect("valid pro regex"), rep))
    .collect()
});

static CASUAL_RULES: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        (
            r"(?i)\bI would like to inform you that\b",
            "Just a heads up,",
        ),
        (r"(?i)\bPlease be advised that\b", "FYI:"),
        (r"(?i)\bI would be grateful if\b", "Could you please"),
        (r"(?i)\bDo not hesitate to contact me\b", "Let me know"),
    ]
    .into_iter()
    .map(|(pat, rep)| (Regex::new(pat).expect("valid casual regex"), rep))
    .collect()
});

static CODE_RULES: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        (r"(?i)\btriple equals\b", "==="),
        (r"(?i)\bdouble equals\b", "=="),
        (r"(?i)\bnot equals\b", "!="),
        (r"(?i)\bis equal to\b", "="),
        (r"(?i)\bequals\b", "="),
        (r"(?i)\barrow function\b", "=>"),
        (r"(?i)\barrow\b", "=>"),
        (r"(?i)\bopen curly brace\b", "{"),
        (r"(?i)\bclose curly brace\b", "}"),
        (r"(?i)\bopen brace\b", "{"),
        (r"(?i)\bclose brace\b", "}"),
        (r"(?i)\bopen square bracket\b", "["),
        (r"(?i)\bclose square bracket\b", "]"),
        (r"(?i)\bopen bracket\b", "["),
        (r"(?i)\bclose bracket\b", "]"),
        (r"(?i)\bopen paren\b", "("),
        (r"(?i)\bclose paren\b", ")"),
        (r"(?i)\bsemicolon\b", ";"),
        (r"(?i)\bconsole dot log\b", "console.log"),
        (r"(?i)\bconsole log\b", "console.log"),
        (r"(?i)\bdot\b", "."),
    ]
    .into_iter()
    .map(|(pat, rep)| (Regex::new(pat).expect("valid code regex"), rep))
    .collect()
});

/// Supported API protocol formats for LLM inference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LlmApiType {
    /// OpenAI-compatible chat completions API (`/v1/chat/completions`).
    /// Supported by Ollama, llama.cpp server, LocalAI, vLLM, and LiteLLM.
    OpenAiCompatible,
    /// Ollama native generate API (`/api/generate`).
    OllamaNative,
}

/// Configuration settings for the Micro-LLM post-processing engine.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmConfig {
    /// Whether LLM transformation is enabled. Defaults to false (0ms fast path).
    pub enabled: bool,
    /// Target API endpoint base URL or full path.
    /// Example: `"http://127.0.0.1:11434"` (Ollama) or `"http://127.0.0.1:8080"` (llama.cpp)
    pub endpoint: String,
    /// Model name identifier (e.g. `"qwen2.5:0.5b"`, `"llama3.2:1b"`, `"qwen2.5:1.5b"`).
    pub model: String,
    /// API protocol type.
    pub api_type: LlmApiType,
    /// Request timeout in milliseconds (default: 2000ms).
    pub timeout_ms: u64,
    /// Generation temperature (default: 0.1 for high determinism).
    pub temperature: f32,
    /// Maximum tokens to generate (default: 256 for fast micro-turnaround).
    pub max_tokens: u32,
}

impl Default for LlmConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            endpoint: "http://127.0.0.1:11434".to_string(),
            model: "qwen2.5:0.5b".to_string(),
            api_type: LlmApiType::OpenAiCompatible,
            timeout_ms: 2000,
            temperature: 0.1,
            max_tokens: 256,
        }
    }
}

/// Trait defining LLM transformation capabilities.
pub trait LlmClient: Send + Sync {
    /// Transform `prompt` text according to `system_prompt`.
    fn transform(&self, prompt: &str, system_prompt: &str) -> Result<String>;
    /// Check whether the LLM server is reachable.
    fn is_available(&self) -> bool;
}

/// HTTP-based LLM client for local micro-LLMs (Ollama, llama.cpp, etc.).
pub struct HttpLlmClient {
    config: LlmConfig,
    agent: ureq::Agent,
}

impl HttpLlmClient {
    /// Create a new HTTP LLM client from configuration.
    pub fn new(config: LlmConfig) -> Self {
        let timeout = Duration::from_millis(config.timeout_ms);
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_millis(500))
            .timeout_read(timeout)
            .timeout_write(timeout)
            .build();
        Self { config, agent }
    }

    /// Access the underlying config.
    pub fn config(&self) -> &LlmConfig {
        &self.config
    }

    fn resolve_endpoint(&self) -> String {
        let base = self.config.endpoint.trim_end_matches('/');
        match self.config.api_type {
            LlmApiType::OpenAiCompatible => {
                if base.ends_with("/chat/completions") {
                    base.to_string()
                } else if base.ends_with("/v1") {
                    format!("{}/chat/completions", base)
                } else {
                    format!("{}/v1/chat/completions", base)
                }
            }
            LlmApiType::OllamaNative => {
                if base.ends_with("/api/generate") {
                    base.to_string()
                } else {
                    format!("{}/api/generate", base)
                }
            }
        }
    }

    fn clean_llm_output(raw: &str) -> String {
        let trimmed = raw.trim();
        if trimmed.starts_with("```") {
            let after_open = trimmed.trim_start_matches('`');
            // Drop optional single-line fence language identifier before newline or inline text.
            let body = if let Some(nl_idx) = after_open.find('\n') {
                &after_open[nl_idx + 1..]
            } else {
                after_open
            };
            if let Some(end_idx) = body.rfind("```") {
                return body[..end_idx].trim().to_string();
            }
            return body.trim().to_string();
        }
        trimmed.to_string()
    }

    fn parse_bounded_json(response: ureq::Response) -> Result<serde_json::Value> {
        let reader = response.into_reader().take(MAX_LLM_RESPONSE_BYTES);
        serde_json::from_reader(reader)
            .map_err(|e| CoreError::Llm(format!("Failed to parse JSON response: {}", e)))
    }

    fn normalized_base_url(&self) -> &str {
        let trimmed = self.config.endpoint.trim_end_matches('/');
        for suffix in [
            "/v1/chat/completions",
            "/chat/completions",
            "/api/generate",
            "/v1",
        ] {
            if let Some(base) = trimmed.strip_suffix(suffix) {
                return base.trim_end_matches('/');
            }
        }
        trimmed
    }
}

impl LlmClient for HttpLlmClient {
    fn is_available(&self) -> bool {
        let base = self.normalized_base_url();
        let candidates: Vec<String> = match self.config.api_type {
            LlmApiType::OpenAiCompatible => {
                vec![format!("{}/v1/models", base), format!("{}/api/tags", base)]
            }
            LlmApiType::OllamaNative => vec![format!("{}/api/tags", base)],
        };

        candidates.iter().any(|url| {
            self.agent
                .get(url)
                .call()
                .map(|resp| resp.status() == 200)
                .unwrap_or(false)
        })
    }

    fn transform(&self, prompt: &str, system_prompt: &str) -> Result<String> {
        let url = self.resolve_endpoint();

        match self.config.api_type {
            LlmApiType::OpenAiCompatible => {
                let body = serde_json::json!({
                    "model": self.config.model,
                    "messages": [
                        {"role": "system", "content": system_prompt},
                        {"role": "user", "content": prompt}
                    ],
                    "temperature": self.config.temperature,
                    "max_tokens": self.config.max_tokens,
                    "stream": false
                });

                let response = self
                    .agent
                    .post(&url)
                    .set("Content-Type", "application/json")
                    .send_json(body)
                    .map_err(|e| CoreError::Llm(format!("HTTP request failed: {}", e)))?;

                let res_json = Self::parse_bounded_json(response)?;

                let content = res_json["choices"][0]["message"]["content"]
                    .as_str()
                    .ok_or_else(|| {
                        CoreError::Llm(
                            "Missing 'choices[0].message.content' in response".to_string(),
                        )
                    })?;

                Ok(Self::clean_llm_output(content))
            }
            LlmApiType::OllamaNative => {
                let body = serde_json::json!({
                    "model": self.config.model,
                    "system": system_prompt,
                    "prompt": prompt,
                    "stream": false,
                    "options": {
                        "temperature": self.config.temperature,
                        "num_predict": self.config.max_tokens
                    }
                });

                let response = self
                    .agent
                    .post(&url)
                    .set("Content-Type", "application/json")
                    .send_json(body)
                    .map_err(|e| CoreError::Llm(format!("Ollama HTTP request failed: {}", e)))?;

                let res_json = Self::parse_bounded_json(response)?;

                let content = res_json["response"].as_str().ok_or_else(|| {
                    CoreError::Llm("Missing 'response' in Ollama output".to_string())
                })?;

                Ok(Self::clean_llm_output(content))
            }
        }
    }
}

/// Deterministic, zero-dependency fallback transformer.
///
/// Used when the LLM server is offline, disabled, or unreachable,
/// ensuring spoken formatting commands always succeed with 0ms latency.
pub struct FallbackTransformer;

impl FallbackTransformer {
    /// Apply fallback transformations to `raw_text` for the specified mode.
    pub fn transform_fallback(mode: LlmTransformMode, raw_text: &str) -> String {
        match mode {
            LlmTransformMode::SmartAuto => Self::smart_auto(raw_text),
            LlmTransformMode::CleanTranscript => Self::clean_transcript(raw_text),
            LlmTransformMode::BulletPoints => Self::to_bullet_points(raw_text),
            LlmTransformMode::ProfessionalTone => Self::to_professional(raw_text),
            LlmTransformMode::CasualTone => Self::to_casual(raw_text),
            LlmTransformMode::VoiceToCode => Self::to_code(raw_text),
            LlmTransformMode::Custom => raw_text.trim().to_string(),
        }
    }

    /// Intelligent auto-cleanup: strips fillers, formats spoken numbered lists,
    /// and ensures sentence capitalization and ending punctuation.
    pub fn smart_auto(raw_text: &str) -> String {
        let cleaned = Self::clean_transcript(raw_text);
        if cleaned.is_empty() {
            return String::new();
        }

        if let Some(items) = extract_numbered_items(&cleaned) {
            return items
                .into_iter()
                .enumerate()
                .map(|(i, item)| format!("{}. {}", i + 1, capitalize_first(&item)))
                .collect::<Vec<_>>()
                .join("\n");
        }

        let capitalized = capitalize_first(&cleaned);
        if !capitalized.ends_with('.') && !capitalized.ends_with('?') && !capitalized.ends_with('!')
        {
            format!("{}.", capitalized)
        } else {
            capitalized
        }
    }

    /// Strips common filler words and repeated stutter tokens.
    pub fn clean_transcript(raw_text: &str) -> String {
        let cleaned = FILLER_RE.replace_all(raw_text, "");

        // Collapse multi-spaces and fix spacing before punctuation
        let spaced = MULTI_SPACE_RE.replace_all(&cleaned, " ");
        let fixed = PUNCT_SPACE_RE.replace_all(&spaced, "$1");

        // Remove duplicate adjacent words (e.g. "the the" -> "the")
        let mut words: Vec<&str> = Vec::new();
        for word in fixed.split_whitespace() {
            if let Some(&last) = words.last() {
                if word.eq_ignore_ascii_case(last) {
                    continue;
                }
            }
            words.push(word);
        }

        words.join(" ")
    }

    /// Converts comma-separated, sentence-separated, or numbered speech into markdown bullet items.
    pub fn to_bullet_points(raw_text: &str) -> String {
        let cleaned = Self::clean_transcript(raw_text);
        if cleaned.is_empty() {
            return String::new();
        }

        if let Some(items) = extract_numbered_items(&cleaned) {
            return items
                .into_iter()
                .map(|item| format!("- {}", capitalize_first(&item)))
                .collect::<Vec<_>>()
                .join("\n");
        }

        // Split on newlines, semicolons, sentence periods (preserving decimals like 3.14),
        // or comma list separators.
        let mut normalized = cleaned.replace(". ", "\n");
        if normalized.ends_with('.') {
            normalized.pop();
        }

        let parts: Vec<&str> = normalized
            .split(['\n', ';', ','])
            .flat_map(|s| s.split(" and then "))
            .flat_map(|s| s.split(" also "))
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();

        if parts.is_empty() {
            return format!("- {}", cleaned);
        }

        parts
            .into_iter()
            .map(|p| {
                let trimmed = p.trim_start_matches("- ").trim_start_matches("* ").trim();
                let stripped = strip_leading_list_marker(trimmed);
                format!("- {}", capitalize_first(stripped))
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Rewrites spoken text to formal business tone using rule-based substitution.
    pub fn to_professional(raw_text: &str) -> String {
        let mut text = Self::clean_transcript(raw_text);

        for (re, to) in PRO_RULES.iter() {
            text = re.replace_all(&text, *to).into_owned();
        }

        let capitalized = capitalize_first(&text);
        if !capitalized.ends_with('.')
            && !capitalized.ends_with('?')
            && !capitalized.ends_with('!')
            && !capitalized.is_empty()
        {
            format!("{}.", capitalized)
        } else {
            capitalized
        }
    }

    /// Rewrites text into casual chat tone.
    pub fn to_casual(raw_text: &str) -> String {
        let mut res = Self::clean_transcript(raw_text);
        for (re, to) in CASUAL_RULES.iter() {
            res = re.replace_all(&res, *to).into_owned();
        }
        res
    }

    /// Voice to code syntax replacements.
    pub fn to_code(raw_text: &str) -> String {
        let mut res = Self::clean_transcript(raw_text);
        for (re, to) in CODE_RULES.iter() {
            res = re.replace_all(&res, *to).into_owned();
        }
        res = CODE_DOT_SPACE_RE.replace_all(&res, ".").into_owned();
        res = CODE_OPEN_SPACE_RE.replace_all(&res, "$1").into_owned();
        res = CODE_CLOSE_SPACE_RE.replace_all(&res, "$1").into_owned();
        res = CODE_BEFORE_CALL_PAREN_RE
            .replace_all(&res, "$1(")
            .into_owned();
        res.trim().to_string()
    }
}

fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
    }
}

static NUMBERED_START_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:(?:number\s+)?(?:one|1)(?:[.):,\-]\s*|\s+)|(?:first)[.):,\-]\s*)")
        .expect("valid start regex")
});

static NUMBERED_NEXT_RES: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"(?i)(?:^|[\s.;,]+)(?:(?:number\s+)?(?:two|2)(?:[.):,\-]\s*|\s+)|(?:second)[.):,\-]\s*)",
        r"(?i)(?:^|[\s.;,]+)(?:(?:number\s+)?(?:three|3)(?:[.):,\-]\s*|\s+)|(?:third)[.):,\-]\s*)",
        r"(?i)(?:^|[\s.;,]+)(?:(?:number\s+)?(?:four|4)(?:[.):,\-]\s*|\s+)|(?:fourth)[.):,\-]\s*)",
        r"(?i)(?:^|[\s.;,]+)(?:(?:number\s+)?(?:five|5)(?:[.):,\-]\s*|\s+)|(?:fifth)[.):,\-]\s*)",
        r"(?i)(?:^|[\s.;,]+)(?:number\s+)?(?:six|6)(?:[.):,\-]\s*|\s+)",
        r"(?i)(?:^|[\s.;,]+)(?:number\s+)?(?:seven|7)(?:[.):,\-]\s*|\s+)",
        r"(?i)(?:^|[\s.;,]+)(?:number\s+)?(?:eight|8)(?:[.):,\-]\s*|\s+)",
        r"(?i)(?:^|[\s.;,]+)(?:number\s+)?(?:nine|9)(?:[.):,\-]\s*|\s+)",
        r"(?i)(?:^|[\s.;,]+)(?:number\s+)?(?:ten|10)(?:[.):,\-]\s*|\s+)",
    ]
    .into_iter()
    .map(|pat| Regex::new(pat).expect("valid numbered next regex"))
    .collect()
});

static LEADING_LIST_MARKER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:(?:number\s+)?(?:one|two|three|four|five|six|seven|eight|nine|ten|[1-9]|10)(?:[.):,\-]\s*|\s+)|(?:first|second|third|fourth|fifth)[.):,\-]\s*)",
    )
    .expect("valid leading list marker regex")
});

fn strip_leading_list_marker(s: &str) -> &str {
    if let Some(m) = LEADING_LIST_MARKER_RE.find(s) {
        let rest = s[m.end()..].trim();
        if !rest.is_empty() {
            return rest;
        }
    }
    s
}

fn clean_list_item(s: &str) -> String {
    s.trim()
        .trim_end_matches(|c: char| c == ',' || c == ';' || c == '.')
        .trim()
        .to_string()
}

/// Detect sequential spoken list items starting at 1 ("one ... two ... three ...",
/// "first ... second ...", or "1. ... 2. ...") and return the extracted items.
fn extract_numbered_items(text: &str) -> Option<Vec<String>> {
    let trimmed = text.trim();
    let start_match = NUMBERED_START_RE.find(trimmed)?;
    let mut rest = &trimmed[start_match.end()..];
    let mut items = Vec::new();

    for next_re in NUMBERED_NEXT_RES.iter() {
        let Some(m) = next_re.find(rest) else {
            break;
        };
        let item = clean_list_item(&rest[..m.start()]);
        if item.is_empty() {
            return None;
        }
        items.push(item);
        rest = &rest[m.end()..];
    }

    if items.is_empty() {
        return None;
    }

    let last_item = clean_list_item(rest);
    if !last_item.is_empty() {
        items.push(last_item);
    }

    if items.len() < 2 {
        return None;
    }

    // Guard against false positives in 2-item prose like "one of my friends has two cats".
    if items.len() == 2 && items[0].to_ascii_lowercase().starts_with("of ") {
        return None;
    }

    Some(items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fallback_clean_transcript() {
        let input = "I was um thinking that uh maybe we should go like this";
        let cleaned = FallbackTransformer::clean_transcript(input);
        assert_eq!(cleaned, "I was thinking that maybe we should go like this");
    }

    #[test]
    fn test_fallback_dedup() {
        let input = "we need the the report today";
        let cleaned = FallbackTransformer::clean_transcript(input);
        assert_eq!(cleaned, "we need the report today");
    }

    #[test]
    fn test_fallback_bullet_points() {
        let input = "first item, second item and then third item";
        let bullets = FallbackTransformer::to_bullet_points(input);
        assert!(bullets.contains("- First item"));
        assert!(bullets.contains("- Second item"));
        assert!(bullets.contains("- Third item"));
    }

    #[test]
    fn test_fallback_professional() {
        let input = "we gonna ship this asap yeah";
        let prof = FallbackTransformer::to_professional(input);
        assert_eq!(prof, "We going to ship this as soon as possible yes.");
    }

    #[test]
    fn test_fallback_code() {
        let input = "const x equals five semicolon";
        let code = FallbackTransformer::to_code(input);
        assert_eq!(code, "const x = five;");

        let call = "foo dot bar open paren close paren semicolon";
        assert_eq!(FallbackTransformer::to_code(call), "foo.bar();");
    }

    #[test]
    fn test_clean_llm_output_single_and_multiline_fences() {
        assert_eq!(
            HttpLlmClient::clean_llm_output("```hello world```"),
            "hello world"
        );
        assert_eq!(
            HttpLlmClient::clean_llm_output("```markdown\n- a\n- b\n```"),
            "- a\n- b"
        );
    }

    #[test]
    fn test_smart_auto_and_bullet_number_stripping() {
        assert_eq!(
            FallbackTransformer::smart_auto(
                "one buy groceries two complete syllabus three open antigravity"
            ),
            "1. Buy groceries\n2. Complete syllabus\n3. Open antigravity"
        );
        assert_eq!(
            FallbackTransformer::smart_auto("first, check email, second, review PR"),
            "1. Check email\n2. Review PR"
        );
        assert_eq!(
            FallbackTransformer::smart_auto("one of my friends has two cats"),
            "One of my friends has two cats."
        );
        assert_eq!(
            FallbackTransformer::to_bullet_points(
                "one buy groceries two complete syllabus three open antigravity"
            ),
            "- Buy groceries\n- Complete syllabus\n- Open antigravity"
        );
    }
}
