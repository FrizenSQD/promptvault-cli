//! Self-contained RFC 8259 JSON parser and serializer with zero external dependencies.

use std::fmt;

const MAX_NESTING_DEPTH: usize = 128;

/// Represents any valid JSON value.
#[derive(Debug, Clone, PartialEq)]
pub enum JsonValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Array(Vec<JsonValue>),
    Object(Vec<(String, JsonValue)>),
}

/// Error returned when parsing malformed JSON input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonError {
    pub message: String,
    pub line: usize,
    pub col: usize,
}

impl fmt::Display for JsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "JSON parse error at line {}, column {}: {}",
            self.line, self.col, self.message
        )
    }
}

impl std::error::Error for JsonError {}

impl JsonValue {
    /// Looks up a field in a JSON object by key.
    pub fn get(&self, key: &str) -> Option<&JsonValue> {
        match self {
            JsonValue::Object(entries) => {
                // Return the last matching entry if duplicate keys ever exist, per common JSON convention.
                entries.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
            }
            _ => None,
        }
    }

    /// Returns the string slice if this value is a `JsonValue::Str`.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            JsonValue::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    /// Returns the boolean value if this value is a `JsonValue::Bool`.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            JsonValue::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// Returns an `i64` if this value is an integer (or an exact integral float).
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            JsonValue::Int(n) => Some(*n),
            JsonValue::Float(f) if f.fract() == 0.0 && *f >= i64::MIN as f64 && *f <= i64::MAX as f64 => {
                Some(*f as i64)
            }
            _ => None,
        }
    }

    /// Returns a `u64` if this value is a non-negative integer.
    pub fn as_u64(&self) -> Option<u64> {
        self.as_i64().and_then(|n| u64::try_from(n).ok())
    }

    /// Returns an `f64` for any numeric JSON value.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            JsonValue::Int(n) => Some(*n as f64),
            JsonValue::Float(f) => Some(*f),
            _ => None,
        }
    }

    /// Returns a slice of elements if this value is a `JsonValue::Array`.
    pub fn as_array(&self) -> Option<&[JsonValue]> {
        match self {
            JsonValue::Array(items) => Some(items.as_slice()),
            _ => None,
        }
    }

    /// Returns a slice of key-value pairs if this value is a `JsonValue::Object`.
    pub fn as_object(&self) -> Option<&[(String, JsonValue)]> {
        match self {
            JsonValue::Object(entries) => Some(entries.as_slice()),
            _ => None,
        }
    }

    /// Serializes this value into a compact JSON string.
    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        self.write_json(&mut out, None, 0);
        out
    }

    /// Serializes this value into a human-readable pretty-printed JSON string (2-space indent).
    pub fn to_json_pretty(&self) -> String {
        let mut out = String::new();
        self.write_json(&mut out, Some(2), 0);
        out.push('\n');
        out
    }

    fn write_json(&self, out: &mut String, indent: Option<usize>, depth: usize) {
        match self {
            JsonValue::Null => out.push_str("null"),
            JsonValue::Bool(true) => out.push_str("true"),
            JsonValue::Bool(false) => out.push_str("false"),
            JsonValue::Int(n) => out.push_str(&n.to_string()),
            JsonValue::Float(f) => {
                if f.is_finite() {
                    let s = f.to_string();
                    out.push_str(&s);
                    if !s.contains('.') && !s.contains('e') && !s.contains('E') {
                        out.push_str(".0");
                    }
                } else {
                    out.push_str("null");
                }
            }
            JsonValue::Str(s) => write_escaped_string(s, out),
            JsonValue::Array(items) => {
                if items.is_empty() {
                    out.push_str("[]");
                    return;
                }
                out.push('[');
                let next_depth = depth + 1;
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    if let Some(step) = indent {
                        out.push('\n');
                        push_spaces(out, next_depth * step);
                    }
                    item.write_json(out, indent, next_depth);
                }
                if let Some(step) = indent {
                    out.push('\n');
                    push_spaces(out, depth * step);
                }
                out.push(']');
            }
            JsonValue::Object(entries) => {
                if entries.is_empty() {
                    out.push_str("{}");
                    return;
                }
                out.push('{');
                let next_depth = depth + 1;
                for (i, (key, val)) in entries.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    if let Some(step) = indent {
                        out.push('\n');
                        push_spaces(out, next_depth * step);
                    }
                    write_escaped_string(key, out);
                    if indent.is_some() {
                        out.push_str(": ");
                    } else {
                        out.push(':');
                    }
                    val.write_json(out, indent, next_depth);
                }
                if let Some(step) = indent {
                    out.push('\n');
                    push_spaces(out, depth * step);
                }
                out.push('}');
            }
        }
    }
}

fn push_spaces(out: &mut String, count: usize) {
    for _ in 0..count {
        out.push(' ');
    }
}

/// Escapes a Rust string as a valid JSON string literal including quotes.
pub fn write_escaped_string(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Parses a JSON string into a [`JsonValue`].
pub fn parse(input: &str) -> Result<JsonValue, JsonError> {
    let mut parser = Parser::new(input);
    parser.skip_whitespace();
    let value = parser.parse_value(0)?;
    parser.skip_whitespace();
    if !parser.is_eof() {
        return Err(parser.error("unexpected trailing characters after JSON value"));
    }
    Ok(value)
}

struct Parser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    line: usize,
    col: usize,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
            line: 1,
            col: 1,
        }
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn bump_byte(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        if b == b'\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(b)
    }

    fn error(&self, msg: impl Into<String>) -> JsonError {
        JsonError {
            message: msg.into(),
            line: self.line,
            col: self.col,
        }
    }

    fn skip_whitespace(&mut self) {
        while let Some(b) = self.peek() {
            match b {
                b' ' | b'\t' | b'\r' | b'\n' => {
                    self.bump_byte();
                }
                _ => break,
            }
        }
    }

    fn parse_value(&mut self, depth: usize) -> Result<JsonValue, JsonError> {
        if depth > MAX_NESTING_DEPTH {
            return Err(self.error("maximum JSON nesting depth exceeded"));
        }
        self.skip_whitespace();
        let b = self
            .peek()
            .ok_or_else(|| self.error("unexpected end of JSON input"))?;
        match b {
            b'n' => self.parse_literal("null", JsonValue::Null),
            b't' => self.parse_literal("true", JsonValue::Bool(true)),
            b'f' => self.parse_literal("false", JsonValue::Bool(false)),
            b'"' => self.parse_string().map(JsonValue::Str),
            b'[' => self.parse_array(depth + 1),
            b'{' => self.parse_object(depth + 1),
            b'-' | b'0'..=b'9' => self.parse_number(),
            _ => Err(self.error(format!("unexpected character '{}'", b as char))),
        }
    }

    fn parse_literal(&mut self, expected: &str, value: JsonValue) -> Result<JsonValue, JsonError> {
        for expected_byte in expected.bytes() {
            match self.bump_byte() {
                Some(actual) if actual == expected_byte => {}
                _ => return Err(self.error(format!("expected literal '{}'", expected))),
            }
        }
        Ok(value)
    }

    fn parse_string(&mut self) -> Result<String, JsonError> {
        if self.bump_byte() != Some(b'"') {
            return Err(self.error("expected '\"' to start string"));
        }
        let mut out = String::new();
        while !self.is_eof() {
            let b = self.bytes[self.pos];
            match b {
                b'"' => {
                    self.bump_byte();
                    return Ok(out);
                }
                b'\\' => {
                    self.bump_byte();
                    let esc = self
                        .bump_byte()
                        .ok_or_else(|| self.error("unterminated escape sequence"))?;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000C}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let code = self.parse_hex4()?;
                            if (0xD800..=0xDBFF).contains(&code) {
                                // High surrogate must be followed by a low surrogate \uXXXX.
                                if self.peek() != Some(b'\\') {
                                    return Err(self.error("unpaired high UTF-16 surrogate"));
                                }
                                self.bump_byte();
                                if self.bump_byte() != Some(b'u') {
                                    return Err(self.error("expected \\u for low UTF-16 surrogate"));
                                }
                                let low = self.parse_hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&low) {
                                    return Err(self.error("invalid low UTF-16 surrogate"));
                                }
                                let combined = 0x10000
                                    + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                                let ch = char::from_u32(combined)
                                    .ok_or_else(|| self.error("invalid Unicode scalar value"))?;
                                out.push(ch);
                            } else if (0xDC00..=0xDFFF).contains(&code) {
                                return Err(self.error("unexpected low UTF-16 surrogate"));
                            } else {
                                let ch = char::from_u32(code as u32)
                                    .ok_or_else(|| self.error("invalid Unicode escape"))?;
                                out.push(ch);
                            }
                        }
                        other => {
                            return Err(self.error(format!(
                                "invalid escape sequence '\\{}'",
                                other as char
                            )));
                        }
                    }
                }
                0x00..=0x1F => {
                    return Err(self.error("unescaped control character in JSON string"));
                }
                _ => {
                    // Decode full UTF-8 character from the remaining slice.
                    let rest = &self.src[self.pos..];
                    let ch = rest
                        .chars()
                        .next()
                        .ok_or_else(|| self.error("unexpected end of string"))?;
                    out.push(ch);
                    self.pos += ch.len_utf8();
                    self.col += 1;
                }
            }
        }
        Err(self.error("unterminated JSON string"))
    }

    fn parse_hex4(&mut self) -> Result<u16, JsonError> {
        let mut value: u16 = 0;
        for _ in 0..4 {
            let b = self
                .bump_byte()
                .ok_or_else(|| self.error("incomplete \\uXXXX escape"))?;
            let digit = match b {
                b'0'..=b'9' => (b - b'0') as u16,
                b'a'..=b'f' => (b - b'a' + 10) as u16,
                b'A'..=b'F' => (b - b'A' + 10) as u16,
                _ => return Err(self.error("invalid hex digit in \\uXXXX escape")),
            };
            value = (value << 4) | digit;
        }
        Ok(value)
    }

    fn parse_number(&mut self) -> Result<JsonValue, JsonError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.bump_byte();
        }
        match self.peek() {
            Some(b'0') => {
                self.bump_byte();
                if matches!(self.peek(), Some(b'0'..=b'9')) {
                    return Err(self.error("leading zeros are not allowed in JSON numbers"));
                }
            }
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.bump_byte();
                }
            }
            _ => return Err(self.error("expected digit in JSON number")),
        }

        let mut is_float = false;

        if self.peek() == Some(b'.') {
            is_float = true;
            self.bump_byte();
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.error("expected digit after decimal point"));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.bump_byte();
            }
        }

        if matches!(self.peek(), Some(b'e' | b'E')) {
            is_float = true;
            self.bump_byte();
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.bump_byte();
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.error("expected digit in exponent"));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.bump_byte();
            }
        }

        let raw = &self.src[start..self.pos];
        if !is_float {
            if let Ok(int_val) = raw.parse::<i64>() {
                return Ok(JsonValue::Int(int_val));
            }
        }
        let float_val = raw
            .parse::<f64>()
            .map_err(|_| self.error(format!("invalid JSON number '{}'", raw)))?;
        if !float_val.is_finite() {
            return Err(self.error(format!("number '{}' overflows IEEE-754 f64", raw)));
        }
        Ok(JsonValue::Float(float_val))
    }

    fn parse_array(&mut self, depth: usize) -> Result<JsonValue, JsonError> {
        self.bump_byte(); // '['
        self.skip_whitespace();
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.bump_byte();
            return Ok(JsonValue::Array(items));
        }
        loop {
            let value = self.parse_value(depth)?;
            items.push(value);
            self.skip_whitespace();
            match self.peek() {
                Some(b',') => {
                    self.bump_byte();
                }
                Some(b']') => {
                    self.bump_byte();
                    return Ok(JsonValue::Array(items));
                }
                _ => return Err(self.error("expected ',' or ']' in JSON array")),
            }
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<JsonValue, JsonError> {
        self.bump_byte(); // '{'
        self.skip_whitespace();
        let mut entries = Vec::new();
        if self.peek() == Some(b'}') {
            self.bump_byte();
            return Ok(JsonValue::Object(entries));
        }
        loop {
            self.skip_whitespace();
            if self.peek() != Some(b'"') {
                return Err(self.error("expected string key in JSON object"));
            }
            let key = self.parse_string()?;
            self.skip_whitespace();
            if self.bump_byte() != Some(b':') {
                return Err(self.error("expected ':' after object key"));
            }
            let value = self.parse_value(depth)?;
            entries.push((key, value));
            self.skip_whitespace();
            match self.peek() {
                Some(b',') => {
                    self.bump_byte();
                }
                Some(b'}') => {
                    self.bump_byte();
                    return Ok(JsonValue::Object(entries));
                }
                _ => return Err(self.error("expected ',' or '}' in JSON object")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_complex_object_and_escaping() {
        let original = JsonValue::Object(vec![
            ("name".to_string(), JsonValue::Str("Prompt \"Vault\"\nLine 2\t\\path".to_string())),
            ("unicode".to_string(), JsonValue::Str("Привет 🌍 — 日本語".to_string())),
            ("version".to_string(), JsonValue::Int(42)),
            ("negative".to_string(), JsonValue::Int(-1024)),
            ("ratio".to_string(), JsonValue::Float(3.14159)),
            ("active".to_string(), JsonValue::Bool(true)),
            ("archived".to_string(), JsonValue::Bool(false)),
            ("empty".to_string(), JsonValue::Null),
            (
                "tags".to_string(),
                JsonValue::Array(vec![
                    JsonValue::Str("rust".to_string()),
                    JsonValue::Str("ai-2026".to_string()),
                ]),
            ),
        ]);

        let pretty = original.to_json_pretty();
        let parsed = parse(&pretty).expect("pretty JSON should parse cleanly");
        assert_eq!(parsed, original);

        let compact = original.to_json_string();
        let parsed_compact = parse(&compact).expect("compact JSON should parse cleanly");
        assert_eq!(parsed_compact, original);
    }

    #[test]
    fn parses_unicode_escapes_and_surrogate_pairs() {
        let raw = r#"{"smile":"\uD83D\uDE80","cyr":"\u041F\u0440\u0438\u0432\u0435\u0442","ctrl":"\b\f\n\r\t\/"}"#;
        let parsed = parse(raw).expect("valid escapes should parse");
        assert_eq!(parsed.get("smile").and_then(JsonValue::as_str), Some("🚀"));
        assert_eq!(parsed.get("cyr").and_then(JsonValue::as_str), Some("Привет"));
        assert_eq!(
            parsed.get("ctrl").and_then(JsonValue::as_str),
            Some("\u{0008}\u{000C}\n\r\t/")
        );
    }

    #[test]
    fn rejects_invalid_json_inputs() {
        assert!(parse("").is_err());
        assert!(parse("{unquoted: 1}").is_err());
        assert!(parse("[1, 2,]").is_err());
        assert!(parse("0123").is_err());
        assert!(parse("\"raw\nnewline\"").is_err());
        assert!(parse("true false").is_err());
        assert!(parse(r#"{"bad":"\uD800"}"#).is_err());
    }
}
