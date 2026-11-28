//! Spawn the five documented `wame` commands and map each result to an [`Outcome`].
//!
//! [`Job`] is the command whitelist: `status --json`, `sync`, `sync --full`,
//! `doctor`, and `config --path`. A child is started with a null stdin and
//! captured stdout and stderr. The working directory and environment are left
//! as inherited.
//!
//! A spawn error of kind [`std::io::ErrorKind::NotFound`] is [`Outcome::NotFound`].
//! Every finished process goes through [`crate::parse::classify`]. A `status`
//! exit of 0 whose stdout is not a status object is [`Outcome::Unexpected`].
//! Busy and not-built match on stderr for every job. A `doctor` run is the
//! exception in `contracts/tray-cli.md`: exit 0 or 1 with at least one parsed
//! check line is [`Outcome::Ok`], and a generic failure applies only when no
//! check line parses.

use std::io::ErrorKind;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::parse;

/// One of the five `wame` invocations the tray is allowed to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Job {
    Status,
    Sync,
    FullSync,
    Doctor,
    ConfigPath,
}

impl Job {
    /// Arguments after the program name. No variant accepts free-form text.
    pub fn args(&self) -> &'static [&'static str] {
        match self {
            Job::Status => &["status", "--json"],
            Job::Sync => &["sync"],
            Job::FullSync => &["sync", "--full"],
            Job::Doctor => &["doctor"],
            Job::ConfigPath => &["config", "--path"],
        }
    }
}

/// What `run` learned from one child process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Ok { stdout: String },
    Busy,
    NotBuilt,
    NotFound,
    Failed { line: String },
    Unexpected,
}

/// Run `bin` with `job`'s arguments and map the process result to an [`Outcome`].
pub fn run(bin: &Path, job: Job) -> Outcome {
    let output = match Command::new(bin)
        .args(job.args())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
    {
        Ok(output) => output,
        Err(err) if err.kind() == ErrorKind::NotFound => return Outcome::NotFound,
        Err(err) => return failure_from_stderr(&err.to_string()),
    };

    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr);
    let status = output.status;
    interpret(job, status.success(), status.code(), stdout, &stderr)
}

fn interpret(job: Job, exit_ok: bool, code: Option<i32>, stdout: String, stderr: &str) -> Outcome {
    if let Some(failure) = parse::classify(exit_ok, stderr) {
        // Busy and not-built win over a generic failure. Doctor is the exception
        // in the tray contract: exit 0 or 1 with a parsed check line keeps stdout.
        if matches!(failure, parse::Failure::Failed { .. })
            && doctor_stdout_is_the_result(job, code, &stdout)
        {
            return Outcome::Ok { stdout };
        }
        return outcome_from_failure(failure);
    }

    match job {
        Job::Status if parse::parse_status(&stdout).is_err() => Outcome::Unexpected,
        Job::Doctor if !doctor_stdout_is_the_result(job, code, &stdout) => {
            failure_from_stderr(stderr)
        }
        _ => Outcome::Ok { stdout },
    }
}

fn doctor_stdout_is_the_result(job: Job, code: Option<i32>, stdout: &str) -> bool {
    matches!(job, Job::Doctor)
        && matches!(code, Some(0) | Some(1))
        && !parse::parse_doctor(stdout).is_empty()
}

fn failure_from_stderr(stderr: &str) -> Outcome {
    match parse::classify(false, stderr) {
        Some(failure) => outcome_from_failure(failure),
        None => Outcome::Failed {
            line: String::new(),
        },
    }
}

fn outcome_from_failure(failure: parse::Failure) -> Outcome {
    match failure {
        parse::Failure::Busy => Outcome::Busy,
        parse::Failure::NotBuilt => Outcome::NotBuilt,
        parse::Failure::Failed { line } => Outcome::Failed { line },
    }
}

#[cfg(test)]
mod tests {
    use super::{Job, Outcome, interpret};

    #[test]
    fn status_argv_is_status_json() {
        assert_eq!(Job::Status.args(), &["status", "--json"][..]);
    }

    #[test]
    fn sync_argv_is_sync() {
        assert_eq!(Job::Sync.args(), &["sync"][..]);
    }

    #[test]
    fn full_sync_argv_is_sync_full() {
        assert_eq!(Job::FullSync.args(), &["sync", "--full"][..]);
    }

    #[test]
    fn doctor_argv_is_doctor() {
        assert_eq!(Job::Doctor.args(), &["doctor"][..]);
    }

    #[test]
    fn config_path_argv_is_config_path() {
        assert_eq!(Job::ConfigPath.args(), &["config", "--path"][..]);
    }

    #[test]
    fn every_job_argv_equals_exactly_the_five_contract_lists() {
        let jobs = [
            Job::Status,
            Job::Sync,
            Job::FullSync,
            Job::Doctor,
            Job::ConfigPath,
        ];
        let mut got: Vec<Vec<&str>> = Vec::new();
        for job in jobs {
            let args = job.args();
            let expected: &[&str] = match job {
                Job::Status => &["status", "--json"],
                Job::Sync => &["sync"],
                Job::FullSync => &["sync", "--full"],
                Job::Doctor => &["doctor"],
                Job::ConfigPath => &["config", "--path"],
            };
            assert_eq!(args, expected);
            assert!(
                args.iter().all(|arg| *arg != "chats" && *arg != "search"),
                "{job:?} argv {args:?}"
            );
            got.push(args.to_vec());
        }
        got.sort();
        let mut whitelist = vec![
            vec!["config", "--path"],
            vec!["doctor"],
            vec!["status", "--json"],
            vec!["sync"],
            vec!["sync", "--full"],
        ];
        whitelist.sort();
        assert_eq!(got, whitelist);
        assert_eq!(got.len(), 5);
    }

    #[test]
    fn doctor_stdout_is_kept_only_for_exit_0_or_1_with_a_check_line() {
        let stdout = "index: FAIL stale\n";
        let stderr = "doctor: required checks failed\n";
        assert_eq!(
            interpret(Job::Doctor, false, Some(1), stdout.to_string(), stderr),
            Outcome::Ok {
                stdout: stdout.to_string(),
            }
        );
        assert_eq!(
            interpret(Job::Doctor, true, Some(0), "database: ok\n".to_string(), ""),
            Outcome::Ok {
                stdout: "database: ok\n".to_string(),
            }
        );
        assert_eq!(
            interpret(Job::Doctor, false, Some(2), stdout.to_string(), stderr),
            Outcome::Failed {
                line: "doctor: required checks failed".to_string(),
            }
        );
        assert_eq!(
            interpret(
                Job::Doctor,
                true,
                Some(0),
                "warning: nope\n".to_string(),
                ""
            ),
            Outcome::Failed {
                line: String::new(),
            }
        );
        assert_eq!(
            interpret(
                Job::Doctor,
                false,
                Some(1),
                stdout.to_string(),
                "error: another sync is running\n"
            ),
            Outcome::Busy
        );
        assert_eq!(
            interpret(
                Job::Doctor,
                false,
                Some(1),
                stdout.to_string(),
                "The index has not been built yet. Run: wame sync\n"
            ),
            Outcome::NotBuilt
        );
    }
}
