//! Значок в трее для проверки: `cargo run -p mercurius --example tray-item
//! [ИМЯ-ЗНАЧКА]`. Регистрируется у сторожа (панель Mercurius или любая
//! другая), показывает значок из темы и меню из трёх пунктов с флажком и
//! подменю. Что с ним делают — печатает.

use std::{collections::HashMap, time::Duration};

use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

struct Item {
    icon: String,
}

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl Item {
    #[zbus(property)]
    fn id(&self) -> String {
        "mercurius-tray-item".into()
    }
    #[zbus(property)]
    fn title(&self) -> String {
        "Проверка трея".into()
    }
    #[zbus(property)]
    fn category(&self) -> String {
        "ApplicationStatus".into()
    }
    #[zbus(property)]
    fn status(&self) -> String {
        "Active".into()
    }
    #[zbus(property)]
    fn icon_name(&self) -> String {
        self.icon.clone()
    }
    #[zbus(property)]
    fn icon_theme_path(&self) -> String {
        String::new()
    }
    #[zbus(property)]
    fn menu(&self) -> OwnedObjectPath {
        OwnedObjectPath::try_from("/Menu").expect("путь")
    }
    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }
    fn activate(&self, x: i32, y: i32) {
        println!("activate {x} {y}");
    }
    fn secondary_activate(&self, x: i32, y: i32) {
        println!("secondary {x} {y}");
    }
    fn context_menu(&self, x: i32, y: i32) {
        println!("context-menu {x} {y}");
    }
    fn scroll(&self, delta: i32, orientation: String) {
        println!("scroll {delta} {orientation}");
    }
}

struct Menu;

type Layout = (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>);

fn node(id: i32, props: &[(&str, Value<'static>)], children: Vec<OwnedValue>) -> Layout {
    let props = props
        .iter()
        .map(|(k, v)| {
            (
                (*k).to_string(),
                OwnedValue::try_from(v.clone()).expect("значение"),
            )
        })
        .collect();
    (id, props, children)
}

fn child(layout: Layout) -> OwnedValue {
    OwnedValue::try_from(Value::from(layout)).expect("пункт")
}

#[zbus::interface(name = "com.canonical.dbusmenu")]
impl Menu {
    fn get_layout(&self, _parent: i32, _depth: i32, _props: Vec<String>) -> (u32, Layout) {
        let open = node(1, &[("label", Value::from("_Открыть"))], Vec::new());
        let quiet = node(
            2,
            &[
                ("label", Value::from("Без звука")),
                ("toggle-type", Value::from("checkmark")),
                ("toggle-state", Value::from(1i32)),
            ],
            Vec::new(),
        );
        let sep = node(3, &[("type", Value::from("separator"))], Vec::new());
        let more = node(
            4,
            &[
                ("label", Value::from("Ещё")),
                ("children-display", Value::from("submenu")),
            ],
            vec![
                child(node(5, &[("label", Value::from("Настройки"))], Vec::new())),
                child(node(
                    6,
                    &[
                        ("label", Value::from("Недоступно")),
                        ("enabled", Value::from(false)),
                    ],
                    Vec::new(),
                )),
            ],
        );
        let quit = node(7, &[("label", Value::from("Выйти"))], Vec::new());
        let root = node(
            0,
            &[("children-display", Value::from("submenu"))],
            vec![
                child(open),
                child(quiet),
                child(sep),
                child(more),
                child(quit),
            ],
        );
        (1, root)
    }

    fn event(&self, id: i32, event: String, _data: OwnedValue, _time: u32) {
        println!("menu {id} {event}");
    }

    fn about_to_show(&self, _id: i32) -> bool {
        false
    }
}

fn main() -> zbus::Result<()> {
    let icon = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "preferences-system".into());
    let name = format!("org.kde.StatusNotifierItem-{}-1", std::process::id());
    let conn = zbus::blocking::connection::Builder::session()?
        .name(name.as_str())?
        .serve_at("/StatusNotifierItem", Item { icon })?
        .serve_at("/Menu", Menu)?
        .build()?;
    conn.call_method(
        Some("org.kde.StatusNotifierWatcher"),
        "/StatusNotifierWatcher",
        Some("org.kde.StatusNotifierWatcher"),
        "RegisterStatusNotifierItem",
        &(name.as_str(),),
    )?;
    println!("зарегистрирован: {name}");
    loop {
        std::thread::sleep(Duration::from_secs(60));
    }
}
