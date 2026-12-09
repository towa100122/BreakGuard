use chrono::NaiveDate;
use std::{path::PathBuf, rc::Rc, time::Duration};

use windows_reactor::*;

use crate::{
    Command,
    timer::{Settings, Snapshot, Status, ThemeSchedule},
    usage::Day,
    usage_ui,
    windows::{MonitorBounds, center_notice, place_overlay},
};

const CLOCK: &[u8] = include_bytes!("../assets/fluent/clock.svg");
const HEART: &[u8] = include_bytes!("../assets/fluent/heart.svg");

fn icon(svg: &'static [u8]) -> Icon {
    Icon::image_svg(EncodedImage::from_static(svg))
}

fn image(svg: &'static [u8], size: f64) -> Image {
    Image::new()
        .source_svg(EncodedImage::from_static(svg))
        .width(size)
        .height(size)
}

pub(crate) fn title(label: &str) -> TextBlock {
    TextBlock::new()
        .text(label)
        .font_size(28.)
        .font_weight(FontWeight::SEMI_BOLD)
}

pub(crate) fn body(label: impl AsRef<str>) -> TextBlock {
    TextBlock::new()
        .text(label)
        .font_size(14.)
        .text_wrapping(TextWrapping::Wrap)
}

pub(crate) fn card(content: impl Into<View>) -> Border {
    Border::new()
        .background(ThemeBrush::CardBackground)
        .corner_radius(8.)
        .content(content)
}

fn countdown(seconds: u64, hours: bool) -> String {
    if seconds >= 3600 || hours {
        format!(
            "{:02}:{:02}:{:02}",
            seconds / 3600,
            (seconds / 60) % 60,
            seconds % 60
        )
    } else {
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    }
}

fn primary(text: impl Into<View>) -> Button {
    Button::new().style(ButtonStyle::Accent).content(text)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Timer,
    Usage,
    Settings,
}

#[derive(Clone, Copy, PartialEq)]
pub enum PanelKind {
    Main,
    Warning,
    Break(usize, MonitorBounds),
}

#[derive(Clone, PartialEq)]
pub struct PanelInput {
    pub kind: PanelKind,
    pub snapshot: Snapshot,
    pub theme: WindowTheme,
    pub today: NaiveDate,
    pub today_seconds: u64,
    pub usage_icons: PathBuf,
    pub history: (NaiveDate, Option<Rc<Day>>),
    pub window_icon: Rc<str>,
    pub break_clock: Option<(String, String)>,
    pub confirming_emergency: bool,
    pub screen_request: (u64, Screen),
    pub problem: Option<&'static str>,
    pub action: Callback<Command>,
}

impl PanelInput {
    fn click(&self, command: Command) -> Callback<()> {
        let send = self.action.clone();
        Callback::new(move |()| send.call(command.clone()))
    }
}
#[derive(Clone)]
pub enum Message {
    PlaceOverlay,
    NavigationSelection(Option<Rc<str>>),
    NavigationPaneOpen(bool),
    ViewportWidth(WindowSize),
    ThemeEnabled(bool),
    ThemeTime(bool, Rc<str>),
    PlaceNotice,
    NoticePlaced,
    Change(usize, Option<f64>),
    Postpone(Option<f64>),
    Save,
    ResetDraft,
    OverlayReady(usize, bool),
    DragStart(PointerEventInfo),
    DragMove(PointerEventInfo),
    DragRelease(PointerEventInfo),
    DragLost,
    DragCancel,
}

pub struct Panel {
    screen: Screen,
    navigation_open: bool,
    viewport: f64,
    request: u64,
    draft: [Option<i32>; 6],
    saved: Settings,
    theme: ScheduleDraft,
    postpone: i32,
    placement_request: Option<ComponentTimer>,
    placement_attempts: u8,
    drag: EmergencyDrag,
    drag_reset: Option<ComponentTimer>,
}

#[derive(PartialEq, Eq)]
struct ScheduleDraft {
    enabled: bool,
    light_at: Rc<str>,
    dark_at: Rc<str>,
}

impl From<ThemeSchedule> for ScheduleDraft {
    fn from(schedule: ThemeSchedule) -> Self {
        let format = |minute: u16| format!("{:02}:{:02}", minute / 60, minute % 60).into();
        Self {
            enabled: schedule.enabled,
            light_at: format(schedule.light_at),
            dark_at: format(schedule.dark_at),
        }
    }
}

impl ScheduleDraft {
    fn settings(&self) -> Option<ThemeSchedule> {
        fn parse(value: &str) -> Option<u16> {
            let (hour, minute) = value.trim().split_once(':')?;
            let hour: u16 = hour.parse().ok()?;
            let minute: u16 = minute.parse().ok()?;
            (hour < 24 && minute < 60).then_some(hour * 60 + minute)
        }
        let defaults = ThemeSchedule::default();
        let light_at = parse(&self.light_at).or((!self.enabled).then_some(defaults.light_at))?;
        let dark_at = parse(&self.dark_at).or((!self.enabled).then_some(defaults.dark_at))?;
        (!self.enabled || light_at != dark_at).then_some(ThemeSchedule {
            enabled: self.enabled,
            light_at,
            dark_at,
        })
    }
}

struct Field {
    label: &'static str,
    description: &'static str,
    unit: &'static str,
    min: i32,
    max: i32,
    glyph: &'static str,
}

const FIELDS: [Field; 6] = [
    Field {
        label: "休憩までの使用時間",
        description: "この時間に達すると休憩を予告します。",
        unit: "分",
        min: 1,
        max: 240,
        glyph: "\u{e917}",
    },
    Field {
        label: "休憩時間",
        description: "1回の休憩の長さです。",
        unit: "分",
        min: 1,
        max: 120,
        glyph: "\u{eb51}",
    },
    Field {
        label: "入力待ちとみなす時間",
        description: "入力がないときに使用時間の計測を止めます。",
        unit: "秒",
        min: 10,
        max: 600,
        glyph: "\u{e916}",
    },
    Field {
        label: "休憩前の予告",
        description: "予告から休憩が始まるまでの時間です。",
        unit: "秒",
        min: 3,
        max: 30,
        glyph: "\u{ea8f}",
    },
    Field {
        label: "延期の上限",
        description: "休憩ごとに1回延期できます。",
        unit: "分",
        min: 1,
        max: 60,
        glyph: "\u{e917}",
    },
    Field {
        label: "一時的に使える時間",
        description: "休憩中に1回だけPCの利用を再開できます。",
        unit: "分",
        min: 1,
        max: 30,
        glyph: "\u{e916}",
    },
];

fn fields(settings: Settings) -> [Option<i32>; 6] {
    [
        settings.work_minutes,
        settings.break_minutes,
        settings.idle_threshold_seconds,
        settings.countdown_seconds,
        settings.max_postpone_minutes,
        settings.temporary_resume_minutes,
    ]
    .map(Some)
}

fn numeric(value: Option<f64>, min: i32, max: i32) -> Option<i32> {
    value.and_then(|value| {
        (value.is_finite()
            && value.fract() == 0.
            && value >= f64::from(min)
            && value <= f64::from(max))
        .then_some(value as i32)
    })
}

impl Component for Panel {
    type Input = PanelInput;
    type Message = Message;

    fn create(input: &PanelInput, cx: &ComponentContext<Self>) -> Self {
        let placement_request = matches!(input.kind, PanelKind::Break(..))
            .then(|| cx.set_local_timeout(Duration::from_millis(40), || Message::PlaceOverlay))
            .or_else(|| {
                (input.kind == PanelKind::Warning).then(|| {
                    cx.set_local_timeout(Duration::from_millis(40), || Message::PlaceNotice)
                })
            });
        Self {
            screen: input.screen_request.1,
            navigation_open: false,
            viewport: 848.,
            request: input.screen_request.0,
            draft: fields(input.snapshot.settings),
            saved: input.snapshot.settings,
            theme: ScheduleDraft::from(input.snapshot.settings.theme_schedule),
            postpone: 1,
            placement_request,
            placement_attempts: 0,
            drag: EmergencyDrag::default(),
            drag_reset: None,
        }
    }

    fn input_changed(&mut self, input: &PanelInput, _: &ComponentContext<Self>) {
        if !input.confirming_emergency {
            self.drag = EmergencyDrag::default();
        }
        if input.screen_request.0 != self.request {
            self.request = input.screen_request.0;
            self.screen = input.screen_request.1;
        }
        if input.snapshot.settings != self.saved {
            self.saved = input.snapshot.settings;
            self.draft = fields(self.saved);
            self.theme = ScheduleDraft::from(self.saved.theme_schedule);
        }
    }

    fn update(&mut self, message: Message, cx: &ComponentContext<Self>) {
        match message {
            Message::NavigationSelection(tag) => match tag.as_deref() {
                Some("timer") => self.screen = Screen::Timer,
                Some("usage") => self.screen = Screen::Usage,
                Some("settings") => self.screen = Screen::Settings,
                _ => {}
            },
            Message::NavigationPaneOpen(open) => self.navigation_open = open,
            Message::ViewportWidth(size) => self.viewport = size.width,
            Message::ThemeEnabled(enabled) => self.theme.enabled = enabled,
            Message::ThemeTime(light, value) => {
                if light {
                    self.theme.light_at = value;
                } else {
                    self.theme.dark_at = value;
                }
            }
            Message::PlaceNotice => {
                self.placement_request.take();
                let _ = cx.run_window(move |window| {
                    center_notice(window.as_raw());
                    Message::NoticePlaced
                });
            }
            Message::NoticePlaced => {}
            Message::Change(index, value) => {
                let field = &FIELDS[index];
                self.draft[index] = numeric(value, field.min, field.max);
            }
            Message::Postpone(value) => {
                if let Some(value) = numeric(value, 1, self.saved.max_postpone_minutes) {
                    self.postpone = value;
                }
            }
            Message::ResetDraft => {
                self.draft = fields(self.saved);
                self.theme = ScheduleDraft::from(self.saved.theme_schedule);
            }
            Message::Save => {
                if let [
                    Some(work),
                    Some(rest),
                    Some(idle),
                    Some(countdown),
                    Some(delay),
                    Some(resume),
                ] = self.draft
                    && let Some(theme_schedule) = self.theme.settings()
                {
                    cx.input().action.call(Command::Save(Settings {
                        work_minutes: work,
                        break_minutes: rest,
                        idle_threshold_seconds: idle,
                        countdown_seconds: countdown,
                        max_postpone_minutes: delay,
                        temporary_resume_minutes: resume,
                        theme_schedule,
                    }));
                }
            }
            Message::PlaceOverlay => {
                self.placement_request.take();
                self.placement_attempts += 1;
                if let PanelKind::Break(index, bounds) = cx.input().kind
                    && !cx.run_window(move |window| {
                        Message::OverlayReady(index, place_overlay(window.as_raw(), bounds))
                    })
                {
                    cx.input().action.call(Command::OverlayReady(index, false));
                }
            }
            Message::OverlayReady(index, ready) => {
                if !ready && self.placement_attempts < 4 {
                    self.placement_request =
                        Some(cx.set_local_timeout(Duration::from_millis(100), || {
                            Message::PlaceOverlay
                        }));
                } else {
                    cx.input().action.call(Command::OverlayReady(index, ready));
                }
            }
            Message::DragStart(pointer) => {
                if cx.input().confirming_emergency
                    && !pointer.is_right_button_pressed
                    && !pointer.is_middle_button_pressed
                {
                    self.drag_reset.take();
                    self.drag.start(pointer.pointer_id, pointer.x);
                }
            }
            Message::DragMove(pointer) => {
                self.drag.move_to(pointer.pointer_id, pointer.x);
            }
            Message::DragRelease(pointer) => {
                self.drag_reset.take();
                if self.drag.release(pointer.pointer_id, pointer.x)
                    && cx.input().confirming_emergency
                    && let PanelKind::Break(index, _) = cx.input().kind
                {
                    cx.input().action.call(Command::ConfirmEmergency(index));
                }
            }
            Message::DragLost => {
                // Reactor releases capture before queuing PointerReleased.
                self.drag_reset =
                    Some(cx.set_local_timeout(Duration::from_millis(16), || Message::DragCancel));
            }
            Message::DragCancel => {
                self.drag_reset.take();
                self.drag = EmergencyDrag::default();
            }
        }
    }

    fn view(&self, input: &PanelInput, cx: &mut ViewContext<Self>) -> View {
        match input.kind {
            PanelKind::Main => {
                cx.window_title("BreakGuard");
                cx.on_window_size(cx.callback(Message::ViewportWidth));
                cx.window_visuals(
                    WindowVisuals::new()
                        .backdrop(SystemBackdrop::Mica)
                        .theme(input.theme)
                        .icon(input.window_icon.clone())
                        .client_size(848., 644.)
                        .constraints(WindowConstraints {
                            min_width: Some(580.),
                            min_height: Some(460.),
                            ..WindowConstraints::default()
                        }),
                );
                let content = match self.screen {
                    Screen::Timer => scroll_page(timer_page(input)),
                    Screen::Usage => usage_ui::page(input, self.viewport >= 790.),
                    Screen::Settings => scroll_page(self.settings_page(input, cx)),
                };
                let navigation = NavigationView::new()
                    .pane_display_mode(NavigationViewPaneDisplayMode::LeftCompact)
                    .is_pane_open(self.navigation_open)
                    .on_is_pane_open_changed(cx.callback(Message::NavigationPaneOpen))
                    .is_settings_visible(false)
                    .always_show_header(false)
                    .is_back_button_visible(NavigationViewBackButtonVisible::Collapsed)
                    .menu_items((
                        rail_item(
                            "timer",
                            "タイマー",
                            "\u{e917}",
                            self.screen == Screen::Timer,
                        ),
                        rail_item("usage", "概要", "\u{e9d9}", self.screen == Screen::Usage),
                    ))
                    .footer_menu_items((rail_item(
                        "settings",
                        "設定",
                        "\u{e713}",
                        self.screen == Screen::Settings,
                    ),))
                    .on_selected_tag_changed(cx.callback(Message::NavigationSelection))
                    .content(content)
                    .grid_row(1);
                Grid::new()
                    .rows([GridLength::Auto, GridLength::STAR])
                    .children((
                        TitleBar::new().title("BreakGuard").icon(icon(CLOCK)),
                        navigation,
                    ))
                    .into()
            }
            PanelKind::Warning => {
                cx.window_title("休憩予告の操作");
                cx.window_visuals(
                    WindowVisuals::new()
                        .backdrop(SystemBackdrop::Mica)
                        .theme(input.theme)
                        .client_size(396., 90.)
                        .always_on_top(true)
                        .minimizable(false)
                        .maximizable(false),
                );
                self.warning_actions(input, cx)
            }
            PanelKind::Break(index, bounds) => {
                cx.window_title("BreakGuard · 休憩中");
                cx.window_visuals(
                    WindowVisuals::new()
                        .theme(WindowTheme::Dark)
                        .initial_position(ScreenPoint::new(bounds.left, bounds.top))
                        .always_on_top(true),
                );
                break_page(input, cx, index, self.drag.offset)
            }
        }
    }
}

fn scroll_page(content: View) -> View {
    ScrollViewer::new()
        .content(
            Border::new()
                .padding(Thickness::new(24., 20., 24., 28.))
                .content(content),
        )
        .into()
}
fn timer_page(input: &PanelInput) -> View {
    let state = &input.snapshot;
    let (label, note) = match state.status {
        Status::Work => (
            "次の休憩まで",
            state.idle.then_some("入力がない間は計測を止めています。"),
        ),
        Status::Paused => ("次の休憩まで", Some("計測を一時停止しています。")),
        Status::Warning => ("休憩開始まで", None),
        Status::Postponed => ("延期した休憩まで", None),
        Status::Break => ("休憩終了まで", None),
        Status::Temporary => ("休憩に戻るまで", None),
    };
    let hours =
        state.settings.work_minutes >= 60 && matches!(state.status, Status::Work | Status::Paused);
    let pause = Button::new()
        .content(if state.status == Status::Paused {
            "計測を再開"
        } else {
            "一時停止"
        })
        .is_enabled(matches!(state.status, Status::Work | Status::Paused))
        .on_click(input.click(Command::Pause));
    let timer_icon = image(CLOCK, 76.)
        .grid_column(1)
        .vertical_alignment(VerticalAlignment::Center)
        .margin(Thickness::new(14., 0., 0., 0.));
    let reading = Grid::new()
        .columns([GridLength::STAR, GridLength::Auto])
        .children((
            StackPanel::new().spacing(3.).children((
                body(label),
                TextBlock::new()
                    .text(countdown(state.remaining, hours))
                    .font_size(58.)
                    .font_weight(FontWeight::SEMI_BOLD),
            )),
            timer_icon,
        ));
    let actions = StackPanel::new()
        .orientation(Orientation::Horizontal)
        .spacing(8.)
        .children((
            primary("今すぐ休憩")
                .is_enabled(state.status != Status::Break)
                .on_click(input.click(Command::Start)),
            pause,
        ));
    let mut timer_rows: Vec<View> = vec![
        reading.into(),
        ProgressBar::new()
            .minimum(0.)
            .maximum(1.)
            .value(state.progress)
            .automation_name("休憩までの使用時間")
            .into(),
        Grid::new()
            .columns([GridLength::STAR, GridLength::Auto])
            .children((
                body(format!("使用時間 {}", countdown(state.elapsed, hours))),
                body(format!("{}分で休憩", state.settings.work_minutes)).grid_column(1),
            ))
            .into(),
    ];
    if let Some(note) = note {
        timer_rows.push(body(note).into());
    }
    timer_rows.push(actions.into());

    let mut page: Vec<View> = vec![title("休憩タイマー").into()];
    if let Some(notice) = active_notice(input) {
        page.push(notice.into());
    }
    page.extend([
        card(StackPanel::new().spacing(14.).children(timer_rows))
            .padding(20.)
            .into(),
        usage_ui::summary_card("今日の累計使用時間", input.today_seconds).into(),
        card(
            Grid::new()
                .columns([GridLength::Auto, GridLength::STAR, GridLength::Auto])
                .children((
                    image(HEART, 28.).vertical_alignment(VerticalAlignment::Center),
                    body("1回の休憩")
                        .grid_column(1)
                        .vertical_alignment(VerticalAlignment::Center)
                        .margin(Thickness::new(12., 0., 0., 0.)),
                    body(format!("{}分", state.settings.break_minutes))
                        .grid_column(2)
                        .vertical_alignment(VerticalAlignment::Center),
                )),
        )
        .padding(Thickness::new(16., 11., 16., 11.))
        .into(),
    ]);
    StackPanel::new().spacing(14.).children(page).into()
}

fn active_notice(input: &PanelInput) -> Option<InfoBar> {
    input
        .problem
        .or(input
            .snapshot
            .effects_warning
            .then_some("画面の明るさを変更または復元できませんでした。"))
        .map(|message| {
            InfoBar::new()
                .is_open(true)
                .is_closable(false)
                .severity(InfoBarSeverity::Warning)
                .message(message)
        })
}

fn notice(input: &PanelInput) -> View {
    active_notice(input)
        .map(View::from)
        .unwrap_or_else(|| Border::new().height(0.).into())
}

impl Panel {
    fn settings_dirty(&self) -> bool {
        self.draft != fields(self.saved)
            || self.theme != ScheduleDraft::from(self.saved.theme_schedule)
    }

    fn theme_panel(&self, cx: &ViewContext<Self>) -> View {
        let times = |label: &'static str, light: bool, value: &str| {
            StackPanel::new().spacing(4.).children((
                body(label),
                TextBox::new()
                    .width(96.)
                    .text(value)
                    .placeholder_text("HH:mm")
                    .is_enabled(self.theme.enabled)
                    .automation_name(label)
                    .on_text_changed(cx.callback(move |value| Message::ThemeTime(light, value))),
            ))
        };
        let mut items: Vec<View> = vec![
            ToggleSwitch::new()
                .header("時刻に合わせて切り替える")
                .is_on(self.theme.enabled)
                .on_toggled(cx.callback(Message::ThemeEnabled))
                .into(),
            StackPanel::new()
                .orientation(Orientation::Horizontal)
                .spacing(16.)
                .children((
                    times("ライトに切り替える時刻", true, &self.theme.light_at),
                    times("ダークに切り替える時刻", false, &self.theme.dark_at),
                ))
                .into(),
        ];
        if self.theme.enabled && self.theme.settings().is_none() {
            items.push(body("異なる時刻を HH:mm 形式で入力してください。").into());
        }
        StackPanel::new()
            .spacing(6.)
            .children((
                body("外観").font_weight(FontWeight::SEMI_BOLD),
                card(StackPanel::new().spacing(8.).children(items)).padding(12.),
            ))
            .into()
    }

    fn settings_page(&self, input: &PanelInput, cx: &ViewContext<Self>) -> View {
        let row = |index: usize| {
            let field = &FIELDS[index];
            let content = Grid::new()
                .columns([
                    GridLength::Auto,
                    GridLength::STAR,
                    GridLength::Auto,
                    GridLength::Auto,
                ])
                .children((
                    FontIcon::new()
                        .glyph(field.glyph)
                        .font_size(20.)
                        .width(26.)
                        .vertical_alignment(VerticalAlignment::Center),
                    StackPanel::new()
                        .grid_column(1)
                        .spacing(2.)
                        .margin(Thickness::new(12., 0., 12., 0.))
                        .children((
                            body(field.label).font_weight(FontWeight::SEMI_BOLD),
                            body(field.description).font_size(12.),
                        )),
                    NumberBox::new()
                        .grid_column(2)
                        .width(96.)
                        .vertical_alignment(VerticalAlignment::Center)
                        .automation_name(field.label)
                        .minimum(f64::from(field.min))
                        .maximum(f64::from(field.max))
                        .spin_button_placement_mode(NumberBoxSpinButtonPlacementMode::Hidden)
                        .value(self.draft[index].map(f64::from))
                        .on_value_changed(cx.callback(move |value| Message::Change(index, value))),
                    body(field.unit)
                        .grid_column(3)
                        .min_width(17.)
                        .vertical_alignment(VerticalAlignment::Center)
                        .margin(Thickness::new(8., 0., 0., 0.)),
                ));
            card(content).padding(Thickness::new(14., 9., 14., 9.))
        };
        StackPanel::new()
            .spacing(13.)
            .children((
                title("設定"),
                notice(input),
                StackPanel::new().spacing(4.).children((
                    body("タイマー").font_weight(FontWeight::SEMI_BOLD),
                    row(0),
                    row(1),
                    row(2),
                )),
                StackPanel::new().spacing(4.).children((
                    body("予告と一時再開").font_weight(FontWeight::SEMI_BOLD),
                    row(3),
                    row(4),
                    row(5),
                )),
                self.theme_panel(cx),
                card(
                    Grid::new()
                        .columns([GridLength::STAR, GridLength::Auto])
                        .children((
                            body("BreakGuardのバージョン"),
                            body(env!("CARGO_PKG_VERSION"))
                                .font_weight(FontWeight::SEMI_BOLD)
                                .grid_column(1),
                        )),
                )
                .padding(Thickness::new(14., 12., 14., 12.)),
                StackPanel::new()
                    .orientation(Orientation::Horizontal)
                    .spacing(8.)
                    .horizontal_alignment(HorizontalAlignment::Right)
                    .children((
                        Button::new()
                            .content("キャンセル")
                            .is_enabled(self.settings_dirty())
                            .on_click(cx.message(Message::ResetDraft)),
                        primary("保存")
                            .is_enabled(
                                self.draft.iter().all(Option::is_some)
                                    && self.theme.settings().is_some()
                                    && self.settings_dirty(),
                            )
                            .on_click(cx.message(Message::Save)),
                    )),
            ))
            .into()
    }

    fn warning_actions(&self, input: &PanelInput, cx: &ViewContext<Self>) -> View {
        let max = input.snapshot.settings.max_postpone_minutes;
        Border::new()
            .padding(14.)
            .content(
                StackPanel::new()
                    .orientation(Orientation::Horizontal)
                    .horizontal_alignment(HorizontalAlignment::Center)
                    .vertical_alignment(VerticalAlignment::Center)
                    .spacing(8.)
                    .children((
                        primary("今すぐ休憩").on_click(input.click(Command::Start)),
                        NumberBox::new()
                            .width(62.)
                            .automation_name("延期する分数")
                            .minimum(1.)
                            .maximum(f64::from(max))
                            .spin_button_placement_mode(NumberBoxSpinButtonPlacementMode::Hidden)
                            .value(f64::from(self.postpone))
                            .on_value_changed(cx.callback(Message::Postpone)),
                        Button::new()
                            .content("分 延期")
                            .on_click(input.click(Command::Postpone(self.postpone))),
                    )),
            )
            .into()
    }
}

fn rail_item(tag: &str, label: &str, glyph: &str, selected: bool) -> NavigationViewItem {
    NavigationViewItem::new()
        .tag(tag)
        .automation_name(label)
        .is_selected(selected)
        .icon(Icon::font(glyph))
        .content(label)
}
const DIALOG_ACTION_HEIGHT: f64 = 48.;
const SLIDER_WIDTH: f64 = 248.;
const THUMB_WIDTH: f64 = 64.;
const TRACK_INSET: f64 = 4.;
const SLIDER_TRAVEL: f64 = SLIDER_WIDTH - THUMB_WIDTH - TRACK_INSET * 2.;
const WHITE: Color = Color::rgb(255, 255, 255);
const BLACK: Color = Color::rgb(0, 0, 0);

#[derive(Default)]
struct EmergencyDrag {
    pointer: Option<(u32, f64)>,
    offset: f64,
}

impl EmergencyDrag {
    fn start(&mut self, id: u32, x: f64) {
        if self.pointer.is_none() && (TRACK_INSET..=TRACK_INSET + THUMB_WIDTH).contains(&x) {
            self.pointer = Some((id, x));
        }
    }

    fn move_to(&mut self, id: u32, x: f64) {
        if let Some((active_id, start)) = self.pointer
            && active_id == id
            && x.is_finite()
        {
            self.offset = (x - start).clamp(0., SLIDER_TRAVEL);
        }
    }

    fn release(&mut self, id: u32, x: f64) -> bool {
        let Some((active_id, start)) = self.pointer else {
            return false;
        };
        if active_id != id {
            return false;
        }
        *self = Self::default();
        x.is_finite() && x - start >= SLIDER_TRAVEL - TRACK_INSET
    }
}

fn emergency_dialog(
    input: &PanelInput,
    cx: &ViewContext<Panel>,
    index: usize,
    offset: f64,
) -> ContentDialog {
    let red = Color::rgb(190, 37, 49);
    let thumb = Border::new()
        .width(THUMB_WIDTH)
        .height(DIALOG_ACTION_HEIGHT - TRACK_INSET * 2.)
        .horizontal_alignment(HorizontalAlignment::Left)
        .vertical_alignment(VerticalAlignment::Center)
        .margin(Thickness::new(TRACK_INSET + offset, 0., 0., 0.))
        .corner_radius(5.)
        .background(Color::rgb(255, 255, 255))
        .content(
            FontIcon::new()
                .glyph("\u{e72a}")
                .font_size(18.)
                .foreground(red),
        );
    // The track stays put while its child moves, so pointer coordinates and
    // capture stay relative to the same surface throughout the gesture.
    let track = Border::new()
        .width(SLIDER_WIDTH)
        .height(DIALOG_ACTION_HEIGHT)
        .background(red)
        .corner_radius(6.)
        .content(Grid::new().children((thumb,)))
        .automation_name("緊急解除スライダー")
        .pointer_cursor(InputSystemCursorShape::Hand)
        .capture_pointer_on_press(true)
        .on_pointer_pressed(cx.callback(Message::DragStart))
        .on_pointer_moved(cx.callback(Message::DragMove))
        .on_pointer_released(cx.callback(Message::DragRelease))
        .on_pointer_capture_lost(cx.message(Message::DragLost))
        .on_pointer_canceled(cx.message(Message::DragCancel));
    ContentDialog::new()
        .is_open(input.confirming_emergency)
        .title("本当に再開しますか？")
        .content(
            StackPanel::new().min_width(352.).spacing(20.).children((
                body("再開するにはスライダーを右端までドラッグ"),
                StackPanel::new()
                    .orientation(Orientation::Horizontal)
                    .horizontal_alignment(HorizontalAlignment::Right)
                    .spacing(8.)
                    .children((
                        Button::new()
                            .vertical_alignment(VerticalAlignment::Center)
                            .width(92.)
                            .height(DIALOG_ACTION_HEIGHT)
                            .content("キャンセル")
                            .on_click(input.click(Command::CancelEmergency(index))),
                        track,
                    )),
            )),
        )
        .on_closed({
            let action = input.action.clone();
            move |_| action.call(Command::CancelEmergency(index))
        })
}

fn lock_button(label: &str, background: Color, foreground: Color) -> Button {
    let mut resources = ResourceOverrides::new();
    for state in ["", "PointerOver", "Pressed", "Disabled"] {
        resources = resources
            .set(format!("ButtonBackground{state}"), background)
            .set(format!("ButtonForeground{state}"), foreground)
            .set(format!("ButtonBorderBrush{state}"), foreground);
    }
    Button::new()
        .background(background)
        .resource_overrides(resources)
        .content(body(label).foreground(foreground))
}
fn break_page(input: &PanelInput, cx: &ViewContext<Panel>, index: usize, offset: f64) -> View {
    let state = &input.snapshot;
    let (time, date) = input
        .break_clock
        .as_ref()
        .expect("break overlay has a clock");
    let heading = StackPanel::new().spacing(2.).children((
        TextBlock::new()
            .text(time)
            .font_size(64.)
            .font_weight(FontWeight::SEMI_BOLD)
            .text_alignment(TextAlignment::Center),
        body(date)
            .font_size(18.)
            .text_alignment(TextAlignment::Center),
    ));
    let resumable = state.can_resume && !input.confirming_emergency;
    let resume: View = if resumable {
        lock_button("一時再開", WHITE, BLACK)
            .on_click(input.click(Command::Resume))
            .into()
    } else {
        Border::new()
            .border_brush(WHITE)
            .border_thickness(1.)
            .corner_radius(4.)
            .padding(Thickness::new(12., 6., 12., 6.))
            .content(
                body(if state.can_resume {
                    "一時再開"
                } else {
                    "再開済み"
                })
                .foreground(WHITE),
            )
            .into()
    };
    let actions = StackPanel::new()
        .orientation(Orientation::Horizontal)
        .horizontal_alignment(HorizontalAlignment::Center)
        .spacing(12.)
        .children((
            resume,
            Border::new()
                .border_brush(WHITE)
                .border_thickness(1.)
                .corner_radius(4.)
                .content(
                    lock_button("緊急解除", BLACK, WHITE)
                        .on_click(input.click(Command::BeginEmergency(index))),
                ),
        ));
    let rest = Border::new()
        .border_brush(WHITE)
        .border_thickness(1.)
        .corner_radius(12.)
        .padding(Thickness::new(28., 22., 28., 22.))
        .content(
            StackPanel::new().spacing(12.).children((
                title("⌛️休憩中です").text_alignment(TextAlignment::Center),
                body(format!(
                    "残り {}分{}秒",
                    state.remaining / 60,
                    state.remaining % 60
                ))
                .font_size(24.)
                .text_alignment(TextAlignment::Center),
                actions,
                input
                    .problem
                    .or(input
                        .snapshot
                        .effects_warning
                        .then_some("画面の明るさを変更または復元できませんでした。"))
                    .map(|message| View::from(body(message).foreground(WHITE)))
                    .unwrap_or_else(|| Border::new().height(0.).into()),
            )),
        );
    Grid::new()
        .background(BLACK)
        .children((ScrollViewer::new().content(
            Grid::new().min_height(370.).children((StackPanel::new()
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center)
                .margin(20.)
                .spacing(24.)
                .children((heading, rest)),)),
        ),))
        .content_dialog(emergency_dialog(input, cx, index, offset))
}

#[cfg(test)]
mod emergency_drag_tests {
    use super::*;

    #[test]
    fn release_requires_a_complete_drag_started_on_the_handle() {
        let mut drag = EmergencyDrag::default();
        drag.start(1, SLIDER_WIDTH - TRACK_INSET);
        assert!(!drag.release(1, SLIDER_WIDTH));

        drag.start(1, 12.);
        drag.move_to(2, 240.);
        assert_eq!(drag.offset, 0.);
        assert!(!drag.release(2, 240.));
        assert!(!drag.release(1, 15.));

        drag.start(1, 12.);
        drag.move_to(1, 240.);
        assert_eq!(drag.offset, SLIDER_TRAVEL);
        assert!(drag.release(1, 240.));
        assert_eq!(drag.offset, 0.);
    }

    #[test]
    fn identifies_normal_and_overnight_theme_boundaries() {
        let schedule = ThemeSchedule {
            enabled: true,
            light_at: 420,
            dark_at: 1140,
        };
        assert_eq!(schedule.is_dark(419), Some(true));
        assert_eq!(schedule.is_dark(420), Some(false));
        assert_eq!(schedule.is_dark(1140), Some(true));
        let reversed = ThemeSchedule {
            light_at: 1140,
            dark_at: 420,
            ..schedule
        };
        assert_eq!(reversed.is_dark(1000), Some(true));
        assert_eq!(reversed.is_dark(1140), Some(false));
    }
}
