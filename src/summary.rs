use std::path::Path;

use serde::Serialize;

use crate::parser::{FailedTest, ParsedLog, TestCounts};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Succeeded,
    Failed,
    Interrupted,
}

#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    pub status: Status,
    pub outcome: String,
    pub action: String,
    pub exit_code: i32,
    pub signal: Option<i32>,
    pub duration_secs: f64,
    pub log_lines: usize,
    pub error_count: usize,
    pub errors: Vec<String>,
    pub warning_count: usize,
    pub warnings: Vec<String>,
    pub tests: TestCounts,
    pub failed_test_count: usize,
    pub failed_tests: Vec<FailedTest>,
    pub hints: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tail: Vec<String>,
    pub log_path: String,
    pub xcresult_path: Option<String>,
}

pub struct SummaryInput<'a> {
    pub parsed: ParsedLog,
    pub action: &'a str,
    pub exit_code: i32,
    pub signal: Option<i32>,
    pub duration_secs: f64,
    pub log_path: &'a Path,
    pub cli_xcresult_path: Option<String>,
}

impl Summary {
    pub fn build(input: SummaryInput<'_>) -> Self {
        let SummaryInput {
            parsed,
            action,
            exit_code,
            signal,
            duration_secs,
            log_path,
            cli_xcresult_path,
        } = input;

        // Round duration to 1 decimal place for consistent JSON and text output
        let duration_secs = (duration_secs * 10.0).round() / 10.0;

        let status = if signal.is_some() {
            Status::Interrupted
        } else if let Some(ref banner) = parsed.banner {
            if banner.succeeded && exit_code == 0 {
                Status::Succeeded
            } else {
                Status::Failed
            }
        } else if exit_code == 0 {
            Status::Succeeded
        } else {
            Status::Failed
        };

        let display_action = parsed
            .banner
            .as_ref()
            .map(|b| b.action.clone())
            .unwrap_or_else(|| action.to_ascii_uppercase());

        let is_test_run = display_action == "TEST"
            || action.eq_ignore_ascii_case("test")
            || action.eq_ignore_ascii_case("test-without-building")
            || parsed.test_counts.any();

        let outcome = format_outcome(
            status,
            &display_action,
            parsed.banner.is_some(),
            is_test_run,
            &parsed.test_counts,
            exit_code,
            duration_secs,
        );

        let xcresult_path = cli_xcresult_path.or(parsed.xcresult_path);
        let tail = if status != Status::Succeeded {
            parsed.tail_lines
        } else {
            Vec::new()
        };

        Summary {
            status,
            outcome,
            action: display_action,
            exit_code,
            signal,
            duration_secs,
            log_lines: parsed.total_lines,
            error_count: parsed.error_count,
            errors: parsed.errors,
            warning_count: parsed.warning_count,
            warnings: parsed.warnings,
            tests: parsed.test_counts,
            failed_test_count: parsed.failed_test_count,
            failed_tests: parsed.failed_tests,
            hints: parsed.hints,
            tail,
            log_path: log_path.display().to_string(),
            xcresult_path,
        }
    }

    pub fn format_text(&self, show_warnings: bool) -> String {
        let mut lines = Vec::new();
        lines.push(self.outcome.clone());

        if self.error_count > 0 {
            lines.push(format!("errors ({}):", self.error_count));
            for err in &self.errors {
                lines.push(format!("  {err}"));
            }
            if self.error_count > self.errors.len() {
                lines.push(format!("  +{} more", self.error_count - self.errors.len()));
            }
        }

        if self.warning_count > 0 {
            if show_warnings {
                lines.push(format!("warnings ({}):", self.warning_count));
                for warn in &self.warnings {
                    lines.push(format!("  {warn}"));
                }
                if self.warning_count > self.warnings.len() {
                    lines.push(format!(
                        "  +{} more",
                        self.warning_count - self.warnings.len()
                    ));
                }
            } else {
                lines.push(format!("warnings: {}", self.warning_count));
            }
        }

        if self.failed_test_count > 0 {
            lines.push(format!("failed tests ({}):", self.failed_test_count));
            for test in &self.failed_tests {
                lines.push(format!("  {}", format_failed_test(test)));
            }
            if self.failed_test_count > self.failed_tests.len() {
                lines.push(format!(
                    "  +{} more",
                    self.failed_test_count - self.failed_tests.len()
                ));
            }
        }

        for hint in &self.hints {
            lines.push(format!("hint: {hint}"));
        }

        if !self.tail.is_empty() {
            lines.push(format!("tail (last {} lines):", self.tail.len()));
            for line in &self.tail {
                lines.push(format!("  {line}"));
            }
        }

        lines.push(format!("log: {}", self.log_path));
        if let Some(ref xcresult) = self.xcresult_path {
            lines.push(format!("xcresult: {xcresult}"));
        }

        lines.join("\n")
    }

    pub fn format_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }
}

fn format_outcome(
    status: Status,
    action: &str,
    has_banner: bool,
    is_test_run: bool,
    counts: &TestCounts,
    exit_code: i32,
    duration_secs: f64,
) -> String {
    match status {
        Status::Interrupted => format!("INTERRUPTED in {duration_secs:.1}s"),
        Status::Succeeded => {
            if is_test_run && counts.any() {
                if counts.skipped > 0 {
                    format!(
                        "TEST SUCCEEDED {} passed ({} skipped) in {duration_secs:.1}s",
                        counts.passed, counts.skipped
                    )
                } else {
                    format!(
                        "TEST SUCCEEDED {} passed in {duration_secs:.1}s",
                        counts.passed
                    )
                }
            } else {
                format!("{action} SUCCEEDED in {duration_secs:.1}s")
            }
        }
        Status::Failed => {
            if !has_banner && !counts.any() {
                format!("FAILED (exit {exit_code}) in {duration_secs:.1}s")
            } else if is_test_run && counts.any() {
                let executed = counts.passed + counts.failed;
                let total = if executed > 0 {
                    executed
                } else {
                    counts.total()
                };
                if counts.skipped > 0 {
                    format!(
                        "TEST FAILED {} of {} failed ({} skipped) in {duration_secs:.1}s",
                        counts.failed, total, counts.skipped
                    )
                } else {
                    format!(
                        "TEST FAILED {} of {} failed in {duration_secs:.1}s",
                        counts.failed, total
                    )
                }
            } else {
                format!("{action} FAILED in {duration_secs:.1}s")
            }
        }
    }
}

fn format_failed_test(test: &FailedTest) -> String {
    match (&test.location, &test.message) {
        (Some(loc), Some(msg)) => format!("{} ({loc}): {msg}", test.id),
        (Some(loc), None) => format!("{} ({loc})", test.id),
        (None, Some(msg)) => format!("{}: {msg}", test.id),
        (None, None) => test.id.clone(),
    }
}
