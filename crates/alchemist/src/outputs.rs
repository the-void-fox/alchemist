//! `[outputs]`: где мониторы стоят и что о них знать настройкам. Режим
//! меняет сама видеокарта — в `backend/udev.rs`.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use smithay::output::{Mode, Output, Scale};

use crate::{backend::Backend, config::ModeSpec, state::Alchemist};

/// Монитор для раздела «Мониторы»: ответ на `"outputs"`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OutputState {
    pub name: String,
    /// Режим сейчас, той же записью, что в конфиге: `2560x1440@239.97`.
    pub mode: Option<String>,
    /// Все режимы, как их назвал монитор. Во вложенном режиме пусто.
    pub modes: Vec<String>,
    pub scale: f64,
    /// Место и размер в логических пикселях.
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    /// `[outputs.ИМЯ]` из файлов конфига, без Соли.
    pub config: Option<Value>,
}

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

impl Alchemist {
    pub fn output_states(&self) -> Vec<OutputState> {
        let files = self.config_source.load_files().ok();
        let config = |name: &str| {
            let table = files.as_ref()?.1.get("outputs")?.get(name)?;
            serde_json::to_value(table).ok()
        };
        let mut states: Vec<OutputState> = (self.space.outputs())
            .filter_map(|output| {
                let area = self.space.output_geometry(output)?;
                let name = output.name();
                Some(OutputState {
                    mode: output.current_mode().map(|mode| spec(mode).to_string()),
                    modes: self.output_modes(output),
                    scale: output.current_scale().fractional_scale(),
                    x: area.loc.x,
                    y: area.loc.y,
                    width: area.size.w,
                    height: area.size.h,
                    config: config(&name),
                    name,
                })
            })
            .collect();
        states.sort_by_key(|s| (s.x, s.y));
        states
    }

    fn output_modes(&self, output: &Output) -> Vec<String> {
        match &self.backend {
            Some(Backend::Udev(udev)) => udev.modes(output),
            _ => Vec::new(),
        }
    }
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
