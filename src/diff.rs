//! Line-by-line unified diff engine using Longest Common Subsequence (LCS) with
//! common prefix/suffix trimming and optional ANSI color output.

/// A single edit operation in a line-based diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffOp {
    Equal(String),
    Delete(String),
    Insert(String),
}

/// A contiguous unified diff hunk with 1-based line ranges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffHunk {
    pub old_start: usize,
    pub old_count: usize,
    pub new_start: usize,
    pub new_count: usize,
    pub lines: Vec<DiffOp>,
}

/// Complete unified diff result between two text revisions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnifiedDiff {
    pub from_label: String,
    pub to_label: String,
    pub hunks: Vec<DiffHunk>,
    pub additions: usize,
    pub deletions: usize,
}

impl UnifiedDiff {
    /// Returns `true` when there are no differences between the two inputs.
    pub fn is_empty(&self) -> bool {
        self.hunks.is_empty()
    }

    /// Renders the unified diff as text, optionally using ANSI escape sequences.
    pub fn format(&self, color: bool) -> String {
        if self.is_empty() {
            return String::new();
        }

        let (bold, red, green, cyan, reset) = if color {
            ("\x1b[1m", "\x1b[31m", "\x1b[32m", "\x1b[36m", "\x1b[0m")
        } else {
            ("", "", "", "", "")
        };

        let mut out = String::new();
        out.push_str(&format!("{}--- {}{}\n", bold, self.from_label, reset));
        out.push_str(&format!("{}+++ {}{}\n", bold, self.to_label, reset));

        for hunk in &self.hunks {
            out.push_str(&format!(
                "{}@@ -{},{} +{},{} @@{}\n",
                cyan, hunk.old_start, hunk.old_count, hunk.new_start, hunk.new_count, reset
            ));
            for op in &hunk.lines {
                match op {
                    DiffOp::Equal(line) => {
                        out.push(' ');
                        out.push_str(line);
                        out.push('\n');
                    }
                    DiffOp::Delete(line) => {
                        out.push_str(red);
                        out.push('-');
                        out.push_str(line);
                        out.push_str(reset);
                        out.push('\n');
                    }
                    DiffOp::Insert(line) => {
                        out.push_str(green);
                        out.push('+');
                        out.push_str(line);
                        out.push_str(reset);
                        out.push('\n');
                    }
                }
            }
        }
        out
    }
}

fn split_lines(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    text.lines().map(|l| l.to_string()).collect()
}

/// Computes raw edit script (`Equal`, `Delete`, `Insert`) between two line slices.
fn compute_ops(old_lines: &[String], new_lines: &[String]) -> Vec<DiffOp> {
    let old_len = old_lines.len();
    let new_len = new_lines.len();

    // Trim shared prefix to reduce DP matrix size.
    let mut prefix = 0;
    while prefix < old_len && prefix < new_len && old_lines[prefix] == new_lines[prefix] {
        prefix += 1;
    }

    // Trim shared suffix.
    let mut suffix = 0;
    while suffix < (old_len - prefix)
        && suffix < (new_len - prefix)
        && old_lines[old_len - 1 - suffix] == new_lines[new_len - 1 - suffix]
    {
        suffix += 1;
    }

    let old_mid = &old_lines[prefix..old_len - suffix];
    let new_mid = &new_lines[prefix..new_len - suffix];
    let m = old_mid.len();
    let n = new_mid.len();

    let mut ops = Vec::with_capacity(old_len.max(new_len));

    for line in &old_lines[..prefix] {
        ops.push(DiffOp::Equal(line.clone()));
    }

    if m == 0 {
        for line in new_mid {
            ops.push(DiffOp::Insert(line.clone()));
        }
    } else if n == 0 {
        for line in old_mid {
            ops.push(DiffOp::Delete(line.clone()));
        }
    } else {
        // Classic bottom-up LCS DP table: dp[i][j] = LCS length of old_mid[i..] and new_mid[j..].
        let cols = n + 1;
        let mut dp = vec![0usize; (m + 1) * cols];
        for i in (0..m).rev() {
            for j in (0..n).rev() {
                if old_mid[i] == new_mid[j] {
                    dp[i * cols + j] = dp[(i + 1) * cols + (j + 1)] + 1;
                } else {
                    let down = dp[(i + 1) * cols + j];
                    let right = dp[i * cols + (j + 1)];
                    dp[i * cols + j] = down.max(right);
                }
            }
        }

        let mut i = 0;
        let mut j = 0;
        while i < m && j < n {
            if old_mid[i] == new_mid[j] {
                ops.push(DiffOp::Equal(old_mid[i].clone()));
                i += 1;
                j += 1;
            } else if dp[(i + 1) * cols + j] >= dp[i * cols + (j + 1)] {
                ops.push(DiffOp::Delete(old_mid[i].clone()));
                i += 1;
            } else {
                ops.push(DiffOp::Insert(new_mid[j].clone()));
                j += 1;
            }
        }
        while i < m {
            ops.push(DiffOp::Delete(old_mid[i].clone()));
            i += 1;
        }
        while j < n {
            ops.push(DiffOp::Insert(new_mid[j].clone()));
            j += 1;
        }
    }

    for line in &old_lines[old_len - suffix..] {
        ops.push(DiffOp::Equal(line.clone()));
    }

    ops
}

/// Computes a unified diff with `context_lines` lines of surrounding context per hunk.
pub fn compute_unified_diff(
    old_text: &str,
    new_text: &str,
    from_label: &str,
    to_label: &str,
    context_lines: usize,
) -> UnifiedDiff {
    let old_lines = split_lines(old_text);
    let new_lines = split_lines(new_text);
    let ops = compute_ops(&old_lines, &new_lines);

    let mut additions = 0;
    let mut deletions = 0;
    let mut change_indices = Vec::new();

    for (idx, op) in ops.iter().enumerate() {
        match op {
            DiffOp::Insert(_) => {
                additions += 1;
                change_indices.push(idx);
            }
            DiffOp::Delete(_) => {
                deletions += 1;
                change_indices.push(idx);
            }
            DiffOp::Equal(_) => {}
        }
    }

    if change_indices.is_empty() {
        return UnifiedDiff {
            from_label: from_label.to_string(),
            to_label: to_label.to_string(),
            hunks: Vec::new(),
            additions: 0,
            deletions: 0,
        };
    }

    // Track 1-based line numbers before each op index.
    let mut old_line_at = Vec::with_capacity(ops.len() + 1);
    let mut new_line_at = Vec::with_capacity(ops.len() + 1);
    let mut old_cursor = 1usize;
    let mut new_cursor = 1usize;
    for op in &ops {
        old_line_at.push(old_cursor);
        new_line_at.push(new_cursor);
        match op {
            DiffOp::Equal(_) => {
                old_cursor += 1;
                new_cursor += 1;
            }
            DiffOp::Delete(_) => old_cursor += 1,
            DiffOp::Insert(_) => new_cursor += 1,
        }
    }
    old_line_at.push(old_cursor);
    new_line_at.push(new_cursor);

    // Group nearby changes into merged hunk ranges [start..end).
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for &idx in &change_indices {
        let start = idx.saturating_sub(context_lines);
        let end = (idx + context_lines + 1).min(ops.len());
        if let Some(last) = ranges.last_mut() {
            if start <= last.1 {
                last.1 = last.1.max(end);
                continue;
            }
        }
        ranges.push((start, end));
    }

    let mut hunks = Vec::with_capacity(ranges.len());
    for (start, end) in ranges {
        let slice = &ops[start..end];
        let old_count = slice
            .iter()
            .filter(|op| matches!(op, DiffOp::Equal(_) | DiffOp::Delete(_)))
            .count();
        let new_count = slice
            .iter()
            .filter(|op| matches!(op, DiffOp::Equal(_) | DiffOp::Insert(_)))
            .count();

        let old_start = if old_count == 0 {
            old_line_at[start].saturating_sub(1)
        } else {
            old_line_at[start]
        };
        let new_start = if new_count == 0 {
            new_line_at[start].saturating_sub(1)
        } else {
            new_line_at[start]
        };

        hunks.push(DiffHunk {
            old_start,
            old_count,
            new_start,
            new_count,
            lines: slice.to_vec(),
        });
    }

    UnifiedDiff {
        from_label: from_label.to_string(),
        to_label: to_label.to_string(),
        hunks,
        additions,
        deletions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_inputs_produce_empty_diff() {
        let text = "Line 1\nLine 2\nLine 3";
        let diff = compute_unified_diff(text, text, "v1", "v2", 3);
        assert!(diff.is_empty());
        assert_eq!(diff.additions, 0);
        assert_eq!(diff.deletions, 0);
        assert_eq!(diff.format(false), "");
    }

    #[test]
    fn computes_unified_diff_with_additions_and_deletions() {
        let old = "Role: Engineer\nLanguage: Python\nFocus: readability\nTask: {{code}}";
        let new = "Role: Principal Engineer\nLanguage: Rust\nFocus: readability\nConstraints: zero deps\nTask: {{code}}";

        let diff = compute_unified_diff(old, new, "code-review@v1", "code-review@v2", 2);
        assert!(!diff.is_empty());
        assert_eq!(diff.deletions, 2);
        assert_eq!(diff.additions, 3);

        let plain = diff.format(false);
        assert!(plain.contains("--- code-review@v1"));
        assert!(plain.contains("+++ code-review@v2"));
        assert!(plain.contains("-Role: Engineer"));
        assert!(plain.contains("+Role: Principal Engineer"));
        assert!(plain.contains("+Constraints: zero deps"));
        assert!(plain.contains(" Focus: readability"));

        let colored = diff.format(true);
        assert!(colored.contains("\x1b[31m-Role: Engineer\x1b[0m"));
        assert!(colored.contains("\x1b[32m+Role: Principal Engineer\x1b[0m"));
    }

    #[test]
    fn splits_distant_changes_into_multiple_hunks() {
        let old = (1..=12)
            .map(|n| format!("line {}", n))
            .collect::<Vec<_>>()
            .join("\n");
        let new = (1..=12)
            .map(|n| {
                if n == 2 {
                    "line 2 edited".to_string()
                } else if n == 11 {
                    "line 11 edited".to_string()
                } else {
                    format!("line {}", n)
                }
            })
            .collect::<Vec<_>>()
            .join("\n");

        let diff = compute_unified_diff(&old, &new, "v1", "v2", 1);
        assert_eq!(diff.hunks.len(), 2);
        assert_eq!(diff.additions, 2);
        assert_eq!(diff.deletions, 2);
    }
}
