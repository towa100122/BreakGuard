use chrono::{Local, NaiveDate, TimeZone};
use windows_reactor::*;

use crate::{
    Command,
    ui::{PanelInput, body, card, title},
    usage::{Day, icon_path},
};

pub fn duration(seconds: u64) -> String {
    let (hours, minutes) = (seconds / 3600, (seconds / 60) % 60);
    if hours > 0 {
        format!("{hours}時間{minutes}分")
    } else {
        format!("{minutes}分{}秒", seconds % 60)
    }
}

pub(crate) fn summary_card(label: &str, seconds: u64) -> Border {
    card(
        Grid::new()
            .columns([GridLength::Auto, GridLength::STAR, GridLength::Auto])
            .children((
                FontIcon::new()
                    .glyph("\u{e9d9}")
                    .font_size(22.)
                    .width(28.)
                    .vertical_alignment(VerticalAlignment::Center),
                body(label)
                    .grid_column(1)
                    .vertical_alignment(VerticalAlignment::Center)
                    .margin(Thickness::new(12., 0., 12., 0.)),
                body(duration(seconds))
                    .grid_column(2)
                    .font_size(20.)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .vertical_alignment(VerticalAlignment::Center),
            )),
    )
    .padding(Thickness::new(16., 14., 16., 14.))
}
fn time_of_day(seconds: u32, show_seconds: bool) -> String {
    if show_seconds {
        return format!(
            "{:02}:{:02}:{:02}",
            seconds / 3600,
            (seconds / 60) % 60,
            seconds % 60
        );
    }
    format!("{:02}:{:02}", seconds / 3600, (seconds / 60) % 60)
}

fn as_picker_date(date: NaiveDate) -> Option<DateTime> {
    let noon = date.and_hms_opt(12, 0, 0)?;
    let time = Local.from_local_datetime(&noon).earliest()?;
    Some(DateTime::from_unix_secs(time.timestamp()))
}

fn arrow(glyph: &str, label: &str, date: Option<NaiveDate>, input: &PanelInput) -> Button {
    let action = input.action.clone();
    Button::new()
        .style(ButtonStyle::Subtle)
        .width(44.)
        .height(44.)
        .automation_name(label)
        .is_enabled(date.is_some())
        .content(FontIcon::new().glyph(glyph).font_size(16.))
        .on_click(move || {
            if let Some(date) = date {
                action.call(Command::UsageDate(date));
            }
        })
}

fn section(heading: &str, rows: Vec<View>) -> View {
    StackPanel::new()
        .spacing(8.)
        .children((
            body(heading)
                .font_size(18.)
                .font_weight(FontWeight::SEMI_BOLD),
            card(StackPanel::new().spacing(8.).children(rows)).padding(16.),
        ))
        .into()
}

fn row(label: impl AsRef<str>, value: impl AsRef<str>) -> View {
    Grid::new()
        .columns([GridLength::STAR, GridLength::Auto])
        .children((
            body(label).margin(Thickness::new(0., 0., 16., 0.)),
            body(value).grid_column(1),
        ))
        .into()
}

fn metric(label: &str, glyph: &str, value: &str, column: i32) -> Border {
    card(
        StackPanel::new().spacing(8.).children((
            StackPanel::new()
                .orientation(Orientation::Horizontal)
                .spacing(8.)
                .children((
                    FontIcon::new().glyph(glyph).font_size(16.),
                    body(label).font_size(12.),
                )),
            title(value).font_size(24.),
        )),
    )
    .grid_column(column)
    .padding(14.)
}

fn metrics(day: &Day) -> Grid {
    Grid::new()
        .columns([GridLength::STAR, GridLength::STAR, GridLength::STAR])
        .column_spacing(10.)
        .children((
            metric("累計使用時間", "\u{e9d9}", &duration(day.seconds), 0),
            metric(
                "緊急再開",
                "\u{e785}",
                &format!("{}回", day.emergency_resumes),
                1,
            ),
            metric("一時停止", "\u{e769}", &format!("{}回", day.pauses), 2),
        ))
}

fn app_row(input: &PanelInput, app: &str, seconds: u64) -> View {
    let icon: View = icon_path(&input.usage_icons, app)
        .filter(|path| path.is_file())
        .and_then(|path| Image::new().source_file(path).ok())
        .map(|image| {
            image
                .width(28.)
                .height(28.)
                .vertical_alignment(VerticalAlignment::Center)
                .into()
        })
        .unwrap_or_else(|| {
            FontIcon::new()
                .glyph("\u{e7f4}")
                .font_size(20.)
                .width(28.)
                .vertical_alignment(VerticalAlignment::Center)
                .into()
        });
    Grid::new()
        .columns([GridLength::Auto, GridLength::STAR, GridLength::Auto])
        .column_spacing(12.)
        .min_height(36.)
        .children((
            icon,
            TextBlock::new()
                .text(app)
                .text_trimming(TextTrimming::CharacterEllipsis)
                .vertical_alignment(VerticalAlignment::Center)
                .grid_column(1),
            body(duration(seconds))
                .font_weight(FontWeight::SEMI_BOLD)
                .vertical_alignment(VerticalAlignment::Center)
                .grid_column(2),
        ))
        .into()
}
pub fn page(input: &PanelInput, wide: bool) -> View {
    let (date, data) = &input.history;
    let action = input.action.clone();
    let date_picker = CalendarDatePicker::new()
        .date(as_picker_date(*date))
        .max_date(as_picker_date(input.today).expect("today is a valid date"))
        .height(44.)
        .is_today_highlighted(true)
        .automation_name("使用時間の日付を選ぶ")
        .vertical_alignment(VerticalAlignment::Center)
        .on_date_changed(move |value: Option<DateTime>| {
            if let Some(date) =
                value.and_then(|date| Local.timestamp_opt(date.unix_secs(), 0).single())
            {
                action.call(Command::UsageDate(date.date_naive()));
            }
        });
    let controls = StackPanel::new()
        .orientation(Orientation::Horizontal)
        .horizontal_alignment(HorizontalAlignment::Center)
        .spacing(4.)
        .children((
            arrow("\u{e76b}", "前の日", date.pred_opt(), input),
            date_picker,
            arrow(
                "\u{e76c}",
                "次の日",
                date.succ_opt().filter(|day| *day <= input.today),
                input,
            ),
        ));
    let mut sections: Vec<View> = Vec::new();
    if let Some(day) = data {
        sections.push(metrics(day).into());
        if day.seconds == 0 {
            sections.push(body("この日の使用記録はありません。").into());
        } else {
            let hourly = day
                .hourly
                .iter()
                .enumerate()
                .filter(|&(_, seconds)| *seconds > 0)
                .map(|(hour, seconds)| {
                    row(format!("{hour:02}:00〜"), duration(u64::from(*seconds)))
                })
                .collect();
            let sessions = day
                .sessions
                .iter()
                .map(|session| {
                    row(
                        time_of_day(session.start, session.start / 60 == session.end / 60),
                        format!(
                            "〜 {}",
                            time_of_day(session.end, session.start / 60 == session.end / 60)
                        ),
                    )
                })
                .collect();
            let hourly = section("時間帯別", hourly);
            let sessions = section("使い始め・使い終わり", sessions);
            if wide {
                sections.push(
                    Grid::new()
                        .columns([GridLength::STAR, GridLength::STAR])
                        .column_spacing(16.)
                        .children((
                            Border::new()
                                .vertical_alignment(VerticalAlignment::Top)
                                .content(hourly),
                            Border::new()
                                .grid_column(1)
                                .vertical_alignment(VerticalAlignment::Top)
                                .content(sessions),
                        ))
                        .into(),
                );
            } else {
                sections.extend([hourly, sessions]);
            }
            let mut apps: Vec<_> = day.apps.iter().collect();
            apps.sort_by(|(name1, time1), (name2, time2)| {
                time2.cmp(time1).then_with(|| name1.cmp(name2))
            });
            sections.push(section(
                "アプリ別（フォアグラウンド）",
                apps.into_iter()
                    .map(|(app, seconds)| app_row(input, app, *seconds))
                    .collect(),
            ));
        }
    } else {
        sections.push(body("この日の使用記録を読み込めませんでした。").into());
    }
    let header = Border::new()
        .padding(Thickness::new(24., 20., 24., 14.))
        .content(
            StackPanel::new()
                .spacing(10.)
                .children((title("概要"), controls)),
        );
    let records = ScrollViewer::new().grid_row(1).content(
        Border::new()
            .padding(Thickness::new(24., 0., 24., 28.))
            .content(StackPanel::new().spacing(16.).children(sections)),
    );
    Grid::new()
        .rows([GridLength::Auto, GridLength::STAR])
        .children((header, records))
        .into()
}
