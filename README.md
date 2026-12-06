# promptvault-cli

[![CI](https://github.com/FrizenSQD/promptvault-cli/actions/workflows/ci.yml/badge.svg)](https://github.com/FrizenSQD/promptvault-cli/actions/workflows/ci.yml)
[![Rust](https://img.shields.io/badge/Rust-2021%20Edition-orange?logo=rust)](https://www.rust-lang.org/)
[![Dependencies](https://img.shields.io/badge/dependencies-0%20external%20crates-brightgreen)](#architecture)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

A fast, zero-dependency cross-platform CLI in Rust for managing, versioning, diffing, estimating tokens for, and rendering AI prompts locally.

## Why PromptVault in 2026?

In 2026, engineering teams treat prompts as first-class production artifacts across coding agents, multi-model pipelines (GPT, Claude, Gemini), incident playbooks, and automated code review workflows. Yet most developers still keep critical prompts scattered across chat histories, sticky notes, and untrackable Markdown snippets.

`promptvault-cli` gives you a single, portable, Git-friendly local vault (`~/.promptvault/vault.json`) with immutable revision history, colored unified diffs, strict template rendering (`{{var}}` and `{{var|default}}`), and multi-model token estimation — compiled into a single tiny binary with **zero external crate dependencies**.

## Features

- **Zero External Dependencies** — Built 100% on the Rust 2021 standard library (`std`) for instant, deterministic builds on Windows, Linux, and macOS.
- **Versioned Prompt Vault** — Every update appends an immutable numbered revision (`v1`, `v2`, ...) with UTC ISO-8601 timestamps, target model hints, and commit notes.
- **Template Rendering Engine** — Supports `{{variable}}`, `{{variable|default}}`, literal brace escaping (`\{{`), variable extraction, and clear failure messages on missing required inputs.
- **Colored Unified Diff** — LCS-based line-by-line unified diff (`diff <slug> <v1> <v2>`) with summary counts and ANSI color output (automatically honoring `--no-color` and `NO_COLOR`).
- **Multi-Model Token Estimator** — Heuristic token estimates for GPT (`o200k_base`), Claude, and Gemini tokenizers alongside character, byte, word, and line metrics.
- **Full-Text Search & Filtering** — Case-insensitive Unicode-safe search across slugs, titles, tags, and bodies with contextual snippets, plus `--tag` filtering and `--format table|json`.
- **Portable Exports** — Export the entire vault to a structured Markdown handbook (`--format md`) or a complete JSON backup (`--format json`).
- **Flexible Vault Location** — Configure via `--vault <path>`, `PROMPTVAULT_PATH`, or default to `~/.promptvault/vault.json`.

## Installation

### From Source (Rust 1.70+)

```bash
git clone https://github.com/FrizenSQD/promptvault-cli.git
cd promptvault-cli
cargo build --release
```

The compiled binary is located at:
- **Linux / macOS:** `target/release/promptvault-cli`
- **Windows:** `target\release\promptvault-cli.exe`

You can also install it directly into Cargo's `bin` directory:

```bash
cargo install --path .
```

### Pre-built Binaries

Download the latest release binary from the [GitHub Releases](https://github.com/FrizenSQD/promptvault-cli/releases) page and place it on your `PATH`.

## Quick Start & Usage

### 1. Initialize a Vault

Seed a new vault with 3 curated 2026 starter prompts (`code-review`, `system-architect`, `bug-triage`):

```bash
promptvault-cli init
```

### 2. List & Inspect Prompts

```bash
# Formatted table view
promptvault-cli list

# Filter by tag or emit JSON for scripting
promptvault-cli list --tag sre
promptvault-cli list --format json

# Inspect metadata, discovered template variables, token counts, and body
promptvault-cli get code-review
promptvault-cli get code-review --version 1 --raw
```

### 3. Add & Version Prompts

Create a new prompt or append a new revision to an existing slug (inline `--body`, from `--file <path>`, or `--file -` for `stdin`):

```bash
promptvault-cli add api-security \
  --title "API Security Threat Review" \
  --tags security,api,backend \
  --model claude-sonnet-4-5 \
  --note "Initial OWASP API Top 10 checklist" \
  --body "Audit the {{service}} REST API ({{auth|JWT}}) for auth bypass and injection risks:\n{{spec}}"

# Append v2 from a file (inherits title, tags, and model unless overridden)
promptvault-cli add api-security \
  --file ./prompts/api-security-v2.txt \
  --note "Added rate-limiting and SSRF checks"
```

### 4. Render Templates

Substitute variables and defaults cleanly to `stdout` (ideal for piping into clipboard tools or LLM CLIs):

```bash
promptvault-cli render code-review \
  --var language="Rust" \
  --var code="pub fn add(a: i32, b: i32) -> i32 { a + b }"
```

If any required variable without a default is omitted, `promptvault-cli` exits non-zero with exact `--var` instructions.

### 5. History, Diff & Search

```bash
# Show all revisions with timestamps, token counts, and notes
promptvault-cli history api-security

# Colored unified diff between v1 and v2
promptvault-cli diff api-security 1 2

# Full-text search across slugs, titles, tags, and bodies
promptvault-cli search OpenTelemetry
```

### 6. Export & Delete

```bash
# Generate a Markdown handbook for your team
promptvault-cli export --format md --output ./PROMPT_HANDBOOK.md

# Create a full JSON backup
promptvault-cli export --format json --output ./vault-backup.json

# Delete a prompt and all of its revisions
promptvault-cli delete api-security
```

### Global Options

| Option / Env Var | Description |
| --- | --- |
| `--vault <path>` | Override the vault JSON path for a single command |
| `PROMPTVAULT_PATH` | Environment variable overriding the default vault path |
| `--no-color` / `NO_COLOR` | Disable ANSI color sequences in terminal output |
| `-h`, `--help` | Show global or subcommand-specific help |
| `-V`, `--version` | Print `promptvault-cli` version |

## Architecture

```text
src/
├── lib.rs       # Public library root exposing core modules
├── main.rs      # CLI argument parser, command dispatcher, ANSI output, help text
├── json.rs      # Custom RFC 8259 JSON parser & pretty/compact serializer (UTF-16 surrogates, escaping)
├── storage.rs   # Vault/Prompt/Revision models, atomic persistence, UTC timestamps, search, MD/JSON export
├── template.rs  # {{var}} & {{var|default}} template tokenizer, variable extractor, strict renderer
├── diff.rs      # LCS-based line-by-line unified diff generator with hunk merging and ANSI coloring
└── tokens.rs    # Multi-model lexical token estimator (GPT, Claude, Gemini) + text metrics
tests/
└── integration_tests.rs  # End-to-end vault & CLI binary tests in isolated temp directories
```

## Running Tests

```bash
# Run all unit and integration tests
cargo test

# Strict compiler warning check
RUSTFLAGS="-D warnings" cargo check --all-targets
```

## License

MIT License — Copyright (c) 2026 Timur Tugarin. See [LICENSE](LICENSE) for details.
