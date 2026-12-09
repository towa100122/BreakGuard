#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app_icon;
mod hud;
mod standby;
mod timer;
mod ui;
mod usage;
mod usage_ui;
mod windows;

const SCREEN_FILTER_MARKER: &str = "screen-filter-active";

use chrono::{NaiveDate, Timelike};
use std::{
    cell::RefCell,
    io,
    path::PathBuf,
    ptr::null_mut,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use timer::{Settings, Snapshot, Status, Timer};
use ui::{Panel, PanelInput, Screen};
use usage::{Day, UsageLog};
use windows::{Brightness, ControlEvents, KeyboardLock};
use windows_reactor::{
    App, Application, ApplicationContext, ApplicationView, ApplicationViewContext, Key,
    LocalSender, Menu, MenuItem, NotifyIcon,
};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{KillTimer, MB_ICONERROR, MessageBoxW, SetTimer},
};

#[derive(Clone)]
enum Command {
    Tick,
    ShowCountdownActions,
    Show(Screen),
    UsageDate(NaiveDate),
    Pause,
    Start,
    Postpone(i32),
    Resume,
    BeginEmergency(usize),
    CancelEmergency(usize),
    ConfirmEmergency(usize),
    Save(Settings),
    OverlayReady(usize, bool),
    Exit,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StatusIcon {
    Normal,
    Warning,
    Break,
    Temporary,
}

impl StatusIcon {
    fn select(state: &Snapshot) -> Self {
        match state.status {
            Status::Break => Self::Break,
            Status::Temporary => Self::Temporary,
            Status::Warning => Self::Warning,
            Status::Work | Status::Postponed if state.remaining <= 60 => Self::Warning,
            _ => Self::Normal,
        }
    }

    fn resource(self) -> usize {
        match self {
            Self::Normal => 1,
            Self::Warning => 11,
            Self::Break => 12,
            Self::Temporary => 13,
        }
    }

    fn tooltip(self) -> &'static str {
        match self {
            Self::Normal => "BreakGuard",
            Self::Warning => "BreakGuard — 休憩が近づいています",
            Self::Break => "BreakGuard — 休憩中",
            Self::Temporary => "BreakGuard — 休憩を一時中断中",
        }
    }
}
struct Input {
    directory: PathBuf,
    icons: [PathBuf; 4],
    events: RefCell<Option<ControlEvents>>,
    timer: RefCell<Option<Timer>>,
    initial_screen: Option<Screen>,
    usage: RefCell<Option<UsageLog>>,
}

struct BreakGuard {
    timer: Timer,
    directory: PathBuf,
    icons: [PathBuf; 4],
    events: ControlEvents,
    usage: UsageLog,
    history: Option<(NaiveDate, Option<Rc<Day>>)>,
    countdown: Option<hud::Countdown>,
    brightness: mpsc::Sender<Brightness>,
    brightness_thread: Option<thread::JoinHandle<()>>,
    brightness_warning: Arc<AtomicBool>,
    keyboard: Option<KeyboardLock>,
    effects_enabled: bool,
    emergency: Option<usize>,
    problem: Option<&'static str>,
    status: Status,
    screen_request: (u64, Screen),
    monitors: Vec<windows::MonitorBounds>,
    overlay_ready: Vec<bool>,
    overlay_deadline: Option<Instant>,
    tick_id: usize,
}

thread_local! {
    static TICK_SENDER: RefCell<Option<LocalSender<Command>>> = const { RefCell::new(None) };
}

unsafe extern "system" fn tick_callback(_: HWND, _: u32, _: usize, _: u32) {
    TICK_SENDER.with(|slot| {
        if let Some(sender) = slot.borrow().as_ref() {
            let _ = sender.send(Command::Tick);
        }
    });
}

fn open_countdown_actions() {
    TICK_SENDER.with(|slot| {
        if let Some(sender) = slot.borrow().as_ref() {
            let _ = sender.send(Command::ShowCountdownActions);
        }
    });
}
impl BreakGuard {
    fn release_break(&mut self) {
        self.emergency = None;
        self.keyboard.take();
        if self.effects_enabled {
            if windows::set_grayscale(false) {
                let _ = std::fs::remove_file(self.directory.join(SCREEN_FILTER_MARKER));
            }
            let _ = self.brightness.send(Brightness::Restore);
            self.effects_enabled = false;
        }
        self.monitors.clear();
        self.overlay_ready.clear();
        self.overlay_deadline = None;
    }

    fn overlay_failed(&mut self, now: Instant, cx: &ApplicationContext<Self>) {
        self.release_break();
        self.timer.reset(now);
        self.problem = Some("全画面の休憩画面を表示できなかったため、休憩を解除しました。");
        cx.show_window("main");
    }

    fn reconcile(&mut self, now: Instant, cx: &ApplicationContext<Self>) {
        let snapshot = self.timer.snapshot(now);
        let mut status = snapshot.status;
        if status == self.status {
            if let Some(countdown) = &mut self.countdown {
                countdown.update(snapshot.remaining);
            }
            if self
                .overlay_deadline
                .is_some_and(|deadline| now >= deadline)
            {
                self.overlay_failed(now, cx);
                self.status = Status::Work;
            }
            return;
        }

        self.countdown.take();
        if self.status == Status::Break {
            self.release_break();
        }
        match status {
            Status::Warning | Status::Temporary => {
                self.countdown =
                    hud::Countdown::new(status == Status::Temporary).and_then(|mut countdown| {
                        countdown.update(snapshot.remaining).then_some(countdown)
                    });
                if self.countdown.is_none() && status == Status::Warning {
                    cx.show_window("warning");
                }
            }
            Status::Break => {
                self.monitors = windows::monitors();
                if self.monitors.is_empty() {
                    self.overlay_failed(now, cx);
                    status = Status::Work;
                } else {
                    self.overlay_ready = vec![false; self.monitors.len()];
                    self.overlay_deadline = Some(now + Duration::from_secs(5));
                    for index in 0..self.monitors.len() {
                        cx.show_window(overlay_key(index));
                    }
                }
            }
            _ => {}
        }
        self.status = status;
    }

    fn panel_input(&self, cx: &ApplicationViewContext<Self>, kind: ui::PanelKind) -> PanelInput {
        let mut snapshot = self.timer.snapshot(Instant::now());
        snapshot.effects_warning = self.brightness_warning.load(Relaxed);
        let (today, usage_today) = self.usage.today();
        let history = if kind == ui::PanelKind::Main {
            self.history
                .clone()
                .unwrap_or_else(|| (today, Some(Rc::new(usage_today.clone()))))
        } else {
            (today, None)
        };
        let now = chrono::Local::now();
        let minute = (now.hour() * 60 + now.minute()) as u16;
        let theme = match snapshot.settings.theme_schedule.is_dark(minute) {
            Some(true) => windows_reactor::WindowTheme::Dark,
            Some(false) => windows_reactor::WindowTheme::Light,
            None => windows_reactor::WindowTheme::System,
        };
        PanelInput {
            theme,
            today,
            today_seconds: usage_today.seconds,
            usage_icons: self.usage.icons_directory(),
            history,
            window_icon: self.icons[StatusIcon::select(&snapshot) as usize]
                .to_string_lossy()
                .into(),
            kind,
            snapshot,
            break_clock: matches!(kind, ui::PanelKind::Break(..)).then(windows::local_datetime),
            confirming_emergency: matches!(kind, ui::PanelKind::Break(index, _) if self.emergency == Some(index)),
            screen_request: self.screen_request,
            problem: self.problem,
            action: cx.forward(),
        }
    }
}

fn overlay_key(index: usize) -> String {
    format!("break-{index}")
}

impl Application for BreakGuard {
    type Input = Input;
    type Message = Command;

    fn create(input: &Input, cx: &ApplicationContext<Self>) -> Self {
        windows::initialize_filter();
        let brightness_warning = Arc::new(AtomicBool::new(false));
        let (brightness, handle) =
            windows::brightness_worker(input.directory.clone(), brightness_warning.clone());
        TICK_SENDER.with(|slot| slot.replace(Some(cx.sender())));
        let tick_id = unsafe { SetTimer(null_mut(), 0, 250, Some(tick_callback)) };
        assert_ne!(tick_id, 0, "could not start the Windows timer");
        let mut model = Self {
            timer: input
                .timer
                .borrow_mut()
                .take()
                .expect("timer state is available"),
            directory: input.directory.clone(),
            icons: input.icons.clone(),
            usage: input
                .usage
                .borrow_mut()
                .take()
                .expect("usage log is available"),
            history: None,
            countdown: None,
            events: input
                .events
                .borrow_mut()
                .take()
                .expect("the control events are available"),
            brightness,
            brightness_thread: Some(handle),
            brightness_warning,
            keyboard: None,
            effects_enabled: false,
            emergency: None,
            problem: None,
            status: Status::Work,
            screen_request: (0, input.initial_screen.unwrap_or(Screen::Timer)),
            monitors: Vec::new(),
            overlay_ready: Vec::new(),
            overlay_deadline: None,
            tick_id,
        };
        if input.initial_screen.is_some() {
            cx.show_window("main");
        } else {
            model.timer.refresh_warning(Instant::now());
        }
        model.reconcile(Instant::now(), cx);
        model
    }

    fn update(&mut self, command: Command, cx: &ApplicationContext<Self>) {
        let now = Instant::now();
        match command {
            Command::Tick => {
                let idle = windows::idle_time();
                self.usage.tick(now, self.timer.records_usage(idle));
                if self.events.quit.signaled() {
                    self.release_break();
                    cx.exit();
                    return;
                }
                if self.events.show.signaled() {
                    self.screen_request = (self.screen_request.0.wrapping_add(1), Screen::Timer);
                    cx.show_window("main");
                }
                if self.events.unlock_requested() {
                    if self.status == Status::Break {
                        self.usage.record_action(usage::Action::EmergencyResume);
                    }
                    self.timer.reset(now);
                } else {
                    self.timer.tick(now, idle);
                }
            }
            Command::ShowCountdownActions => {
                if self.status == Status::Warning {
                    cx.show_window("warning");
                }
            }
            Command::Show(screen) => {
                self.screen_request = (self.screen_request.0.wrapping_add(1), screen);
                cx.show_window("main");
            }
            Command::UsageDate(date) => {
                let (today, _) = self.usage.today();
                if date == today {
                    self.history = None;
                } else if date < today {
                    self.history = Some((date, self.usage.read(date).ok().map(Rc::new)));
                }
            }
            Command::Pause => {
                if self.timer.toggle_pause(now) {
                    self.usage.record_action(usage::Action::Pause);
                }
            }
            Command::Start => {
                self.problem = None;
                self.timer.start_break(now);
            }
            Command::Postpone(minutes) => self.timer.postpone(now, minutes),
            Command::Resume => {
                if self.emergency.is_none() {
                    self.timer.resume_temporarily(now);
                }
            }
            Command::BeginEmergency(index) => {
                if self.status == Status::Break
                    && self.effects_enabled
                    && self.emergency.is_none()
                    && index < self.monitors.len()
                {
                    self.emergency = Some(index);
                    if !windows::set_grayscale(false) {
                        self.problem = Some("画面の色を戻せませんでした。");
                    }
                }
            }
            Command::CancelEmergency(index) => {
                if self.emergency == Some(index) {
                    self.emergency = None;
                    if self.status == Status::Break && !windows::set_grayscale(true) {
                        self.problem = Some("画面をグレースケールに戻せませんでした。");
                    }
                }
            }
            Command::ConfirmEmergency(index) => {
                if self.status == Status::Break && self.emergency == Some(index) {
                    self.usage.record_action(usage::Action::EmergencyResume);
                    self.timer.reset(now);
                }
            }
            Command::Save(settings) => match settings.save(&self.directory) {
                Ok(settings) => {
                    self.timer.settings = settings;
                    self.problem = None;
                }
                Err(_) => self.problem = Some("設定を保存できませんでした。"),
            },
            Command::OverlayReady(index, ready) => {
                if self.overlay_deadline.is_some() && index < self.overlay_ready.len() {
                    if !ready {
                        self.overlay_failed(now, cx);
                    } else {
                        self.overlay_ready[index] = true;
                        if self.overlay_ready.iter().all(|ready| *ready) {
                            self.overlay_deadline = None;
                            self.effects_enabled = true;
                            let filter = std::fs::create_dir_all(&self.directory)
                                .and_then(|()| {
                                    std::fs::write(self.directory.join(SCREEN_FILTER_MARKER), [])
                                })
                                .is_ok()
                                && windows::set_grayscale(true);
                            self.keyboard = KeyboardLock::install();
                            if !filter || self.keyboard.is_none() {
                                self.problem = Some(
                                    "休憩中の画面効果またはキーボード制限を有効にできませんでした。",
                                );
                            }
                            let _ = self.brightness.send(Brightness::Dim);
                        }
                    }
                }
            }
            Command::Exit => {
                self.release_break();
                cx.exit();
            }
        }
        self.reconcile(now, cx);
    }

    fn view(&self, _: &Input, cx: &ApplicationViewContext<Self>) -> ApplicationView {
        let pause = match self.status {
            Status::Work => MenuItem::item("pause", "一時停止"),
            Status::Paused => MenuItem::item("pause", "計測を再開"),
            _ => MenuItem::disabled("pause", "一時停止"),
        };
        let start = if self.status == Status::Break {
            MenuItem::disabled("start", "今すぐ休憩")
        } else {
            MenuItem::item("start", "今すぐ休憩")
        };
        let warning_actions = if self.status == Status::Warning {
            MenuItem::item("warning", "休憩予告の操作")
        } else {
            MenuItem::disabled("warning", "休憩予告の操作")
        };
        let icon = StatusIcon::select(&self.timer.snapshot(Instant::now()));
        let notify_icon = NotifyIcon::new(&self.icons[icon as usize])
            .tooltip(icon.tooltip())
            .on_activate(cx.callback(|_| Command::Show(Screen::Timer)))
            .menu(Menu::new(
                [
                    MenuItem::item("open", "BreakGuardを開く"),
                    MenuItem::separator("actions"),
                    start,
                    warning_actions,
                    pause,
                    MenuItem::item("settings", "設定"),
                    MenuItem::separator("end"),
                    MenuItem::item("exit", "終了"),
                ],
                cx.callback(tray_action),
            ));

        let mut view = ApplicationView::new()
            .notify_icon("breakguard", notify_icon)
            .window::<Panel>("main", self.panel_input(cx, ui::PanelKind::Main));
        if self.status == Status::Warning {
            view = view.window::<Panel>("warning", self.panel_input(cx, ui::PanelKind::Warning));
        }
        for (index, bounds) in self.monitors.iter().enumerate() {
            view = view.window::<Panel>(
                overlay_key(index),
                self.panel_input(cx, ui::PanelKind::Break(index, *bounds)),
            );
        }
        view
    }
}

impl Drop for BreakGuard {
    fn drop(&mut self) {
        unsafe { KillTimer(null_mut(), self.tick_id) };
        TICK_SENDER.with(|slot| slot.replace(None));
        self.release_break();
        windows::close_filter();
        let _ = self.brightness.send(Brightness::Exit);
        if let Some(thread) = self.brightness_thread.take() {
            let _ = thread.join();
        }
    }
}

fn tray_action(key: Key) -> Command {
    match key.as_str() {
        Some("settings") => Command::Show(Screen::Settings),
        Some("start") => Command::Start,
        Some("warning") => Command::ShowCountdownActions,
        Some("pause") => Command::Pause,
        Some("exit") => Command::Exit,
        _ => Command::Show(Screen::Timer),
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let base = std::env::var_os("LOCALAPPDATA")
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA"))?;
    let directory = PathBuf::from(base).join("BreakGuard");
    let args: Vec<_> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|arg| arg.eq_ignore_ascii_case(flag));
    let emergency = has("--unlock") || has("--force-restore");
    let background = has("--background");
    if has("--quit") {
        windows::send_quit();
        return Ok(());
    }
    if emergency && windows::send_unlock() {
        return Ok(());
    }
    let Some(_singleton) = windows::claim_singleton()? else {
        if !emergency && !background {
            windows::send_show();
        }
        return Ok(());
    };
    if emergency {
        windows::initialize_filter();
        windows::close_filter();
        let _ = std::fs::remove_file(directory.join(SCREEN_FILTER_MARKER));
        if !windows::restore_brightness(&directory) {
            return Err("明るさを復元できませんでした。".into());
        }
        return Ok(());
    }

    let events = ControlEvents::new()?;
    let mut timer = Timer::new(Settings::load(&directory), Instant::now());
    let mut usage = UsageLog::open(&directory, Instant::now());
    let initial_screen = if background {
        // Recover a previous break before starting the lightweight tray session.
        if directory.join("state.json").exists() || directory.join(SCREEN_FILTER_MARKER).exists() {
            windows::initialize_filter();
            windows::close_filter();
            let _ = std::fs::remove_file(directory.join(SCREEN_FILTER_MARKER));
            windows::restore_brightness(&directory);
        }
        match standby::run(&mut timer, &mut usage, &events)? {
            standby::Wake::Exit => return Ok(()),
            standby::Wake::Screen(screen) => Some(screen),
            standby::Wake::Break => None,
        }
    } else {
        Some(Screen::Timer)
    };
    let icon_dir = tempfile::Builder::new().prefix("breakguard-").tempdir()?;
    let files: [(&str, &[u8]); 4] = [
        ("BreakGuard.ico", include_bytes!("../assets/breakguard.ico")),
        ("Warning.ico", include_bytes!("../assets/warning.ico")),
        ("Break.ico", include_bytes!("../assets/rest.ico")),
        ("Temporary.ico", include_bytes!("../assets/temporary.ico")),
    ];
    let icons = files.map(|(filename, _)| icon_dir.path().join(filename));
    for ((_, bytes), path) in files.into_iter().zip(&icons) {
        std::fs::write(path, bytes)?;
    }
    App::run_application::<BreakGuard>(Input {
        directory,
        icons,
        usage: RefCell::new(Some(usage)),
        events: RefCell::new(Some(events)),
        timer: RefCell::new(Some(timer)),
        initial_screen,
    })?;
    Ok(())
}

fn main() {
    windows::enable_per_monitor_dpi();
    if let Err(error) = run() {
        eprintln!("{error}");
        let title: Vec<u16> = "BreakGuard".encode_utf16().chain([0]).collect();
        let message: Vec<u16> = format!("BreakGuardを起動できませんでした。\n{error}")
            .encode_utf16()
            .chain([0])
            .collect();
        unsafe { MessageBoxW(null_mut(), message.as_ptr(), title.as_ptr(), MB_ICONERROR) };
        std::process::exit(1);
    }
}
