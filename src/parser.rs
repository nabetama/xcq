use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

pub const MAX_DIAGNOSTICS: usize = 20;
pub const MAX_FAILED_TESTS: usize = 20;
const MAX_DEDUP_SET: usize = 10_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FailedTest {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct TestCounts {
    pub passed: usize,
    pub failed: usize,
    pub skipped: usize,
}

impl TestCounts {
    pub fn total(&self) -> usize {
        self.passed + self.failed + self.skipped
    }

    pub fn any(&self) -> bool {
        self.total() > 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultBanner {
    pub action: String,
    pub succeeded: bool,
}

#[derive(Debug, Clone)]
pub struct ParsedLog {
    pub banner: Option<ResultBanner>,
    pub errors: Vec<String>,
    pub error_count: usize,
    pub warnings: Vec<String>,
    pub warning_count: usize,
    pub failed_tests: Vec<FailedTest>,
    pub failed_test_count: usize,
    pub test_counts: TestCounts,
    pub hints: Vec<String>,
    pub xcresult_path: Option<String>,
    pub tail_lines: Vec<String>,
    pub total_lines: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum HintKind {
    TestCrash,
    TestHostDied,
    DeviceBusy,
    CodeSigning,
    SimulatorBoot,
    DestinationNotFound,
}

impl HintKind {
    fn message(self) -> &'static str {
        match self {
            HintKind::TestCrash => {
                "test process crashed — inspect the log or crash report for the failing test"
            }
            HintKind::TestHostDied => {
                "test host exited unexpectedly — check for startup crashes or missing dynamic libraries"
            }
            HintKind::DeviceBusy => {
                "device or simulator is busy (preflight checks) — wait a moment or reboot the target device and retry"
            }
            HintKind::CodeSigning => {
                "code signing failed — check your development team, signing certificate, and provisioning profile"
            }
            HintKind::SimulatorBoot => {
                "simulator failed to boot — try 'xcrun simctl shutdown all' and retry"
            }
            HintKind::DestinationNotFound => {
                "no matching destination found — run 'xcodebuild -showdestinations' or 'xcrun simctl list devices'"
            }
        }
    }
}

struct PendingIssue {
    location: Option<String>,
    messages: Vec<String>,
}

pub struct LogParser {
    banner: Option<ResultBanner>,
    errors: Vec<String>,
    seen_errors: HashSet<String>,
    error_count: usize,
    warnings: Vec<String>,
    seen_warnings: HashSet<String>,
    warning_count: usize,

    // Individual test counts from XCTest and Swift Testing
    xctest_counts: TestCounts,
    swift_testing_counts: TestCounts,
    // Fallback counts from summary lines if individual test case lines were omitted
    xctest_fallback_total: usize,
    xctest_fallback_failed: usize,
    swift_testing_fallback_total: usize,
    swift_testing_fallback_failed: usize,

    // Pending assertions/issues keyed by test id/name until the test result line arrives
    pending_issues: HashMap<String, PendingIssue>,
    pending_order: Vec<String>,
    failed_tests: Vec<FailedTest>,
    failed_test_count: usize,

    hints: Vec<String>,
    seen_hints: HashSet<HintKind>,

    xcresult_path: Option<String>,
    tail_limit: usize,
    tail_buf: VecDeque<String>,
    total_lines: usize,
}

// Pre-compiled regular expressions
static ANSI_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\x1b\[[0-9;]*[A-Za-z]").expect("valid regex"));

static BANNER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\*\*\s+([A-Z][A-Z0-9 _-]*?)\s+(SUCCEEDED|FAILED)\s+\*\*$").expect("valid regex")
});

// XCTest patterns
static XCTEST_ASSERT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(.+?):(\d+): error: (-\[[^\]]+\]|\+\[[^\]]+\]|[A-Za-z_][A-Za-z0-9_.]*\.[A-Za-z_][A-Za-z0-9_]*) : (.+)$",
    )
    .expect("valid regex")
});

static XCTEST_CASE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"Test Case '([^']+)' (passed|failed|skipped)(?: \([\d.]+ seconds\))?\.?")
        .expect("valid regex")
});

static XCTEST_EXECUTED_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"Executed (\d+) tests?, with (\d+) failures? \(\d+ unexpected\) in")
        .expect("valid regex")
});

// Swift Testing patterns
static SWIFT_TESTING_ISSUE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"^[✘✗×◇]\s+Test\s+"([^"]+)"(?:\s+\([^)]*\))?\s+recorded an issue at\s+([^:]+:\d+(?::\d+)?):\s*(.+)$"#,
    )
    .expect("valid regex")
});

static SWIFT_TESTING_FAILED_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"^[✘✗×]\s+Test\s+"([^"]+)"(?:\s+\([^)]*\))?\s+failed after\s+[\d.]+\s+seconds?(?:\s+with\s+\d+\s+issues?)?\.?$"#,
    )
    .expect("valid regex")
});

static SWIFT_TESTING_PASSED_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"^[✔✓]\s+Test\s+"([^"]+)"(?:\s+\([^)]*\))?\s+passed after\s+[\d.]+\s+seconds?\.?$"#,
    )
    .expect("valid regex")
});

static SWIFT_TESTING_SKIPPED_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"^[◇⊘]\s+Test\s+"([^"]+)"(?:\s+\([^)]*\))?\s+skipped\b"#).expect("valid regex")
});

static SWIFT_TESTING_RUN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^[✔✓✘✗×]\s+Test run with (\d+) tests?(?:\s+in \d+ suites?)?\s+(passed|failed) after\s+[\d.]+\s+seconds?(?:\s+with\s+(\d+)\s+issues?)?\.?$",
    )
    .expect("valid regex")
});

// Diagnostics patterns
static LOCATED_ERROR_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^.+?:\d+(?::\d+)?: error: .+$").expect("valid regex"));

static TOOL_ERROR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:error:|xcodebuild: error:|clang(?:\+\+)?: error:|swiftc?: error:|Code Signing Error:|ld: (?:error:|symbol\(s\) not found|library not found|framework not found|file not found|undefined symbols)|Undefined symbols for architecture |[A-Za-z0-9_./-]+: error: )",
    )
    .expect("valid regex")
});

static LOCATED_WARNING_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^.+?:\d+(?::\d+)?: warning: .+$").expect("valid regex"));

static TOOL_WARNING_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:warning:|[A-Za-z0-9_./-]+: warning: )").expect("valid regex")
});

// Hint patterns
static HINT_CRASH_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|\s)Crash:|Restarting after unexpected exit, crash, or test timeout")
        .expect("valid regex")
});

static HINT_HOST_DIED_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"Test host .* died|The test runner exited with code|Early unexpected exit")
        .expect("valid regex")
});

static HINT_BUSY_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"Busy \(preflight checks\)|Device is busy").expect("valid regex"));

static HINT_SIGNING_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"requires a development team|No signing certificate|No profiles for .* were found|Provisioning profile .* doesn't|Code Signing Error:",
    )
    .expect("valid regex")
});

static HINT_SIM_BOOT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"Unable to boot the Simulator|Failed to boot").expect("valid regex")
});

static HINT_DEST_NOT_FOUND_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"Unable to find a destination matching").expect("valid regex"));

static XCRESULT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"([^\s'"]+\.xcresult)\b"#).expect("valid regex"));

impl LogParser {
    pub fn new(tail_limit: usize) -> Self {
        Self {
            banner: None,
            errors: Vec::new(),
            seen_errors: HashSet::new(),
            error_count: 0,
            warnings: Vec::new(),
            seen_warnings: HashSet::new(),
            warning_count: 0,
            xctest_counts: TestCounts::default(),
            swift_testing_counts: TestCounts::default(),
            xctest_fallback_total: 0,
            xctest_fallback_failed: 0,
            swift_testing_fallback_total: 0,
            swift_testing_fallback_failed: 0,
            pending_issues: HashMap::new(),
            pending_order: Vec::new(),
            failed_tests: Vec::new(),
            failed_test_count: 0,
            hints: Vec::new(),
            seen_hints: HashSet::new(),
            xcresult_path: None,
            tail_limit,
            tail_buf: VecDeque::with_capacity(tail_limit.min(1024)),
            total_lines: 0,
        }
    }

    /// Process a single line from xcodebuild output (without trailing newline).
    pub fn feed_line(&mut self, raw_line: &str) {
        self.total_lines += 1;

        let line = raw_line.trim_end_matches(['\r', '\n']);
        if self.tail_limit > 0 {
            if self.tail_buf.len() == self.tail_limit {
                self.tail_buf.pop_front();
            }
            self.tail_buf.push_back(line.to_string());
        }

        let cleaned = if line.contains('\x1b') {
            ANSI_RE.replace_all(line, "")
        } else {
            std::borrow::Cow::Borrowed(line)
        };
        let trimmed = cleaned.trim();
        if trimmed.is_empty() {
            return;
        }

        // Check for .xcresult path anywhere in the line
        if trimmed.contains(".xcresult")
            && let Some(cap) = XCRESULT_RE.captures(trimmed)
        {
            self.xcresult_path = Some(cap[1].to_string());
        }

        // Always inspect for hints (e.g., signing error lines are also errors)
        self.check_hints(trimmed);

        // 1. Result banner
        if trimmed.starts_with("** ")
            && trimmed.ends_with(" **")
            && let Some(cap) = BANNER_RE.captures(trimmed)
        {
            self.banner = Some(ResultBanner {
                action: cap[1].trim().to_string(),
                succeeded: &cap[2] == "SUCCEEDED",
            });
            return;
        }

        // 2. XCTest assertion line (must run BEFORE compile error check to avoid double-counting)
        if trimmed.contains(": error: ")
            && let Some(cap) = XCTEST_ASSERT_RE.captures(trimmed)
        {
            let location = format!("{}:{}", &cap[1], &cap[2]);
            let test_id = cap[3].to_string();
            let message = cap[4].trim().to_string();
            self.record_pending_issue(test_id, Some(location), message);
            return;
        }

        // 3. XCTest Test Case line
        if trimmed.contains("Test Case '")
            && let Some(cap) = XCTEST_CASE_RE.captures(trimmed)
        {
            let test_id = cap[1].to_string();
            match &cap[2] {
                "passed" => {
                    self.xctest_counts.passed += 1;
                    self.pending_issues.remove(&test_id);
                }
                "skipped" => {
                    self.xctest_counts.skipped += 1;
                    self.pending_issues.remove(&test_id);
                }
                "failed" => {
                    self.xctest_counts.failed += 1;
                    self.finalize_failed_test(test_id);
                }
                _ => {}
            }
            return;
        }

        // 4. XCTest summary fallback line
        if trimmed.contains("Executed ")
            && trimmed.contains("failures")
            && let Some(cap) = XCTEST_EXECUTED_RE.captures(trimmed)
        {
            if let (Ok(total), Ok(failed)) = (cap[1].parse::<usize>(), cap[2].parse::<usize>())
                && total >= self.xctest_fallback_total
            {
                self.xctest_fallback_total = total;
                self.xctest_fallback_failed = failed;
            }
            return;
        }

        // 5. Swift Testing lines
        if trimmed.starts_with(['✘', '✗', '×', '✔', '✓', '◇', '⊘']) {
            if let Some(cap) = SWIFT_TESTING_ISSUE_RE.captures(trimmed) {
                let test_name = cap[1].to_string();
                let location = cap[2].to_string();
                let message = cap[3].trim().to_string();
                self.record_pending_issue(test_name, Some(location), message);
                return;
            }
            if let Some(cap) = SWIFT_TESTING_FAILED_RE.captures(trimmed) {
                self.swift_testing_counts.failed += 1;
                self.finalize_failed_test(cap[1].to_string());
                return;
            }
            if SWIFT_TESTING_PASSED_RE.is_match(trimmed) {
                self.swift_testing_counts.passed += 1;
                return;
            }
            if SWIFT_TESTING_SKIPPED_RE.is_match(trimmed) {
                self.swift_testing_counts.skipped += 1;
                return;
            }
            if let Some(cap) = SWIFT_TESTING_RUN_RE.captures(trimmed) {
                if let Ok(total) = cap[1].parse::<usize>() {
                    self.swift_testing_fallback_total += total;
                    if &cap[2] == "failed" {
                        let issues = cap
                            .get(3)
                            .and_then(|m| m.as_str().parse::<usize>().ok())
                            .unwrap_or(1);
                        self.swift_testing_fallback_failed += issues.min(total);
                    }
                }
                return;
            }
        }

        // 6. Compile / linker / xcodebuild errors
        if (trimmed.contains("error:")
            || trimmed.starts_with("Code Signing Error:")
            || trimmed.starts_with("ld: ")
            || trimmed.starts_with("Undefined symbols for architecture "))
            && !trimmed.starts_with("ld: warning:")
            && (LOCATED_ERROR_RE.is_match(trimmed) || TOOL_ERROR_RE.is_match(trimmed))
        {
            self.record_error(trimmed);
            return;
        }

        // 7. Warnings
        if trimmed.contains("warning:")
            && (LOCATED_WARNING_RE.is_match(trimmed) || TOOL_WARNING_RE.is_match(trimmed))
        {
            self.record_warning(trimmed);
        }
    }

    fn record_error(&mut self, line: &str) {
        if self.seen_errors.contains(line) {
            return;
        }
        if self.seen_errors.len() < MAX_DEDUP_SET {
            self.seen_errors.insert(line.to_string());
        }
        self.error_count += 1;
        if self.errors.len() < MAX_DIAGNOSTICS {
            self.errors.push(line.to_string());
        }
    }

    fn record_warning(&mut self, line: &str) {
        if self.seen_warnings.contains(line) {
            return;
        }
        if self.seen_warnings.len() < MAX_DEDUP_SET {
            self.seen_warnings.insert(line.to_string());
        }
        self.warning_count += 1;
        if self.warnings.len() < MAX_DIAGNOSTICS {
            self.warnings.push(line.to_string());
        }
    }

    fn record_pending_issue(&mut self, test_id: String, location: Option<String>, message: String) {
        let entry = self
            .pending_issues
            .entry(test_id.clone())
            .or_insert_with(|| {
                self.pending_order.push(test_id);
                PendingIssue {
                    location: None,
                    messages: Vec::new(),
                }
            });
        if entry.location.is_none() {
            entry.location = location;
        }
        if !entry.messages.contains(&message) && entry.messages.len() < 3 {
            entry.messages.push(message);
        }
    }

    fn finalize_failed_test(&mut self, test_id: String) {
        self.failed_test_count += 1;
        let pending = self.pending_issues.remove(&test_id);
        if self.failed_tests.len() < MAX_FAILED_TESTS {
            let (location, message) = match pending {
                Some(p) => (
                    p.location,
                    if p.messages.is_empty() {
                        None
                    } else {
                        Some(p.messages.join("; "))
                    },
                ),
                None => (None, None),
            };
            self.failed_tests.push(FailedTest {
                id: test_id,
                location,
                message,
            });
        }
    }

    fn check_hints(&mut self, line: &str) {
        if !self.seen_hints.contains(&HintKind::TestCrash) && HINT_CRASH_RE.is_match(line) {
            self.add_hint(HintKind::TestCrash);
        }
        if !self.seen_hints.contains(&HintKind::TestHostDied) && HINT_HOST_DIED_RE.is_match(line) {
            self.add_hint(HintKind::TestHostDied);
        }
        if !self.seen_hints.contains(&HintKind::DeviceBusy) && HINT_BUSY_RE.is_match(line) {
            self.add_hint(HintKind::DeviceBusy);
        }
        if !self.seen_hints.contains(&HintKind::CodeSigning) && HINT_SIGNING_RE.is_match(line) {
            self.add_hint(HintKind::CodeSigning);
        }
        if !self.seen_hints.contains(&HintKind::SimulatorBoot) && HINT_SIM_BOOT_RE.is_match(line) {
            self.add_hint(HintKind::SimulatorBoot);
        }
        if !self.seen_hints.contains(&HintKind::DestinationNotFound)
            && HINT_DEST_NOT_FOUND_RE.is_match(line)
        {
            self.add_hint(HintKind::DestinationNotFound);
        }
    }

    fn add_hint(&mut self, kind: HintKind) {
        if self.seen_hints.insert(kind) {
            self.hints.push(kind.message().to_string());
        }
    }

    /// Finalize parsing and return the aggregated summary data.
    pub fn finish(mut self) -> ParsedLog {
        // Flush any tests that recorded an assertion/issue before crashing without a final line
        let remaining_order = std::mem::take(&mut self.pending_order);
        for test_id in remaining_order {
            if self.pending_issues.contains_key(&test_id) {
                self.finalize_failed_test(test_id);
            }
        }

        // Combine XCTest and Swift Testing counts (using fallback only if individual lines were absent)
        let xctest = if self.xctest_counts.any() {
            self.xctest_counts
        } else if self.xctest_fallback_total > 0 {
            TestCounts {
                passed: self
                    .xctest_fallback_total
                    .saturating_sub(self.xctest_fallback_failed),
                failed: self.xctest_fallback_failed,
                skipped: 0,
            }
        } else {
            TestCounts::default()
        };

        let swift_testing = if self.swift_testing_counts.any() {
            self.swift_testing_counts
        } else if self.swift_testing_fallback_total > 0 {
            TestCounts {
                passed: self
                    .swift_testing_fallback_total
                    .saturating_sub(self.swift_testing_fallback_failed),
                failed: self.swift_testing_fallback_failed,
                skipped: 0,
            }
        } else {
            TestCounts::default()
        };

        let test_counts = TestCounts {
            passed: xctest.passed + swift_testing.passed,
            failed: xctest.failed + swift_testing.failed,
            skipped: xctest.skipped + swift_testing.skipped,
        };

        ParsedLog {
            banner: self.banner,
            errors: self.errors,
            error_count: self.error_count,
            warnings: self.warnings,
            warning_count: self.warning_count,
            failed_tests: self.failed_tests,
            failed_test_count: self.failed_test_count,
            test_counts,
            hints: self.hints,
            xcresult_path: self.xcresult_path,
            tail_lines: self.tail_buf.into_iter().collect(),
            total_lines: self.total_lines,
        }
    }
}
