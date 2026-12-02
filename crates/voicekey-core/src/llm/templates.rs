//! Micro-LLM templates and command parser for VoiceKey.
//!
//! Provides deterministic prompt templates for bullet point formatting,
//! filler-word & stutter cleanup, professional/casual tone shifts, and code syntax translations.
//! Also provides spoken directive detection (e.g. "VoiceKey bullets: ...").

use serde::{Deserialize, Serialize};

/// Pre-defined transformation modes supported by the Micro-LLM engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LlmTransformMode {
    /// Intelligent auto-cleanup: fixes punctuation/grammar/typos, strips fillers, and formats spoken lists.
    SmartAuto,
    /// Natural clean-up: strips filler words ("uh", "um", "like"), fixes stutters and false starts.
    CleanTranscript,
    /// Converts freeform ideas into a crisp markdown bulleted list.
    BulletPoints,
    /// Rewrites spoken thoughts into a concise, professional business email/message.
    ProfessionalTone,
    /// Formats spoken thoughts into a friendly, casual chat message.
    CasualTone,
    /// Translates spoken programming instructions into valid code syntax.
    VoiceToCode,
    /// Custom instruction supplied by the user.
    Custom,
}

impl LlmTransformMode {
    /// Return the system prompt for the given transform mode.
    pub fn system_prompt(&self) -> &'static str {
        match self {
            Self::SmartAuto => {
                "You are an ultra-fast, intelligent dictation editor. Clean up the raw spoken transcript: \
                 fix grammar, spelling, capitalization, and missing punctuation; remove filler words \
                 (uh, um, like, you know), stutters, and false starts. If the speaker is dictating a \
                 numbered or sequential list (e.g. 'one ... two ... three ...' or 'first ... second ...'), \
                 format it as a clean numbered list ('1. ...', '2. ...') without keeping the spoken number words. \
                 Keep the speaker's exact meaning and words otherwise. \
                 Output ONLY the final text with no commentary, preamble, or quotes."
            }
            Self::CleanTranscript => {
                "You are an ultra-fast text editor. Your task is to clean up a raw spoken transcript. \
                 Remove filler words (uh, um, like, you know), false starts, and repeated words. \
                 Fix punctuation, capitalization, and sentence flow, but do NOT add commentary, explanations, or quotes. \
                 Output ONLY the cleaned text."
            }
            Self::BulletPoints => {
                "You are an ultra-fast text formatter. Turn the spoken input into a clean, \
                 concise markdown bullet point list where each item starts with '- '. \
                 If the input contains spoken list markers like 'one', 'two', 'three', 'first', 'second', '1.', or '2.', \
                 remove those markers from each item. Fix spelling, capitalization, and punctuation. \
                 Do NOT add commentary, explanations, intros, or markdown backticks. \
                 Output ONLY the bullet points."
            }
            Self::ProfessionalTone => {
                "You are an ultra-fast writing assistant. Rewrite the spoken input into clear, polite, \
                 and concise professional workplace communication suitable for an email or formal message. \
                 Do NOT add commentary, subject lines, or explanations. \
                 Output ONLY the rewritten text."
            }
            Self::CasualTone => {
                "You are an ultra-fast writing assistant. Rewrite the spoken input into a friendly, \
                 conversational message suitable for Slack or team chat. Keep it concise and natural. \
                 Do NOT add commentary or explanations. \
                 Output ONLY the rewritten text."
            }
            Self::VoiceToCode => {
                "You are an ultra-fast voice-to-code translator. Convert the spoken programming statements \
                 into clean, idiomatic code without markdown blocks unless necessary. \
                 Do NOT add explanations or prose. \
                 Output ONLY the code."
            }
            Self::Custom => {
                "You are an ultra-fast text assistant. Follow the user's specific instruction concisely. \
                 Output ONLY the final processed text without preamble."
            }
        }
    }
}

/// A parsed voice command from spoken dictation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedVoiceCommand {
    /// Detected transformation mode.
    pub mode: LlmTransformMode,
    /// Custom prompt instruction if mode is `Custom`.
    pub custom_instruction: Option<String>,
    /// The actual content payload to transform.
    pub payload: String,
}

/// Spoken command prefix parser.
///
/// Detects phrases like:
/// - `"VoiceKey bullet points: meeting notes ..."`
/// - `"VoiceKey clean: I was thinking like maybe we should ..."`
/// - `"VoiceKey professional: tell him we are delayed ..."`
/// - `"VoiceKey code: const user id equals user dot id ..."`
/// - `"VoiceKey [instruction]: [content]"`
pub fn parse_spoken_command(raw_text: &str) -> Option<ParsedVoiceCommand> {
    let text = raw_text.trim();
    let remainder = strip_spoken_prefix(text)?;
    if remainder.is_empty() {
        return None;
    }

    // Check specific known action keywords directly against `remainder` via case-insensitive
    // ASCII prefix matching (never slicing `original` using `.to_lowercase().len()`).
    if let Some(payload) = strip_command_keyword(
        remainder,
        &["bullet points", "bullets", "bullet list", "list"],
    ) {
        return Some(ParsedVoiceCommand {
            mode: LlmTransformMode::BulletPoints,
            custom_instruction: None,
            payload,
        });
    }

    if let Some(payload) = strip_command_keyword(
        remainder,
        &[
            "clean transcript",
            "clean up",
            "cleanup",
            "fix grammar",
            "clean",
        ],
    ) {
        return Some(ParsedVoiceCommand {
            mode: LlmTransformMode::CleanTranscript,
            custom_instruction: None,
            payload,
        });
    }

    if let Some(payload) = strip_command_keyword(
        remainder,
        &["professional", "formal", "email tone", "business"],
    ) {
        return Some(ParsedVoiceCommand {
            mode: LlmTransformMode::ProfessionalTone,
            custom_instruction: None,
            payload,
        });
    }

    if let Some(payload) = strip_command_keyword(remainder, &["casual", "slack", "friendly"]) {
        return Some(ParsedVoiceCommand {
            mode: LlmTransformMode::CasualTone,
            custom_instruction: None,
            payload,
        });
    }

    if let Some(payload) = strip_command_keyword(remainder, &["code", "syntax", "program"]) {
        return Some(ParsedVoiceCommand {
            mode: LlmTransformMode::VoiceToCode,
            custom_instruction: None,
            payload,
        });
    }

    // If separated by a colon, treat first part as custom instruction
    if let Some(colon_idx) = remainder.find(':') {
        let instruction = remainder[..colon_idx].trim().to_string();
        let payload = remainder[colon_idx + 1..].trim().to_string();
        if !instruction.is_empty() && !payload.is_empty() {
            return Some(ParsedVoiceCommand {
                mode: LlmTransformMode::Custom,
                custom_instruction: Some(instruction),
                payload,
            });
        }
    }

    // Default fallback: general cleanup of the remaining phrase
    Some(ParsedVoiceCommand {
        mode: LlmTransformMode::CleanTranscript,
        custom_instruction: None,
        payload: remainder.to_string(),
    })
}

fn strip_ascii_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let bytes = s.as_bytes();
    let pbytes = prefix.as_bytes();
    if bytes.len() < pbytes.len() || !bytes[..pbytes.len()].eq_ignore_ascii_case(pbytes) {
        return None;
    }
    let rest = &s[pbytes.len()..];
    if rest.is_empty()
        || rest.starts_with(':')
        || rest.starts_with(',')
        || rest.starts_with('.')
        || rest.starts_with('-')
        || rest.starts_with(char::is_whitespace)
    {
        Some(rest)
    } else {
        None
    }
}

fn strip_spoken_prefix(text: &str) -> Option<&str> {
    for prefix in [
        "voicekey",
        "voice key",
        "voice-key",
        "voiceky",
        "voice ki",
        "vk",
    ] {
        if let Some(rest) = strip_ascii_prefix_ci(text, prefix) {
            return Some(
                rest.trim_start_matches(|c: char| {
                    c == ':' || c == ',' || c == '.' || c == '-' || c.is_whitespace()
                })
                .trim(),
            );
        }
    }
    None
}

fn strip_command_keyword(original_str: &str, keywords: &[&str]) -> Option<String> {
    for kw in keywords {
        if let Some(next) = strip_ascii_prefix_ci(original_str, kw) {
            return Some(
                next.trim_start_matches(|c: char| {
                    c == ':' || c == ',' || c == '.' || c == '-' || c.is_whitespace()
                })
                .trim()
                .to_string(),
            );
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_bullet_points_command() {
        let cmd = parse_spoken_command("VoiceKey bullets: buy milk, call John, finish PR");
        assert!(cmd.is_some());
        let c = cmd.unwrap();
        assert_eq!(c.mode, LlmTransformMode::BulletPoints);
        assert_eq!(c.payload, "buy milk, call John, finish PR");
    }

    #[test]
    fn test_parse_clean_command() {
        let cmd = parse_spoken_command("VoiceKey clean: uh I was like thinking we should go");
        assert!(cmd.is_some());
        let c = cmd.unwrap();
        assert_eq!(c.mode, LlmTransformMode::CleanTranscript);
        assert_eq!(c.payload, "uh I was like thinking we should go");
    }

    #[test]
    fn test_parse_professional_command() {
        let cmd = parse_spoken_command(
            "voice key professional: I cannot make it today let us meet tomorrow",
        );
        assert!(cmd.is_some());
        let c = cmd.unwrap();
        assert_eq!(c.mode, LlmTransformMode::ProfessionalTone);
        assert_eq!(c.payload, "I cannot make it today let us meet tomorrow");
    }

    #[test]
    fn test_parse_code_command() {
        let cmd = parse_spoken_command("VK code: const x equals ten");
        assert!(cmd.is_some());
        let c = cmd.unwrap();
        assert_eq!(c.mode, LlmTransformMode::VoiceToCode);
        assert_eq!(c.payload, "const x equals ten");
    }

    #[test]
    fn test_parse_custom_instruction() {
        let cmd = parse_spoken_command(
            "VoiceKey summarize in three words: the quick brown fox jumps over the lazy dog",
        );
        assert!(cmd.is_some());
        let c = cmd.unwrap();
        assert_eq!(c.mode, LlmTransformMode::Custom);
        assert_eq!(
            c.custom_instruction,
            Some("summarize in three words".into())
        );
        assert_eq!(c.payload, "the quick brown fox jumps over the lazy dog");
    }

    #[test]
    fn test_non_command_returns_none() {
        let cmd = parse_spoken_command("Today was a great day working on VoiceKey features");
        assert!(cmd.is_none());
    }

    #[test]
    fn test_unicode_case_expansion_does_not_panic() {
        // Turkish capital dotted I and Kelvin sign expand UTF-8 byte lengths on to_lowercase().
        let cmd = parse_spoken_command("VoiceKey clean: İstanbul K temperature").unwrap();
        assert_eq!(cmd.mode, LlmTransformMode::CleanTranscript);
        assert_eq!(cmd.payload, "İstanbul K temperature");
    }

    #[test]
    fn test_fuzzy_prefix_and_period_separators() {
        let cmd = parse_spoken_command(
            "voiceky bullets one buy groceries two complete syllabus three open antigravity",
        )
        .unwrap();
        assert_eq!(cmd.mode, LlmTransformMode::BulletPoints);
        assert_eq!(
            cmd.payload,
            "one buy groceries two complete syllabus three open antigravity"
        );

        let cmd2 = parse_spoken_command("VoiceKey. Bullets. buy milk, call John").unwrap();
        assert_eq!(cmd2.mode, LlmTransformMode::BulletPoints);
        assert_eq!(cmd2.payload, "buy milk, call John");
    }
}
