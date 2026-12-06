//! Multi-model token estimation heuristics for GPT (o200k_base), Claude, and Gemini families,
//! along with character, byte, word, and line counts.

/// Text statistics and multi-model token estimates for a prompt body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenEstimate {
    pub chars: usize,
    pub bytes: usize,
    pub words: usize,
    pub lines: usize,
    pub gpt_tokens: usize,
    pub claude_tokens: usize,
    pub gemini_tokens: usize,
}

impl TokenEstimate {
    /// Selects the most relevant model family estimate based on the target model string.
    pub fn for_model(&self, model: &str) -> usize {
        let lower = model.to_ascii_lowercase();
        if lower.contains("claude") || lower.contains("anthropic") {
            self.claude_tokens
        } else if lower.contains("gemini") || lower.contains("google") {
            self.gemini_tokens
        } else {
            self.gpt_tokens
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CharClass {
    AsciiAlpha,
    AsciiDigit,
    Newline,
    Whitespace,
    Punctuation,
    ExtendedLatinOrCyrillic,
    CjkOrSymbol,
}

fn classify(ch: char) -> CharClass {
    if ch.is_ascii_alphabetic() {
        CharClass::AsciiAlpha
    } else if ch.is_ascii_digit() {
        CharClass::AsciiDigit
    } else if ch == '\n' {
        CharClass::Newline
    } else if ch.is_whitespace() {
        CharClass::Whitespace
    } else if ch.is_ascii_punctuation() {
        CharClass::Punctuation
    } else if is_cyrillic_or_latin_ext(ch) {
        CharClass::ExtendedLatinOrCyrillic
    } else {
        CharClass::CjkOrSymbol
    }
}

fn is_cyrillic_or_latin_ext(ch: char) -> bool {
    let cp = ch as u32;
    (0x00C0..=0x024F).contains(&cp) || (0x0400..=0x04FF).contains(&cp)
}

/// Estimates token counts across GPT, Claude, and Gemini tokenizers plus basic text metrics.
pub fn estimate(text: &str) -> TokenEstimate {
    let bytes = text.len();
    let chars = text.chars().count();
    let words = text.split_whitespace().count();
    let lines = if text.is_empty() {
        0
    } else {
        text.lines().count()
    };

    if text.is_empty() {
        return TokenEstimate {
            chars: 0,
            bytes: 0,
            words: 0,
            lines: 0,
            gpt_tokens: 0,
            claude_tokens: 0,
            gemini_tokens: 0,
        };
    }

    let mut gpt = 0.0_f64;
    let mut claude = 0.0_f64;
    let mut gemini = 0.0_f64;

    let mut iter = text.chars().peekable();
    while let Some(ch) = iter.next() {
        let class = classify(ch);
        let mut run_len = 1_usize;
        while let Some(&next) = iter.peek() {
            if classify(next) == class {
                iter.next();
                run_len += 1;
            } else {
                break;
            }
        }

        match class {
            CharClass::AsciiAlpha => {
                // Short common English words usually map to 1 BPE/SentencePiece token;
                // longer identifiers/words split roughly every 4 characters.
                let g = if run_len <= 5 {
                    1.0
                } else {
                    (run_len as f64 / 4.2).ceil()
                };
                let c = if run_len <= 4 {
                    1.0
                } else {
                    (run_len as f64 / 3.8).ceil()
                };
                let m = if run_len <= 5 {
                    1.0
                } else {
                    (run_len as f64 / 4.4).ceil()
                };
                gpt += g;
                claude += c;
                gemini += m;
            }
            CharClass::AsciiDigit => {
                // o200k_base merges up to 3 digits per token; SentencePiece often splits digits finer.
                gpt += (run_len as f64 / 3.0).ceil();
                claude += (run_len as f64 / 2.6).ceil();
                gemini += (run_len as f64 / 1.5).ceil();
            }
            CharClass::Newline => {
                gpt += run_len as f64 * 0.9;
                claude += run_len as f64;
                gemini += run_len as f64 * 0.95;
            }
            CharClass::Whitespace => {
                // Single spaces attach to adjacent words; indentation runs cost extra tokens.
                if run_len > 1 {
                    gpt += ((run_len - 1) as f64 / 4.0).ceil();
                    claude += ((run_len - 1) as f64 / 3.5).ceil();
                    gemini += ((run_len - 1) as f64 / 4.0).ceil();
                }
            }
            CharClass::Punctuation => {
                // Brackets, operators, and template braces split densely in code-heavy prompts.
                gpt += (run_len as f64 / 1.8).ceil();
                claude += (run_len as f64 / 1.5).ceil();
                gemini += (run_len as f64 / 1.7).ceil();
            }
            CharClass::ExtendedLatinOrCyrillic => {
                gpt += (run_len as f64 / 2.3).ceil();
                claude += (run_len as f64 / 1.9).ceil();
                gemini += (run_len as f64 / 2.5).ceil();
            }
            CharClass::CjkOrSymbol => {
                gpt += run_len as f64 * 1.15;
                claude += run_len as f64 * 1.35;
                gemini += run_len as f64 * 1.1;
            }
        }
    }

    TokenEstimate {
        chars,
        bytes,
        words,
        lines,
        gpt_tokens: (gpt.round() as usize).max(1),
        claude_tokens: (claude.round() as usize).max(1),
        gemini_tokens: (gemini.round() as usize).max(1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_text_produces_zero_counts() {
        let est = estimate("");
        assert_eq!(est.chars, 0);
        assert_eq!(est.bytes, 0);
        assert_eq!(est.words, 0);
        assert_eq!(est.lines, 0);
        assert_eq!(est.gpt_tokens, 0);
        assert_eq!(est.claude_tokens, 0);
        assert_eq!(est.gemini_tokens, 0);
    }

    #[test]
    fn estimates_realistic_prompt_counts_and_model_selection() {
        let prompt = "You are a principal Rust architect.\nReview {{code}} for memory safety and concurrency bugs.";
        let est = estimate(prompt);
        assert_eq!(est.lines, 2);
        assert_eq!(est.words, 14);
        assert!(est.gpt_tokens >= 14 && est.gpt_tokens <= 32);
        assert!(est.claude_tokens >= est.gpt_tokens);
        assert!(est.gemini_tokens >= 14 && est.gemini_tokens <= 32);
        assert_eq!(est.for_model("claude-sonnet-4-5"), est.claude_tokens);
        assert_eq!(est.for_model("gemini-2.5-pro"), est.gemini_tokens);
        assert_eq!(est.for_model("gpt-5"), est.gpt_tokens);
    }

    #[test]
    fn handles_unicode_cyrillic_and_cjk() {
        let text = "Привет мир 🚀 日本語テスト";
        let est = estimate(text);
        assert_eq!(est.words, 4);
        assert!(est.bytes > est.chars);
        assert!(est.gpt_tokens >= 8);
        assert!(est.claude_tokens >= est.gpt_tokens);
    }
}
