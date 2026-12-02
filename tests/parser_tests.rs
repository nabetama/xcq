use std::ffi::OsString;
use std::path::{Path, PathBuf};

use xcq::cli::{Cli, extract_action, extract_result_bundle_path, resolve_log_dir_with_env};
use xcq::log_file::create_log_file_with_timestamp;
use xcq::parser::{LogParser, MAX_DIAGNOSTICS};
use xcq::summary::{Status, Summary, SummaryInput};

fn parse_fixture(name: &str, tail_limit: usize) -> xcq::parser::ParsedLog {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    let content = std::fs::read_to_string(&path).expect("fixture should exist");
    let mut parser = LogParser::new(tail_limit);
    for line in content.lines() {
        parser.feed_line(line);
    }
    parser.finish()
}

#[test]
fn build_success_fixture() {
    let parsed = parse_fixture("build_success.log", 5);
    assert_eq!(parsed.error_count, 0);
    // Duplicate warning is deduplicated: 3 lines -> 2 unique warnings
    assert_eq!(parsed.warning_count, 2);
    assert_eq!(parsed.warnings.len(), 2);

    let summary = Summary::build(SummaryInput {
        parsed,
        action: "build",
        exit_code: 0,
        signal: None,
        duration_secs: 42.34,
        log_path: Path::new("/tmp/xcq/20261202-101500-build.log"),
        cli_xcresult_path: None,
    });

    assert_eq!(summary.status, Status::Succeeded);
    assert_eq!(summary.outcome, "BUILD SUCCEEDED in 42.3s");
    // Tail is omitted on success even when tail_limit > 0
    assert!(summary.tail.is_empty());

    let text = summary.format_text(false);
    assert!(text.contains("BUILD SUCCEEDED in 42.3s"));
    assert!(text.contains("warnings: 2"));
    assert!(!text.contains("AppDelegate.swift"));
    assert!(text.contains("log: /tmp/xcq/20261202-101500-build.log"));

    let text_with_warnings = summary.format_text(true);
    assert!(text_with_warnings.contains("warnings (2):"));
    assert!(text_with_warnings.contains("AppDelegate.swift:18:13: warning:"));
}

#[test]
fn compile_errors_dedup_and_cap() {
    let parsed = parse_fixture("compile_errors.log", 3);
    // 22 unique located errors (alpha01..alpha22, with alpha01 duplicated once)
    // + Undefined symbols + ld: symbol(s) not found + clang: error: = 25 unique errors
    assert_eq!(parsed.error_count, 25);
    assert_eq!(parsed.errors.len(), MAX_DIAGNOSTICS);

    let summary = Summary::build(SummaryInput {
        parsed,
        action: "build",
        exit_code: 65,
        signal: None,
        duration_secs: 12.1,
        log_path: Path::new("/tmp/xcq/build.log"),
        cli_xcresult_path: None,
    });

    assert_eq!(summary.status, Status::Failed);
    assert_eq!(summary.outcome, "BUILD FAILED in 12.1s");
    assert_eq!(summary.tail.len(), 3);

    let text = summary.format_text(false);
    assert!(text.contains("errors (25):"));
    assert!(text.contains("+5 more"));
    assert!(text.contains("tail (last 3 lines):"));
}

#[test]
fn xctest_failure_does_not_double_count_compile_errors() {
    let parsed = parse_fixture("xctest_failure.log", 0);
    assert_eq!(
        parsed.error_count, 0,
        "XCTest assertions must not be compile errors"
    );
    assert_eq!(parsed.test_counts.passed, 1);
    assert_eq!(parsed.test_counts.failed, 2);
    assert_eq!(parsed.test_counts.skipped, 1);
    assert_eq!(parsed.failed_test_count, 2);
    assert_eq!(parsed.failed_tests[0].id, "-[FooTests testBar]");
    assert_eq!(
        parsed.failed_tests[0].location.as_deref(),
        Some("/tmp/work/MyApp/Tests/FooTests.swift:42")
    );
    assert_eq!(
        parsed.failed_tests[0].message.as_deref(),
        Some("XCTAssertEqual failed: (\"1\") is not equal to (\"2\")")
    );
    assert_eq!(
        parsed.xcresult_path.as_deref(),
        Some("/tmp/work/DerivedData/Logs/Test/Test-MyApp-2026.12.02.xcresult")
    );

    let summary = Summary::build(SummaryInput {
        parsed,
        action: "test",
        exit_code: 65,
        signal: None,
        duration_secs: 58.4,
        log_path: Path::new("/tmp/xcq/test.log"),
        cli_xcresult_path: None,
    });

    assert_eq!(
        summary.outcome,
        "TEST FAILED 2 of 3 failed (1 skipped) in 58.4s"
    );
    let text = summary.format_text(false);
    assert!(text.contains("failed tests (2):"));
    assert!(text.contains(
        "-[FooTests testBar] (/tmp/work/MyApp/Tests/FooTests.swift:42): XCTAssertEqual failed"
    ));
    assert!(
        text.contains("xcresult: /tmp/work/DerivedData/Logs/Test/Test-MyApp-2026.12.02.xcresult")
    );
}

#[test]
fn swift_testing_failure_fixture() {
    let parsed = parse_fixture("swift_testing_failure.log", 0);
    assert_eq!(parsed.error_count, 0);
    assert_eq!(parsed.test_counts.passed, 1);
    assert_eq!(parsed.test_counts.failed, 1);
    assert_eq!(parsed.test_counts.skipped, 1);
    assert_eq!(parsed.failed_test_count, 1);
    assert_eq!(parsed.failed_tests[0].id, "adds numbers");
    assert_eq!(
        parsed.failed_tests[0].location.as_deref(),
        Some("CalcTests.swift:12:5")
    );
    assert_eq!(
        parsed.failed_tests[0].message.as_deref(),
        Some("Expectation failed: (a + b) == 5")
    );

    let summary = Summary::build(SummaryInput {
        parsed,
        action: "test",
        exit_code: 65,
        signal: None,
        duration_secs: 3.2,
        log_path: Path::new("/tmp/xcq/test.log"),
        cli_xcresult_path: None,
    });

    assert_eq!(
        summary.outcome,
        "TEST FAILED 1 of 2 failed (1 skipped) in 3.2s"
    );
}

#[test]
fn mixed_xctest_and_swift_testing_counts_combined() {
    let parsed = parse_fixture("mixed_tests.log", 0);
    assert_eq!(parsed.error_count, 0);
    assert_eq!(parsed.test_counts.passed, 2);
    assert_eq!(parsed.test_counts.failed, 2);
    assert_eq!(parsed.test_counts.skipped, 1);
    assert_eq!(parsed.failed_test_count, 2);
    assert_eq!(parsed.failed_tests[0].id, "-[LegacyTests testBroken]");
    assert_eq!(parsed.failed_tests[1].id, "modern fails");
}

#[test]
fn crash_and_test_host_died_hints() {
    let parsed = parse_fixture("crash_and_host_died.log", 0);
    assert!(
        parsed
            .hints
            .iter()
            .any(|h| h.contains("test process crashed")),
        "expected crash hint, got {:?}",
        parsed.hints
    );
    assert!(
        parsed
            .hints
            .iter()
            .any(|h| h.contains("test host exited unexpectedly")),
        "expected test host died hint, got {:?}",
        parsed.hints
    );
}

#[test]
fn signing_error_fixture() {
    let parsed = parse_fixture("signing_error.log", 0);
    assert_eq!(parsed.error_count, 3);
    assert_eq!(parsed.hints.len(), 1);
    assert!(parsed.hints[0].contains("code signing failed"));

    let summary = Summary::build(SummaryInput {
        parsed,
        action: "archive",
        exit_code: 65,
        signal: None,
        duration_secs: 4.5,
        log_path: Path::new("/tmp/xcq/archive.log"),
        cli_xcresult_path: None,
    });

    assert_eq!(summary.outcome, "ARCHIVE FAILED in 4.5s");
    let text = summary.format_text(false);
    assert!(text.contains("hint: code signing failed"));
}

#[test]
fn simulator_boot_destination_and_busy_hints() {
    let parsed = parse_fixture("simulator_and_busy.log", 0);
    assert_eq!(parsed.hints.len(), 3);
    assert!(
        parsed
            .hints
            .iter()
            .any(|h| h.contains("no matching destination"))
    );
    assert!(
        parsed
            .hints
            .iter()
            .any(|h| h.contains("simulator failed to boot"))
    );
    assert!(
        parsed
            .hints
            .iter()
            .any(|h| h.contains("busy (preflight checks)"))
    );
    assert_eq!(
        parsed.xcresult_path.as_deref(),
        Some("/tmp/work/Logs/SimFail.xcresult")
    );
}

#[test]
fn test_success_with_skipped_fixture() {
    let parsed = parse_fixture("test_success_skipped.log", 0);
    let summary = Summary::build(SummaryInput {
        parsed,
        action: "test",
        exit_code: 0,
        signal: None,
        duration_secs: 61.0,
        log_path: Path::new("/tmp/xcq/test.log"),
        cli_xcresult_path: None,
    });
    assert_eq!(
        summary.outcome,
        "TEST SUCCEEDED 2 passed (1 skipped) in 61.0s"
    );
    assert_eq!(
        summary.xcresult_path.as_deref(),
        Some("/tmp/work/DerivedData/Logs/Test/Pass.xcresult")
    );
}

#[test]
fn no_banner_fallback_outcomes_and_json_schema() {
    let parser = LogParser::new(0);
    let summary_fail = Summary::build(SummaryInput {
        parsed: parser.finish(),
        action: "build",
        exit_code: 65,
        signal: None,
        duration_secs: 1.5,
        log_path: Path::new("/tmp/xcq/fail.log"),
        cli_xcresult_path: Some("/tmp/out.xcresult".to_string()),
    });
    assert_eq!(summary_fail.outcome, "FAILED (exit 65) in 1.5s");
    let json_str = summary_fail.format_json().expect("json serialization");
    let value: serde_json::Value = serde_json::from_str(&json_str).expect("valid json");
    assert_eq!(value["status"], "failed");
    assert_eq!(value["exit_code"], 65);
    assert_eq!(value["xcresult_path"], "/tmp/out.xcresult");

    let parser2 = LogParser::new(0);
    let summary_int = Summary::build(SummaryInput {
        parsed: parser2.finish(),
        action: "build",
        exit_code: 130,
        signal: Some(2),
        duration_secs: 2.0,
        log_path: Path::new("/tmp/xcq/int.log"),
        cli_xcresult_path: None,
    });
    assert_eq!(summary_int.status, Status::Interrupted);
    assert_eq!(summary_int.outcome, "INTERRUPTED in 2.0s");
}

#[test]
fn cli_parsing_and_helpers() {
    // Leading xcodebuild single-hyphen flags do not conflict with xcq options
    let cli = Cli::try_parse_from_raw([
        "xcq",
        "--json",
        "--tail",
        "10",
        "-project",
        "MyApp.xcodeproj",
        "-scheme",
        "test",
        "build",
        "CODE_SIGNING_ALLOWED=NO",
    ])
    .expect("should parse");
    assert!(cli.json);
    assert_eq!(cli.tail, 10);
    assert_eq!(
        cli.xcodebuild_args,
        vec![
            "-project",
            "MyApp.xcodeproj",
            "-scheme",
            "test",
            "build",
            "CODE_SIGNING_ALLOWED=NO"
        ]
    );
    assert_eq!(extract_action(&cli.xcodebuild_args), "build");

    // Explicit `--` separator
    let cli2 = Cli::try_parse_from_raw(["xcq", "--warnings", "--", "--version"]).expect("parse");
    assert!(cli2.warnings);
    assert_eq!(cli2.xcodebuild_args, vec!["--version"]);

    // Multiple actions -> last one wins; `-scheme test` does not count as `test` action
    assert_eq!(
        extract_action(&[
            "-scheme".into(),
            "test".into(),
            "clean".into(),
            "archive".into()
        ]),
        "archive"
    );
    assert_eq!(extract_action(&["-scheme".into(), "test".into()]), "build");

    // `-resultBundlePath` extraction
    assert_eq!(
        extract_result_bundle_path(&["-resultBundlePath".into(), "/tmp/a.xcresult".into()]),
        Some("/tmp/a.xcresult".to_string())
    );
    assert_eq!(
        extract_result_bundle_path(&["-resultBundlePath=/tmp/b.xcresult".into()]),
        Some("/tmp/b.xcresult".to_string())
    );

    // Log dir priority: --log-dir > XCQ_LOG_DIR > TMPDIR/xcq > /tmp/xcq
    assert_eq!(
        resolve_log_dir_with_env(
            Some(Path::new("/cli")),
            Some(OsString::from("/env")),
            Some(OsString::from("/tmpbase"))
        ),
        PathBuf::from("/cli")
    );
    assert_eq!(
        resolve_log_dir_with_env(
            None,
            Some(OsString::from("/env")),
            Some(OsString::from("/tmpbase"))
        ),
        PathBuf::from("/env")
    );
    assert_eq!(
        resolve_log_dir_with_env(None, None, Some(OsString::from("/tmpbase"))),
        PathBuf::from("/tmpbase/xcq")
    );
    assert_eq!(
        resolve_log_dir_with_env(None, None, None),
        PathBuf::from("/tmp/xcq")
    );
}

#[test]
fn log_file_never_overwrites_in_same_second() {
    let dir = std::env::temp_dir().join(format!("xcq-unit-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let (_f1, p1) = create_log_file_with_timestamp(&dir, "20261202-120000", "build").unwrap();
    let (_f2, p2) = create_log_file_with_timestamp(&dir, "20261202-120000", "build").unwrap();
    assert_ne!(p1, p2);
    assert!(p1.ends_with("20261202-120000-build.log"));
    assert!(p2.ends_with("20261202-120000-build-1.log"));

    let _ = std::fs::remove_dir_all(&dir);
}
