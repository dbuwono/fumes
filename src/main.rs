mod cli;
mod login_item;
mod notification_center;
mod presentation;
mod run_loop;
mod ui;

use std::{
    cell::RefCell,
    env,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use dispatch2::{DispatchQueue, DispatchQueueGlobalPriority, DispatchTime, GlobalQueueIdentifier};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSAlert, NSApplication, NSApplicationActivationPolicy};
use objc2_foundation::{NSString, NSTimeZone};

use fumes::{
    config::Config,
    fetch::{Fetcher, POLL_INTERVAL},
    state::State,
};
use notification_center::NotificationCenter;

const MANUAL_INTERVAL: Duration = Duration::from_secs(60);
const AGE_INTERVAL: Duration = Duration::from_secs(60);

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

struct App {
    config: Arc<Config>,
    status_bar: ui::StatusBar,
    popover: Option<ui::Popover>,
    preview: bool,
    state: State,
    fetcher: Option<Fetcher>,
    last_manual: Option<Instant>,
    refresh_pending: bool,
    notification_center: Option<NotificationCenter>,
}

impl App {
    fn can_refresh(&self) -> bool {
        !self.preview
            && !self.refresh_pending
            && self
                .last_manual
                .is_none_or(|start| start.elapsed() >= MANUAL_INTERVAL)
    }

    fn render(&self) {
        let mtm = MainThreadMarker::new().expect("main thread");
        self.status_bar
            .render(&self.state, &self.config.menubar, mtm);
        if let Some(popover) = self.popover.as_ref().filter(|popover| popover.is_open()) {
            popover.render(&self.state, &self.status_bar, self.can_refresh());
        }
    }

    fn open_popover(&mut self) {
        let mtm = MainThreadMarker::new().expect("main thread");
        let can_refresh = self.can_refresh();
        let popover = self.popover.get_or_insert_with(|| {
            let popover = self.status_bar.make_popover(&self.state, mtm);
            if self.preview {
                popover.set_demo_appearance();
            }
            popover
        });
        if !popover.is_open() {
            popover.render(&self.state, &self.status_bar, can_refresh);
            self.status_bar.show(popover, mtm);
            popover.focus(mtm);
            if self.preview {
                popover.log_demo_frame(mtm);
            }
        }
    }

    fn request_refresh(&mut self) {
        if !self.can_refresh() {
            return;
        }
        self.last_manual = Some(Instant::now());
        let when = DispatchTime::try_from(MANUAL_INTERVAL).expect("valid refresh interval");
        DispatchQueue::global_queue(GlobalQueueIdentifier::Priority(
            DispatchQueueGlobalPriority::Default,
        ))
        .after(when, || run_loop::on_main(|| with_app(|app| app.render())))
        .expect("schedule refresh availability");

        if self.fetcher.is_some() {
            self.start_poll();
        } else {
            self.refresh_pending = true;
            self.render();
        }
    }

    fn start_poll(&mut self) {
        let Some(mut fetcher) = self.fetcher.take() else {
            return;
        };
        let config = Arc::clone(&self.config);
        let sources: Vec<_> = self.state.meters.iter().map(|meter| meter.source).collect();
        self.render();
        thread::spawn(move || {
            fetcher.poll(&config, &sources, |result| {
                run_loop::on_main(move || {
                    with_app(|app| {
                        match app.state.apply([result]) {
                            Ok(notices) => {
                                if let Some(center) = &mut app.notification_center {
                                    center.send(notices);
                                }
                            }
                            Err(_) => eprintln!("fumes: could not save usage state"),
                        }
                        app.render();
                    });
                });
            });
            run_loop::on_main(move || {
                with_app(|app| {
                    app.fetcher = Some(fetcher);
                    if std::mem::take(&mut app.refresh_pending) {
                        app.start_poll();
                    }
                });
            });
        });
    }
}

fn with_app(action: impl FnOnce(&mut App)) {
    APP.with_borrow_mut(|slot| action(slot.as_mut().expect("app initialized")));
}

fn refresh() {
    with_app(App::request_refresh);
}

fn finish_notification_authorization(granted: bool) {
    with_app(|app| {
        if let Some(center) = &mut app.notification_center {
            center.finish_authorization(granted);
        }
    });
}

fn toggle_popover() {
    with_app(|app| {
        if let Some(popover) = app.popover.as_ref().filter(|popover| popover.is_open()) {
            popover.close();
        } else {
            app.open_popover();
        }
    });
}

fn toggle_login() {
    with_app(|app| {
        if !app.preview && !login_item::set_enabled(!login_item::is_enabled()) {
            eprintln!("fumes: could not change the login item");
        }
        app.render();
    });
}

// A menu bar app has no terminal to complain to, so a broken config gets a dialog.
fn fail_on_config(error: &std::io::Error, mtm: MainThreadMarker) -> ! {
    eprintln!("fumes: could not load configuration: {error}");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str("fumes can't read its configuration"));
    alert.setInformativeText(&NSString::from_str(&format!(
        "{error}\n\nFix ~/.config/fumes/config.toml and open fumes again."
    )));
    alert.runModal();
    std::process::exit(1);
}

fn select_tab(index: usize) {
    with_app(|app| {
        if app.state.select_meter(index).is_err() {
            eprintln!("fumes: could not save selected tab");
        }
        app.render();
    });
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if let Some(code) = cli::run(&args) {
        std::process::exit(code);
    }
    let demo_open = env::var_os("FUMES_DEMO_OPEN").is_some_and(|value| value == "1");
    let preview = demo_open && env::var_os("FUMES_HOME").is_some_and(|home| !home.is_empty());
    let mtm = MainThreadMarker::new().expect("main thread");
    let config = match Config::load() {
        Ok(mut config) => {
            config.notifications &= !preview && NotificationCenter::is_bundled();
            Arc::new(config)
        }
        Err(error) => fail_on_config(&error, mtm),
    };
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    APP.with_borrow_mut(|slot| {
        let mut state = State::load(&config);
        state.utc_offset = NSTimeZone::localTimeZone().secondsFromGMT() as i64;
        *slot = Some(App {
            status_bar: ui::StatusBar::new(mtm),
            popover: None,
            preview,
            state,
            notification_center: config.notifications.then(NotificationCenter::new),
            config,
            fetcher: (!preview).then(Fetcher::default),
            last_manual: None,
            refresh_pending: false,
        });
    });
    with_app(|app| {
        if let Some(center) = &mut app.notification_center {
            match app.state.begin_notification_authorization() {
                Ok(true) => center.request_authorization(),
                Ok(false) => {}
                Err(_) => eprintln!("fumes: could not save notification preferences"),
            }
        }
        app.render();
        app.start_poll();
    });
    if demo_open {
        // Let AppKit attach the status button to the menu bar before anchoring the popover.
        DispatchQueue::main()
            .after(
                DispatchTime::try_from(Duration::from_millis(750)).expect("valid launch delay"),
                || with_app(App::open_popover),
            )
            .expect("schedule demo popover");
    }

    thread::spawn(|| {
        let mut until_poll = POLL_INTERVAL;
        loop {
            thread::sleep(AGE_INTERVAL);
            until_poll = until_poll.saturating_sub(AGE_INTERVAL);
            let poll = until_poll.is_zero();
            if poll {
                until_poll = POLL_INTERVAL;
            }
            run_loop::on_main(move || {
                with_app(|app| {
                    if poll && app.fetcher.is_some() {
                        app.start_poll();
                    } else {
                        app.render();
                    }
                });
            });
        }
    });
    app.run();
}
