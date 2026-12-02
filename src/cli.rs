use std::ffi::OsString;
use std::path::PathBuf;

use clap::Parser;

/// Run `xcodebuild`, save the full output to a log file, and print a concise summary.
///
/// Place xcq options before xcodebuild arguments, or separate them with `--`.
#[derive(Debug, Clone, Parser, PartialEq, Eq)]
#[command(
    name = "xcq",
    version,
    about = "Run xcodebuild, save the full log, and print a concise summary",
    long_about = "Run xcodebuild, save the full output to a log file, and print a concise summary.\n\nPlace xcq options before xcodebuild arguments, or separate them with `--`."
)]
pub struct Cli {
    /// Directory to store full xcodebuild logs (overrides XCQ_LOG_DIR)
    #[arg(long, value_name = "DIR")]
    pub log_dir: Option<PathBuf>,

    /// Output the summary as machine-readable JSON
    #[arg(long)]
    pub json: bool,

    /// Include warning lines in the summary (by default only the count is shown)
    #[arg(long)]
    pub warnings: bool,

    /// On failure, include the last N lines of the log in the summary
    #[arg(long, default_value_t = 0, value_name = "N")]
    pub tail: usize,

    /// Arguments passed directly to xcodebuild without modification
    #[arg(
        value_name = "XCODEBUILD_ARGS",
        trailing_var_arg = true,
        allow_hyphen_values = true
    )]
    pub xcodebuild_args: Vec<String>,
}

impl Cli {
    /// Parse CLI arguments from the process environment.
    pub fn parse_env() -> Self {
        Self::parse_from_raw(std::env::args_os())
    }

    /// Parse CLI arguments from an iterator, separating leading xcq options from
    /// xcodebuild arguments so single-hyphen xcodebuild flags (e.g. `-project`)
    /// never collide with xcq's own option parser.
    pub fn parse_from_raw<I, T>(raw: I) -> Self
    where
        I: IntoIterator<Item = T>,
        T: Into<OsString>,
    {
        let normalized = split_leading_xcq_args(raw);
        Self::parse_from(normalized)
    }

    /// Fallible version of `parse_from_raw` for testing.
    pub fn try_parse_from_raw<I, T>(raw: I) -> Result<Self, clap::Error>
    where
        I: IntoIterator<Item = T>,
        T: Into<OsString>,
    {
        let normalized = split_leading_xcq_args(raw);
        Self::try_parse_from(normalized)
    }

    /// Resolve the log directory with priority: `--log-dir` > `XCQ_LOG_DIR` > `${TMPDIR}/xcq` > `/tmp/xcq`.
    pub fn resolve_log_dir(&self) -> PathBuf {
        resolve_log_dir_with_env(
            self.log_dir.as_deref(),
            std::env::var_os("XCQ_LOG_DIR"),
            std::env::var_os("TMPDIR"),
        )
    }

    /// Resolve the xcodebuild executable path from `XCQ_XCODEBUILD` or default to `xcodebuild`.
    pub fn resolve_xcodebuild_bin() -> OsString {
        match std::env::var_os("XCQ_XCODEBUILD") {
            Some(val) if !val.is_empty() => val,
            _ => OsString::from("xcodebuild"),
        }
    }
}

pub fn resolve_log_dir_with_env(
    cli_log_dir: Option<&std::path::Path>,
    env_xcq_log_dir: Option<OsString>,
    env_tmpdir: Option<OsString>,
) -> PathBuf {
    if let Some(dir) = cli_log_dir {
        return dir.to_path_buf();
    }
    if let Some(dir) = env_xcq_log_dir
        && !dir.is_empty()
    {
        return PathBuf::from(dir);
    }
    if let Some(tmp) = env_tmpdir
        && !tmp.is_empty()
    {
        return PathBuf::from(tmp).join("xcq");
    }
    PathBuf::from("/tmp/xcq")
}

fn split_leading_xcq_args<I, T>(raw: I) -> Vec<OsString>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    let items: Vec<OsString> = raw.into_iter().map(Into::into).collect();
    if items.is_empty() {
        return items;
    }

    let mut out = Vec::with_capacity(items.len() + 1);
    out.push(items[0].clone());

    let mut i = 1;
    while i < items.len() {
        let s = items[i].to_string_lossy();
        if s == "--" {
            out.push(OsString::from("--"));
            out.extend_from_slice(&items[i + 1..]);
            return out;
        }
        if matches!(
            s.as_ref(),
            "--json" | "--warnings" | "--help" | "-h" | "--version" | "-V"
        ) {
            out.push(items[i].clone());
            i += 1;
            continue;
        }
        if s == "--log-dir" || s == "--tail" {
            out.push(items[i].clone());
            i += 1;
            if i < items.len() {
                out.push(items[i].clone());
                i += 1;
            }
            continue;
        }
        if s.starts_with("--log-dir=") || s.starts_with("--tail=") {
            out.push(items[i].clone());
            i += 1;
            continue;
        }

        // First non-xcq argument: everything from here onward belongs to xcodebuild.
        out.push(OsString::from("--"));
        out.extend_from_slice(&items[i..]);
        return out;
    }

    out
}

const KNOWN_ACTIONS: &[&str] = &[
    "build",
    "build-for-testing",
    "analyze",
    "archive",
    "test",
    "test-without-building",
    "install-src",
    "installsrc",
    "install",
    "clean",
    "docbuild",
];

const OPTIONS_WITH_VALUE: &[&str] = &[
    "-project",
    "-target",
    "-workspace",
    "-scheme",
    "-configuration",
    "-xcconfig",
    "-arch",
    "-sdk",
    "-destination",
    "-destination-timeout",
    "-resultBundlePath",
    "-resultBundleVersion",
    "-derivedDataPath",
    "-archivePath",
    "-exportPath",
    "-exportOptionsPlist",
    "-clonedSourcePackagesDirPath",
    "-packageCachePath",
    "-only-testing",
    "-skip-testing",
    "-testPlan",
    "-test-iterations",
    "-maximum-test-execution-time-allowance",
    "-default-test-execution-time-allowance",
    "-jobs",
    "-toolchain",
    "-xctestrun",
    "-testLanguage",
    "-testRegion",
    "-scmProvider",
    "-authenticationKeyPath",
    "-authenticationKeyID",
    "-authenticationKeyIssuerID",
];

/// Extract the primary xcodebuild action from arguments.
/// If multiple actions are present, returns the last one; if none, returns `"build"`.
pub fn extract_action(args: &[String]) -> String {
    let mut last_action: Option<&str> = None;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if OPTIONS_WITH_VALUE.contains(&arg) {
            i += 2;
            continue;
        }
        if KNOWN_ACTIONS.contains(&arg) {
            last_action = Some(arg);
        }
        i += 1;
    }
    last_action.unwrap_or("build").to_string()
}

/// Extract `-resultBundlePath <path>` from xcodebuild arguments if provided.
pub fn extract_result_bundle_path(args: &[String]) -> Option<String> {
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "-resultBundlePath" {
            return args.get(i + 1).cloned();
        }
        if let Some(rest) = arg.strip_prefix("-resultBundlePath=")
            && !rest.is_empty()
        {
            return Some(rest.to_string());
        }
        i += 1;
    }
    None
}
