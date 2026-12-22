//! Режимы питания — у power-profiles-daemon (или tuned-ppd) по системной
//! шине. Зовётся из потока карточки, пока она открыта; службы нет —
//! режимов нет.

use std::{collections::HashMap, time::Duration};

use tracing::{debug, warn};
use zbus::{
    blocking::Connection,
    zvariant::{Array, Dict, OwnedValue, Value},
};

use super::battery::Profiles;

const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
/// Новое имя службы и прежнее: имя, оно же интерфейс, и путь.
const NAMES: [(&str, &str); 2] = [
    (
        "org.freedesktop.UPower.PowerProfiles",
        "/org/freedesktop/UPower/PowerProfiles",
    ),
    ("net.hadess.PowerProfiles", "/net/hadess/PowerProfiles"),
];

pub struct Daemon {
    bus: Connection,
    name: &'static str,
    path: &'static str,
}

impl Daemon {
    /// Служба на системной шине, если она есть. Ждать её дольше секунды
    /// незачем: карточка откроется без режимов.
    pub fn find() -> Option<Self> {
        let bus = zbus::block_on(async {
            zbus::connection::Builder::system()?
                .method_timeout(Duration::from_secs(1))
                .build()
                .await
        });
        let bus = match bus {
            Ok(bus) => Connection::from(bus),
            Err(e) => {
                debug!("режим питания: {e}");
                return None;
            }
        };
        (NAMES.into_iter())
            .map(|(name, path)| Self {
                bus: bus.clone(),
                name,
                path,
            })
            .find(|daemon| daemon.read().is_some())
    }

    pub fn read(&self) -> Option<Profiles> {
        let reply = (self.bus)
            .call_method(
                Some(self.name),
                self.path,
                Some(PROPERTIES),
                "GetAll",
                &self.name,
            )
            .ok()?;
        parse(&reply.body().deserialize().ok()?)
    }

    pub fn set(&self, profile: &str) {
        let change = (self.name, "ActiveProfile", Value::from(profile));
        let done =
            (self.bus).call_method(Some(self.name), self.path, Some(PROPERTIES), "Set", &change);
        if let Err(e) = done {
            warn!("режим питания «{profile}»: {e}");
        }
    }
}

/// `ActiveProfile` — строка, `Profiles` — массив словарей с именем в
/// `Profile`. Меньше двух режимов — выбирать не из чего.
fn parse(props: &HashMap<String, OwnedValue>) -> Option<Profiles> {
    let text = |v: &Value| match v {
        Value::Str(s) => Some(s.to_string()),
        _ => None,
    };
    let active = text(props.get("ActiveProfile")?)?;
    let list = <&Array>::try_from(&**props.get("Profiles")?).ok()?;
    let names: Vec<String> = (list.iter())
        .filter_map(|item| <&Dict>::try_from(item).ok())
        .filter_map(|dict| {
            (dict.iter()).find_map(|(key, value)| {
                let value = match value {
                    Value::Value(inner) => inner,
                    plain => plain,
                };
                (text(key)? == "Profile").then(|| text(value)).flatten()
            })
        })
        .collect();
    (names.len() > 1).then_some(Profiles { names, active })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props(active: &str, names: &[&str]) -> HashMap<String, OwnedValue> {
        let list: Vec<HashMap<&str, Value>> = names
            .iter()
            .map(|n| {
                HashMap::from([
                    ("Driver", Value::from("platform_profile")),
                    ("Profile", Value::from(*n)),
                ])
            })
            .collect();
        HashMap::from([
            (
                "ActiveProfile".to_string(),
                Value::from(active).try_to_owned().unwrap(),
            ),
            (
                "Profiles".to_string(),
                Value::from(list).try_to_owned().unwrap(),
            ),
        ])
    }

    #[test]
    fn profiles_from_properties() {
        let found = parse(&props("balanced", &["power-saver", "balanced"])).unwrap();
        assert_eq!(found.active, "balanced");
        assert_eq!(found.names, ["power-saver", "balanced"]);
        assert_eq!(parse(&props("balanced", &["balanced"])), None);
        assert_eq!(parse(&HashMap::new()), None);
    }
}
