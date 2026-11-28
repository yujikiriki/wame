//! tao event loop and tray-icon glue.
//!
//! The menu text, the deadlines and which jobs may start live in [`model`].
//! This file builds the menu bar, forwards menu clicks, and runs the jobs
//! [`model::Effect`] names on worker threads. It creates no window.

use std::env;
use std::sync::Arc;
use std::time::Instant;

use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::platform::macos::{ActivationPolicy as TaoActivationPolicy, EventLoopExtMacOS};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use wame_tray::icon;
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
    /// Id of the last item. [`model::render`] always ends with Quit.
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
        let Some(quit_id) = self.rows.as_ref().map(|rows| rows.quit_id.clone()) else {
            return;
        };
        if event.id != quit_id {
            return;
        }
        // Exit leaves a running child alone. Nothing here kills a process.
        let effect = self.state.quit(Instant::now());
        self.apply(effect, control_flow);
    }

    fn on_job(&mut self, job: Job, outcome: Outcome, control_flow: &mut ControlFlow) {
        let effect = match job {
            Job::Status => self.state.status_done(Instant::now(), &outcome),
            // Sync, doctor and Open data folder stay disabled until a later
            // task wires them. No transition starts those jobs.
            Job::Sync | Job::FullSync | Job::Doctor | Job::ConfigPath => return,
        };
        self.sync_menu();
        self.apply(effect, control_flow);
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

fn menu_from(lines: &[model::Line]) -> (Menu, MenuRows) {
    let menu = Menu::new();
    let mut kinds = Vec::with_capacity(lines.len());
    let mut items = Vec::new();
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
                quit_id = Some(item.id().clone());
                append(&menu, &item);
                kinds.push(RowKind::Item);
                items.push(item);
            }
        }
    }
    let quit_id = quit_id.unwrap_or_else(|| panic!("menu has no Quit item"));
    (
        menu,
        MenuRows {
            kinds,
            items,
            quit_id,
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
    use tao::platform::macos::ActivationPolicy as TaoActivationPolicy;

    use super::{RowKind, UserEvent, same_row_layout, tao_activation_policy};
    use wame_tray::model::{ActivationPolicy, Line, TrayConfig};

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
}
