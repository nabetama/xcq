use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn xcq_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_xcq"))
}

fn make_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("xcq-it-{label}-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_executable_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, body).unwrap();
    let mut perms = fs::metadata(&path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&path, perms).unwrap();
    path
}

#[test]
fn propagates_exit_code_zero_and_writes_full_log_and_args() {
    let dir = make_temp_dir("ok");
    let log_dir = dir.join("logs");
    let args_file = dir.join("captured_args.txt");

    let fake = write_executable_script(
        &dir,
        "fake_xcodebuild.sh",
        &format!(
            r#"#!/bin/sh
printf '%s\n' "$@" > "{}"
echo "CompileSwift normal arm64 /tmp/work/MyApp/Main.swift"
echo "/tmp/work/MyApp/Main.swift:10:5: warning: unused variable" >&2
echo "** BUILD SUCCEEDED **"
exit 0
"#,
            args_file.display()
        ),
    );

    let output = Command::new(xcq_bin())
        .env("XCQ_XCODEBUILD", &fake)
        .args([
            "--log-dir",
            log_dir.to_str().unwrap(),
            "-project",
            "MyApp.xcodeproj",
            "-scheme",
            "MyApp",
            "build",
            "CODE_SIGNING_ALLOWED=NO",
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("BUILD SUCCEEDED in "));
    assert!(stdout.contains("warnings: 1"));

    // Verify args were passed unmodified
    let captured_args = fs::read_to_string(&args_file).unwrap();
    assert_eq!(
        captured_args.lines().collect::<Vec<_>>(),
        vec![
            "-project",
            "MyApp.xcodeproj",
            "-scheme",
            "MyApp",
            "build",
            "CODE_SIGNING_ALLOWED=NO"
        ]
    );

    // Verify log file exists in log_dir and contains full stdout + stderr
    let log_line = stdout
        .lines()
        .find(|l| l.starts_with("log: "))
        .expect("log line");
    let log_path = PathBuf::from(log_line.trim_start_matches("log: "));
    assert!(log_path.starts_with(&log_dir));
    let log_contents = fs::read_to_string(&log_path).unwrap();
    assert!(log_contents.contains("CompileSwift normal arm64 /tmp/work/MyApp/Main.swift"));
    assert!(log_contents.contains("/tmp/work/MyApp/Main.swift:10:5: warning: unused variable"));
    assert!(log_contents.contains("** BUILD SUCCEEDED **"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn propagates_nonzero_exit_code_and_supports_json_and_tail_and_invalid_utf8() {
    let dir = make_temp_dir("fail");
    let log_dir = dir.join("logs");

    let fake = write_executable_script(
        &dir,
        "fake_xcodebuild_fail.sh",
        r#"#!/bin/sh
printf 'invalid utf8: \377\376\n'
echo "/tmp/work/MyApp/Foo.swift:7:3: error: cannot convert value" >&2
echo "last line before failure"
echo "** BUILD FAILED **"
exit 65
"#,
    );

    let output = Command::new(xcq_bin())
        .env("XCQ_XCODEBUILD", &fake)
        .env("XCQ_LOG_DIR", &log_dir)
        .args(["--json", "--tail", "2", "--", "build"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(65));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let json: serde_json::Value = serde_json::from_str(&stdout).expect("valid JSON output");
    assert_eq!(json["status"], "failed");
    assert_eq!(json["exit_code"], 65);
    assert_eq!(json["error_count"], 1);
    assert_eq!(
        json["errors"][0],
        "/tmp/work/MyApp/Foo.swift:7:3: error: cannot convert value"
    );
    assert_eq!(json["tail"].as_array().unwrap().len(), 2);
    let log_path = PathBuf::from(json["log_path"].as_str().unwrap());
    assert!(log_path.starts_with(&log_dir));
    assert!(log_path.exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn forwards_sigint_to_child_and_prints_summary() {
    let dir = make_temp_dir("sigint");
    let log_dir = dir.join("logs");
    let ready_file = dir.join("ready");

    let fake = write_executable_script(
        &dir,
        "fake_xcodebuild_slow.sh",
        &format!(
            r#"#!/bin/sh
trap 'echo "caught sigint"; exit 130' INT
echo "starting slow build"
touch "{}"
while true; do
    sleep 1
done
"#,
            ready_file.display()
        ),
    );

    let child = Command::new(xcq_bin())
        .env("XCQ_XCODEBUILD", &fake)
        .args(["--log-dir", log_dir.to_str().unwrap(), "build"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let pid = child.id() as i32;

    // Wait up to 3 seconds for the child script to install its trap
    for _ in 0..60 {
        if ready_file.exists() {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(ready_file.exists(), "fake xcodebuild did not start in time");

    unsafe {
        libc::kill(pid, libc::SIGINT);
    }

    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(130));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("INTERRUPTED in "),
        "expected INTERRUPTED summary, got: {stdout}"
    );
    assert!(stdout.contains("log: "));

    let log_line = stdout.lines().find(|l| l.starts_with("log: ")).unwrap();
    let log_path = PathBuf::from(log_line.trim_start_matches("log: "));
    let log_contents = fs::read_to_string(&log_path).unwrap();
    assert!(log_contents.contains("caught sigint"));

    let _ = fs::remove_dir_all(&dir);
}
