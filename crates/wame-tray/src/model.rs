//! In-memory tray state and the menu it renders.
//!
//! The event loop owns a [`TrayState`] and applies [`TrayState::start`],
//! [`TrayState::refresh_tick`], [`TrayState::status_done`],
//! [`TrayState::sync_now`], [`TrayState::full_resync`], [`TrayState::sync_done`],
//! [`TrayState::run_doctor`], [`TrayState::doctor_done`],
//! [`TrayState::open_data_folder`], [`TrayState::config_path_done`]
//! and [`TrayState::quit`]. Each takes the loop's clock and returns an [`Effect`]:
//! jobs for a worker thread, or exit. None of them spawn a process, write a
//! file, or open a network connection. [`WIRED`] enables Sync now, Full
//! resync, Run doctor and Open data folder.
//! [`render_with`] takes an explicit [`Wired`]
//! so the enablement formula can be tested with other flag combinations.
//! A status read sets `status_inflight` so a later tick cannot start a second one.
//! A sync or doctor run that finishes during that read sets `refresh_pending`, and the
//! returning status read starts one more.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::locate::locate;
use crate::parse::{self, Check, StatusSnapshot};
use crate::runner::{Job, Outcome};

/// How long the event loop waits between status reads (FR-025).
const REFRESH_AFTER: Duration = Duration::from_secs(60);

/// What the status row says. `Loading` is the launch placeholder until the
/// first status read finishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatusLine {
    Snapshot(StatusSnapshot),
    NotBuilt,
    NotFound,
    Unexpected,
    Error(String),
    Loading,
}

/// One menu row. Separators have no label and cannot be chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    Item { text: String, enabled: bool },
    Separator,
}

/// What the event loop should do after a transition.
///
/// [`Effect::Jobs`] is the only way work leaves this module. The event-loop
/// thread does not run those jobs (SC-001, SC-002). [`Effect::Exit`] does not
/// carry a job, so quit cannot kill a child (FR-030).
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum Effect {
    Jobs(Vec<Job>),
    Exit,
}

/// macOS activation policy. `main` maps this onto tao; this module does not
/// link the GUI crates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivationPolicy {
    /// No Dock icon and no window (FR-020).
    Accessory,
}

/// Values `main` must take from here instead of writing as literals (E1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrayConfig {
    pub activation_policy: ActivationPolicy,
    pub autosave_name: &'static str,
    pub icon_templated: bool,
    pub icon_size: u32,
    pub icon_scale: f64,
}

impl Default for TrayConfig {
    fn default() -> Self {
        Self {
            activation_policy: ActivationPolicy::Accessory,
            autosave_name: "dev.wame.tray",
            icon_templated: true,
            icon_size: 36,
            icon_scale: 2.0,
        }
    }
}

/// The tray's whole memory. Nothing here is written to disk (FR-031).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayState {
    pub binary: Option<PathBuf>,
    pub status: StatusLine,
    pub running: Option<Job>,
    pub outcome: Option<String>,
    pub doctor: Vec<Check>,
    pub next_refresh: Instant,
    /// A status read has been started and has not finished.
    pub status_inflight: bool,
    /// A sync or doctor run finished while a status read was already in flight. The next
    /// [`Self::status_done`] starts one more status read.
    pub refresh_pending: bool,
}

impl TrayState {
    /// Launch state: still checking, no binary yet, refresh due immediately
    /// until [`Self::start`] schedules the first real deadline.
    pub fn new(now: Instant) -> Self {
        Self {
            binary: None,
            status: StatusLine::Loading,
            running: None,
            outcome: None,
            doctor: Vec::new(),
            next_refresh: now,
            status_inflight: false,
            refresh_pending: false,
        }
    }

    /// Locate `wame`. When it exists, start a status read, set
    /// `status_inflight`, and schedule the next one. The read is not
    /// user-visible: `running` stays `None`.
    ///
    /// A missing binary sets [`StatusLine::NotFound`], leaves
    /// `status_inflight` clear, and starts nothing. That branch also
    /// schedules `now + 60s`. The data-model table names the deadline only on
    /// the found branch; without one, `WaitUntil` would spin.
    pub fn start(
        &mut self,
        now: Instant,
        override_bin: Option<&OsStr>,
        exe: &Path,
        path_var: Option<&OsStr>,
        exists: impl Fn(&Path) -> bool,
    ) -> Effect {
        self.binary = locate(override_bin, exe, path_var, exists);
        self.next_refresh = now + REFRESH_AFTER;
        if self.binary.is_none() {
            self.status = StatusLine::NotFound;
            self.status_inflight = false;
            return Effect::Jobs(vec![]);
        }
        self.status_inflight = true;
        Effect::Jobs(vec![Job::Status])
    }

    /// When `now` has reached [`TrayState::next_refresh`], schedule the next
    /// tick 60 seconds out.
    ///
    /// An idle tray that has a binary, and no status read already in flight,
    /// starts [`Job::Status`] and sets `status_inflight`. It does not set
    /// `running`. A tick while `status_inflight` or `running` is set does not
    /// start a job (FR-025). A tick with no binary does not start one either.
    /// A tick that arrives early does not move the deadline.
    pub fn refresh_tick(&mut self, now: Instant) -> Effect {
        if now < self.next_refresh {
            return Effect::Jobs(vec![]);
        }
        self.next_refresh = now + REFRESH_AFTER;
        if self.status_inflight || self.running.is_some() || self.binary.is_none() {
            return Effect::Jobs(vec![]);
        }
        self.status_inflight = true;
        Effect::Jobs(vec![Job::Status])
    }

    /// Apply a finished status read and clear `status_inflight`. `outcome`,
    /// `doctor`, `running`, `binary` and `next_refresh` stay as they were
    /// (FR-025, clarify Q2).
    ///
    /// [`Outcome::Busy`] is not a status-contract result. If it arrives
    /// anyway, the status row becomes the FR-027 phrase "Sync already
    /// running" so the row does not stay on `Checking…`.
    ///
    /// When [`Self::refresh_pending`] is set and a binary is present, this
    /// read may predate a finished sync, so clear the flag and start one
    /// more [`Job::Status`].
    pub fn status_done(&mut self, now: Instant, outcome: &Outcome) -> Effect {
        self.status = status_from_outcome(outcome);
        self.status_inflight = false;
        // Finishing a status read is not a refresh tick. `now` is the loop
        // clock and must not be written into `next_refresh`.
        let _ = now;
        if self.refresh_pending && self.binary.is_some() {
            self.refresh_pending = false;
            self.status_inflight = true;
            return Effect::Jobs(vec![Job::Status]);
        }
        Effect::Jobs(vec![])
    }

    /// Leave the event loop. A running child is left running (FR-030).
    pub fn quit(&self, now: Instant) -> Effect {
        let _ = now;
        Effect::Exit
    }

    /// Start an incremental sync. Ignored when a job is already running or
    /// no binary was located: the outcome, the doctor lines and the deadline
    /// stay as they were.
    pub fn sync_now(&mut self, now: Instant) -> Effect {
        self.begin_action(now, Job::Sync, "Syncing…")
    }

    /// Start a full rebuild. Same rules as [`Self::sync_now`], including the
    /// "Syncing…" outcome line.
    pub fn full_resync(&mut self, now: Instant) -> Effect {
        self.begin_action(now, Job::FullSync, "Syncing…")
    }

    /// Start a doctor run. Same busy and missing-binary rules as
    /// [`Self::sync_now`]. The outcome line becomes "Running doctor…" and
    /// any doctor lines already on the menu are cleared.
    pub fn run_doctor(&mut self, now: Instant) -> Effect {
        self.begin_action(now, Job::Doctor, "Running doctor…")
    }

    /// Finish the sync that is running.
    ///
    /// `running` becomes `None` and the outcome line becomes the phrase for
    /// `outcome`. Then [`Self::refresh_after_action`] starts a status read,
    /// or marks one pending if a read is already in flight. `next_refresh`
    /// is not moved. A call while `running` is anything other than
    /// [`Job::Sync`] or [`Job::FullSync`] changes nothing.
    pub fn sync_done(&mut self, now: Instant, outcome: &Outcome) -> Effect {
        let _ = now;
        if !matches!(self.running, Some(Job::Sync | Job::FullSync)) {
            return Effect::Jobs(vec![]);
        }
        self.running = None;
        self.outcome = Some(sync_outcome_text(outcome));
        self.refresh_after_action()
    }

    /// Finish the doctor run that is in progress.
    ///
    /// `running` becomes `None`. Parsed check lines become the summary and
    /// the failed checks (FR-028); the readable-check advice is the detail
    /// [`parse::parse_doctor`] stored. Any other outcome uses the same
    /// outcome-line phrases as a finished sync and stores no check lines.
    /// Then [`Self::refresh_after_action`] starts a status read, or marks one
    /// pending if a read is already in flight. `next_refresh` is not moved.
    /// A call while `running` is anything other than [`Job::Doctor`] changes
    /// nothing.
    pub fn doctor_done(&mut self, now: Instant, outcome: &Outcome) -> Effect {
        let _ = now;
        if !matches!(self.running, Some(Job::Doctor)) {
            return Effect::Jobs(vec![]);
        }
        self.running = None;
        let (summary, failures) = doctor_report(outcome);
        self.outcome = Some(summary);
        self.doctor = failures;
        self.refresh_after_action()
    }

    /// Start `wame config --path` when a binary is present.
    ///
    /// A sync or doctor may already be running. This does not read or set
    /// `running`, and it leaves `outcome` and `doctor` as they are, so Sync
    /// and Doctor stay available and an in-flight line stays on the menu.
    /// `next_refresh` is not moved, and no status read is started.
    pub fn open_data_folder(&mut self, now: Instant) -> Effect {
        let _ = now;
        if self.binary.is_none() {
            return Effect::Jobs(vec![]);
        }
        Effect::Jobs(vec![Job::ConfigPath])
    }

    /// Apply a finished `config --path`.
    ///
    /// `running` is left as it was. An Ok result that has a parent directory
    /// does not change `outcome`; the event loop opens that directory. An Ok
    /// result with no parent sets "wame failed". Any other result uses the
    /// same outcome-line phrases as a finished sync. The phrase is stored
    /// only when nothing is running. While a sync or doctor is running, the
    /// phrase is dropped so that job's own line stays. No status read is
    /// started, and `next_refresh` is not moved.
    pub fn config_path_done(&mut self, now: Instant, outcome: &Outcome) -> Effect {
        let _ = now;
        if self.running.is_none()
            && let Some(phrase) = config_path_phrase(outcome)
        {
            self.outcome = Some(phrase);
        }
        Effect::Jobs(vec![])
    }

    /// Start one status read after a user action, or remember to start it
    /// when the read already in flight returns.
    ///
    /// Doctor completion (T018) uses this same path. A missing binary starts
    /// nothing and does not set [`Self::refresh_pending`].
    fn refresh_after_action(&mut self) -> Effect {
        if self.binary.is_none() {
            return Effect::Jobs(vec![]);
        }
        if self.status_inflight {
            self.refresh_pending = true;
            return Effect::Jobs(vec![]);
        }
        self.status_inflight = true;
        Effect::Jobs(vec![Job::Status])
    }

    fn begin_action(&mut self, now: Instant, job: Job, outcome: &str) -> Effect {
        let _ = now;
        if self.running.is_some() || self.binary.is_none() {
            return Effect::Jobs(vec![]);
        }
        self.running = Some(job);
        self.outcome = Some(outcome.to_string());
        self.doctor.clear();
        Effect::Jobs(vec![job])
    }
}

/// Which action rows a later task has connected to a worker.
///
/// T017 sets [`Wired::sync`] (Sync now and Full resync), T018 sets
/// [`Wired::doctor`], and [`Wired::open_folder`] is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wired {
    pub sync: bool,
    pub doctor: bool,
    pub open_folder: bool,
}

/// The flags this task ships. Sync now, Full resync, Run doctor and Open
/// data folder are connected.
pub const WIRED: Wired = Wired {
    sync: true,
    doctor: true,
    open_folder: true,
};

/// Menu rows for [`WIRED`]. Sync now, Full resync and Run doctor follow the
/// idle-with-binary rule. Open data folder is enabled when a binary is
/// present. Quit is enabled.
pub fn render(state: &TrayState) -> Vec<Line> {
    render_with(state, &WIRED)
}

/// Menu rows in spec FR-023 order, with the separators from data-model.md.
///
/// `Sync now` and `Full resync` are enabled when `wired.sync` is set, nothing
/// is running, and a binary is present. `Run doctor` uses `wired.doctor` the
/// same way. `Open data folder` is enabled when `wired.open_folder` is set
/// and a binary is present, including while another job runs. Quit is always
/// enabled. The outcome row is omitted until `outcome` is `Some`.
pub fn render_with(state: &TrayState, wired: &Wired) -> Vec<Line> {
    let mut lines = Vec::with_capacity(8 + state.doctor.len());
    lines.push(item(status_text(&state.status), false));
    if let Some(outcome) = &state.outcome {
        lines.push(item(outcome.clone(), false));
    }
    for check in &state.doctor {
        if !check.ok {
            lines.push(item(format!("✗ {}: {}", check.name, check.detail), false));
        }
    }
    let idle_with_binary = state.running.is_none() && state.binary.is_some();
    let sync_enabled = wired.sync && idle_with_binary;
    let doctor_enabled = wired.doctor && idle_with_binary;
    let open_enabled = wired.open_folder && state.binary.is_some();
    lines.push(Line::Separator);
    lines.push(item("Sync now", sync_enabled));
    lines.push(item("Full resync", sync_enabled));
    lines.push(item("Run doctor", doctor_enabled));
    lines.push(Line::Separator);
    lines.push(item("Open data folder", open_enabled));
    lines.push(item("Quit", true));
    lines
}

fn item(text: impl Into<String>, enabled: bool) -> Line {
    Line::Item {
        text: text.into(),
        enabled,
    }
}

fn status_text(status: &StatusLine) -> String {
    match status {
        StatusLine::Snapshot(snapshot) => snapshot_text(snapshot),
        StatusLine::Loading => "Checking…".to_string(),
        StatusLine::NotBuilt => "Index not built".to_string(),
        StatusLine::NotFound => "wame not found — set WAME_BIN".to_string(),
        StatusLine::Unexpected => "Unexpected output from wame".to_string(),
        StatusLine::Error(line) => line.clone(),
    }
}

fn snapshot_text(snapshot: &StatusSnapshot) -> String {
    let mut line = format!(
        "Last sync {} · {} chats · {} messages",
        parse::format_age(snapshot.index_age_seconds),
        parse::format_count(snapshot.chats),
        parse::format_count(snapshot.messages),
    );
    if !snapshot.warnings.is_empty() {
        let count = i64::try_from(snapshot.warnings.len()).unwrap_or(i64::MAX);
        line.push_str(" · ");
        line.push_str(&parse::format_count(count));
        line.push_str(" warnings");
    }
    line
}

fn status_from_outcome(outcome: &Outcome) -> StatusLine {
    match outcome {
        Outcome::Ok { stdout } => match parse::parse_status(stdout) {
            Ok(snapshot) => StatusLine::Snapshot(snapshot),
            Err(()) => StatusLine::Unexpected,
        },
        Outcome::NotBuilt => StatusLine::NotBuilt,
        Outcome::NotFound => StatusLine::NotFound,
        Outcome::Unexpected => StatusLine::Unexpected,
        Outcome::Failed { line } => StatusLine::Error(line.clone()),
        Outcome::Busy => StatusLine::Error("Sync already running".to_string()),
    }
}

/// Outcome-line text after Sync or FullSync. Stdout from a successful sync
/// is ignored. [`Outcome::NotFound`] uses the FR-027 phrase, which is shorter
/// than the status row. An empty [`Outcome::Failed`] line is "wame failed".
/// [`Outcome::Unexpected`] uses the same words as the status row; a sync child
/// does not produce it, but the match has to be exhaustive.
fn sync_outcome_text(outcome: &Outcome) -> String {
    match outcome {
        Outcome::Ok { .. } => "Sync finished".to_string(),
        Outcome::Busy => "Sync already running".to_string(),
        Outcome::NotBuilt => "Index not built".to_string(),
        Outcome::NotFound => "wame not found".to_string(),
        Outcome::Failed { line } if line.is_empty() => "wame failed".to_string(),
        Outcome::Failed { line } => line.clone(),
        Outcome::Unexpected => "Unexpected output from wame".to_string(),
    }
}

/// Summary and failure rows for a finished doctor run.
///
/// [`Outcome::Ok`] is read by [`parse::parse_doctor`]. When that returns no
/// checks, the contract treats the run as a failure, so the outcome line is
/// "wame failed" and there are no rows. Every other variant uses
/// [`sync_outcome_text`] and stores no checks.
fn doctor_report(outcome: &Outcome) -> (String, Vec<Check>) {
    match outcome {
        Outcome::Ok { stdout } => {
            let checks = parse::parse_doctor(stdout);
            if checks.is_empty() {
                return ("wame failed".to_string(), Vec::new());
            }
            let failures: Vec<Check> = checks.into_iter().filter(|check| !check.ok).collect();
            let summary = if failures.is_empty() {
                "Doctor: all checks ok".to_string()
            } else {
                format!("Doctor: {} check(s) failed", failures.len())
            };
            (summary, failures)
        }
        other => (sync_outcome_text(other), Vec::new()),
    }
}

/// Parent directory of an Ok `wame config --path` line (FR-029).
///
/// A trailing newline is dropped. Empty output, a path with no parent, and
/// every non-Ok outcome yield `None`.
pub fn config_path_parent(outcome: &Outcome) -> Option<PathBuf> {
    let Outcome::Ok { stdout } = outcome else {
        return None;
    };
    let line = stdout.trim_end_matches(['\r', '\n']);
    let line = line.lines().next().unwrap_or("");
    if line.is_empty() {
        return None;
    }
    let parent = Path::new(line).parent()?;
    if parent.as_os_str().is_empty() {
        return None;
    }
    Some(parent.to_path_buf())
}

/// Outcome-line text after `config --path`, when the tray is idle.
///
/// `None` means the line stays as it was: an Ok path has a parent, and the
/// event loop opens that directory instead of printing a phrase.
fn config_path_phrase(outcome: &Outcome) -> Option<String> {
    match outcome {
        Outcome::Ok { .. } if config_path_parent(outcome).is_some() => None,
        Outcome::Ok { .. } => Some("wame failed".to_string()),
        other => Some(sync_outcome_text(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ActivationPolicy, Effect, Line, StatusLine, TrayConfig, TrayState, WIRED, Wired, render,
        render_with,
    };
    use crate::parse::{Check, StatusSnapshot};
    use crate::runner::{Job, Outcome};
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    const MINUTE: Duration = Duration::from_secs(60);
    const ALL_ON: Wired = Wired {
        sync: true,
        doctor: true,
        open_folder: true,
    };
    const EXE: &str = "/Applications/Wame.app/Contents/MacOS/wame-tray";
    const SIBLING: &str = "/Applications/Wame.app/Contents/MacOS/wame";

    /// Age phrases computed from data-model.md, not from `format_age`.
    const AGES: &[(i64, &str)] = &[
        (-1, "just now"),
        (0, "just now"),
        (59, "just now"),
        (60, "1 min ago"),
        (61, "1 min ago"),
        (119, "1 min ago"),
        (120, "2 min ago"),
        (733, "12 min ago"),
        (3_599, "59 min ago"),
        (3_600, "1 h ago"),
        (7_199, "1 h ago"),
        (7_200, "2 h ago"),
        (86_399, "23 h ago"),
        (86_400, "1 d ago"),
        (172_800, "2 d ago"),
    ];

    /// Count phrases with thousands separators, including a negative.
    const COUNTS: &[(i64, &str)] = &[
        (0, "0"),
        (1, "1"),
        (40, "40"),
        (999, "999"),
        (1_000, "1,000"),
        (1_200, "1,200"),
        (1_234_567, "1,234,567"),
        (-1_200, "-1,200"),
    ];

    fn snapshot(age: i64, chats: i64, messages: i64, warnings: &[&str]) -> StatusSnapshot {
        StatusSnapshot {
            last_sync_at: None,
            index_age_seconds: age,
            chats,
            messages,
            warnings: warnings.iter().map(|text| (*text).to_string()).collect(),
        }
    }

    fn item(text: &str, enabled: bool) -> Line {
        Line::Item {
            text: text.to_string(),
            enabled,
        }
    }

    fn disabled(text: &str) -> Line {
        item(text, false)
    }

    /// Action rows once every later task has flipped [`Wired`].
    /// Sync and doctor follow idle-with-binary. Open folder follows binary.
    fn action_tail(binary: bool, busy: bool) -> Vec<Line> {
        let actions = binary && !busy;
        vec![
            Line::Separator,
            item("Sync now", actions),
            item("Full resync", actions),
            item("Run doctor", actions),
            Line::Separator,
            item("Open data folder", binary),
            item("Quit", true),
        ]
    }

    fn menu(head: &[&str], binary: bool, busy: bool) -> Vec<Line> {
        let mut lines: Vec<Line> = head.iter().copied().map(disabled).collect();
        lines.extend(action_tail(binary, busy));
        lines
    }

    fn start_found(state: &mut TrayState, now: Instant) -> Effect {
        state.start(now, None, Path::new(EXE), None, |path| {
            path == Path::new(SIBLING)
        })
    }

    fn start_missing(state: &mut TrayState, now: Instant) -> Effect {
        state.start(
            now,
            Some(OsStr::new("/no/such/wame")),
            Path::new(EXE),
            Some(OsStr::new("/usr/bin:/bin")),
            |_| false,
        )
    }

    fn sample_outcomes() -> Vec<Outcome> {
        vec![
            Outcome::NotBuilt,
            Outcome::NotFound,
            Outcome::Unexpected,
            Outcome::Busy,
            Outcome::Failed {
                line: "schema is older than this version".to_string(),
            },
            Outcome::Ok {
                stdout: status_json(),
            },
            Outcome::Ok {
                stdout: "not json".to_string(),
            },
        ]
    }

    fn status_json() -> String {
        concat!(
            r#"{"messages":1200,"warnings":["row missing"],"chats":40,"#,
            r#""index_age_seconds":733,"last_sync_at":"2026-11-28T14:02:11Z","extra":1}"#,
            "\n",
        )
        .to_string()
    }

    #[test]
    fn start_with_a_binary_runs_status_and_leaves_actions_available() {
        let now = Instant::now();
        let mut state = TrayState::new(now);
        state.next_refresh = now + Duration::from_secs(5);
        let effect = start_found(&mut state, now);

        assert_eq!(effect, Effect::Jobs(vec![Job::Status]));
        assert_eq!(state.binary.as_deref(), Some(Path::new(SIBLING)));
        assert_eq!(state.running, None);
        assert!(state.status_inflight);
        assert_eq!(state.status, StatusLine::Loading);
        assert_eq!(state.outcome, None);
        assert_eq!(state.next_refresh, now + MINUTE);
        assert_eq!(
            render_with(&state, &ALL_ON),
            menu(&["Checking…"], true, false),
            "a status read must not disable actions"
        );
    }

    #[test]
    fn start_without_a_binary_is_not_found_and_disables_actions() {
        let now = Instant::now();
        let mut state = TrayState::new(now);
        let effect = start_missing(&mut state, now);

        assert_eq!(effect, Effect::Jobs(vec![]));
        assert_eq!(state.binary, None);
        assert_eq!(state.running, None);
        assert!(!state.status_inflight);
        assert_eq!(state.status, StatusLine::NotFound);
        assert_eq!(state.next_refresh, now + MINUTE);
        assert_eq!(
            render_with(&state, &ALL_ON),
            menu(&["wame not found — set WAME_BIN"], false, false)
        );
    }

    #[test]
    fn refresh_tick_when_idle_starts_status() {
        let now = Instant::now();
        let deadline = now + MINUTE;
        for elapsed_ms in [0_u64, 1, 59_999, 60_000, 60_001, 120_000] {
            let tick = now + Duration::from_millis(elapsed_ms);
            let mut state = TrayState::new(now);
            state.binary = Some(PathBuf::from(SIBLING));
            state.status = StatusLine::NotBuilt;
            state.next_refresh = deadline;
            state.outcome = Some("kept".to_string());
            let effect = state.refresh_tick(tick);

            if tick < deadline {
                assert_eq!(effect, Effect::Jobs(vec![]), "early {elapsed_ms}");
                assert_eq!(state.next_refresh, deadline, "early {elapsed_ms}");
                assert!(!state.status_inflight, "early {elapsed_ms}");
            } else {
                assert_eq!(effect, Effect::Jobs(vec![Job::Status]), "due {elapsed_ms}");
                assert_eq!(state.next_refresh, tick + MINUTE, "due {elapsed_ms}");
                assert!(state.status_inflight, "due {elapsed_ms}");
            }
            assert_eq!(state.running, None, "{elapsed_ms}");
            assert_eq!(state.status, StatusLine::NotBuilt, "{elapsed_ms}");
            assert_eq!(state.outcome.as_deref(), Some("kept"), "{elapsed_ms}");
        }
    }

    #[test]
    fn refresh_tick_when_busy_skips_and_reschedules() {
        let now = Instant::now();
        let deadline = now + MINUTE;
        let jobs = [
            Job::Status,
            Job::Sync,
            Job::FullSync,
            Job::Doctor,
            Job::ConfigPath,
        ];
        for job in jobs {
            for elapsed_ms in [60_000_u64, 60_001, 90_000] {
                let tick = now + Duration::from_millis(elapsed_ms);
                let mut state = TrayState::new(now);
                state.binary = Some(PathBuf::from(SIBLING));
                state.running = Some(job);
                state.status = StatusLine::Loading;
                state.next_refresh = deadline;
                let effect = state.refresh_tick(tick);
                assert_eq!(effect, Effect::Jobs(vec![]), "{job:?} {elapsed_ms}");
                assert_eq!(state.next_refresh, tick + MINUTE, "{job:?}");
                assert_eq!(state.running, Some(job));
                assert_eq!(state.status, StatusLine::Loading);
                assert!(!state.status_inflight);
            }
        }

        let mut idle_without_binary = TrayState::new(now);
        idle_without_binary.next_refresh = deadline;
        let effect = idle_without_binary.refresh_tick(deadline);
        assert_eq!(effect, Effect::Jobs(vec![]));
        assert_eq!(idle_without_binary.next_refresh, deadline + MINUTE);
        assert_eq!(idle_without_binary.status, StatusLine::Loading);
        assert!(!idle_without_binary.status_inflight);
    }

    #[test]
    fn refresh_deadline_is_not_moved_by_unrelated_events() {
        let now = Instant::now();
        let deadline = now + MINUTE;
        let kept = Check {
            name: "readable".to_string(),
            ok: false,
            detail: "Grant it".to_string(),
        };
        for extra in [
            Duration::ZERO,
            Duration::from_secs(1),
            MINUTE,
            Duration::from_secs(3_600),
        ] {
            let tick = now + extra;
            let mut state = TrayState::new(now);
            state.next_refresh = deadline;
            state.binary = Some(PathBuf::from(SIBLING));
            state.running = Some(Job::Sync);
            state.outcome = Some("kept".to_string());
            state.doctor = vec![kept.clone()];
            state.status = StatusLine::Loading;

            let effect = state.status_done(tick, &Outcome::NotBuilt);
            assert_eq!(effect, Effect::Jobs(vec![]));
            assert_eq!(state.next_refresh, deadline);
            assert_eq!(state.outcome.as_deref(), Some("kept"));
            assert_eq!(state.running, Some(Job::Sync));
            assert_eq!(state.doctor, vec![kept.clone()]);
            assert_eq!(state.binary.as_deref(), Some(Path::new(SIBLING)));
            assert_eq!(state.status, StatusLine::NotBuilt);

            assert_eq!(state.quit(tick), Effect::Exit);
            assert_eq!(state.next_refresh, deadline);
            assert_eq!(state.running, Some(Job::Sync));
            assert_eq!(state.outcome.as_deref(), Some("kept"));
        }
    }

    #[test]
    fn status_done_leaves_outcome_untouched() {
        let now = Instant::now();
        let deadline = now + MINUTE;
        let parsed = StatusSnapshot {
            last_sync_at: Some("2026-11-28T14:02:11Z".to_string()),
            index_age_seconds: 733,
            chats: 40,
            messages: 1200,
            warnings: vec!["row missing".to_string()],
        };
        let expected = [
            (Outcome::NotBuilt, StatusLine::NotBuilt),
            (Outcome::NotFound, StatusLine::NotFound),
            (Outcome::Unexpected, StatusLine::Unexpected),
            (
                Outcome::Busy,
                StatusLine::Error("Sync already running".to_string()),
            ),
            (
                Outcome::Failed {
                    line: "schema is older than this version".to_string(),
                },
                StatusLine::Error("schema is older than this version".to_string()),
            ),
            (
                Outcome::Ok {
                    stdout: status_json(),
                },
                StatusLine::Snapshot(parsed),
            ),
            (
                Outcome::Ok {
                    stdout: "not json".to_string(),
                },
                StatusLine::Unexpected,
            ),
        ];

        for (outcome, status) in expected {
            let mut state = TrayState::new(now);
            state.next_refresh = deadline;
            state.binary = Some(PathBuf::from(SIBLING));
            state.running = Some(Job::FullSync);
            state.outcome = Some("kept".to_string());
            state.status_inflight = true;
            let effect = state.status_done(now + Duration::from_secs(90), &outcome);
            assert_eq!(effect, Effect::Jobs(vec![]), "{outcome:?}");
            assert!(!state.status_inflight, "{outcome:?}");
            assert_eq!(state.outcome.as_deref(), Some("kept"), "{outcome:?}");
            assert_eq!(state.status, status, "{outcome:?}");
            assert_eq!(state.next_refresh, deadline, "{outcome:?}");
            assert_eq!(state.running, Some(Job::FullSync), "{outcome:?}");
            assert_eq!(
                state.binary.as_deref(),
                Some(Path::new(SIBLING)),
                "{outcome:?}"
            );
        }
    }

    #[test]
    fn rendered_lines_for_every_status_variant() {
        let now = Instant::now();
        let cases = [
            (StatusLine::Loading, "Checking…", true),
            (StatusLine::NotBuilt, "Index not built", true),
            (StatusLine::NotFound, "wame not found — set WAME_BIN", false),
            (StatusLine::Unexpected, "Unexpected output from wame", true),
            (
                StatusLine::Error("schema is older than this version".to_string()),
                "schema is older than this version",
                true,
            ),
            (StatusLine::Error(String::new()), "", true),
            (
                StatusLine::Snapshot(snapshot(733, 40, 1_200, &[])),
                "Last sync 12 min ago · 40 chats · 1,200 messages",
                true,
            ),
        ];
        for (status, text, binary_present) in cases {
            let mut state = TrayState::new(now);
            state.status = status;
            if binary_present {
                state.binary = Some(PathBuf::from(SIBLING));
            }
            assert_eq!(
                render_with(&state, &ALL_ON),
                menu(&[text], binary_present, false),
                "{text}"
            );
        }

        // With every row wired, "Index not built" keeps the sync actions
        // available (spec US1 scenario 2).
        let mut not_built = TrayState::new(now);
        not_built.status = StatusLine::NotBuilt;
        not_built.binary = Some(PathBuf::from(SIBLING));
        assert_eq!(
            render_with(&not_built, &ALL_ON),
            menu(&["Index not built"], true, false)
        );
    }

    #[test]
    fn snapshot_lines_cover_age_buckets_counts_and_warnings() {
        let now = Instant::now();
        for &(age, age_text) in AGES {
            for &(chats, chats_text) in COUNTS {
                for &(messages, messages_text) in COUNTS {
                    let expected = format!(
                        "Last sync {age_text} · {chats_text} chats · {messages_text} messages"
                    );
                    let mut state = TrayState::new(now);
                    state.binary = Some(PathBuf::from(SIBLING));
                    state.status = StatusLine::Snapshot(snapshot(age, chats, messages, &[]));
                    assert_eq!(
                        render_with(&state, &ALL_ON),
                        menu(&[&expected], true, false),
                        "age {age} chats {chats} messages {messages}"
                    );
                }
            }
        }

        let warned = [
            (vec!["a".to_string()], " · 1 warnings"),
            (vec!["a".to_string(), "b".to_string()], " · 2 warnings"),
            (vec![String::new(), String::new()], " · 2 warnings"),
            (vec!["w".to_string(); 1_000], " · 1,000 warnings"),
        ];
        for (warnings, suffix) in warned {
            let mut snapshot = snapshot(733, 40, 1_200, &[]);
            snapshot.warnings = warnings;
            let mut state = TrayState::new(now);
            state.binary = Some(PathBuf::from(SIBLING));
            state.status = StatusLine::Snapshot(snapshot);
            let expected = format!("Last sync 12 min ago · 40 chats · 1,200 messages{suffix}");
            assert_eq!(render_with(&state, &ALL_ON)[0], disabled(&expected));
        }
    }

    #[test]
    fn outcome_and_doctor_failures_render_as_disabled_lines() {
        let now = Instant::now();
        let mut state = TrayState::new(now);
        state.binary = Some(PathBuf::from(SIBLING));
        state.status = StatusLine::Snapshot(snapshot(60, 1, 1_000, &[]));
        state.outcome = Some("Doctor: 2 check(s) failed".to_string());
        state.doctor = vec![
            Check {
                name: "database".to_string(),
                ok: true,
                detail: "fine".to_string(),
            },
            Check {
                name: "readable".to_string(),
                ok: false,
                detail: "Grant it".to_string(),
            },
            Check {
                name: "index".to_string(),
                ok: false,
                detail: "empty".to_string(),
            },
        ];
        assert_eq!(
            render_with(&state, &ALL_ON),
            menu(
                &[
                    "Last sync 1 min ago · 1 chats · 1,000 messages",
                    "Doctor: 2 check(s) failed",
                    "✗ readable: Grant it",
                    "✗ index: empty",
                ],
                true,
                false,
            )
        );
    }

    #[test]
    fn no_binary_disables_every_action_and_quit_stays_enabled() {
        let now = Instant::now();
        let statuses = [
            StatusLine::Loading,
            StatusLine::NotBuilt,
            StatusLine::NotFound,
            StatusLine::Unexpected,
            StatusLine::Error("disk full".to_string()),
            StatusLine::Snapshot(snapshot(0, 0, 0, &[])),
        ];
        for status in statuses {
            for running in [None, Some(Job::Sync), Some(Job::Doctor)] {
                let mut state = TrayState::new(now);
                state.status = status.clone();
                state.running = running;
                let lines = render_with(&state, &ALL_ON);
                assert_eq!(
                    lines.last(),
                    Some(&item("Quit", true)),
                    "{status:?} {running:?}"
                );
                for label in ["Sync now", "Full resync", "Run doctor", "Open data folder"] {
                    assert!(
                        lines.contains(&item(label, false)),
                        "{label} enabled without a binary ({status:?})"
                    );
                    assert!(
                        !lines.contains(&item(label, true)),
                        "{label} enabled without a binary ({status:?})"
                    );
                }
            }
        }

        let mut busy = TrayState::new(now);
        busy.binary = Some(PathBuf::from(SIBLING));
        busy.running = Some(Job::Sync);
        busy.status = StatusLine::NotBuilt;
        assert_eq!(
            render_with(&busy, &ALL_ON),
            menu(&["Index not built"], true, true)
        );
        assert_eq!(
            render_with(&busy, &ALL_ON).last(),
            Some(&item("Quit", true))
        );
    }

    #[test]
    fn menu_enablement_follows_binary_and_running_for_every_job() {
        let now = Instant::now();
        let statuses = [
            (StatusLine::Loading, "Checking…"),
            (StatusLine::NotBuilt, "Index not built"),
            (StatusLine::NotFound, "wame not found — set WAME_BIN"),
            (StatusLine::Unexpected, "Unexpected output from wame"),
            (StatusLine::Error("disk full".to_string()), "disk full"),
            (StatusLine::Error(String::new()), ""),
        ];
        let running_states = [
            None,
            Some(Job::Status),
            Some(Job::Sync),
            Some(Job::FullSync),
            Some(Job::Doctor),
            Some(Job::ConfigPath),
        ];
        for (status, text) in statuses {
            for running in running_states {
                for binary in [None, Some(PathBuf::from(SIBLING))] {
                    let mut state = TrayState::new(now);
                    state.status = status.clone();
                    state.running = running;
                    state.binary = binary.clone();
                    assert_eq!(
                        render_with(&state, &ALL_ON),
                        menu(&[text], binary.is_some(), running.is_some()),
                        "{text:?} running={running:?} binary={}",
                        binary.is_some()
                    );
                }
            }
        }
    }

    #[test]
    fn no_transition_starts_sync_or_full_sync_without_a_user_action() {
        let now = Instant::now();
        let mut state = TrayState::new(now);
        let found = start_found(&mut state, now);
        assert_eq!(found, Effect::Jobs(vec![Job::Status]));

        let mut missing = TrayState::new(now);
        let absent = start_missing(&mut missing, now);
        assert_eq!(absent, Effect::Jobs(vec![]));

        let mut idle = TrayState::new(now);
        idle.binary = Some(PathBuf::from(SIBLING));
        idle.next_refresh = now;
        let refreshed = idle.refresh_tick(now);
        assert_eq!(refreshed, Effect::Jobs(vec![Job::Status]));

        let mut busy = TrayState::new(now);
        busy.binary = Some(PathBuf::from(SIBLING));
        busy.running = Some(Job::FullSync);
        busy.next_refresh = now;
        let skipped = busy.refresh_tick(now);
        assert_eq!(skipped, Effect::Jobs(vec![]));

        let mut effects = vec![found, absent, refreshed, skipped];
        for outcome in sample_outcomes() {
            let mut state = TrayState::new(now);
            state.binary = Some(PathBuf::from(SIBLING));
            state.running = Some(Job::Sync);
            let done = state.status_done(now, &outcome);
            assert_eq!(done, Effect::Jobs(vec![]), "{outcome:?}");
            assert_eq!(state.quit(now), Effect::Exit, "{outcome:?}");
            effects.push(done);
        }

        for elapsed_ms in [0_u64, 59_999, 60_000, 120_000] {
            for running in [None, Some(Job::Sync), Some(Job::Doctor)] {
                let mut state = TrayState::new(now);
                state.next_refresh = now + MINUTE;
                state.running = running;
                state.binary = Some(PathBuf::from(SIBLING));
                effects.push(state.refresh_tick(now + Duration::from_millis(elapsed_ms)));
            }
        }

        for effect in effects {
            let Effect::Jobs(jobs) = effect else {
                continue;
            };
            assert!(
                jobs.iter().all(|job| *job == Job::Status),
                "a transition started a job without a user action: {jobs:?}"
            );
        }
    }

    #[test]
    fn quit_while_busy_exits_without_starting_a_job() {
        let now = Instant::now();
        let deadline = now + MINUTE;
        let mut state = TrayState::new(now);
        state.binary = Some(PathBuf::from(SIBLING));
        state.running = Some(Job::Sync);
        state.outcome = Some("Syncing…".to_string());
        state.next_refresh = deadline;
        state.status = StatusLine::Snapshot(snapshot(60, 2, 3, &[]));

        assert_eq!(state.quit(now + Duration::from_secs(3)), Effect::Exit);
        assert_eq!(state.running, Some(Job::Sync));
        assert_eq!(state.outcome.as_deref(), Some("Syncing…"));
        assert_eq!(state.next_refresh, deadline);
        assert_eq!(state.binary.as_deref(), Some(Path::new(SIBLING)));
    }

    #[test]
    fn refresh_while_status_is_in_flight_skips_until_status_done() {
        let now = Instant::now();
        let mut state = TrayState::new(now);
        let started = start_found(&mut state, now);
        assert_eq!(started, Effect::Jobs(vec![Job::Status]));
        assert!(state.status_inflight);
        assert_eq!(state.running, None);
        let deadline = state.next_refresh;

        let during = state.refresh_tick(deadline);
        assert_eq!(during, Effect::Jobs(vec![]));
        assert_eq!(state.next_refresh, deadline + MINUTE);
        assert!(state.status_inflight);
        assert_eq!(state.running, None);

        let done = state.status_done(deadline, &Outcome::NotBuilt);
        assert_eq!(done, Effect::Jobs(vec![]));
        assert!(!state.status_inflight);
        assert_eq!(state.status, StatusLine::NotBuilt);
        assert_eq!(state.next_refresh, deadline + MINUTE);

        let again = state.refresh_tick(state.next_refresh);
        assert_eq!(again, Effect::Jobs(vec![Job::Status]));
        assert!(state.status_inflight);
    }

    #[test]
    fn shipped_wired_enables_sync_doctor_and_open_when_a_binary_is_present() {
        assert_eq!(
            WIRED,
            Wired {
                sync: true,
                doctor: true,
                open_folder: true,
            }
        );
        let now = Instant::now();
        let statuses = [
            StatusLine::Loading,
            StatusLine::NotBuilt,
            StatusLine::NotFound,
            StatusLine::Unexpected,
            StatusLine::Error("disk full".to_string()),
            StatusLine::Snapshot(snapshot(733, 40, 1_200, &["a"])),
        ];
        let running_states = [None, Some(Job::Sync), Some(Job::Doctor), Some(Job::Status)];
        for status in statuses {
            for running in running_states {
                for binary in [None, Some(PathBuf::from(SIBLING))] {
                    for inflight in [false, true] {
                        for outcome in [None, Some("Syncing…".to_string())] {
                            let mut state = TrayState::new(now);
                            state.status = status.clone();
                            state.running = running;
                            state.binary = binary.clone();
                            state.status_inflight = inflight;
                            state.outcome = outcome.clone();
                            let lines = render(&state);
                            assert_eq!(lines, render_with(&state, &WIRED));
                            let actions_on = binary.is_some() && running.is_none();
                            let label = format!(
                                "status={status:?} running={running:?} binary={} inflight={inflight} outcome={outcome:?}",
                                binary.is_some(),
                            );
                            for action in ["Sync now", "Full resync", "Run doctor"] {
                                assert!(
                                    lines.contains(&item(action, actions_on)),
                                    "{action} enabled={actions_on} missing ({label})"
                                );
                                assert!(
                                    !lines.contains(&item(action, !actions_on)),
                                    "{action} enabled={} present ({label})",
                                    !actions_on
                                );
                            }
                            let open_on = binary.is_some();
                            assert!(
                                lines.contains(&item("Open data folder", open_on)),
                                "Open data folder enabled={open_on} missing ({label})"
                            );
                            assert!(
                                !lines.contains(&item("Open data folder", !open_on)),
                                "Open data folder enabled={} present ({label})",
                                !open_on
                            );
                            assert_eq!(lines.last(), Some(&item("Quit", true)), "{label}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn wired_flags_enable_only_their_own_rows() {
        let now = Instant::now();
        let mut state = TrayState::new(now);
        state.binary = Some(PathBuf::from(SIBLING));
        state.status = StatusLine::NotBuilt;
        let lines = render_with(
            &state,
            &Wired {
                sync: true,
                doctor: false,
                open_folder: false,
            },
        );
        assert!(lines.contains(&item("Sync now", true)));
        assert!(lines.contains(&item("Full resync", true)));
        assert!(lines.contains(&item("Run doctor", false)));
        assert!(lines.contains(&item("Open data folder", false)));
        assert_eq!(lines.last(), Some(&item("Quit", true)));

        state.running = Some(Job::Sync);
        let busy = render_with(
            &state,
            &Wired {
                sync: true,
                doctor: true,
                open_folder: true,
            },
        );
        assert!(busy.contains(&item("Sync now", false)));
        assert!(busy.contains(&item("Run doctor", false)));
        assert!(busy.contains(&item("Open data folder", true)));
    }

    #[test]
    fn tray_config_default_pins_the_menu_bar_values() {
        assert_eq!(
            TrayConfig::default(),
            TrayConfig {
                activation_policy: ActivationPolicy::Accessory,
                autosave_name: "dev.wame.tray",
                icon_templated: true,
                icon_size: 36,
                icon_scale: 2.0,
            }
        );
    }

    fn ready(now: Instant) -> TrayState {
        let mut state = TrayState::new(now);
        state.binary = Some(PathBuf::from(SIBLING));
        state.status = StatusLine::Snapshot(snapshot(733, 40, 1_200, &[]));
        state.next_refresh = now + MINUTE;
        state
    }

    #[test]
    fn sync_now_and_full_resync_show_syncing_and_disable_actions() {
        let now = Instant::now();
        let check = |start: fn(&mut TrayState, Instant) -> Effect, job: Job| {
            let mut state = ready(now);
            state.doctor = vec![
                Check {
                    name: "index".to_string(),
                    ok: false,
                    detail: "empty".to_string(),
                },
                Check {
                    name: "readable".to_string(),
                    ok: true,
                    detail: "fine".to_string(),
                },
            ];
            let deadline = state.next_refresh;
            let effect = start(&mut state, now + Duration::from_secs(4));
            assert_eq!(effect, Effect::Jobs(vec![job]));
            assert_eq!(state.running, Some(job));
            assert_eq!(state.outcome.as_deref(), Some("Syncing…"));
            assert!(state.doctor.is_empty(), "{job:?} must clear doctor lines");
            assert!(!state.status_inflight);
            assert_eq!(state.next_refresh, deadline);
            assert_eq!(
                state.status,
                StatusLine::Snapshot(snapshot(733, 40, 1_200, &[]))
            );
            let shown = render_with(&state, &ALL_ON);
            assert!(shown.contains(&disabled("Syncing…")));
            assert!(shown.contains(&item("Sync now", false)), "{job:?}");
            assert!(shown.contains(&item("Full resync", false)), "{job:?}");
            assert!(shown.contains(&item("Run doctor", false)), "{job:?}");
            assert!(shown.contains(&item("Open data folder", true)), "{job:?}");
            assert_eq!(shown.last(), Some(&item("Quit", true)));
            assert!(shown.contains(&disabled(
                "Last sync 12 min ago · 40 chats · 1,200 messages"
            )));
        };
        check(TrayState::sync_now, Job::Sync);
        check(TrayState::full_resync, Job::FullSync);
    }

    #[test]
    fn sync_requests_are_ignored_while_busy_or_without_a_binary() {
        let now = Instant::now();
        let mut busy = ready(now);
        assert_eq!(busy.sync_now(now), Effect::Jobs(vec![Job::Sync]));
        let deadline = busy.next_refresh;
        let again = busy.full_resync(now + Duration::from_secs(1));
        assert_eq!(again, Effect::Jobs(vec![]));
        assert_eq!(busy.running, Some(Job::Sync));
        assert_eq!(busy.outcome.as_deref(), Some("Syncing…"));
        assert_eq!(busy.next_refresh, deadline);
        assert_eq!(
            busy.sync_now(now + Duration::from_secs(2)),
            Effect::Jobs(vec![])
        );
        assert_eq!(busy.running, Some(Job::Sync));

        let mut missing = TrayState::new(now);
        missing.next_refresh = now + MINUTE;
        assert_eq!(missing.sync_now(now), Effect::Jobs(vec![]));
        assert_eq!(missing.full_resync(now), Effect::Jobs(vec![]));
        assert_eq!(missing.running, None);
        assert_eq!(missing.outcome, None);
        assert_eq!(missing.next_refresh, now + MINUTE);
        assert!(!missing.status_inflight);
    }

    #[test]
    fn finished_sync_sets_the_outcome_and_refreshes_status() {
        let now = Instant::now();
        let long = "n".repeat(81);
        let rows = vec![
            (
                Outcome::Ok {
                    stdout: String::new(),
                },
                "Sync finished",
            ),
            (
                Outcome::Ok {
                    stdout: "error: ignored".to_string(),
                },
                "Sync finished",
            ),
            (
                Outcome::Ok {
                    stdout: status_json(),
                },
                "Sync finished",
            ),
            (Outcome::Busy, "Sync already running"),
            (Outcome::NotBuilt, "Index not built"),
            (Outcome::NotFound, "wame not found"),
            (
                Outcome::Failed {
                    line: "disk full".to_string(),
                },
                "disk full",
            ),
            (
                Outcome::Failed {
                    line: String::new(),
                },
                "wame failed",
            ),
            (
                Outcome::Failed {
                    line: "error: still has the prefix".to_string(),
                },
                "error: still has the prefix",
            ),
            (
                Outcome::Failed {
                    line: "índice dañado".to_string(),
                },
                "índice dañado",
            ),
            (Outcome::Failed { line: long.clone() }, long.as_str()),
            (Outcome::Unexpected, "Unexpected output from wame"),
        ];
        for (outcome, phrase) in &rows {
            let check = |start: fn(&mut TrayState, Instant) -> Effect, job: Job| {
                let mut state = ready(now);
                let deadline = state.next_refresh;
                assert_eq!(start(&mut state, now), Effect::Jobs(vec![job]), "{phrase}");
                let effect = state.sync_done(now + Duration::from_secs(2), outcome);
                assert_eq!(effect, Effect::Jobs(vec![Job::Status]), "{job:?} {phrase}");
                assert_eq!(state.running, None, "{job:?} {phrase}");
                assert_eq!(state.outcome.as_deref(), Some(*phrase), "{job:?}");
                assert!(state.status_inflight, "{job:?} {phrase}");
                assert_eq!(state.next_refresh, deadline, "{job:?} {phrase}");
                assert_eq!(
                    state.status,
                    StatusLine::Snapshot(snapshot(733, 40, 1_200, &[])),
                    "{phrase} must not replace the status row"
                );
                assert!(
                    render_with(&state, &ALL_ON).contains(&disabled(phrase)),
                    "{phrase}"
                );
                let refreshed = state.status_done(now + Duration::from_secs(3), &Outcome::NotBuilt);
                assert_eq!(refreshed, Effect::Jobs(vec![]));
                assert_eq!(state.outcome.as_deref(), Some(*phrase));
                assert_eq!(state.status, StatusLine::NotBuilt);
                assert!(!state.status_inflight);
                assert_eq!(state.next_refresh, deadline);
            };
            check(TrayState::sync_now, Job::Sync);
            check(TrayState::full_resync, Job::FullSync);
        }
    }

    #[test]
    fn failure_line_persists_across_refresh_ticks_until_the_next_user_action() {
        let now = Instant::now();
        let failure = "schema is older than this version";
        let check = |start: fn(&mut TrayState, Instant) -> Effect,
                     next_action: fn(&mut TrayState, Instant) -> Effect,
                     job: Job| {
            let mut state = ready(now);
            let deadline = state.next_refresh;
            assert_eq!(
                start(&mut state, now + Duration::from_secs(1)),
                Effect::Jobs(vec![job])
            );
            let finished = state.sync_done(
                now + Duration::from_secs(9),
                &Outcome::Failed {
                    line: failure.to_string(),
                },
            );
            assert_eq!(finished, Effect::Jobs(vec![Job::Status]));
            assert_eq!(state.outcome.as_deref(), Some(failure));
            assert_eq!(state.running, None);
            assert!(state.status_inflight);
            assert_eq!(state.next_refresh, deadline);

            let early = state.refresh_tick(now + Duration::from_secs(12));
            assert_eq!(early, Effect::Jobs(vec![]));
            assert_eq!(state.next_refresh, deadline);
            assert_eq!(state.outcome.as_deref(), Some(failure));

            let skipped = state.refresh_tick(deadline);
            assert_eq!(skipped, Effect::Jobs(vec![]));
            assert_eq!(state.next_refresh, deadline + MINUTE);
            assert!(state.status_inflight);
            assert_eq!(state.outcome.as_deref(), Some(failure));

            assert_eq!(state.quit(deadline + Duration::from_secs(1)), Effect::Exit);
            assert_eq!(state.outcome.as_deref(), Some(failure));
            assert_eq!(state.next_refresh, deadline + MINUTE);

            let refreshed = state.status_done(
                deadline + Duration::from_secs(2),
                &Outcome::Ok {
                    stdout: status_json(),
                },
            );
            assert_eq!(refreshed, Effect::Jobs(vec![]));
            assert!(!state.status_inflight);
            assert_eq!(state.outcome.as_deref(), Some(failure));
            assert_eq!(
                render(&state)[0],
                disabled("Last sync 12 min ago · 40 chats · 1,200 messages · 1 warnings")
            );
            assert!(render(&state).contains(&disabled(failure)));
            assert!(render(&state).contains(&item("Sync now", true)));

            let still_early = state.refresh_tick(deadline + Duration::from_secs(30));
            assert_eq!(still_early, Effect::Jobs(vec![]));
            assert_eq!(state.outcome.as_deref(), Some(failure));
            assert_eq!(state.next_refresh, deadline + MINUTE);

            let due = state.refresh_tick(deadline + MINUTE);
            assert_eq!(due, Effect::Jobs(vec![Job::Status]));
            assert_eq!(state.outcome.as_deref(), Some(failure));
            let after_due = state.status_done(deadline + MINUTE, &Outcome::NotBuilt);
            assert_eq!(after_due, Effect::Jobs(vec![]));
            assert_eq!(state.status, StatusLine::NotBuilt);
            assert_eq!(state.outcome.as_deref(), Some(failure));
            assert!(render(&state).contains(&disabled("Index not built")));
            assert!(render(&state).contains(&disabled(failure)));

            state.doctor = vec![Check {
                name: "layout".to_string(),
                ok: false,
                detail: "mismatch".to_string(),
            }];
            let started = next_action(&mut state, deadline + MINUTE + Duration::from_secs(5));
            assert!(
                matches!(started, Effect::Jobs(jobs) if jobs.len() == 1 && jobs[0] != Job::Status)
            );
            assert_eq!(state.outcome.as_deref(), Some("Syncing…"));
            assert!(state.doctor.is_empty());
            assert!(render_with(&state, &ALL_ON).contains(&disabled("Syncing…")));
            assert!(
                !render_with(&state, &ALL_ON)
                    .iter()
                    .any(|line| line == &disabled(failure))
            );
        };
        check(TrayState::sync_now, TrayState::full_resync, Job::Sync);
        check(TrayState::full_resync, TrayState::sync_now, Job::FullSync);
    }

    #[test]
    fn sync_done_is_a_no_op_unless_that_sync_is_running() {
        let now = Instant::now();
        for running in [
            None,
            Some(Job::Status),
            Some(Job::Doctor),
            Some(Job::ConfigPath),
        ] {
            let mut state = ready(now);
            state.running = running;
            state.outcome = Some("kept".to_string());
            state.doctor = vec![Check {
                name: "index".to_string(),
                ok: false,
                detail: "empty".to_string(),
            }];
            let deadline = state.next_refresh;
            let effect = state.sync_done(
                now,
                &Outcome::Failed {
                    line: "disk full".to_string(),
                },
            );
            assert_eq!(effect, Effect::Jobs(vec![]), "{running:?}");
            assert_eq!(state.running, running, "{running:?}");
            assert_eq!(state.outcome.as_deref(), Some("kept"), "{running:?}");
            assert!(!state.status_inflight, "{running:?}");
            assert_eq!(state.next_refresh, deadline);
            assert_eq!(state.doctor.len(), 1);
        }

        let mut state = ready(now);
        assert_eq!(state.sync_now(now), Effect::Jobs(vec![Job::Sync]));
        state.status_inflight = true;
        let deadline = state.next_refresh;
        let effect = state.sync_done(now, &Outcome::NotBuilt);
        assert_eq!(effect, Effect::Jobs(vec![]));
        assert!(state.refresh_pending);
        assert_eq!(state.running, None);
        assert_eq!(state.outcome.as_deref(), Some("Index not built"));
        assert!(state.status_inflight);
        assert_eq!(state.next_refresh, deadline);

        let follow = state.status_done(now, &Outcome::NotBuilt);
        assert_eq!(follow, Effect::Jobs(vec![Job::Status]));
        assert!(state.status_inflight);
        assert!(!state.refresh_pending);
        assert_eq!(state.outcome.as_deref(), Some("Index not built"));
        assert_eq!(state.next_refresh, deadline);

        let second = state.status_done(now, &Outcome::NotBuilt);
        assert_eq!(second, Effect::Jobs(vec![]));
        assert!(!state.status_inflight);
        assert!(!state.refresh_pending);
        assert_eq!(state.outcome.as_deref(), Some("Index not built"));
        assert_eq!(state.next_refresh, deadline);

        let mut state = ready(now);
        assert_eq!(state.full_resync(now), Effect::Jobs(vec![Job::FullSync]));
        state.binary = None;
        let effect = state.sync_done(
            now,
            &Outcome::Ok {
                stdout: String::new(),
            },
        );
        assert_eq!(effect, Effect::Jobs(vec![]));
        assert_eq!(state.running, None);
        assert_eq!(state.outcome.as_deref(), Some("Sync finished"));
        assert!(!state.status_inflight);
        assert!(!state.refresh_pending);
    }

    #[test]
    fn empty_failure_line_is_wame_failed() {
        let now = Instant::now();
        let mut state = ready(now);
        assert_eq!(state.sync_now(now), Effect::Jobs(vec![Job::Sync]));
        let effect = state.sync_done(
            now,
            &Outcome::Failed {
                line: String::new(),
            },
        );
        assert_eq!(effect, Effect::Jobs(vec![Job::Status]));
        assert_eq!(state.outcome.as_deref(), Some("wame failed"));
        assert!(render(&state).contains(&disabled("wame failed")));
        assert!(!render(&state).contains(&disabled("")));
    }

    #[test]
    fn shipped_menu_enables_run_doctor_when_idle_with_a_binary() {
        let now = Instant::now();
        let mut state = ready(now);
        let lines = render(&state);
        assert!(
            lines.contains(&item("Run doctor", true)),
            "idle with a binary must enable Run doctor"
        );
        assert!(
            !lines.contains(&item("Run doctor", false)),
            "idle with a binary must not also show Run doctor disabled"
        );
        assert!(lines.contains(&item("Open data folder", true)));
        assert!(!lines.contains(&item("Open data folder", false)));

        state.running = Some(Job::Sync);
        let busy = render(&state);
        assert!(busy.contains(&item("Run doctor", false)));
        assert!(!busy.contains(&item("Run doctor", true)));
        assert!(busy.contains(&item("Sync now", false)));
        assert!(busy.contains(&item("Open data folder", true)));
        assert!(!busy.contains(&item("Open data folder", false)));

        state.running = None;
        state.binary = None;
        let missing = render(&state);
        assert!(missing.contains(&item("Run doctor", false)));
        assert!(!missing.contains(&item("Run doctor", true)));
        assert!(missing.contains(&item("Open data folder", false)));
        assert!(!missing.contains(&item("Open data folder", true)));
        assert_eq!(missing.last(), Some(&item("Quit", true)));
    }

    /// Advice research.md T8 requires on a failed readable check. Written here
    /// as the expected menu text, not taken from `parse_doctor`.
    const READABLE_ADVICE: &str = "Grant Full Disk Access to the app that launched \
wame-tray (System Settings \u{2192} Privacy & Security)";

    const CHECK_NAMES: [&str; 4] = ["database", "readable", "layout", "index"];

    fn summary_for(failures: usize) -> &'static str {
        match failures {
            0 => "Doctor: all checks ok",
            1 => "Doctor: 1 check(s) failed",
            2 => "Doctor: 2 check(s) failed",
            3 => "Doctor: 3 check(s) failed",
            4 => "Doctor: 4 check(s) failed",
            _ => panic!("failure count {failures} is outside the four checks"),
        }
    }

    fn fail_line(name: &str) -> String {
        let detail = match name {
            "readable" => READABLE_ADVICE,
            "database" | "layout" | "index" => "broken",
            other => panic!("unknown check {other}"),
        };
        format!("\u{2717} {name}: {detail}")
    }

    fn cross_lines(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .filter_map(|line| match line {
                Line::Item { text, .. } if text.starts_with('\u{2717}') => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn doctor_done_summarises_every_mix_of_the_four_checks() {
        let now = Instant::now();
        for mask in 0u32..16 {
            let failing: Vec<&str> = CHECK_NAMES
                .into_iter()
                .enumerate()
                .filter(|(index, _)| mask & (1 << index) != 0)
                .map(|(_, name)| name)
                .collect();
            let mut stdout_lines = Vec::new();
            for name in CHECK_NAMES {
                if failing.contains(&name) {
                    stdout_lines.push(format!("{name}: FAIL broken"));
                } else {
                    stdout_lines.push(format!("{name}: ok kept"));
                }
            }
            stdout_lines.push("warning: skipped".to_string());
            stdout_lines.push("other: FAIL nope".to_string());
            let stdout = stdout_lines.join("\n");

            let mut state = ready(now);
            state.outcome = Some("Sync finished".to_string());
            state.doctor = vec![Check {
                name: "layout".to_string(),
                ok: false,
                detail: "old".to_string(),
            }];
            let deadline = state.next_refresh;
            assert_eq!(
                state.run_doctor(now + Duration::from_secs(2)),
                Effect::Jobs(vec![Job::Doctor]),
                "mask {mask}"
            );
            assert_eq!(state.running, Some(Job::Doctor), "mask {mask}");
            assert_eq!(
                state.outcome.as_deref(),
                Some("Running doctor\u{2026}"),
                "mask {mask}"
            );
            assert!(
                state.doctor.is_empty(),
                "mask {mask} must clear old doctor lines"
            );
            assert!(!state.status_inflight, "mask {mask}");
            assert_eq!(state.next_refresh, deadline, "mask {mask}");
            assert_eq!(
                state.status,
                StatusLine::Snapshot(snapshot(733, 40, 1_200, &[])),
                "mask {mask}"
            );
            let running_menu = render_with(&state, &ALL_ON);
            assert!(
                running_menu.contains(&disabled("Running doctor\u{2026}")),
                "mask {mask}"
            );
            assert!(
                running_menu.contains(&item("Run doctor", false)),
                "mask {mask}"
            );
            assert!(
                running_menu.contains(&item("Sync now", false)),
                "mask {mask}"
            );
            assert!(
                running_menu.contains(&item("Full resync", false)),
                "mask {mask}"
            );
            assert!(cross_lines(&running_menu).is_empty(), "mask {mask}");

            let effect = state.doctor_done(now + Duration::from_secs(5), &Outcome::Ok { stdout });
            assert_eq!(effect, Effect::Jobs(vec![Job::Status]), "mask {mask}");
            assert_eq!(state.running, None, "mask {mask}");
            assert!(state.status_inflight, "mask {mask}");
            assert!(!state.refresh_pending, "mask {mask}");
            assert_eq!(state.next_refresh, deadline, "mask {mask}");
            assert_eq!(
                state.status,
                StatusLine::Snapshot(snapshot(733, 40, 1_200, &[])),
                "mask {mask} must not replace the status row"
            );
            let summary = summary_for(failing.len());
            assert_eq!(state.outcome.as_deref(), Some(summary), "mask {mask}");
            let stored: Vec<&str> = state
                .doctor
                .iter()
                .map(|check| check.name.as_str())
                .collect();
            assert_eq!(stored, failing, "mask {mask}");
            assert!(state.doctor.iter().all(|check| !check.ok), "mask {mask}");

            let shown = render_with(&state, &ALL_ON);
            assert!(shown.contains(&disabled(summary)), "mask {mask}");
            assert!(
                !shown.contains(&disabled("Running doctor\u{2026}")),
                "mask {mask}"
            );
            let expected: Vec<String> = failing.iter().copied().map(fail_line).collect();
            assert_eq!(cross_lines(&shown), expected, "mask {mask}");
            let texts: Vec<&str> = shown
                .iter()
                .filter_map(|line| match line {
                    Line::Item { text, .. } => Some(text.as_str()),
                    Line::Separator => None,
                })
                .collect();
            assert!(
                !texts.iter().any(|text| text.contains("kept")),
                "mask {mask}"
            );
            assert!(
                !texts.iter().any(|text| text.contains("skipped")),
                "mask {mask}"
            );
            assert!(
                !texts.iter().any(|text| text.contains("nope")),
                "mask {mask}"
            );
            assert!(
                !texts.iter().any(|text| text.contains(": old")),
                "mask {mask}"
            );
            if failing.contains(&"readable") {
                assert!(
                    texts.iter().any(|text| text.contains(READABLE_ADVICE)),
                    "mask {mask}"
                );
                assert!(
                    !texts
                        .iter()
                        .any(|text| text.starts_with("\u{2717} readable:")
                            && text.contains("broken")),
                    "mask {mask}"
                );
            }
            assert!(shown.contains(&item("Run doctor", true)), "mask {mask}");
            assert!(shown.contains(&item("Sync now", true)), "mask {mask}");

            let refreshed = state.status_done(now + Duration::from_secs(6), &Outcome::NotBuilt);
            assert_eq!(refreshed, Effect::Jobs(vec![]), "mask {mask}");
            assert_eq!(state.outcome.as_deref(), Some(summary), "mask {mask}");
            assert_eq!(state.status, StatusLine::NotBuilt, "mask {mask}");
            assert!(!state.status_inflight, "mask {mask}");
            assert_eq!(state.next_refresh, deadline, "mask {mask}");
            let after = render_with(&state, &ALL_ON);
            assert!(after.contains(&disabled(summary)), "mask {mask}");
            assert_eq!(cross_lines(&after), expected, "mask {mask}");
        }
    }

    #[test]
    fn repeated_fail_lines_each_count_and_keep_stdout_order() {
        let now = Instant::now();
        let stdout = "\
index: FAIL first\n\
database: ok\n\
index: FAIL second\n\
readable: FAIL denied\n";
        let mut state = ready(now);
        assert_eq!(state.run_doctor(now), Effect::Jobs(vec![Job::Doctor]));
        let effect = state.doctor_done(
            now,
            &Outcome::Ok {
                stdout: stdout.to_string(),
            },
        );
        assert_eq!(effect, Effect::Jobs(vec![Job::Status]));
        assert_eq!(state.outcome.as_deref(), Some("Doctor: 3 check(s) failed"));
        assert_eq!(
            cross_lines(&render_with(&state, &ALL_ON)),
            vec![
                "\u{2717} index: first".to_string(),
                "\u{2717} index: second".to_string(),
                format!("\u{2717} readable: {READABLE_ADVICE}"),
            ]
        );
        let shown = render_with(&state, &ALL_ON);
        assert!(
            !shown
                .iter()
                .any(|line| matches!(line, Line::Item { text, .. } if text.contains("denied")))
        );
    }

    #[test]
    fn doctor_lines_clear_when_a_new_action_starts() {
        let now = Instant::now();
        let stdout = "index: FAIL stale\nreadable: FAIL Operation not permitted\n";
        let mut state = ready(now);
        assert_eq!(state.run_doctor(now), Effect::Jobs(vec![Job::Doctor]));
        assert_eq!(
            state.doctor_done(
                now,
                &Outcome::Ok {
                    stdout: stdout.to_string(),
                },
            ),
            Effect::Jobs(vec![Job::Status])
        );
        assert!(state.status_inflight);
        assert_eq!(
            state.sync_now(now + Duration::from_secs(1)),
            Effect::Jobs(vec![Job::Sync])
        );
        assert_eq!(state.outcome.as_deref(), Some("Syncing\u{2026}"));
        assert!(state.doctor.is_empty());
        let shown = render_with(&state, &ALL_ON);
        assert!(shown.contains(&disabled("Syncing\u{2026}")));
        assert!(cross_lines(&shown).is_empty());
        assert!(!shown.iter().any(|line| {
            matches!(line, Line::Item { text, .. } if text.contains("check") || text.contains("stale"))
        }));

        let mut state = ready(now);
        assert_eq!(state.run_doctor(now), Effect::Jobs(vec![Job::Doctor]));
        assert_eq!(
            state.doctor_done(
                now,
                &Outcome::Ok {
                    stdout: stdout.to_string(),
                },
            ),
            Effect::Jobs(vec![Job::Status])
        );
        assert_eq!(
            state.status_done(now, &Outcome::NotBuilt),
            Effect::Jobs(vec![])
        );
        assert_eq!(state.run_doctor(now), Effect::Jobs(vec![Job::Doctor]));
        assert!(state.doctor.is_empty());
        assert_eq!(state.outcome.as_deref(), Some("Running doctor\u{2026}"));
        let again = render_with(&state, &ALL_ON);
        assert!(again.contains(&disabled("Running doctor\u{2026}")));
        assert!(cross_lines(&again).is_empty());
        assert!(again.contains(&item("Run doctor", false)));
        assert!(again.contains(&item("Sync now", false)));
        assert!(again.contains(&item("Full resync", false)));
        assert!(again.contains(&item("Open data folder", true)));
    }

    #[test]
    fn doctor_lines_persist_across_refresh_ticks_until_the_next_action() {
        let now = Instant::now();
        let mut state = ready(now);
        let deadline = state.next_refresh;
        assert_eq!(state.run_doctor(now), Effect::Jobs(vec![Job::Doctor]));
        assert_eq!(
            state.doctor_done(
                now + Duration::from_secs(2),
                &Outcome::Ok {
                    stdout: "layout: FAIL mismatch\n".to_string(),
                },
            ),
            Effect::Jobs(vec![Job::Status])
        );
        assert_eq!(state.outcome.as_deref(), Some("Doctor: 1 check(s) failed"));
        assert_eq!(state.next_refresh, deadline);

        let skipped = state.refresh_tick(deadline);
        assert_eq!(skipped, Effect::Jobs(vec![]));
        assert_eq!(state.next_refresh, deadline + MINUTE);
        assert!(state.status_inflight);
        assert_eq!(state.outcome.as_deref(), Some("Doctor: 1 check(s) failed"));

        assert_eq!(
            state.status_done(deadline, &Outcome::NotBuilt),
            Effect::Jobs(vec![])
        );
        assert!(render(&state).contains(&disabled("\u{2717} layout: mismatch")));
        assert!(render(&state).contains(&disabled("Doctor: 1 check(s) failed")));

        let early = state.refresh_tick(deadline + Duration::from_secs(10));
        assert_eq!(early, Effect::Jobs(vec![]));
        assert_eq!(state.next_refresh, deadline + MINUTE);
        assert!(render(&state).contains(&disabled("\u{2717} layout: mismatch")));

        let due = state.refresh_tick(deadline + MINUTE);
        assert_eq!(due, Effect::Jobs(vec![Job::Status]));
        assert!(render(&state).contains(&disabled("\u{2717} layout: mismatch")));
        assert_eq!(
            state.status_done(deadline + MINUTE, &Outcome::NotBuilt),
            Effect::Jobs(vec![])
        );
        assert_eq!(state.status, StatusLine::NotBuilt);
        assert!(render(&state).contains(&disabled("Doctor: 1 check(s) failed")));
        assert!(render(&state).contains(&disabled("\u{2717} layout: mismatch")));

        assert_eq!(
            state.full_resync(deadline + MINUTE + Duration::from_secs(1)),
            Effect::Jobs(vec![Job::FullSync])
        );
        assert!(state.doctor.is_empty());
        assert_eq!(state.outcome.as_deref(), Some("Syncing\u{2026}"));
        let cleared = render_with(&state, &ALL_ON);
        assert!(cross_lines(&cleared).is_empty());
        assert!(!cleared.iter().any(|line| {
            matches!(line, Line::Item { text, .. } if text.contains("mismatch") || text.contains("check(s)"))
        }));
    }

    #[test]
    fn doctor_requests_are_ignored_while_busy_or_without_a_binary() {
        let now = Instant::now();
        for running in [
            Some(Job::Sync),
            Some(Job::FullSync),
            Some(Job::Doctor),
            Some(Job::Status),
            Some(Job::ConfigPath),
        ] {
            let mut state = ready(now);
            state.running = running;
            state.outcome = Some("kept".to_string());
            state.doctor = vec![Check {
                name: "index".to_string(),
                ok: false,
                detail: "stale".to_string(),
            }];
            let deadline = state.next_refresh;
            assert_eq!(state.run_doctor(now), Effect::Jobs(vec![]), "{running:?}");
            assert_eq!(state.running, running, "{running:?}");
            assert_eq!(state.outcome.as_deref(), Some("kept"), "{running:?}");
            assert_eq!(state.doctor.len(), 1, "{running:?}");
            assert_eq!(state.next_refresh, deadline, "{running:?}");
            assert!(!state.status_inflight, "{running:?}");
            assert!(!state.refresh_pending, "{running:?}");
        }

        let mut missing = TrayState::new(now);
        missing.next_refresh = now + MINUTE;
        missing.doctor = vec![Check {
            name: "index".to_string(),
            ok: false,
            detail: "stale".to_string(),
        }];
        assert_eq!(missing.run_doctor(now), Effect::Jobs(vec![]));
        assert_eq!(missing.running, None);
        assert_eq!(missing.outcome, None);
        assert_eq!(missing.doctor.len(), 1);
        assert_eq!(missing.next_refresh, now + MINUTE);
        assert!(!missing.status_inflight);

        let mut state = ready(now);
        assert_eq!(state.run_doctor(now), Effect::Jobs(vec![Job::Doctor]));
        assert_eq!(state.sync_now(now), Effect::Jobs(vec![]));
        assert_eq!(state.full_resync(now), Effect::Jobs(vec![]));
        assert_eq!(state.run_doctor(now), Effect::Jobs(vec![]));
        assert_eq!(state.running, Some(Job::Doctor));
        assert_eq!(state.outcome.as_deref(), Some("Running doctor\u{2026}"));
        assert!(state.doctor.is_empty());
    }

    #[test]
    fn doctor_done_defers_refresh_while_status_is_in_flight() {
        let now = Instant::now();
        let mut state = ready(now);
        let deadline = state.next_refresh;
        assert_eq!(state.run_doctor(now), Effect::Jobs(vec![Job::Doctor]));
        state.status_inflight = true;
        let effect = state.doctor_done(
            now,
            &Outcome::Ok {
                stdout: "database: ok\n".to_string(),
            },
        );
        assert_eq!(effect, Effect::Jobs(vec![]));
        assert!(state.refresh_pending);
        assert!(state.status_inflight);
        assert_eq!(state.running, None);
        assert_eq!(state.outcome.as_deref(), Some("Doctor: all checks ok"));
        assert!(state.doctor.is_empty());
        assert_eq!(state.next_refresh, deadline);

        let follow = state.status_done(now, &Outcome::NotBuilt);
        assert_eq!(follow, Effect::Jobs(vec![Job::Status]));
        assert!(!state.refresh_pending);
        assert!(state.status_inflight);
        assert_eq!(state.outcome.as_deref(), Some("Doctor: all checks ok"));
        assert_eq!(state.next_refresh, deadline);

        let mut state = ready(now);
        let deadline = state.next_refresh;
        assert_eq!(state.run_doctor(now), Effect::Jobs(vec![Job::Doctor]));
        state.binary = None;
        let effect = state.doctor_done(
            now,
            &Outcome::Ok {
                stdout: "database: ok\nindex: FAIL stale\n".to_string(),
            },
        );
        assert_eq!(effect, Effect::Jobs(vec![]));
        assert!(!state.refresh_pending);
        assert!(!state.status_inflight);
        assert_eq!(state.running, None);
        assert_eq!(state.outcome.as_deref(), Some("Doctor: 1 check(s) failed"));
        assert_eq!(state.next_refresh, deadline);
        assert_eq!(state.doctor.len(), 1);
        assert_eq!(state.doctor[0].name, "index");
        assert_eq!(state.doctor[0].detail, "stale");
        assert!(!state.doctor[0].ok);
    }

    #[test]
    fn doctor_done_is_a_no_op_unless_doctor_is_running() {
        let now = Instant::now();
        for running in [
            None,
            Some(Job::Status),
            Some(Job::Sync),
            Some(Job::FullSync),
            Some(Job::ConfigPath),
        ] {
            let mut state = ready(now);
            state.running = running;
            state.outcome = Some("kept".to_string());
            state.doctor = vec![Check {
                name: "index".to_string(),
                ok: false,
                detail: "empty".to_string(),
            }];
            let deadline = state.next_refresh;
            let effect = state.doctor_done(
                now,
                &Outcome::Ok {
                    stdout: "database: FAIL boom\n".to_string(),
                },
            );
            assert_eq!(effect, Effect::Jobs(vec![]), "{running:?}");
            assert_eq!(state.running, running, "{running:?}");
            assert_eq!(state.outcome.as_deref(), Some("kept"), "{running:?}");
            assert_eq!(state.doctor.len(), 1, "{running:?}");
            assert_eq!(state.doctor[0].detail, "empty", "{running:?}");
            assert!(!state.status_inflight, "{running:?}");
            assert!(!state.refresh_pending, "{running:?}");
            assert_eq!(state.next_refresh, deadline, "{running:?}");
        }
    }

    #[test]
    fn doctor_done_maps_non_ok_outcomes_without_check_lines() {
        let now = Instant::now();
        let long = "n".repeat(81);
        let rows = vec![
            (Outcome::Busy, "Sync already running"),
            (Outcome::NotBuilt, "Index not built"),
            (Outcome::NotFound, "wame not found"),
            (
                Outcome::Failed {
                    line: "disk full".to_string(),
                },
                "disk full",
            ),
            (
                Outcome::Failed {
                    line: String::new(),
                },
                "wame failed",
            ),
            (
                Outcome::Failed {
                    line: "error: still has the prefix".to_string(),
                },
                "error: still has the prefix",
            ),
            (Outcome::Unexpected, "Unexpected output from wame"),
            (Outcome::Failed { line: long.clone() }, long.as_str()),
            (
                Outcome::Ok {
                    stdout: String::new(),
                },
                "wame failed",
            ),
            (
                Outcome::Ok {
                    stdout: "warning: nope\n".to_string(),
                },
                "wame failed",
            ),
            (
                Outcome::Ok {
                    stdout: "database: FAILING\n".to_string(),
                },
                "wame failed",
            ),
        ];
        for (outcome, phrase) in &rows {
            let mut state = ready(now);
            state.doctor = vec![Check {
                name: "index".to_string(),
                ok: false,
                detail: "old".to_string(),
            }];
            let deadline = state.next_refresh;
            assert_eq!(
                state.run_doctor(now),
                Effect::Jobs(vec![Job::Doctor]),
                "{phrase}"
            );
            assert!(state.doctor.is_empty(), "{phrase}");
            let effect = state.doctor_done(now + Duration::from_secs(1), outcome);
            assert_eq!(effect, Effect::Jobs(vec![Job::Status]), "{phrase}");
            assert_eq!(state.outcome.as_deref(), Some(*phrase), "{phrase}");
            assert!(state.doctor.is_empty(), "{phrase}");
            assert_eq!(state.running, None, "{phrase}");
            assert!(state.status_inflight, "{phrase}");
            assert_eq!(state.next_refresh, deadline, "{phrase}");
            assert_eq!(
                state.status,
                StatusLine::Snapshot(snapshot(733, 40, 1_200, &[])),
                "{phrase}"
            );
            let shown = render_with(&state, &ALL_ON);
            assert!(shown.contains(&disabled(phrase)), "{phrase}");
            assert!(cross_lines(&shown).is_empty(), "{phrase}");
        }
    }

    #[test]
    fn ok_config_path_maps_to_the_parent_directory() {
        let cases = [
            (
                "/Users/ada/Library/Application Support/wame/config.toml",
                "/Users/ada/Library/Application Support/wame",
            ),
            ("/var/wame/config.toml", "/var/wame"),
            ("/config.toml", "/"),
        ];
        for (path, parent) in cases {
            let plain = Outcome::Ok {
                stdout: path.to_string(),
            };
            assert_eq!(
                super::config_path_parent(&plain).as_deref(),
                Some(Path::new(parent)),
                "{path}"
            );
            let trailed = Outcome::Ok {
                stdout: format!("{path}\n"),
            };
            assert_eq!(
                super::config_path_parent(&trailed).as_deref(),
                Some(Path::new(parent)),
                "trailing newline {path}"
            );
        }

        for stdout in ["", "\n", "\r\n"] {
            let outcome = Outcome::Ok {
                stdout: stdout.to_string(),
            };
            assert_eq!(
                super::config_path_parent(&outcome),
                None,
                "empty output {stdout:?}"
            );
        }

        let not_ok = [
            Outcome::Busy,
            Outcome::NotBuilt,
            Outcome::NotFound,
            Outcome::Unexpected,
            Outcome::Failed {
                line: "/var/wame/config.toml".to_string(),
            },
        ];
        for outcome in not_ok {
            assert_eq!(super::config_path_parent(&outcome), None, "{outcome:?}");
        }

        // A trailing newline after a directory slash must be dropped before
        // the parent is taken. Leaving it on makes the last component the
        // newline and the parent `/var/wame`.
        let slashed = Outcome::Ok {
            stdout: "/var/wame/\n".to_string(),
        };
        assert_eq!(
            super::config_path_parent(&slashed).as_deref(),
            Some(Path::new("/var"))
        );
    }

    #[test]
    fn quit_while_busy_yields_exit_and_records_no_kill() {
        let now = Instant::now();
        let mut recorded = Vec::new();
        for job in [
            Job::Status,
            Job::Sync,
            Job::FullSync,
            Job::Doctor,
            Job::ConfigPath,
        ] {
            let mut state = ready(now);
            state.running = Some(job);
            state.outcome = Some("Syncing…".to_string());
            state.doctor = vec![Check {
                name: "index".to_string(),
                ok: false,
                detail: "stale".to_string(),
            }];
            let deadline = state.next_refresh;
            let effect = state.quit(now + Duration::from_secs(3));
            match &effect {
                Effect::Exit => recorded.push("exit".to_string()),
                Effect::Jobs(jobs) => {
                    for started in jobs {
                        recorded.push(format!("job:{started:?}"));
                    }
                }
            }
            assert_eq!(effect, Effect::Exit, "{job:?}");
            assert_eq!(state.running, Some(job), "{job:?}");
            assert_eq!(state.outcome.as_deref(), Some("Syncing…"), "{job:?}");
            assert_eq!(state.doctor.len(), 1, "{job:?}");
            assert_eq!(state.next_refresh, deadline, "{job:?}");
            assert!(!state.status_inflight, "{job:?}");
            assert!(!state.refresh_pending, "{job:?}");
        }
        assert!(
            recorded.iter().all(|entry| entry == "exit"),
            "quit recorded something other than exit: {recorded:?}"
        );
        assert!(
            recorded.iter().all(|entry| !entry.contains("kill")),
            "quit recorded a kill: {recorded:?}"
        );
    }

    #[test]
    fn open_data_folder_starts_config_path_when_idle_with_a_binary() {
        let now = Instant::now();
        let mut state = ready(now);
        state.doctor = vec![Check {
            name: "index".to_string(),
            ok: false,
            detail: "stale".to_string(),
        }];
        state.outcome = Some("Sync finished".to_string());
        let deadline = state.next_refresh;
        let effect = state.open_data_folder(now + Duration::from_secs(2));
        assert_eq!(effect, Effect::Jobs(vec![Job::ConfigPath]));
        assert_eq!(state.running, None);
        assert_eq!(state.doctor.len(), 1);
        assert_eq!(state.doctor[0].detail, "stale");
        assert_eq!(state.outcome.as_deref(), Some("Sync finished"));
        assert_eq!(state.next_refresh, deadline);
        assert!(!state.status_inflight);
        assert!(!state.refresh_pending);
        assert_eq!(
            state.status,
            StatusLine::Snapshot(snapshot(733, 40, 1_200, &[]))
        );
        let shown = render_with(&state, &ALL_ON);
        assert!(shown.contains(&item("Open data folder", true)));
        assert!(shown.contains(&item("Sync now", true)));
        assert!(shown.contains(&item("Full resync", true)));
        assert!(shown.contains(&item("Run doctor", true)));
        assert!(shown.contains(&disabled("Sync finished")));
    }

    #[test]
    fn open_data_folder_runs_beside_a_sync_and_needs_a_binary() {
        let now = Instant::now();
        for running in [Some(Job::Sync), Some(Job::FullSync), Some(Job::Doctor)] {
            let mut state = ready(now);
            state.running = running;
            state.outcome = Some("Syncing…".to_string());
            state.doctor = vec![Check {
                name: "index".to_string(),
                ok: false,
                detail: "stale".to_string(),
            }];
            let deadline = state.next_refresh;
            assert_eq!(
                state.open_data_folder(now),
                Effect::Jobs(vec![Job::ConfigPath]),
                "{running:?}"
            );
            assert_eq!(state.running, running, "{running:?}");
            assert_eq!(state.outcome.as_deref(), Some("Syncing…"), "{running:?}");
            assert_eq!(state.doctor.len(), 1, "{running:?}");
            assert_eq!(state.doctor[0].detail, "stale", "{running:?}");
            assert_eq!(state.next_refresh, deadline, "{running:?}");
            assert!(!state.status_inflight, "{running:?}");
        }

        let mut missing = TrayState::new(now);
        missing.next_refresh = now + MINUTE;
        missing.outcome = Some("kept".to_string());
        missing.doctor = vec![Check {
            name: "index".to_string(),
            ok: false,
            detail: "stale".to_string(),
        }];
        assert_eq!(missing.open_data_folder(now), Effect::Jobs(vec![]));
        assert_eq!(missing.running, None);
        assert_eq!(missing.outcome.as_deref(), Some("kept"));
        assert_eq!(missing.doctor.len(), 1);
        assert_eq!(missing.next_refresh, now + MINUTE);
    }

    #[test]
    fn config_path_ok_keeps_the_outcome_and_does_not_refresh_status() {
        let now = Instant::now();
        let mut state = ready(now);
        state.outcome = Some("Sync finished".to_string());
        state.doctor = vec![Check {
            name: "layout".to_string(),
            ok: false,
            detail: "mismatch".to_string(),
        }];
        let deadline = state.next_refresh;
        let outcome = Outcome::Ok {
            stdout: "/Users/ada/Library/Application Support/wame/config.toml\n".to_string(),
        };
        let effect = state.config_path_done(now + Duration::from_secs(1), &outcome);
        assert_eq!(effect, Effect::Jobs(vec![]));
        assert_eq!(state.running, None);
        assert_eq!(state.outcome.as_deref(), Some("Sync finished"));
        assert_eq!(state.doctor.len(), 1);
        assert_eq!(state.doctor[0].detail, "mismatch");
        assert!(!state.status_inflight);
        assert!(!state.refresh_pending);
        assert_eq!(state.next_refresh, deadline);
        assert_eq!(
            super::config_path_parent(&outcome).as_deref(),
            Some(Path::new("/Users/ada/Library/Application Support/wame"))
        );
    }

    #[test]
    fn config_path_done_sets_a_phrase_only_while_idle() {
        let now = Instant::now();
        let mut state = ready(now);
        state.outcome = Some("earlier".to_string());
        let deadline = state.next_refresh;
        let effect = state.config_path_done(
            now,
            &Outcome::Failed {
                line: "disk full".to_string(),
            },
        );
        assert_eq!(effect, Effect::Jobs(vec![]));
        assert_eq!(state.running, None);
        assert_eq!(state.outcome.as_deref(), Some("disk full"));
        assert!(!state.status_inflight);
        assert_eq!(state.next_refresh, deadline);
        assert!(render(&state).contains(&disabled("disk full")));

        let mut state = ready(now);
        state.outcome = Some("earlier".to_string());
        assert_eq!(
            state.config_path_done(
                now,
                &Outcome::Failed {
                    line: String::new(),
                },
            ),
            Effect::Jobs(vec![])
        );
        assert_eq!(state.outcome.as_deref(), Some("wame failed"));
        assert_eq!(state.running, None);

        for stdout in ["", "\n"] {
            let mut state = ready(now);
            state.outcome = Some("earlier".to_string());
            assert_eq!(
                state.config_path_done(
                    now,
                    &Outcome::Ok {
                        stdout: stdout.to_string(),
                    },
                ),
                Effect::Jobs(vec![]),
                "{stdout:?}"
            );
            assert_eq!(state.outcome.as_deref(), Some("wame failed"), "{stdout:?}");
            assert_eq!(state.running, None, "{stdout:?}");
            assert!(!state.status_inflight, "{stdout:?}");
        }

        let during = [
            Outcome::Failed {
                line: "disk full".to_string(),
            },
            Outcome::Ok {
                stdout: "/var/wame/config.toml\n".to_string(),
            },
            Outcome::Ok {
                stdout: String::new(),
            },
            Outcome::Ok {
                stdout: "\n".to_string(),
            },
        ];
        for outcome in during {
            let mut state = ready(now);
            state.running = Some(Job::Sync);
            state.outcome = Some("Syncing…".to_string());
            state.doctor = vec![Check {
                name: "index".to_string(),
                ok: false,
                detail: "stale".to_string(),
            }];
            let deadline = state.next_refresh;
            assert_eq!(
                state.config_path_done(now, &outcome),
                Effect::Jobs(vec![]),
                "{outcome:?}"
            );
            assert_eq!(state.running, Some(Job::Sync), "{outcome:?}");
            assert_eq!(state.outcome.as_deref(), Some("Syncing…"), "{outcome:?}");
            assert_eq!(state.doctor.len(), 1, "{outcome:?}");
            assert_eq!(state.next_refresh, deadline, "{outcome:?}");
            assert!(!state.status_inflight, "{outcome:?}");
        }
    }
}
