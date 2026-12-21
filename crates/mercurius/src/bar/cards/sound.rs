//! Карточка звука: у каждого выхода и входа — выбор «по умолчанию», знак
//! (щелчок — без звука) и ползунок громкости.

use mercurius::{layout::Group, ui::Ui, widget::Response};

use super::{
    Ask, Facts, Source,
    parts::{Fact, Pick, Sign, rule},
    track::{Mood, Track},
};
use crate::{
    audio::{
        Audio,
        devices::{self, Device, Devices},
    },
    bar::Config,
};

/// Спрашивает `wpctl` в потоке карточки.
pub struct Mixer {
    /// Потолок громкости, проценты.
    pub max: u32,
}

impl Source for Mixer {
    fn read(&mut self, asks: Vec<Ask>) -> Box<dyn Facts> {
        for ask in last_volumes(asks) {
            match ask {
                Ask::Volume(id, percent) => devices::set_volume(id, percent, self.max),
                Ask::Mute(id, muted) => devices::set_mute(id, muted),
                Ask::Default(id) => devices::set_default(id),
                Ask::Profile(_) => {}
            }
        }
        Box::new(Sound(devices::devices()))
    }
}

/// Ползунок тянут быстрее, чем отвечает `wpctl`: из громкостей одного
/// устройства нужна только последняя.
fn last_volumes(asks: Vec<Ask>) -> Vec<Ask> {
    let mut out: Vec<Ask> = Vec::with_capacity(asks.len());
    for ask in asks {
        if let Ask::Volume(id, _) = ask {
            out.retain(|a| !matches!(a, Ask::Volume(other, _) if *other == id));
        }
        out.push(ask);
    }
    out
}

/// Что на карточке.
#[derive(Clone, Debug, PartialEq)]
struct Sound(Devices);

impl Sound {
    fn device(&mut self, id: u32) -> Option<&mut Device> {
        (self.0.outputs.iter_mut())
            .chain(&mut self.0.inputs)
            .find(|d| d.id == id)
    }
}

impl Facts for Sound {
    fn shape(&self) -> String {
        let row = |list: &[Device]| -> String {
            (list.iter())
                .map(|d| format!("{} {}\n", d.id, d.name))
                .collect()
        };
        format!("{}|{}", row(&self.0.outputs), row(&self.0.inputs))
    }

    fn build(&self, ui: &mut Ui, c: &Config) {
        let sides = [
            ("выход", &self.0.outputs, &c.audio.glyph_output),
            ("вход", &self.0.inputs, &c.audio.glyph_input),
        ];
        for (n, (title, list, glyph)) in sides.into_iter().enumerate() {
            if n > 0 {
                rule(ui);
            }
            let mut head = Fact::new(title, title);
            if list.is_empty() {
                head.set(title, "нет");
            }
            ui.push(head);
            for d in list {
                let id = d.id;
                ui.group(Group::column().inset(0.0, 3.0).gap(0.0), |ui| {
                    ui.push(Pick::new(&format!("pick:{id}"), &d.name).wide());
                    ui.group(Group::row().gap(4.0), |ui| {
                        let label = format!("{} — без звука", d.name);
                        ui.push(Sign::new(&format!("mute:{id}"), &label, glyph));
                        let label = format!("{} — громкость", d.name);
                        let track = format!("level:{id}");
                        ui.push(Track::new(&track, &label, c.audio.max, c.audio.step));
                    });
                });
            }
        }
    }

    fn fill(&self, ui: &mut Ui, _: &Config) -> bool {
        let mut changed = false;
        for d in self.0.outputs.iter().chain(&self.0.inputs) {
            let id = d.id;
            if let Some(pick) = ui.get_mut::<Pick>(&format!("pick:{id}")) {
                changed |= pick.set(d.default);
            }
            if let Some(sign) = ui.get_mut::<Sign>(&format!("mute:{id}")) {
                changed |= sign.set(d.muted);
            }
            if let Some(track) = ui.get_mut::<Track>(&format!("level:{id}")) {
                let mood = if d.muted { Mood::Quiet } else { Mood::Plain };
                changed |= track.set(d.percent, mood);
            }
        }
        changed
    }

    fn respond(&mut self, id: &str, response: &Response, _: &Config) -> Vec<Ask> {
        let Some((what, id)) = id.split_once(':') else {
            return Vec::new();
        };
        let Some((id, d)) = id.parse().ok().and_then(|id| Some((id, self.device(id)?))) else {
            return Vec::new();
        };
        match (what, response) {
            ("pick", Response::Clicked) if !d.default => {
                let outputs = self.0.outputs.iter().any(|d| d.id == id);
                let list = if outputs {
                    &mut self.0.outputs
                } else {
                    &mut self.0.inputs
                };
                for d in list {
                    d.default = d.id == id;
                }
                vec![Ask::Default(id)]
            }
            ("mute", Response::Clicked) => {
                d.muted = !d.muted;
                vec![Ask::Mute(id, d.muted)]
            }
            ("level", Response::Changed(percent)) => {
                let percent = percent.round() as u32;
                let louder = percent > d.percent;
                d.percent = percent;
                let mut asks = vec![Ask::Volume(id, percent)];
                // Громче — значит и звук включить, как у колеса на панели.
                if louder && d.muted {
                    d.muted = false;
                    asks.push(Ask::Mute(id, false));
                }
                asks
            }
            _ => Vec::new(),
        }
    }

    /// Стрелки сразу меняют громкость выбранного выхода.
    fn first(&self) -> Option<String> {
        let d = self.0.outputs.iter().find(|d| d.default)?;
        Some(format!("level:{}", d.id))
    }

    fn audio(&self) -> Option<Audio> {
        let d = self.0.outputs.iter().find(|d| d.default)?;
        Some(Audio {
            percent: d.percent,
            muted: d.muted,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: u32, default: bool, percent: u32, muted: bool) -> Device {
        Device {
            id,
            name: format!("Устройство {id}"),
            default,
            percent,
            muted,
        }
    }

    fn sound() -> Sound {
        Sound(Devices {
            outputs: vec![device(1, true, 60, false), device(2, false, 40, true)],
            inputs: vec![device(3, true, 80, false)],
        })
    }

    #[test]
    fn only_the_last_volume_of_a_device_is_sent() {
        let asks = vec![
            Ask::Volume(1, 10),
            Ask::Mute(1, false),
            Ask::Volume(2, 5),
            Ask::Volume(1, 20),
            Ask::Volume(1, 30),
        ];
        let left = [Ask::Mute(1, false), Ask::Volume(2, 5), Ask::Volume(1, 30)];
        assert_eq!(last_volumes(asks), left);
    }

    #[test]
    fn widgets_answer_with_asks_and_the_card_follows_at_once() {
        let c = crate::bar::tests::bar("").config;
        let mut s = sound();
        assert_eq!(s.first().as_deref(), Some("level:1"));
        // Выбор — среди своих: вход по умолчанию не меняется.
        let asks = s.respond("pick:2", &Response::Clicked, &c);
        assert_eq!(asks, [Ask::Default(2)]);
        assert!(!s.0.outputs[0].default && s.0.outputs[1].default && s.0.inputs[0].default);
        assert!(s.respond("pick:2", &Response::Clicked, &c).is_empty());
        // Громче — со звуком; тише — звук как был.
        let asks = s.respond("level:2", &Response::Changed(35.0), &c);
        assert_eq!(asks, [Ask::Volume(2, 35)]);
        let asks = s.respond("level:2", &Response::Changed(50.0), &c);
        assert_eq!(asks, [Ask::Volume(2, 50), Ask::Mute(2, false)]);
        let asks = s.respond("mute:2", &Response::Clicked, &c);
        assert_eq!(asks, [Ask::Mute(2, true)]);
        // На панели — громкость нового выхода.
        let shown = s.audio().map(|a| (a.percent, a.muted));
        assert_eq!(shown, Some((50, true)));
        assert!(s.respond("level:9", &Response::Changed(1.0), &c).is_empty());
        assert!(s.respond("", &Response::ThemeChanged, &c).is_empty());
    }

    #[test]
    fn shape_changes_with_devices_not_with_volumes() {
        let (a, mut b) = (sound(), sound());
        b.0.outputs[0].percent = 5;
        b.0.outputs[0].default = false;
        assert_eq!(a.shape(), b.shape());
        // То же устройство среди входов — другая карточка.
        let moved = b.0.outputs.pop().unwrap();
        b.0.inputs.insert(0, moved);
        assert_ne!(a.shape(), b.shape());
    }
}
