# xcq

`xcq` wraps `xcodebuild`, streams the full output to a log file, and prints a concise summary to stdout.

A single `xcodebuild` invocation easily produces thousands of lines of output. For AI coding agents, reading the entire log burns context window and buries the actual failure. For humans, it is noisy to scan. `xcq` gives you a few lines with the outcome, errors, failed tests, actionable hints, and the path to the full log when you need to dig deeper.

## Features

- **Streaming & low memory**: processes `xcodebuild` output line by line without buffering the full log in memory; handles invalid UTF-8 lossily.
- **Full log preservation**: merges stdout and stderr into `<log-dir>/<YYYYMMDD-HHMMSS>-<action>.log` without overwriting existing files.
- **Deduplicated diagnostics**: collects compile, linker, and `xcodebuild` errors (up to 20 unique entries + `+N more`) and counts warnings (optionally listing them with `--warnings`).
- **XCTest & Swift Testing support**: extracts failed test IDs, file/line locations, assertion messages, and combined pass/fail/skip counts without double-counting XCTest assertions as compile errors.
- **Actionable hints**: surfaces common buried failures (test crashes, test host exits, busy preflight checks, code signing errors, simulator boot failures, missing destinations).
- **Drop-in exit codes & signals**: mirrors `xcodebuild`'s exit code (`128 + signal` when terminated by a signal) and forwards `SIGINT`/`SIGTERM` to `xcodebuild`, printing the partial summary and log path before exiting.
- **Machine-readable output**: `--json` outputs a structured summary for scripts and agents.
- **Zero network / zero telemetry**: pure Rust, local-only execution.

## Installation

### Homebrew

```bash
brew install nabetama/tap/xcq
```

### Cargo

```bash
cargo install --git https://github.com/nabetama/xcq
```

## Usage

Place `xcq` options before `xcodebuild` arguments, or separate them with `--`. All `xcodebuild` arguments are forwarded unchanged.

```bash
xcq build -project MyApp.xcodeproj -scheme MyApp -destination 'generic/platform=iOS'
xcq test -workspace MyApp.xcworkspace -scheme MyApp -destination 'platform=iOS Simulator,name=iPhone 16'
xcq --warnings --tail 20 build -scheme MyApp
xcq --json test -scheme MyApp
xcq -- -version
```

### Options

| Option | Description |
|---|---|
| `--log-dir <DIR>` | Directory to store full logs (overrides `XCQ_LOG_DIR`) |
| `--json` | Print the summary as machine-readable JSON |
| `--warnings` | Include warning lines in text output (by default only the count is shown) |
| `--tail <N>` | On failure only, include the last `N` lines of the log (default: `0`) |
| `-V`, `--version` | Print version information |
| `-h`, `--help` | Print help information |

### Environment Variables

| Variable | Description |
|---|---|
| `XCQ_LOG_DIR` | Default log directory when `--log-dir` is not specified. Priority: `--log-dir` > `XCQ_LOG_DIR` > `${TMPDIR}/xcq` > `/tmp/xcq`. |
| `XCQ_XCODEBUILD` | Path to the `xcodebuild` executable to run (default: `xcodebuild`). Useful for testing or wrapper setups. |

## Example Output

### Successful build

```text
BUILD SUCCEEDED in 42.3s
warnings: 14
log: /tmp/xcq/20261202-101500-build.log
```

### Compile error

```text
BUILD FAILED in 12.1s
errors (2):
  Sources/Feature.swift:10:5: error: cannot find 'foo' in scope
  ld: symbol(s) not found for architecture arm64
warnings: 3
log: /tmp/xcq/20261202-101600-build.log
```

### Test failure (XCTest & Swift Testing)

```text
TEST FAILED 2 of 128 failed (3 skipped) in 58.4s
failed tests (2):
  -[FooTests testBar] (Tests/FooTests.swift:42): XCTAssertEqual failed: ("1") is not equal to ("2")
  adds numbers (CalcTests.swift:12:5): Expectation failed: (a + b) == 5
log: /tmp/xcq/20261202-101700-test.log
xcresult: ~/Library/Developer/Xcode/DerivedData/MyApp/Logs/Test/Test-MyApp.xcresult
```

### Signing error with hint

```text
ARCHIVE FAILED in 4.5s
errors (1):
  MyApp.xcodeproj: error: Signing for "MyApp" requires a development team.
hint: code signing failed — check your development team, signing certificate, and provisioning profile
log: /tmp/xcq/20261202-101800-archive.log
```

## JSON Output (`--json`)

```json
{
  "status": "failed",
  "outcome": "TEST FAILED 1 of 12 failed (1 skipped) in 8.4s",
  "action": "TEST",
  "exit_code": 65,
  "signal": null,
  "duration_secs": 8.4,
  "log_lines": 2410,
  "error_count": 0,
  "errors": [],
  "warning_count": 2,
  "warnings": [
    "Sources/App.swift:18:13: warning: immutable value 'unused' was never used"
  ],
  "tests": {
    "passed": 11,
    "failed": 1,
    "skipped": 1
  },
  "failed_test_count": 1,
  "failed_tests": [
    {
      "id": "adds numbers",
      "location": "CalcTests.swift:12:5",
      "message": "Expectation failed: (a + b) == 5"
    }
  ],
  "hints": [],
  "log_path": "/tmp/xcq/20261202-101700-test.log",
  "xcresult_path": null
}
```

- `status`: `"succeeded"`, `"failed"`, or `"interrupted"`.
- `errors`, `warnings`, `failed_tests`: deduplicated arrays capped at 20 entries; `error_count`, `warning_count`, and `failed_test_count` report the full unique counts.
- `tail`: omitted unless `--tail N` is set and the run did not succeed.

## Exit Codes

- Returns the exact exit code of `xcodebuild`.
- If `xcodebuild` is terminated by a signal (e.g. `SIGINT`), exits with `128 + signal` (e.g. `130` for `SIGINT`).
- If `xcq` itself fails (e.g. `xcodebuild` not found or log directory cannot be created), prints the reason to stderr and exits with `1`.

## Using with AI Coding Agents

Add a short instruction to your project's agent rules (such as `AGENTS.md` or `CLAUDE.md`):

> Run builds and tests with `xcq` instead of `xcodebuild` (e.g. `xcq build -scheme MyApp`, `xcq test -scheme MyApp`). Read only the concise summary printed to stdout. If you need more context on a failure, `grep` or inspect the specific section of the log file printed on the `log:` line rather than reading the entire file.

## License

Licensed under the Apache License, Version 2.0. See [LICENSE](LICENSE) for details.
