//! Выходы и входы PipeWire через `wpctl`: список с громкостью каждого —
//! `wpctl status`, одной командой, — и что с ними сделать. Команда идёт
//! десяток миллисекунд: звать не из потока рисования.

use std::process::Command;

use super::run;

/// Выход или вход.
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    /// Номер узла PipeWire: по нему и громкость, и выбор.
    pub id: u32,
    pub name: String,
    /// Выбран по умолчанию.
    pub default: bool,
    /// Может быть и больше 100.
    pub percent: u32,
    pub muted: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Devices {
    pub outputs: Vec<Device>,
    pub inputs: Vec<Device>,
}

/// Что есть сейчас. `wpctl` нет или он не ответил — пусто.
pub fn devices() -> Devices {
    match Command::new("wpctl").arg("status").output() {
        Ok(out) if out.status.success() => parse_status(&String::from_utf8_lossy(&out.stdout)),
        Ok(out) => {
            let error = String::from_utf8_lossy(&out.stderr);
            tracing::warn!("wpctl status: {}", error.trim());
            Devices::default()
        }
        Err(e) => {
            tracing::warn!("wpctl: {e}");
            Devices::default()
        }
    }
}

/// Громкость узла `id`, проценты, — не выше `max`.
pub fn set_volume(id: u32, percent: u32, max: u32) {
    let limit = format!("{:.2}", f64::from(max) / 100.0);
    let volume = format!("{}%", percent.min(max));
    run(&["set-volume", "-l", &limit, &id.to_string(), &volume]);
}

pub fn set_mute(id: u32, muted: bool) {
    run(&["set-mute", &id.to_string(), if muted { "1" } else { "0" }]);
}

/// Выход (или вход) `id` — по умолчанию.
pub fn set_default(id: u32) {
    run(&["set-default", &id.to_string()]);
}

/// Вывод `wpctl status`: дерево с разделами Audio, Video, Settings, в
/// Audio — Sinks и Sources. Остальное и незнакомое — мимо.
fn parse_status(text: &str) -> Devices {
    #[derive(Clone, Copy)]
    enum List {
        Outputs,
        Inputs,
    }
    let mut found = Devices::default();
    let mut audio = false;
    let mut list = None;
    for line in text.lines() {
        // Корни дерева — без отступа.
        if line.starts_with(char::is_alphabetic) {
            audio = line.trim() == "Audio";
            list = None;
            continue;
        }
        if !audio {
            continue;
        }
        let body = line
            .trim_start_matches(|c: char| c.is_whitespace() || "│├└─|`-".contains(c))
            .trim_end();
        if let Some(device) = parse_device(body) {
            match list {
                Some(List::Outputs) => found.outputs.push(device),
                Some(List::Inputs) => found.inputs.push(device),
                None => {}
            }
        } else if let Some(title) = body.strip_suffix(':') {
            list = match title {
                "Sinks" => Some(List::Outputs),
                "Sources" => Some(List::Inputs),
                _ => None,
            };
        }
    }
    found
}

/// «*   53. Динамики  [vol: 0.40 MUTED]»: звезда — по умолчанию. В имени
/// бывают и свои скобки, поэтому громкость — с конца. Без громкости (это
/// не выход и не вход) — `None`.
fn parse_device(body: &str) -> Option<Device> {
    let (default, body) = match body.strip_prefix('*') {
        Some(rest) => (true, rest.trim_start()),
        None => (false, body),
    };
    let (id, rest) = body.split_once('.')?;
    let id = id.parse().ok()?;
    let (name, volume) = rest.rsplit_once("[vol:")?;
    let volume = volume.trim().strip_suffix(']')?;
    let mut words = volume.split_whitespace();
    // Запятая — если дробь напечатана по-русски.
    let number: f64 = words.next()?.replace(',', ".").parse().ok()?;
    Some(Device {
        id,
        name: name.trim().into(),
        default,
        percent: (number * 100.0).round().max(0.0) as u32,
        muted: words.any(|w| w == "MUTED"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATUS: &str = "\
PipeWire 'pipewire-0' [1.6.0, user@host, cookie:1]
 └─ Clients:
        34. shell                               [1.6.0, user@host, pid:1]

Audio
 ├─ Devices:
 │      48. Звуковая карта                      [alsa]
 │  
 ├─ Sinks:
 │  *   61. Динамики Аналоговый стерео          [vol: 0.62]
 │     118. Монитор Digital Stereo (HDMI 5) [ABC 27] [vol: 0.40 MUTED]
 │      70. Наушники                            [vol: 1.25]
 │  
 ├─ Sources:
 │      59. Камера                              [vol: 0.76]
 │  *   60. Микрофон                            [vol: 0.58 MUTED]
 │  
 ├─ Filters:
 │      80. Фильтр                              [vol: 0.10]
 │  
 └─ Streams:
        90. Плеер                                                       
             91. output_FL       > Динамики:playback_FL\t[active]

Video
 ├─ Sources:
 │  *   95. Камера                              [vol: 1.00]
 │  
Settings
 └─ Default Configured Devices:
         0. Audio/Sink    alsa_output.example
";

    #[test]
    fn status_lists_outputs_and_inputs() {
        let d = parse_status(STATUS);
        let names: Vec<_> = d.outputs.iter().map(|d| (d.id, d.name.as_str())).collect();
        assert_eq!(
            names,
            [
                (61, "Динамики Аналоговый стерео"),
                (118, "Монитор Digital Stereo (HDMI 5) [ABC 27]"),
                (70, "Наушники"),
            ]
        );
        let levels: Vec<_> = (d.outputs.iter().chain(&d.inputs))
            .map(|d| (d.percent, d.muted, d.default))
            .collect();
        assert_eq!(
            levels,
            [
                (62, false, true),
                (40, true, false),
                (125, false, false),
                (76, false, false),
                (58, true, true),
            ]
        );
        assert_eq!(d.inputs.len(), 2, "видео и фильтры — не входы звука");
    }

    #[test]
    fn strange_status_is_not_a_device() {
        assert_eq!(parse_status(""), Devices::default());
        assert_eq!(
            parse_status("Audio\n ├─ Sinks:\n │  \n"),
            Devices::default()
        );
        let odd = "Audio\n ├─ Sinks:\n │  что-то новое\n │  *  x. Имя [vol: 0.5]\n \
                   │   7. Без громкости\n │   8. Имя [vol: много]\n │   9. Имя [vol: 0,35]\n";
        let d = parse_status(odd);
        assert_eq!(d.outputs.len(), 1);
        assert_eq!((d.outputs[0].id, d.outputs[0].percent), (9, 35));
        // Раздела Audio нет — и устройств нет.
        assert_eq!(
            parse_status("Video\n ├─ Sinks:\n │   7. Имя [vol: 0.5]\n"),
            Devices::default()
        );
    }
}
