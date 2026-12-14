//! `mercurius` — программы на Mercurius в одном бинаре, как busybox: одна
//! копия кода на диске и в памяти. Пока — одна роль, `demo`.

use std::path::PathBuf;

use anyhow::{Result, bail};
use mercurius::{
    layout::Group,
    shell::{PanelSpec, WindowSpec, run_panel, run_window},
    theme::Theme,
    ui::Ui,
    widget::Response,
    widgets::{
        Button, Checkbox, Chip, Choice, DropZone, Icon, Label, List, ListItem, Progress, Slider,
        TextInput, Toggle,
    },
};

const HELP: &str = "\
mercurius — виджеты для Wayland

  mercurius demo [--theme ПУТЬ] [--bottom]   панель-образец: кнопка, поле,
                                             ползунок, перетаскивание (хоть
                                             между двумя панелями: вверху и
                                             --bottom)

  mercurius gallery [--theme ПУТЬ]          окно со всеми виджетами

Клавиатура — щёлкнуть по панели: Tab и Shift+Tab ведут фокус, Enter и
пробел нажимают, стрелки двигают ползунок, Ctrl+C у фишки и Ctrl+V у места
делают то же, что перетаскивание.

Тема: ~/.config/mercurius/theme.toml (образец — theme.toml в исходниках).";

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                // Без запущенного диктора шины доступности нет — это не беда.
                .unwrap_or_else(|_| "warn,zbus=error".into()),
        )
        .init();

    let mut args = std::env::args().skip(1);
    let role = args.next();
    let mut theme = None;
    let mut bottom = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--theme" => theme = args.next().map(PathBuf::from),
            "--bottom" => bottom = true,
            other => bail!("непонятный аргумент «{other}»; см. mercurius --help"),
        }
    }
    match role.as_deref() {
        Some("demo") => demo(Theme::load(theme)?, bottom),
        Some("gallery") => gallery(Theme::load(theme)?),
        None | Some("-h" | "--help") => {
            println!("{HELP}");
            Ok(())
        }
        Some(other) => bail!("роли «{other}» нет; см. mercurius --help"),
    }
}

fn demo(theme: Theme, bottom: bool) -> Result<()> {
    let mut ui = Ui::new(theme, "Mercurius");
    ui.push(Label::new("title", "☿ Mercurius"))
        .push(Button::new("hello", "Нажми"))
        .push(Label::new("count", "нажато: 0").muted())
        .push(TextInput::new("name", "как вас зовут?"))
        .push(Chip::new("drag", if bottom { "снизу" } else { "сверху" }))
        .push(DropZone::new("drop", "брось сюда"))
        .push(Slider::new("volume", "Громкость", 0.5))
        .push(Label::new("value", "50%").muted().reserve("100%"));
    let mut presses = 0;
    let on = Box::new(
        move |ui: &mut Ui, id: &str, response: Response| match (id, response) {
            ("hello", Response::Clicked) => {
                presses += 1;
                if let Some(label) = ui.get_mut::<Label>("count") {
                    label.set_text(format!("нажато: {presses}"));
                }
            }
            ("name", Response::Submitted(name)) => {
                let name = name.trim();
                if let Some(label) = ui.get_mut::<Label>("title") {
                    label.set_text(if name.is_empty() {
                        "☿ Mercurius".into()
                    } else {
                        format!("☿ привет, {name}")
                    });
                }
            }
            ("volume", Response::Changed(v)) => {
                if let Some(label) = ui.get_mut::<Label>("value") {
                    label.set_text(format!("{:.0}%", v * 100.0));
                }
            }
            _ => {}
        },
    );
    run_panel(
        PanelSpec {
            namespace: "mercurius-demo".into(),
            height: 40,
            bottom,
        },
        ui,
        on,
    )
}

/// Окно со всеми виджетами: посмотреть, потрогать, проверить тему.
fn gallery(theme: Theme) -> Result<()> {
    let files = [
        ("Документы", "folder-documents-symbolic", "12 файлов"),
        ("Загрузки", "folder-download-symbolic", "3 файла"),
        ("Музыка", "folder-music-symbolic", "240 файлов"),
        ("Изображения", "folder-pictures-symbolic", "58 файлов"),
        ("README.md", "text-x-generic-symbolic", "4 КБ"),
        ("заметки.txt", "text-x-generic-symbolic", "1 КБ"),
        ("закат.png", "image-x-generic-symbolic", "2,1 МБ"),
        ("песня.flac", "audio-x-generic-symbolic", "31 МБ"),
        ("доклад.mkv", "video-x-generic-symbolic", "700 МБ"),
        ("диск.img", "drive-harddisk-symbolic", "4 ГБ"),
    ];
    let all: Vec<ListItem> = files
        .iter()
        .map(|(name, icon, detail)| ListItem::new(name).icon(icon).detail(detail))
        .collect();

    let mut ui = Ui::new(theme, "Mercurius: виджеты").root(Group::column().padding(16.0).gap(12.0));
    ui.row(|ui| {
        ui.push(Label::new("title", "☿ Виджеты Mercurius"))
            .spacer()
            .push(Label::new("status", "").muted());
    });
    ui.group(Group::column().card(), |ui| {
        ui.row(|ui| {
            ui.push(Button::new("plain", "Кнопка"))
                .push(Button::new("save", "Сохранить").icon("document-save-symbolic"))
                .push(Button::icon_only(
                    "settings",
                    "emblem-system-symbolic",
                    "Настройки",
                ))
                .spacer()
                .push(
                    Label::new("clicks", "нажата: 0")
                        .muted()
                        .reserve("нажата: 99"),
                );
        });
        ui.separator();
        ui.row(|ui| {
            ui.push(Icon::named("wifi-icon", "network-wireless-symbolic"))
                .push(Label::new("wifi-label", "Wi-Fi"))
                .spacer()
                .push(Toggle::new("wifi", "Wi-Fi", true));
        });
        ui.row(|ui| {
            ui.push(Icon::named("bt-icon", "bluetooth-active-symbolic"))
                .push(Label::new("bt-label", "Bluetooth"))
                .spacer()
                .push(Toggle::new("bt", "Bluetooth", false));
        });
        ui.push(Checkbox::new("remember", "Запомнить выбор", true));
        ui.separator();
        ui.row(|ui| {
            ui.push(Label::new("layout-label", "Макет"))
                .spacer()
                .push(Choice::new(
                    "layout",
                    "Макет",
                    &["scrolling", "tiling", "floating"],
                    0,
                ));
        });
        ui.row(|ui| {
            ui.push(Icon::named("volume-icon", "audio-volume-medium-symbolic"))
                .push(Slider::new("volume", "Громкость", 0.5))
                .push(Label::new("volume-value", "50%").muted().reserve("100%"));
        });
        ui.row(|ui| {
            ui.push(Icon::named("disk-icon", "drive-harddisk-symbolic"))
                .push(Progress::new("disk", "Занято на диске", 0.62))
                .push(Label::new("disk-value", "62%").muted().reserve("100%"));
        });
    });
    ui.group(Group::column().card().grow(), |ui| {
        ui.push(TextInput::new("search", "поиск по файлам").grow())
            .push(List::new("files", "Файлы", all.clone()));
    });

    let mut clicks = 0;
    let mut shown = all.clone();
    let on = Box::new(move |ui: &mut Ui, id: &str, response: Response| {
        let status = |ui: &mut Ui, text: String| {
            if let Some(label) = ui.get_mut::<Label>("status") {
                label.set_text(text);
            }
        };
        match (id, response) {
            ("plain", Response::Clicked) => {
                clicks += 1;
                if let Some(label) = ui.get_mut::<Label>("clicks") {
                    label.set_text(format!("нажата: {clicks}"));
                }
            }
            (_, Response::Clicked) => status(ui, format!("нажата «{id}»")),
            ("volume", Response::Changed(v)) => {
                let icon = match v {
                    v if v <= 0.0 => "audio-volume-muted-symbolic",
                    v if v < 0.34 => "audio-volume-low-symbolic",
                    v if v < 0.67 => "audio-volume-medium-symbolic",
                    _ => "audio-volume-high-symbolic",
                };
                if let Some(i) = ui.get_mut::<Icon>("volume-icon") {
                    i.set_name(icon);
                }
                if let Some(label) = ui.get_mut::<Label>("volume-value") {
                    label.set_text(format!("{:.0}%", v * 100.0));
                }
                // Полоса повторяет громкость: видно, как она подъезжает.
                if let Some(p) = ui.get_mut::<Progress>("disk") {
                    p.set(v);
                }
                if let Some(label) = ui.get_mut::<Label>("disk-value") {
                    label.set_text(format!("{:.0}%", v * 100.0));
                }
            }
            (_, Response::Toggled(on)) => {
                status(ui, format!("{id}: {}", if on { "вкл" } else { "выкл" }));
            }
            ("layout", Response::Selected(i)) => {
                let name = ["scrolling", "tiling", "floating"][i];
                status(ui, format!("макет: {name}"));
            }
            ("search", Response::Edited(text)) => {
                let needle = text.to_lowercase();
                shown = all
                    .iter()
                    .filter(|item| item.text.to_lowercase().contains(&needle))
                    .cloned()
                    .collect();
                if let Some(list) = ui.get_mut::<List>("files") {
                    list.set_items(shown.clone());
                }
            }
            ("files", Response::Selected(i)) => {
                status(ui, format!("выбрано: {}", shown[i].text));
            }
            ("files", Response::Activated(i)) => {
                status(ui, format!("открыто: {}", shown[i].text));
            }
            _ => {}
        }
    });
    run_window(
        WindowSpec {
            title: "Mercurius: виджеты".into(),
            app_id: "mercurius-gallery".into(),
            width: 560,
            height: 680,
        },
        ui,
        on,
    )
}
