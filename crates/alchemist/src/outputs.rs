//! `[outputs]`: где мониторы стоят и как их узнать. Режим меняет сама
//! видеокарта — в `backend/udev.rs`, а настройкам о них рассказывает
//! `output_states.rs`.

use std::collections::BTreeMap;

use smithay::{
    output::{Mode, Output, Scale},
    utils::Transform,
};

use crate::config::{ModeSpec, OutputConfig, Turn};

pub fn spec(mode: Mode) -> ModeSpec {
    ModeSpec {
        width: mode.size.w.clamp(0, u16::MAX.into()) as u16,
        height: mode.size.h.clamp(0, u16::MAX.into()) as u16,
        refresh: Some(mode.refresh),
    }
}

pub fn scale(scale: f64) -> Scale {
    if scale.fract() == 0.0 {
        Scale::Integer(scale as i32)
    } else {
        Scale::Fractional(scale)
    }
}

pub fn transform(turn: Turn) -> Transform {
    match turn {
        Turn::Normal => Transform::Normal,
        Turn::Quarter => Transform::_90,
        Turn::Half => Transform::_180,
        Turn::ThreeQuarters => Transform::_270,
        Turn::Flipped => Transform::Flipped,
        Turn::FlippedQuarter => Transform::Flipped90,
        Turn::FlippedHalf => Transform::Flipped180,
        Turn::FlippedThreeQuarters => Transform::Flipped270,
    }
}

/// Кто этот монитор, из EDID: код производителя (`DEL`) и модель.
pub fn identity(edid: &[u8]) -> Option<(String, String)> {
    const MAGIC: [u8; 8] = [0, 255, 255, 255, 255, 255, 255, 0];
    if edid.len() < 128 || edid[..8] != MAGIC {
        return None;
    }
    // Три буквы по пять бит, A — единица.
    let packed = u16::from_be_bytes([edid[8], edid[9]]);
    let make: String = [10, 5, 0]
        .into_iter()
        .map(|shift| char::from(b'@' + (packed >> shift & 31) as u8))
        .collect();
    let named = (0..4)
        .map(|i| &edid[54 + 18 * i..][..18])
        .find(|block| block[..4] == [0, 0, 0, 0xFC])
        .map(|block| {
            // Точка разделяла бы ключи Соли, остальное — мусор.
            let text = block[5..].iter().take_while(|b| **b != b'\n').map(|b| {
                let c = char::from(*b);
                if c.is_ascii_alphanumeric() || "-_+()/".contains(c) {
                    c
                } else {
                    ' '
                }
            });
            let text: String = text.collect();
            text.split_whitespace().collect::<Vec<_>>().join(" ")
        })
        .filter(|name| !name.is_empty());
    // Без имени — номер модели: он есть всегда.
    let model =
        named.unwrap_or_else(|| format!("{:04X}", u16::from_le_bytes([edid[10], edid[11]])));
    Some((make, model))
}

/// `DEL U2720Q`: производитель и модель, как их пишут в `[outputs]`.
pub fn model(output: &Output) -> String {
    let physical = output.physical_properties();
    joined(&physical.make, &physical.model)
}

pub fn joined(make: &str, model: &str) -> String {
    format!("{make} {model}").trim().to_owned()
}

/// Под каким именем монитор записан: разъём главнее модели — по нему
/// различают два одинаковых.
pub fn key<'a>(config: &BTreeMap<String, OutputConfig>, name: &'a str, model: &'a str) -> &'a str {
    if !config.contains_key(name) && config.contains_key(model) {
        model
    } else {
        name
    }
}

pub fn config_for(
    config: &BTreeMap<String, OutputConfig>,
    name: &str,
    model: &str,
) -> OutputConfig {
    let key = key(config, name, model);
    config.get(key).cloned().unwrap_or_default()
}

/// Кому гореть. `(выключен ли в конфиге, горит ли сейчас)` → горит ли.
/// Выключены все — один остаётся: без него ничего не поправить.
pub fn lit(outputs: &[(bool, bool)]) -> Vec<bool> {
    let mut lit: Vec<bool> = outputs.iter().map(|(enabled, _)| *enabled).collect();
    if !lit.contains(&true) && !lit.is_empty() {
        let keep = outputs.iter().position(|(_, on)| *on).unwrap_or(0);
        lit[keep] = true;
    }
    lit
}

/// Точка или размер в логических пикселях.
type Pair = (i32, i32);

/// Монитор, которому ищут место.
#[derive(Clone, Copy, Debug)]
pub struct Placed {
    /// Размер в логических пикселях.
    pub size: Pair,
    /// Место из конфига.
    pub at: Option<Pair>,
}

/// Левые верхние углы, в том же порядке. Без места в конфиге монитор
/// встаёт в начало координат, если оно свободно, иначе — справа от всех.
pub fn place(outputs: &[Placed]) -> Vec<Pair> {
    let mut taken: Vec<(Pair, Pair)> = (outputs.iter())
        .filter_map(|o| Some((o.at?, o.size)))
        .collect();
    let overlaps = |size: Pair, taken: &[(Pair, Pair)]| {
        (taken.iter())
            .any(|(at, of)| at.0 < size.0 && at.0 + of.0 > 0 && at.1 < size.1 && at.1 + of.1 > 0)
    };
    (outputs.iter())
        .map(|o| {
            o.at.unwrap_or_else(|| {
                let at = if overlaps(o.size, &taken) {
                    let right = taken.iter().map(|(at, size)| at.0 + size.0).max();
                    (right.unwrap_or(0), 0)
                } else {
                    (0, 0)
                };
                taken.push((at, o.size));
                at
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: (i32, i32) = (1920, 1080);

    fn placed(at: Option<(i32, i32)>) -> Placed {
        Placed { size: FULL, at }
    }

    #[test]
    fn free_outputs_stand_in_a_row() {
        let two = [placed(None), placed(None)];
        assert_eq!(place(&two), [(0, 0), (1920, 0)]);
        assert!(place(&[]).is_empty());
    }

    #[test]
    fn origin_is_taken_only_when_free() {
        // Слева от начала координат — не мешает.
        let left = [placed(Some((-1920, 0))), placed(None)];
        assert_eq!(place(&left), [(-1920, 0), (0, 0)]);
        // Порядок мониторов ничего не меняет.
        let right = [placed(None), placed(Some((1920, 0)))];
        assert_eq!(place(&right), [(0, 0), (1920, 0)]);
        let busy = [placed(None), placed(Some((100, 50)))];
        assert_eq!(place(&busy), [(2020, 0), (100, 50)]);
    }

    #[test]
    fn edid_names_the_monitor() {
        let mut edid = [0u8; 128];
        edid[1..7].fill(255);
        // D, E, L.
        let packed: u16 = 4 << 10 | 5 << 5 | 12;
        edid[8..10].copy_from_slice(&packed.to_be_bytes());
        edid[10..12].copy_from_slice(&0x41D0u16.to_le_bytes());
        assert_eq!(identity(&edid), Some(("DEL".into(), "41D0".into())));
        edid[72..77].copy_from_slice(&[0, 0, 0, 0xFC, 0]);
        edid[77..90].copy_from_slice(b"U2720Q v1.5\n ");
        let (make, model) = identity(&edid).unwrap();
        assert_eq!(joined(&make, &model), "DEL U2720Q v1 5");
        assert_eq!(identity(&edid[..100]), None);
        assert_eq!(identity(&[7; 128]), None);
    }

    #[test]
    fn connector_beats_model() {
        let config = |keys: &[&str]| -> BTreeMap<String, OutputConfig> {
            (keys.iter().zip(2..))
                .map(|(key, scale)| {
                    let config = OutputConfig {
                        scale: f64::from(scale),
                        ..Default::default()
                    };
                    (key.to_string(), config)
                })
                .collect()
        };
        let scale = |keys: &[&str]| config_for(&config(keys), "DP-1", "DEL U2720Q").scale;
        assert_eq!(scale(&["DEL U2720Q"]), 2.0);
        assert_eq!(scale(&["DEL U2720Q", "DP-1"]), 3.0);
        assert_eq!(scale(&["DP-2"]), 1.0);
        assert_eq!(key(&config(&[]), "DP-1", "DEL U2720Q"), "DP-1");
    }

    #[test]
    fn last_monitor_stays_lit() {
        assert_eq!(lit(&[(true, true), (false, true)]), [true, false]);
        assert_eq!(lit(&[(false, false), (false, true)]), [false, true]);
        assert_eq!(lit(&[(false, false), (false, false)]), [true, false]);
        assert!(lit(&[]).is_empty());
    }

    #[test]
    fn mode_is_written_as_in_config() {
        let mode = Mode {
            size: (2560, 1440).into(),
            refresh: 239_970,
        };
        let text = spec(mode).to_string();
        assert_eq!(text, "2560x1440@239.97");
        assert_eq!(text.parse::<ModeSpec>().unwrap(), spec(mode));
    }
}
