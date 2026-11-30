//! tao event loop and tray-icon glue.
//!
//! The menu text, the deadlines and which jobs may start live in [`model`].
//! This file builds the menu bar, forwards menu clicks, and runs the jobs
//! [`model::Effect`] names on worker threads. It creates no window.

use std::env;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::platform::macos::{ActivationPolicy as TaoActivationPolicy, EventLoopExtMacOS};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use wame_tray::icon;
use wame_tray::launch::{self, LaunchMode};
use wame_tray::locate;
use wame_tray::model::{self, Effect};
use wame_tray::runner::{self, Job, Outcome};

/// What a worker thread may send back. Ids and owned results only: a
/// [`MenuItem`] is not [`Send`].
enum UserEvent {
    Menu(MenuEvent),
    JobDone(Job, Outcome),
}

/// Item versus separator, so a later render can be applied in place.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RowKind {
    Item,
    Separator,
}

struct MenuRows {
    kinds: Vec<RowKind>,
    items: Vec<MenuItem>,
    sync_id: MenuId,
    full_sync_id: MenuId,
    doctor_id: MenuId,
    /// Id of the Open data folder item.
    open_id: MenuId,
    /// Id of the Quit item. [`model::render`] always ends with Quit.
    quit_id: MenuId,
}

/// The loop's memory. The [`TrayIcon`] stays here for the life of `run`;
/// dropping it removes the status item.
struct App {
    config: model::TrayConfig,
    state: model::TrayState,
    tray: Option<TrayIcon>,
    rows: Option<MenuRows>,
    proxy: EventLoopProxy<UserEvent>,
}

fn main() {
    if launch::launch_mode(env::args().skip(1)) == LaunchMode::SyncOnce {
        let exe = env::current_exe().unwrap_or_default();
        let bin = locate::locate(
            env::var_os("WAME_BIN").as_deref(),
            &exe,
            env::var_os("PATH").as_deref(),
            Path::is_file,
        );
        std::process::exit(launch::sync_once(bin.as_deref()));
    }

    let config = model::TrayConfig::default();
    let mut event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    event_loop.set_activation_policy(tao_activation_policy(config.activation_policy));

    let proxy = event_loop.create_proxy();
    let menu_proxy = proxy.clone();
    // muda 0.22 takes `Arc<dyn Fn(MenuEvent) + Send + Sync>`, not a bare closure.
    MenuEvent::set_event_handler(Some(Arc::new(move |event| {
        let _ = menu_proxy.send_event(UserEvent::Menu(event));
    })));

    let mut app = App {
        config,
        state: model::TrayState::new(Instant::now()),
        tray: None,
        rows: None,
        proxy,
    };

    event_loop.run(move |event, _target, control_flow| {
        app.handle(event, control_flow);
        if *control_flow != ControlFlow::Exit {
            *control_flow = ControlFlow::WaitUntil(app.state.next_refresh);
        }
    });
}

fn tao_activation_policy(policy: model::ActivationPolicy) -> TaoActivationPolicy {
    match policy {
        model::ActivationPolicy::Accessory => TaoActivationPolicy::Accessory,
    }
}

fn menu_bar_icon(config: &model::TrayConfig) -> Icon {
    Icon::from_rgba_with_scale(
        icon::glyph(),
        config.icon_size,
        config.icon_size,
        config.icon_scale,
    )
    .unwrap_or_else(|err| panic!("menu-bar icon: {err}"))
}

/// Same item/separator sequence means each row can be updated with
/// `set_text` and `set_enabled`. A different count or kind means the menu
/// has to be rebuilt: outcome and doctor lines insert rows.
fn same_row_layout(current: &[RowKind], lines: &[model::Line]) -> bool {
    current.len() == lines.len()
        && current
            .iter()
            .zip(lines)
            .all(|(kind, line)| *kind == row_kind(line))
}

fn row_kind(line: &model::Line) -> RowKind {
    match line {
        model::Line::Item { .. } => RowKind::Item,
        model::Line::Separator => RowKind::Separator,
    }
}

impl App {
    fn handle(&mut self, event: Event<'_, UserEvent>, control_flow: &mut ControlFlow) {
        match event {
            Event::NewEvents(StartCause::Init) => self.on_init(control_flow),
            Event::NewEvents(StartCause::ResumeTimeReached { .. }) => {
                let effect = self.state.refresh_tick(Instant::now());
                self.sync_menu();
                self.apply(effect, control_flow);
            }
            Event::UserEvent(UserEvent::Menu(event)) => self.on_menu(event, control_flow),
            Event::UserEvent(UserEvent::JobDone(job, outcome)) => {
                self.on_job(job, outcome, control_flow);
            }
            _ => {}
        }
    }

    fn on_init(&mut self, control_flow: &mut ControlFlow) {
        let exe = env::current_exe().unwrap_or_default();
        let effect = self.state.start(
            Instant::now(),
            env::var_os("WAME_BIN").as_deref(),
            &exe,
            env::var_os("PATH").as_deref(),
            std::path::Path::is_file,
        );
        self.install_tray();
        self.apply(effect, control_flow);
    }

    fn on_menu(&mut self, event: MenuEvent, control_flow: &mut ControlFlow) {
        let Some(rows) = self.rows.as_ref() else {
            return;
        };
        let sync_id = rows.sync_id.clone();
        let full_sync_id = rows.full_sync_id.clone();
        let doctor_id = rows.doctor_id.clone();
        let open_id = rows.open_id.clone();
        let quit_id = rows.quit_id.clone();
        // Exit leaves a running child alone. Nothing here kills a process.
        let Some(effect) = effect_for_click(
            &mut self.state,
            &event.id,
            &sync_id,
            &full_sync_id,
            &doctor_id,
            &open_id,
            &quit_id,
            Instant::now(),
        ) else {
            return;
        };
        self.sync_menu();
        self.apply(effect, control_flow);
    }

    fn on_job(&mut self, job: Job, outcome: Outcome, control_flow: &mut ControlFlow) {
        let open_dir = if job == Job::ConfigPath {
            model::config_path_parent(&outcome)
        } else {
            None
        };
        let Some(effect) = effect_for_job(&mut self.state, job, &outcome, Instant::now()) else {
            return;
        };
        self.sync_menu();
        self.apply(effect, control_flow);
        if let Some(dir) = open_dir {
            spawn_finder(dir, run_finder);
        }
    }

    fn install_tray(&mut self) {
        let lines = model::render(&self.state);
        let (menu, rows) = menu_from(&lines);
        let builder = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_autosave_name(self.config.autosave_name);
        let builder = if self.config.icon_templated {
            builder.with_icon_templated(menu_bar_icon(&self.config))
        } else {
            builder.with_icon(menu_bar_icon(&self.config))
        };
        let tray = builder
            .build()
            .unwrap_or_else(|err| panic!("tray icon: {err}"));
        self.tray = Some(tray);
        self.rows = Some(rows);
    }

    fn sync_menu(&mut self) {
        let lines = model::render(&self.state);
        if self
            .rows
            .as_ref()
            .is_some_and(|rows| rows.same_layout(&lines))
        {
            self.rows.as_ref().expect("rows").update(&lines);
            return;
        }
        let (menu, next) = menu_from(&lines);
        if let Some(tray) = &self.tray {
            tray.set_menu(Some(Box::new(menu)));
        }
        self.rows = Some(next);
    }

    fn apply(&self, effect: Effect, control_flow: &mut ControlFlow) {
        match effect {
            Effect::Exit => *control_flow = ControlFlow::Exit,
            Effect::Jobs(jobs) => self.spawn(jobs),
        }
    }

    fn spawn(&self, jobs: Vec<Job>) {
        let Some(binary) = self.state.binary.clone() else {
            return;
        };
        for job in jobs {
            let binary = binary.clone();
            let proxy = self.proxy.clone();
            std::thread::spawn(move || {
                let outcome = runner::run(&binary, job);
                let _ = proxy.send_event(UserEvent::JobDone(job, outcome));
            });
        }
    }
}

impl MenuRows {
    fn same_layout(&self, lines: &[model::Line]) -> bool {
        same_row_layout(&self.kinds, lines)
    }

    fn update(&self, lines: &[model::Line]) {
        let mut items = self.items.iter();
        for line in lines {
            if let model::Line::Item { text, enabled } = line {
                let Some(item) = items.next() else {
                    break;
                };
                item.set_text(text);
                item.set_enabled(*enabled);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActionSlot {
    Sync,
    FullSync,
    Doctor,
    Open,
    Quit,
}

/// Which labelled row a click can start.
fn action_slot(label: &str) -> Option<ActionSlot> {
    match label {
        "Sync now" => Some(ActionSlot::Sync),
        "Full resync" => Some(ActionSlot::FullSync),
        "Run doctor" => Some(ActionSlot::Doctor),
        "Open data folder" => Some(ActionSlot::Open),
        "Quit" => Some(ActionSlot::Quit),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn effect_for_click(
    state: &mut model::TrayState,
    click: &MenuId,
    sync_id: &MenuId,
    full_sync_id: &MenuId,
    doctor_id: &MenuId,
    open_id: &MenuId,
    quit_id: &MenuId,
    now: Instant,
) -> Option<Effect> {
    if click == quit_id {
        Some(state.quit(now))
    } else if click == sync_id {
        Some(state.sync_now(now))
    } else if click == full_sync_id {
        Some(state.full_resync(now))
    } else if click == doctor_id {
        Some(state.run_doctor(now))
    } else if click == open_id {
        Some(state.open_data_folder(now))
    } else {
        None
    }
}

fn effect_for_job(
    state: &mut model::TrayState,
    job: Job,
    outcome: &Outcome,
    now: Instant,
) -> Option<Effect> {
    match job {
        Job::Status => Some(state.status_done(now, outcome)),
        Job::Sync | Job::FullSync => Some(state.sync_done(now, outcome)),
        Job::Doctor => Some(state.doctor_done(now, outcome)),
        Job::ConfigPath => Some(state.config_path_done(now, outcome)),
    }
}

/// Program and directory for "Open data folder". The worker thread runs this
/// program; it is not a wame job.
fn open_command(dir: &Path) -> (&'static str, &Path) {
    ("/usr/bin/open", dir)
}

fn spawn_worker(work: impl FnOnce() + Send + 'static) {
    std::thread::spawn(work);
}

struct FinderCommand {
    program: &'static str,
    args: Vec<PathBuf>,
    null_stdin: bool,
    null_stdout: bool,
    null_stderr: bool,
}

fn finder_command(dir: &Path) -> FinderCommand {
    let (program, arg) = open_command(dir);
    FinderCommand {
        program,
        args: vec![arg.to_path_buf()],
        null_stdin: true,
        null_stdout: true,
        null_stderr: true,
    }
}

fn run_finder(command: FinderCommand) {
    let mut cmd = std::process::Command::new(command.program);
    cmd.args(&command.args);
    if command.null_stdin {
        cmd.stdin(std::process::Stdio::null());
    }
    if command.null_stdout {
        cmd.stdout(std::process::Stdio::null());
    }
    if command.null_stderr {
        cmd.stderr(std::process::Stdio::null());
    }
    let _ = cmd.status();
}

fn spawn_finder(dir: PathBuf, launch: impl FnOnce(FinderCommand) + Send + 'static) {
    spawn_worker(move || {
        launch(finder_command(&dir));
    });
}

fn menu_from(lines: &[model::Line]) -> (Menu, MenuRows) {
    let menu = Menu::new();
    let mut kinds = Vec::with_capacity(lines.len());
    let mut items = Vec::new();
    let mut sync_id = None;
    let mut full_sync_id = None;
    let mut doctor_id = None;
    let mut open_id = None;
    let mut quit_id = None;
    for line in lines {
        match line {
            model::Line::Separator => {
                // The menu keeps its own handle, so this one can drop.
                append(&menu, &PredefinedMenuItem::separator());
                kinds.push(RowKind::Separator);
            }
            model::Line::Item { text, enabled } => {
                let item = MenuItem::new(text, *enabled, None);
                match action_slot(text) {
                    Some(ActionSlot::Sync) => sync_id = Some(item.id().clone()),
                    Some(ActionSlot::FullSync) => full_sync_id = Some(item.id().clone()),
                    Some(ActionSlot::Doctor) => doctor_id = Some(item.id().clone()),
                    Some(ActionSlot::Open) => open_id = Some(item.id().clone()),
                    Some(ActionSlot::Quit) => quit_id = Some(item.id().clone()),
                    None => {}
                }
                append(&menu, &item);
                kinds.push(RowKind::Item);
                items.push(item);
            }
        }
    }
    (
        menu,
        MenuRows {
            kinds,
            items,
            sync_id: sync_id.expect("menu has no Sync now item"),
            full_sync_id: full_sync_id.expect("menu has no Full resync item"),
            doctor_id: doctor_id.expect("menu has no Run doctor item"),
            open_id: open_id.expect("menu has no Open data folder item"),
            quit_id: quit_id.expect("menu has no Quit item"),
        },
    )
}

fn append(menu: &Menu, item: &impl tray_icon::menu::IsMenuItem) {
    if let Err(err) = menu.append(item) {
        panic!("menu item: {err}");
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use tao::platform::macos::ActivationPolicy as TaoActivationPolicy;

    use tray_icon::menu::MenuId;

    use super::{
        ActionSlot, RowKind, UserEvent, action_slot, effect_for_click, effect_for_job,
        same_row_layout, spawn_finder, tao_activation_policy,
    };
    use wame_tray::model::{ActivationPolicy, Effect, Line, TrayConfig, TrayState};
    use wame_tray::runner::{Job, Outcome};

    #[test]
    fn tao_policy_follows_tray_config() {
        let config = TrayConfig::default();
        assert_eq!(config.activation_policy, ActivationPolicy::Accessory);
        assert_eq!(
            tao_activation_policy(config.activation_policy),
            TaoActivationPolicy::Accessory
        );
        assert_ne!(
            tao_activation_policy(config.activation_policy),
            TaoActivationPolicy::Regular
        );
        assert_ne!(
            tao_activation_policy(config.activation_policy),
            TaoActivationPolicy::Prohibited
        );
    }

    #[test]
    fn in_place_update_only_when_row_kinds_match() {
        let item = |text: &str, enabled: bool| Line::Item {
            text: text.to_string(),
            enabled,
        };
        let current = [RowKind::Item, RowKind::Separator, RowKind::Item];
        let same_shape = [item("status-a", false), Line::Separator, item("quit", true)];
        assert!(same_row_layout(&current, &same_shape));

        // The words changed and the shape did not, so the rows stay put.
        let refreshed = [item("status-b", false), Line::Separator, item("quit", true)];
        assert!(same_row_layout(&current, &refreshed));

        let with_outcome = [
            item("status-a", false),
            item("outcome", false),
            Line::Separator,
            item("quit", true),
        ];
        assert!(!same_row_layout(&current, &with_outcome));

        let swapped_lines = [Line::Separator, item("status-a", false), item("quit", true)];
        assert!(!same_row_layout(&current, &swapped_lines));
        assert!(same_row_layout(
            &[RowKind::Separator, RowKind::Item, RowKind::Item],
            &swapped_lines
        ));
    }

    #[test]
    fn user_event_is_send() {
        fn assert_send<T: Send>() {}
        assert_send::<UserEvent>();
    }

    #[test]
    fn rendered_sync_labels_are_the_click_slots() {
        assert_eq!(action_slot("Sync now"), Some(ActionSlot::Sync));
        assert_eq!(action_slot("Full resync"), Some(ActionSlot::FullSync));
        assert_eq!(action_slot("Run doctor"), Some(ActionSlot::Doctor));
        assert_eq!(action_slot("Open data folder"), Some(ActionSlot::Open));
        assert_eq!(action_slot("Quit"), Some(ActionSlot::Quit));
        for label in ["Syncing…", "Sync finished", ""] {
            assert_eq!(action_slot(label), None, "{label}");
        }

        let now = Instant::now();
        let mut state = TrayState::new(now);
        state.binary = Some(std::path::PathBuf::from("/usr/local/bin/wame"));
        state.status = wame_tray::model::StatusLine::NotBuilt;
        let lines = wame_tray::model::render(&state);
        let slots: Vec<_> = lines
            .iter()
            .filter_map(|line| match line {
                Line::Item { text, enabled } => action_slot(text).map(|slot| (slot, *enabled)),
                Line::Separator => None,
            })
            .collect();
        assert_eq!(
            slots,
            vec![
                (ActionSlot::Sync, true),
                (ActionSlot::FullSync, true),
                (ActionSlot::Doctor, true),
                (ActionSlot::Open, true),
                (ActionSlot::Quit, true),
            ]
        );
    }

    #[test]
    fn sync_clicks_and_job_results_use_the_sync_transitions() {
        let now = Instant::now();
        let sync_id = MenuId::new("sync-now");
        let full_id = MenuId::new("full-resync");
        let quit_id = MenuId::new("quit");
        let doctor_id = MenuId::new("run-doctor");
        let open_id = MenuId::new("open-data-folder");
        let binary = std::path::PathBuf::from("/usr/local/bin/wame");

        let mut state = TrayState::new(now);
        state.binary = Some(binary.clone());
        let effect = effect_for_click(
            &mut state, &sync_id, &sync_id, &full_id, &doctor_id, &open_id, &quit_id, now,
        );
        assert_eq!(effect, Some(Effect::Jobs(vec![Job::Sync])));
        assert_eq!(state.outcome.as_deref(), Some("Syncing…"));
        assert_eq!(state.running, Some(Job::Sync));

        let ignored = effect_for_click(
            &mut state,
            &full_id,
            &sync_id,
            &full_id,
            &doctor_id,
            &open_id,
            &quit_id,
            now + std::time::Duration::from_secs(1),
        );
        assert_eq!(ignored, Some(Effect::Jobs(vec![])));
        assert_eq!(state.running, Some(Job::Sync));

        let done = effect_for_job(
            &mut state,
            Job::Sync,
            &Outcome::Busy,
            now + std::time::Duration::from_secs(2),
        );
        assert_eq!(done, Some(Effect::Jobs(vec![Job::Status])));
        assert_eq!(state.outcome.as_deref(), Some("Sync already running"));
        assert_eq!(state.running, None);

        let mut state = TrayState::new(now);
        state.binary = Some(binary);
        let effect = effect_for_click(
            &mut state, &full_id, &sync_id, &full_id, &doctor_id, &open_id, &quit_id, now,
        );
        assert_eq!(effect, Some(Effect::Jobs(vec![Job::FullSync])));
        let finished = effect_for_job(
            &mut state,
            Job::FullSync,
            &Outcome::Failed {
                line: "disk full".to_string(),
            },
            now,
        );
        assert_eq!(finished, Some(Effect::Jobs(vec![Job::Status])));
        assert_eq!(state.outcome.as_deref(), Some("disk full"));

        assert_eq!(
            effect_for_click(
                &mut state, &quit_id, &sync_id, &full_id, &doctor_id, &open_id, &quit_id, now
            ),
            Some(Effect::Exit)
        );
        assert_eq!(state.outcome.as_deref(), Some("disk full"));
        let unknown = MenuId::new("open-folder");
        assert_eq!(
            effect_for_click(
                &mut state, &unknown, &sync_id, &full_id, &doctor_id, &open_id, &quit_id, now,
            ),
            None
        );
        assert_eq!(state.outcome.as_deref(), Some("disk full"));
        assert_eq!(state.running, None);
        assert_eq!(
            effect_for_job(
                &mut state,
                Job::Doctor,
                &Outcome::Ok {
                    stdout: "database: ok\n".to_string(),
                },
                now,
            ),
            Some(Effect::Jobs(vec![]))
        );
        assert_eq!(state.outcome.as_deref(), Some("disk full"));
        assert_eq!(state.running, None);
        assert_eq!(
            effect_for_job(
                &mut state,
                Job::ConfigPath,
                &Outcome::Ok {
                    stdout: "/tmp/wame".to_string(),
                },
                now,
            ),
            Some(Effect::Jobs(vec![]))
        );
    }

    #[test]
    fn doctor_click_and_result_use_the_doctor_transitions() {
        let now = Instant::now();
        let sync_id = MenuId::new("sync-now");
        let full_id = MenuId::new("full-resync");
        let quit_id = MenuId::new("quit");
        let doctor_id = MenuId::new("run-doctor");
        let open_id = MenuId::new("open-data-folder");
        let binary = std::path::PathBuf::from("/usr/local/bin/wame");

        let mut state = TrayState::new(now);
        state.binary = Some(binary);
        let effect = effect_for_click(
            &mut state, &doctor_id, &sync_id, &full_id, &doctor_id, &open_id, &quit_id, now,
        );
        assert_eq!(effect, Some(Effect::Jobs(vec![Job::Doctor])));
        assert_eq!(state.outcome.as_deref(), Some("Running doctor\u{2026}"));
        assert_eq!(state.running, Some(Job::Doctor));

        let ignored = effect_for_click(
            &mut state,
            &sync_id,
            &sync_id,
            &full_id,
            &doctor_id,
            &open_id,
            &quit_id,
            now + std::time::Duration::from_secs(1),
        );
        assert_eq!(ignored, Some(Effect::Jobs(vec![])));
        assert_eq!(state.running, Some(Job::Doctor));
        assert_eq!(state.outcome.as_deref(), Some("Running doctor\u{2026}"));

        let done = effect_for_job(
            &mut state,
            Job::Doctor,
            &Outcome::Ok {
                stdout: "readable: FAIL Operation not permitted\nindex: ok\n".to_string(),
            },
            now + std::time::Duration::from_secs(2),
        );
        assert_eq!(done, Some(Effect::Jobs(vec![Job::Status])));
        assert_eq!(state.running, None);
        assert_eq!(state.outcome.as_deref(), Some("Doctor: 1 check(s) failed"));
        assert_eq!(state.doctor.len(), 1);
        assert_eq!(state.doctor[0].name, "readable");
        assert_eq!(
            state.doctor[0].detail,
            "Grant Full Disk Access to the app that launched wame-tray (System Settings \u{2192} Privacy & Security)"
        );
        assert!(!state.doctor[0].ok);

        assert_eq!(
            effect_for_job(
                &mut state,
                Job::ConfigPath,
                &Outcome::Ok {
                    stdout: "/tmp/wame".to_string(),
                },
                now,
            ),
            Some(Effect::Jobs(vec![]))
        );
    }

    #[test]
    fn spawn_finder_runs_open_on_a_worker_with_one_arg_and_null_stdio() {
        let dirs = [
            std::path::PathBuf::from("/var/wame"),
            std::path::PathBuf::from("/Users/ada/Library/Application Support/wame"),
        ];
        for dir in dirs {
            let (tx, rx) = std::sync::mpsc::channel();
            let main_thread = std::thread::current().id();
            let expected = dir.clone();
            spawn_finder(dir, move |command| {
                let _ = tx.send((std::thread::current().id(), command));
            });
            let (worker, command) = rx
                .recv_timeout(std::time::Duration::from_secs(2))
                .expect("worker thread");
            assert_ne!(worker, main_thread);
            assert_eq!(command.program, "/usr/bin/open");
            assert_eq!(command.args, vec![expected]);
            assert!(command.null_stdin);
            assert!(command.null_stdout);
            assert!(command.null_stderr);
        }
    }

    #[test]
    fn open_data_folder_click_runs_config_path_on_the_model() {
        let now = Instant::now();
        let sync_id = MenuId::new("sync-now");
        let full_id = MenuId::new("full-resync");
        let doctor_id = MenuId::new("run-doctor");
        let open_id = MenuId::new("open-data-folder");
        let quit_id = MenuId::new("quit");
        let mut state = TrayState::new(now);
        state.binary = Some(std::path::PathBuf::from("/usr/local/bin/wame"));

        let effect = effect_for_click(
            &mut state, &open_id, &sync_id, &full_id, &doctor_id, &open_id, &quit_id, now,
        );
        assert_eq!(effect, Some(Effect::Jobs(vec![Job::ConfigPath])));
        assert_eq!(state.running, None);

        let outcome = Outcome::Ok {
            stdout: "/Users/ada/Library/Application Support/wame/config.toml\n".to_string(),
        };
        let done = effect_for_job(&mut state, Job::ConfigPath, &outcome, now);
        assert_eq!(done, Some(Effect::Jobs(vec![])));
        assert_eq!(state.running, None);
        assert_eq!(
            wame_tray::model::config_path_parent(&outcome).as_deref(),
            Some(std::path::Path::new(
                "/Users/ada/Library/Application Support/wame"
            ))
        );

        state.running = Some(Job::Sync);
        state.outcome = Some("Syncing…".to_string());
        let beside = effect_for_click(
            &mut state, &open_id, &sync_id, &full_id, &doctor_id, &open_id, &quit_id, now,
        );
        assert_eq!(beside, Some(Effect::Jobs(vec![Job::ConfigPath])));
        assert_eq!(state.running, Some(Job::Sync));
        assert_eq!(state.outcome.as_deref(), Some("Syncing…"));
    }
}
