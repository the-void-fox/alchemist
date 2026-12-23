//! Всё, что звучит: выходы, входы, программы и режимы звуковых карт.
//! Узнаёт из `pw-dump --monitor` — PipeWire сам присылает изменения, — а
//! меняет через `wpctl` и `pw-metadata`. Что выбрано, помнит WirePlumber.

use std::{
    collections::BTreeMap,
    io::{BufReader, Read},
    process::Command,
    sync::mpsc,
};

use serde_json::Value;

use super::{
    listen::{self, Listener},
    run,
};

/// Выход или вход.
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    /// Номер для команд. Его PipeWire отдаёт следующему, поэтому виджеты
    /// зовутся по `serial`.
    pub id: u32,
    pub serial: u64,
    pub name: String,
    pub default: bool,
    /// Бывает и больше 100.
    pub percent: u32,
    pub muted: bool,
}

/// Программа, которая играет или пишет звук.
#[derive(Clone, Debug, PartialEq)]
pub struct Stream {
    pub id: u32,
    pub serial: u64,
    pub name: String,
    /// Что играет: песня, вкладка. Нечего сказать — пусто.
    pub title: String,
    /// Пишет с входа, а не играет.
    pub records: bool,
    /// Пишет то, что играет выход: вход ей не выбрать.
    pub fixed: bool,
    pub percent: u32,
    pub muted: bool,
    /// `serial` устройства, выбранного для неё; `None` — как у всех.
    pub target: Option<u64>,
}

/// Звуковая карта и её режимы.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub id: u32,
    pub serial: u64,
    pub name: String,
    pub profile: Option<u32>,
    /// Номер и название; недоступных (гнездо пусто) нет.
    pub profiles: Vec<(u32, String)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Graph {
    pub outputs: Vec<Device>,
    pub inputs: Vec<Device>,
    pub streams: Vec<Stream>,
    pub cards: Vec<Card>,
}

/// Что сделать.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    /// Узел, проценты, предел.
    Volume(u32, u32, u32),
    Mute(u32, bool),
    Default(u32),
    /// Программе — устройство (`serial`) или как у всех.
    Target(u32, Option<u64>),
    Profile(u32, u32),
}

/// Объекты PipeWire, которые нам нужны, как их прислал `pw-dump`.
#[derive(Default)]
struct Objects {
    all: BTreeMap<u32, Value>,
    /// Метаданные `default`: чей ключ и значение.
    metadata: BTreeMap<(u32, String), Value>,
}

/// Чего не хватило в присланном.
#[derive(Debug, PartialEq)]
enum Missing {
    Nothing,
    /// Метаданные с этим номером стёрли, а какие — не сказано.
    Metadata(u32),
}

impl Objects {
    fn feed(&mut self, objects: Vec<Value>) -> Missing {
        let mut missing = Missing::Nothing;
        for object in objects {
            let Some(id) = number(object.get("id")).and_then(|id| u32::try_from(id).ok()) else {
                continue;
            };
            let kind = object["type"].as_str().unwrap_or_default();
            if kind.ends_with(":Metadata") {
                if object["props"]["metadata.name"] != "default" {
                    continue;
                }
                let entries = object["metadata"].as_array();
                if entries.is_none_or(Vec::is_empty) {
                    missing = Missing::Metadata(id);
                }
                self.note(entries.into_iter().flatten());
            } else if kind.ends_with(":Node") || kind.ends_with(":Device") {
                self.all.insert(id, object);
            } else if kind.is_empty() {
                // Объекта больше нет, его номер достанется другому.
                self.all.remove(&id);
                self.metadata.retain(|(subject, _), _| *subject != id);
            }
        }
        missing
    }

    fn note<'a>(&mut self, entries: impl Iterator<Item = &'a Value>) {
        for entry in entries {
            let subject = number(entry.get("subject")).and_then(|id| u32::try_from(id).ok());
            if let (Some(subject), Some(key)) = (subject, entry["key"].as_str()) {
                let value = entry["value"].clone();
                self.metadata.insert((subject, key.to_owned()), value);
            }
        }
    }

    fn graph(&self) -> Graph {
        let mut graph = Graph::default();
        let default = |key: &str| {
            let value = self.metadata.get(&(0, format!("default.audio.{key}")));
            value.and_then(|v| v["name"].as_str())
        };
        let (sink, source) = (default("sink"), default("source"));
        for (&id, object) in &self.all {
            let info = &object["info"];
            let props = &info["props"];
            let text = |key: &str| props[key].as_str().filter(|t| !t.trim().is_empty());
            let first = |keys: &[&str]| keys.iter().find_map(|key| text(key)).unwrap_or("—");
            let serial = number(props.get("object.serial")).unwrap_or(id.into());
            let class = text("media.class").unwrap_or_default();
            if class == "Audio/Device" {
                graph.cards.push(Card {
                    id,
                    serial,
                    name: first(&["device.description", "device.name"]).into(),
                    profile: index(&info["params"]["Profile"][0]),
                    profiles: profiles(&info["params"]),
                });
                continue;
            }
            let (percent, muted) = volume(&info["params"]);
            let output = class == "Audio/Sink";
            if output || class.starts_with("Audio/Source") {
                let (list, chosen) = if output {
                    (&mut graph.outputs, sink)
                } else {
                    (&mut graph.inputs, source)
                };
                list.push(Device {
                    id,
                    serial,
                    name: first(&["node.description", "node.nick", "node.name"]).into(),
                    default: chosen.is_some() && chosen == text("node.name"),
                    percent,
                    muted,
                });
            } else if class == "Stream/Output/Audio" || class == "Stream/Input/Audio" {
                // Указатели уровня — в том числе волна панели — не запись.
                if yes(&props["stream.monitor"]) {
                    continue;
                }
                let name = first(&["application.name", "node.description", "node.name"]);
                let title = text("media.name").filter(|title| *title != name);
                graph.streams.push(Stream {
                    id,
                    serial,
                    name: name.into(),
                    title: title.unwrap_or_default().into(),
                    records: class == "Stream/Input/Audio",
                    fixed: yes(&props["stream.capture.sink"]),
                    percent,
                    muted,
                    target: None,
                });
            }
        }
        let Graph {
            outputs,
            inputs,
            streams,
            ..
        } = &mut graph;
        for stream in streams {
            let devices = if stream.records { &*inputs } else { &*outputs };
            stream.target = self.target(stream.id, devices);
        }
        graph
    }

    /// Что выбрано для программы. Записано бывает и `serial`, и имя узла;
    /// устройства уже нет — играет, где все.
    fn target(&self, stream: u32, devices: &[Device]) -> Option<u64> {
        let value = self.metadata.get(&(stream, "target.object".into()))?;
        let serial = number(Some(value)).or_else(|| {
            let name = value.as_str()?;
            devices.iter().find_map(|d| {
                let node = &self.all.get(&d.id)?["info"]["props"]["node.name"];
                (node == name).then_some(d.serial)
            })
        })?;
        (devices.iter().any(|d| d.serial == serial)).then_some(serial)
    }
}

/// Число; `pw-dump` иногда пишет его строкой.
fn number(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

fn yes(value: &Value) -> bool {
    value == true || value == "true"
}

fn index(profile: &Value) -> Option<u32> {
    profile["index"].as_u64()?.try_into().ok()
}

fn profiles(params: &Value) -> Vec<(u32, String)> {
    let now = index(&params["Profile"][0]);
    let list = params["EnumProfile"].as_array();
    (list.into_iter().flatten())
        .filter_map(|profile| {
            let at = index(profile)?;
            let name = profile["description"].as_str()?;
            (profile["available"] != "no" || Some(at) == now).then(|| (at, name.to_owned()))
        })
        .collect()
}

/// Проценты и «без звука». В PipeWire громкость каналов — множитель, а
/// показывают её кубический корень, как `wpctl`.
fn volume(params: &Value) -> (u32, bool) {
    let list = params["Props"].as_array();
    let props = (list.into_iter().flatten()).find(|p| p["channelVolumes"].is_array());
    let Some(props) = props else {
        return (100, false);
    };
    let channels = props["channelVolumes"].as_array();
    let loudest = (channels.into_iter().flatten())
        .filter_map(Value::as_f64)
        .fold(0.0, f64::max);
    ((loudest.cbrt() * 100.0).round() as u32, yes(&props["mute"]))
}

/// Читать новости `pw-dump`, звать `tell` на каждую перемену.
fn follow(out: impl Read, tell: &mut impl FnMut(Graph)) {
    let mut objects = Objects::default();
    let mut last = None;
    let news = serde_json::Deserializer::from_reader(BufReader::new(out));
    for list in news.into_iter::<Vec<Value>>() {
        let Ok(list) = list else { return };
        if let Missing::Metadata(id) = objects.feed(list) {
            match dump(id) {
                Some(full) => {
                    objects.metadata.clear();
                    objects.feed(full);
                }
                None => continue,
            }
        }
        let graph = objects.graph();
        if last.as_ref() != Some(&graph) {
            last = Some(graph.clone());
            tell(graph);
        }
    }
}

/// Один объект целиком.
fn dump(id: u32) -> Option<Vec<Value>> {
    let out = Command::new("pw-dump").arg(id.to_string()).output().ok()?;
    serde_json::from_slice(&out.stdout).ok()
}

/// Следить, пока не отпустят: новый граф на каждую перемену или причина,
/// почему его нет.
pub fn watch(mut tell: impl FnMut(Result<Graph, String>) + Send + 'static) -> Listener {
    fn command() -> Command {
        let mut command = listen::command("pw-dump");
        command.arg("--monitor");
        command
    }
    Listener::start("settings-sound", command, move |out| match out {
        Ok(out) => follow(out, &mut |graph| tell(Ok(graph))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            tell(Err("нет программы pw-dump".into()));
        }
        Err(_) => tell(Err("PipeWire не отвечает".into())),
    })
}

/// Поток, который выполняет просьбы: команды идут десяток миллисекунд.
pub fn worker() -> mpsc::Sender<Ask> {
    let (sender, asks) = mpsc::channel::<Ask>();
    let spawned = std::thread::Builder::new()
        .name("settings-sound-do".into())
        .spawn(move || {
            while let Ok(first) = asks.recv() {
                let waiting = std::iter::once(first).chain(asks.try_iter()).collect();
                last_volumes(waiting).iter().for_each(perform);
            }
        });
    if let Err(e) = spawned {
        tracing::warn!("звук: {e}");
    }
    sender
}

/// Ползунок тянут быстрее, чем отвечает `wpctl`: из громкостей одного узла
/// нужна только последняя.
fn last_volumes(asks: Vec<Ask>) -> Vec<Ask> {
    let mut out: Vec<Ask> = Vec::with_capacity(asks.len());
    for ask in asks {
        if let Ask::Volume(id, ..) = ask {
            out.retain(|a| !matches!(a, Ask::Volume(other, ..) if *other == id));
        }
        out.push(ask);
    }
    out
}

fn perform(ask: &Ask) {
    match ask {
        Ask::Volume(id, percent, max) => {
            let limit = format!("{:.2}", f64::from(*max) / 100.0);
            let volume = format!("{}%", percent.min(max));
            run(&["set-volume", "-l", &limit, &id.to_string(), &volume]);
        }
        Ask::Mute(id, muted) => {
            run(&["set-mute", &id.to_string(), if *muted { "1" } else { "0" }]);
        }
        Ask::Default(id) => run(&["set-default", &id.to_string()]),
        Ask::Profile(id, index) => run(&["set-profile", &id.to_string(), &index.to_string()]),
        Ask::Target(id, target) => {
            let mut command = Command::new("pw-metadata");
            match target {
                Some(serial) => {
                    let serial = serial.to_string();
                    command.args([&id.to_string(), "target.object", &serial, "Spa:Id"])
                }
                None => command.args(["-d", &id.to_string(), "target.object"]),
            };
            if let Err(e) = command.stdout(std::process::Stdio::null()).status() {
                tracing::warn!("pw-metadata: {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn node(id: u32, props: Value, volume: f64, mute: bool) -> Value {
        json!({"id": id, "type": "PipeWire:Interface:Node", "info": {"props": props, "params":
            {"Props": [{"channelVolumes": [volume, volume], "mute": mute}, {"params": []}]}}})
    }

    fn metadata(entries: Value) -> Value {
        json!({"id": 9, "type": "PipeWire:Interface:Metadata",
            "props": {"metadata.name": "default"}, "metadata": entries})
    }

    fn objects() -> Objects {
        let mut objects = Objects::default();
        let missing = objects.feed(vec![
            node(
                20,
                json!({"media.class": "Audio/Sink", "node.name": "speakers",
                "node.description": "Динамики", "object.serial": 120}),
                0.015625,
                false,
            ),
            node(
                21,
                json!({"media.class": "Audio/Sink", "node.name": "hdmi",
                "node.description": "Монитор", "object.serial": 121}),
                1.0,
                true,
            ),
            node(
                22,
                json!({"media.class": "Audio/Source/Virtual", "node.name": "mic",
                "object.serial": 122}),
                1.0,
                false,
            ),
            node(
                30,
                json!({"media.class": "Stream/Output/Audio", "media.name": "Песня",
                "application.name": "Плеер", "object.serial": 130}),
                0.125,
                false,
            ),
            node(
                31,
                json!({"media.class": "Stream/Input/Audio", "stream.monitor": true,
                "node.name": "mercurius-wave"}),
                1.0,
                false,
            ),
            node(32, json!({"media.class": "Video/Source"}), 1.0, false),
            metadata(
                json!([{"subject": 0, "key": "default.audio.sink", "value": {"name": "hdmi"}}]),
            ),
            json!({"id": 40, "type": "PipeWire:Interface:Device", "info": {
                "props": {"media.class": "Audio/Device", "device.description": "Карта"},
                "params": {"Profile": [{"index": 1}], "EnumProfile": [
                    {"index": 0, "description": "Выключено", "available": "yes"},
                    {"index": 1, "description": "Наушники", "available": "no"},
                    {"index": 2, "description": "Пустое гнездо", "available": "no"},
                    {"index": 3, "description": "Pro Audio", "available": "unknown"}]}}}),
        ]);
        assert_eq!(missing, Missing::Nothing);
        objects
    }

    #[test]
    fn dump_becomes_devices_streams_and_cards() {
        let g = objects().graph();
        let out: Vec<_> = (g.outputs.iter())
            .map(|d| (d.name.as_str(), d.percent, d.muted, d.default))
            .collect();
        assert_eq!(
            out,
            [("Динамики", 25, false, false), ("Монитор", 100, true, true)]
        );
        assert_eq!(g.inputs.len(), 1);
        assert_eq!(g.inputs[0].name, "mic", "описания нет — имя узла");
        assert_eq!(g.streams.len(), 1, "указатель уровня — не запись");
        let s = &g.streams[0];
        assert_eq!((s.name.as_str(), s.title.as_str()), ("Плеер", "Песня"));
        assert_eq!((s.percent, s.records, s.target), (50, false, None));
        let names: Vec<_> = (g.cards[0].profiles.iter()).map(|(i, _)| *i).collect();
        assert_eq!(names, [0, 1, 3], "недоступный — только если выбран");
        assert_eq!(g.cards[0].profile, Some(1));
    }

    #[test]
    fn target_is_a_serial_or_a_name_of_a_living_device() {
        let mut o = objects();
        let mut target = |value: Value| {
            o.feed(vec![metadata(
                json!([{"subject": 30, "key": "target.object", "value": value}]),
            )]);
            o.graph().streams[0].target
        };
        assert_eq!(target(json!(120)), Some(120));
        assert_eq!(target(json!("121")), Some(121));
        assert_eq!(target(json!("speakers")), Some(120));
        assert_eq!(target(json!(-1)), None);
        assert_eq!(target(json!(999)), None);
        assert_eq!(target(json!(122)), None, "вход — не для того, кто играет");
    }

    #[test]
    fn gone_objects_take_their_metadata_along() {
        let mut o = objects();
        o.feed(vec![metadata(
            json!([{"subject": 30, "key": "target.object", "value": 120}]),
        )]);
        o.feed(vec![json!({"id": 30, "info": null})]);
        assert!(o.graph().streams.is_empty());
        assert!(!o.metadata.contains_key(&(30, "target.object".into())));
        // Остальное на месте, а стёртые метаданные надо перечитать.
        assert!(o.graph().outputs[1].default);
        assert_eq!(o.feed(vec![metadata(json!([]))]), Missing::Metadata(9));
    }

    #[test]
    fn news_are_told_once_each() {
        let sink = node(
            1,
            json!({"media.class": "Audio/Sink", "node.name": "a"}),
            1.0,
            false,
        );
        let other = json!({"id": 5, "type": "PipeWire:Interface:Client"});
        let text = format!("[{sink}]\n[{other}]\n[{}]", json!({"id": 1, "info": null}));
        let mut told = Vec::new();
        follow(text.as_bytes(), &mut |g: Graph| told.push(g.outputs.len()));
        assert_eq!(told, [1, 0], "чужая новость ничего не меняет");
    }

    #[test]
    fn only_the_last_volume_of_a_node_is_sent() {
        let asks = vec![
            Ask::Volume(1, 10, 100),
            Ask::Mute(1, false),
            Ask::Volume(2, 5, 100),
            Ask::Volume(1, 20, 100),
        ];
        let left = [
            Ask::Mute(1, false),
            Ask::Volume(2, 5, 100),
            Ask::Volume(1, 20, 100),
        ];
        assert_eq!(last_volumes(asks), left);
    }
}
