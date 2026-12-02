use std::process::ExitCode;

use xcq::cli::{Cli, extract_action, extract_result_bundle_path};
use xcq::log_file::create_log_file;
use xcq::runner::run_xcodebuild;
use xcq::summary::{Summary, SummaryInput};

fn main() -> ExitCode {
    let cli = Cli::parse_env();
    let action = extract_action(&cli.xcodebuild_args);
    let cli_xcresult = extract_result_bundle_path(&cli.xcodebuild_args);
    let log_dir = cli.resolve_log_dir();

    let (log_file, log_path) = match create_log_file(&log_dir, &action) {
        Ok(pair) => pair,
        Err(err) => {
            eprintln!(
                "xcq: failed to create log file in '{}': {err}",
                log_dir.display()
            );
            return ExitCode::from(1);
        }
    };

    let executable = Cli::resolve_xcodebuild_bin();
    let run = match run_xcodebuild(&executable, &cli.xcodebuild_args, log_file, cli.tail) {
        Ok(result) => result,
        Err(err) => {
            eprintln!(
                "xcq: failed to execute '{}': {err}",
                executable.to_string_lossy()
            );
            return ExitCode::from(1);
        }
    };

    let summary = Summary::build(SummaryInput {
        parsed: run.parsed,
        action: &action,
        exit_code: run.exit_code,
        signal: run.signal,
        duration_secs: run.duration_secs,
        log_path: &log_path,
        cli_xcresult_path: cli_xcresult,
    });

    if cli.json {
        match summary.format_json() {
            Ok(json) => println!("{json}"),
            Err(err) => {
                eprintln!("xcq: failed to serialize summary as JSON: {err}");
                return ExitCode::from(1);
            }
        }
    } else {
        println!("{}", summary.format_text(cli.warnings));
    }

    ExitCode::from((run.exit_code & 0xff) as u8)
}
