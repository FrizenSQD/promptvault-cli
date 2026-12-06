# Changelog

All notable changes to `promptvault-cli` will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.0.0] - 2026-12-06

### Added
- **Zero-dependency Rust CLI** built strictly on the Rust 2021 standard library for instant, reproducible builds across Windows, Linux, and macOS.
- **Local JSON vault storage** (`~/.promptvault/vault.json`, configurable via `--vault` or `PROMPTVAULT_PATH`) powered by a built-in RFC 8259 JSON parser and serializer (`src/json.rs`).
- **Curated 2026 starter vault** (`init`) seeded with `code-review`, `system-architect`, and `bug-triage` prompts targeting modern GPT, Claude, and Gemini workflows.
- **Immutable revision versioning** (`add`, `get --version`, `history`, `diff`) with UTC ISO-8601 timestamps, commit notes, model hints, and colored LCS-based unified diffs.
- **Prompt template engine** (`src/template.rs`) supporting `{{variable}}`, `{{variable|default}}`, escaped `\{{` literals, variable discovery, and strict missing-variable errors.
- **Multi-model token estimator** (`src/tokens.rs`) computing character, byte, word, line, and per-family token estimates for GPT, Claude, and Gemini models.
- **Full-text search and export** (`list --format table|json`, `search`, `export --format md|json`, `delete`) with Unicode-safe snippets and Markdown handbook generation.
- **Automated test suite & CI** with 26 unit and end-to-end CLI tests running on Ubuntu and Windows via GitHub Actions.
