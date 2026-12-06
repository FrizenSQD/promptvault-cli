//! Lightweight prompt template engine supporting `{{variable}}`, `{{variable|default}}`,
//! escaped literal `\{{`, variable extraction, and strict missing-variable detection.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Specification of a template variable discovered in a prompt body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariableSpec {
    pub name: String,
    pub default: Option<String>,
    pub required: bool,
}

/// Output and telemetry returned by [`render`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderResult {
    pub output: String,
    pub resolved_vars: BTreeMap<String, String>,
    pub defaulted_vars: Vec<String>,
    pub unused_vars: Vec<String>,
}

/// Error returned when parsing or rendering a prompt template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateError {
    UnclosedPlaceholder { position: usize },
    InvalidVariableName { raw: String, position: usize },
    MissingVariables(Vec<String>),
}

impl fmt::Display for TemplateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TemplateError::UnclosedPlaceholder { position } => {
                write!(
                    f,
                    "unclosed template placeholder '{{{{' starting at byte offset {}",
                    position
                )
            }
            TemplateError::InvalidVariableName { raw, position } => {
                write!(
                    f,
                    "invalid variable name '{}' at byte offset {} (allowed: ASCII letters, digits, '_', '-', '.')",
                    raw, position
                )
            }
            TemplateError::MissingVariables(missing) => {
                let flags: Vec<String> = missing
                    .iter()
                    .map(|name| format!("--var {}=<value>", name))
                    .collect();
                write!(
                    f,
                    "missing required template variable(s): {}. Pass them using: {}",
                    missing.join(", "),
                    flags.join(" ")
                )
            }
        }
    }
}

impl std::error::Error for TemplateError {}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Literal(String),
    Placeholder {
        name: String,
        default: Option<String>,
    },
}

fn is_valid_var_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

fn tokenize(template: &str) -> Result<Vec<Token>, TemplateError> {
    let mut tokens = Vec::new();
    let bytes = template.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut lit_start = 0;

    while i < len {
        // Support `\{{` to emit a literal `{{` in prompt text (useful for code/Jinja examples).
        if bytes[i] == b'\\' && i + 2 < len && bytes[i + 1] == b'{' && bytes[i + 2] == b'{' {
            if lit_start < i {
                tokens.push(Token::Literal(template[lit_start..i].to_string()));
            }
            tokens.push(Token::Literal("{{".to_string()));
            i += 3;
            lit_start = i;
            continue;
        }

        if bytes[i] == b'{' && i + 1 < len && bytes[i + 1] == b'{' {
            if lit_start < i {
                tokens.push(Token::Literal(template[lit_start..i].to_string()));
            }
            let open_pos = i;
            let content_start = i + 2;
            let rest = &template[content_start..];
            let Some(rel_close) = rest.find("}}") else {
                return Err(TemplateError::UnclosedPlaceholder { position: open_pos });
            };
            let inside = &rest[..rel_close];
            let (raw_name, default_val) = match inside.find('|') {
                Some(pipe_idx) => {
                    let name_part = inside[..pipe_idx].trim();
                    let default_part = inside[pipe_idx + 1..].trim();
                    (name_part, Some(default_part.to_string()))
                }
                None => (inside.trim(), None),
            };

            if !is_valid_var_name(raw_name) {
                return Err(TemplateError::InvalidVariableName {
                    raw: raw_name.to_string(),
                    position: open_pos,
                });
            }

            tokens.push(Token::Placeholder {
                name: raw_name.to_string(),
                default: default_val,
            });

            i = content_start + rel_close + 2;
            lit_start = i;
            continue;
        }

        i += 1;
    }

    if lit_start < len {
        tokens.push(Token::Literal(template[lit_start..].to_string()));
    }

    Ok(tokens)
}

/// Extracts all unique variables from a prompt template in order of first appearance.
pub fn extract_variables(template: &str) -> Result<Vec<VariableSpec>, TemplateError> {
    let tokens = tokenize(template)?;
    let mut specs: Vec<VariableSpec> = Vec::new();
    let mut index_by_name: BTreeMap<String, usize> = BTreeMap::new();

    for token in tokens {
        if let Token::Placeholder { name, default } = token {
            if let Some(&idx) = index_by_name.get(&name) {
                if specs[idx].default.is_none() && default.is_some() {
                    specs[idx].default = default;
                    specs[idx].required = false;
                }
            } else {
                let idx = specs.len();
                let required = default.is_none();
                specs.push(VariableSpec {
                    name: name.clone(),
                    default,
                    required,
                });
                index_by_name.insert(name, idx);
            }
        }
    }

    Ok(specs)
}

/// Renders a prompt template using `vars` and any inline `{{var|default}}` fallbacks.
/// Returns `Err(TemplateError::MissingVariables(_))` if any required variables are absent.
pub fn render(
    template: &str,
    vars: &BTreeMap<String, String>,
) -> Result<RenderResult, TemplateError> {
    let tokens = tokenize(template)?;

    // Build fallback map so if {{foo|bar}} appears anywhere, {{foo}} also knows its default.
    let mut shared_defaults: BTreeMap<String, String> = BTreeMap::new();
    for token in &tokens {
        if let Token::Placeholder {
            name,
            default: Some(def),
        } = token
        {
            shared_defaults
                .entry(name.clone())
                .or_insert_with(|| def.clone());
        }
    }

    let mut missing = Vec::new();
    let mut missing_seen = BTreeSet::new();
    let mut referenced = BTreeSet::new();

    for token in &tokens {
        if let Token::Placeholder { name, default } = token {
            referenced.insert(name.clone());
            let has_value = vars.contains_key(name)
                || default.is_some()
                || shared_defaults.contains_key(name);
            if !has_value && missing_seen.insert(name.clone()) {
                missing.push(name.clone());
            }
        }
    }

    if !missing.is_empty() {
        return Err(TemplateError::MissingVariables(missing));
    }

    let mut output = String::with_capacity(template.len());
    let mut resolved_vars = BTreeMap::new();
    let mut defaulted_set = BTreeSet::new();
    let mut defaulted_vars = Vec::new();

    for token in tokens {
        match token {
            Token::Literal(text) => output.push_str(&text),
            Token::Placeholder { name, default } => {
                if let Some(provided) = vars.get(&name) {
                    output.push_str(provided);
                    resolved_vars.insert(name, provided.clone());
                } else {
                    let chosen = default
                        .or_else(|| shared_defaults.get(&name).cloned())
                        .unwrap_or_default();
                    output.push_str(&chosen);
                    resolved_vars.insert(name.clone(), chosen);
                    if defaulted_set.insert(name.clone()) {
                        defaulted_vars.push(name);
                    }
                }
            }
        }
    }

    let unused_vars = vars
        .keys()
        .filter(|k| !referenced.contains(*k))
        .cloned()
        .collect();

    Ok(RenderResult {
        output,
        resolved_vars,
        defaulted_vars,
        unused_vars,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_variables_and_defaults() {
        let tpl = "Review this {{language|Rust}} code focusing on {{focus|safety}}:\n{{code}}";
        let mut vars = BTreeMap::new();
        vars.insert("code".to_string(), "fn main() {}".to_string());
        vars.insert("focus".to_string(), "memory performance".to_string());

        let result = render(tpl, &vars).expect("render should succeed");
        assert_eq!(
            result.output,
            "Review this Rust code focusing on memory performance:\nfn main() {}"
        );
        assert_eq!(result.defaulted_vars, vec!["language".to_string()]);
        assert!(result.unused_vars.is_empty());
    }

    #[test]
    fn reports_all_missing_required_variables() {
        let tpl = "Service: {{service}}\nOwner: {{owner|platform}}\nIssue: {{symptoms}} ({{service}})";
        let vars = BTreeMap::new();
        let err = render(tpl, &vars).expect_err("should fail on missing vars");
        assert_eq!(
            err,
            TemplateError::MissingVariables(vec!["service".to_string(), "symptoms".to_string()])
        );
        let msg = err.to_string();
        assert!(msg.contains("--var service=<value>"));
        assert!(msg.contains("--var symptoms=<value>"));
    }

    #[test]
    fn extracts_variables_and_handles_escaped_braces() {
        let tpl = r"Template syntax uses \{{literal}} while {{ target | staging }} and {{target}} use {{version}}.";
        let specs = extract_variables(tpl).expect("extraction should succeed");
        assert_eq!(specs.len(), 2);
        assert_eq!(specs[0].name, "target");
        assert_eq!(specs[0].default.as_deref(), Some("staging"));
        assert!(!specs[0].required);
        assert_eq!(specs[1].name, "version");
        assert_eq!(specs[1].default, None);
        assert!(specs[1].required);

        let mut vars = BTreeMap::new();
        vars.insert("version".to_string(), "2.0".to_string());
        vars.insert("extra".to_string(), "unused".to_string());
        let res = render(tpl, &vars).expect("render should succeed");
        assert_eq!(
            res.output,
            "Template syntax uses {{literal}} while staging and staging use 2.0."
        );
        assert_eq!(res.unused_vars, vec!["extra".to_string()]);
    }

    #[test]
    fn detects_malformed_placeholders() {
        assert!(matches!(
            extract_variables("Hello {{world"),
            Err(TemplateError::UnclosedPlaceholder { .. })
        ));
        assert!(matches!(
            extract_variables("Hello {{bad name}}"),
            Err(TemplateError::InvalidVariableName { .. })
        ));
        assert!(matches!(
            extract_variables("Hello {{}}"),
            Err(TemplateError::InvalidVariableName { .. })
        ));
    }
}
