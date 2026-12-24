//! Что о мониторах знать настройкам: ответ `alchemist msg outputs`.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use smithay::{output::Output, utils::Transform};

use crate::{
    backend::Backend,
    config::Turn,
    outputs::{config_for, key, model, spec},
    state::Alchemist,
};

/// Монитор для раздела «Мониторы»: ответ на `"outputs"`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OutputState {
    /// Разъём: `DP-1`.
    pub name: String,
    /// Производитель и модель из EDID; монитор не назвался — пусто.
    #[serde(default)]
    pub model: String,
    /// Под каким именем он в `[outputs]`: разъём или модель.
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub transform: Turn,
    /// Включена ли переменная частота; `None` — монитор её не умеет.
    #[serde(default)]
    pub vrr: Option<bool>,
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
    /// `[outputs.КЛЮЧ]` из файлов конфига, без Соли.
    pub config: Option<Value>,
}

fn turn(transform: Transform) -> Turn {
    match transform {
        Transform::Normal => Turn::Normal,
        Transform::_90 => Turn::Quarter,
        Transform::_180 => Turn::Half,
        Transform::_270 => Turn::ThreeQuarters,
        Transform::Flipped => Turn::Flipped,
        Transform::Flipped90 => Turn::FlippedQuarter,
        Transform::Flipped180 => Turn::FlippedHalf,
        Transform::Flipped270 => Turn::FlippedThreeQuarters,
    }
}

impl Alchemist {
    pub fn output_states(&self) -> Vec<OutputState> {
        let files = self.config_source.load_files().ok();
        let config = |key: &str| {
            let table = files.as_ref()?.1.get("outputs")?.get(key)?;
            serde_json::to_value(table).ok()
        };
        let mut states: Vec<OutputState> = (self.space.outputs())
            .filter_map(|output| {
                let area = self.space.output_geometry(output)?;
                let name = output.name();
                let model = model(output);
                let key = key(&self.outputs, &name, &model).to_owned();
                Some(OutputState {
                    enabled: true,
                    transform: turn(output.current_transform()),
                    vrr: self.output_vrr(output),
                    mode: output.current_mode().map(|mode| spec(mode).to_string()),
                    modes: self.output_modes(output),
                    scale: output.current_scale().fractional_scale(),
                    x: area.loc.x,
                    y: area.loc.y,
                    width: area.size.w,
                    height: area.size.h,
                    config: config(&key),
                    name,
                    model,
                    key,
                })
            })
            .collect();
        states.sort_by_key(|s| (s.x, s.y));
        // Выключенные — в конце: места у них нет.
        for (name, model, modes) in self.dark_outputs() {
            let key = key(&self.outputs, &name, &model).to_owned();
            let own = config_for(&self.outputs, &name, &model);
            states.push(OutputState {
                enabled: false,
                transform: own.transform,
                vrr: None,
                mode: None,
                modes,
                scale: own.scale,
                x: 0,
                y: 0,
                width: 0,
                height: 0,
                config: config(&key),
                name,
                model,
                key,
            });
        }
        states
    }

    fn output_vrr(&self, output: &Output) -> Option<bool> {
        match &self.backend {
            Some(Backend::Udev(udev)) => udev.vrr(output),
            _ => None,
        }
    }

    /// Подключённые, но выключенные: разъём, модель и режимы.
    fn dark_outputs(&self) -> Vec<(String, String, Vec<String>)> {
        match &self.backend {
            Some(Backend::Udev(udev)) => udev.dark(),
            _ => Vec::new(),
        }
    }

    fn output_modes(&self, output: &Output) -> Vec<String> {
        match &self.backend {
            Some(Backend::Udev(udev)) => udev.modes(output),
            _ => Vec::new(),
        }
    }
}
