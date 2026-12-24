//! Окно пароля: общее у `askpass` и `polkit`. Кто просит, ромбы вместо
//! знаков, подсказка о раскладке. Что делать с набранным, решает программа.

use anyhow::Result;
use mercurius::{
    layout::{Align, Group},
    shell::{LayerSpec, Shell, Spec, SurfaceId},
    text::TextStyle,
    ui::Ui,
    widget::{Key, KeyName, Response},
    widgets::{Button, Label},
};

use crate::secret::Secret;

const WIDTH: u32 = 420;
const HEIGHT: u32 = 246;
/// Между частями окна.
const GAP: f64 = 14.0;
/// Больше ромбов не показываем: длину пароля знать незачем.
const DOTS: usize = 24;
/// Знаков в строке просьбы и под ней. С запасом: что не влезло в ширину,
/// подпись молча обрежет, а здесь важно каждое слово.
const REASON: usize = 36;
const DETAIL: usize = 47;

/// Что ответил человек.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// Ещё набирает.
    Typing,
    Ready,
    Cancel,
}

pub struct Prompt {
    /// Зачем пароль, строками: длинная просьба — на двух.
    reason: Vec<String>,
    /// Мельче под ней: чей пароль, что именно разрешают.
    detail: Vec<String>,
    /// Почему спрашивают снова.
    note: String,
    /// Проверяется: набирать пока нечего.
    busy: bool,
    pub secret: Secret,
    surface: Option<SurfaceId>,
}

impl Prompt {
    pub fn new(reason: &str, detail: &[&str]) -> Self {
        Self {
            reason: wrap(reason, REASON, 3),
            detail: (detail.iter())
                .flat_map(|line| wrap(line, DETAIL, 2))
                .collect(),
            note: String::new(),
            busy: false,
            secret: Secret::new(),
            surface: None,
        }
    }

    /// Показать. `name` — имя поверхности для композитора.
    pub fn open(&mut self, shell: &mut Shell, name: &str) -> Result<()> {
        let ui = self.build(shell);
        // Лишние строки — выше окно, иначе кнопки не поместились бы.
        let lines = self.reason.len().saturating_sub(1) + self.detail.len();
        let gap = if self.detail.is_empty() { 0.0 } else { GAP };
        let height =
            HEIGHT + gap as u32 + (lines as f32 * shell.theme().font.size * 1.7).ceil() as u32;
        let spec = LayerSpec::popup(name, WIDTH, height);
        let id = shell.open(Spec::Layer(spec), ui)?;
        self.surface = Some(id);
        let motion = shell.theme().motion("askpass", "open", "askpass");
        let now = shell.now();
        if let Some(ui) = shell.ui(id) {
            ui.appear("askpass", None, 8.0, &motion, now);
        }
        self.show(shell);
        Ok(())
    }

    #[cfg(feature = "polkit")]
    pub fn close(&mut self, shell: &mut Shell) {
        self.secret.clear();
        if let Some(id) = self.surface.take() {
            shell.close(id);
        }
    }

    fn build(&self, shell: &Shell) -> Ui {
        let plate = Group::column().gap(GAP).padding(24.0).card().outline();
        let mut ui = Ui::new(shell.theme().clone(), "Пароль")
            .transparent()
            .root(plate);
        ui.group(Group::row().gap(12.0).align(Align::Center), |ui| {
            ui.push(Label::new("sign", "🜔").style(TextStyle::SYMBOL.scale(1.4)));
            ui.group(Group::column().shrinkable().gap(2.0), |ui| {
                for (i, line) in self.reason.iter().enumerate() {
                    let id = format!("reason:{i}");
                    ui.push(Label::new(&id, line).strong().shrink());
                }
            });
        });
        if !self.detail.is_empty() {
            ui.group(Group::column().shrinkable().gap(2.0), |ui| {
                for (i, line) in self.detail.iter().enumerate() {
                    let label = Label::new(&format!("detail:{i}"), line);
                    ui.push(label.muted().shrink());
                }
            });
        }
        ui.push(Label::new("dots", "").style(TextStyle::SYMBOL).reserve("◆"));
        ui.separator();
        ui.push(
            Label::new("hint", "")
                .style(TextStyle::LABEL)
                .faint()
                .reserve("caps lock"),
        );
        ui.spacer();
        ui.group(Group::row().gap(12.0), |ui| {
            ui.spacer();
            ui.push(Button::new("cancel", "Отмена"))
                .push(Button::new("ok", "Применить"));
        });
        ui
    }

    /// Ромбы и подсказка: раскладка — чтобы не гадать, почему не подходит.
    pub fn show(&self, shell: &mut Shell) {
        let mut hint = Vec::new();
        if self.busy {
            hint.push("проверяю".to_owned());
        } else {
            if shell.caps_lock() {
                hint.push("caps lock".to_owned());
            }
            if shell.keyboard_layouts() > 1 {
                hint.extend(shell.keyboard_layout().map(str::to_lowercase));
            }
            if self.secret.is_empty() {
                hint.push(if self.note.is_empty() {
                    "введите пароль".into()
                } else {
                    self.note.clone()
                });
            }
        }
        let dots = vec!["◆"; self.secret.chars().min(DOTS)].join(" ");
        let Some(ui) = self.surface.and_then(|id| shell.ui(id)) else {
            return;
        };
        if let Some(label) = ui.get_mut::<Label>("dots") {
            label.set_text(dots);
        }
        if let Some(label) = ui.get_mut::<Label>("hint") {
            label.set_text(hint.join(" · "));
        }
    }

    /// Отдали на проверку или, если `false`, ждём пароль снова.
    #[cfg(feature = "polkit")]
    pub fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
    }

    #[cfg(feature = "polkit")]
    pub fn set_note(&mut self, note: &str) {
        self.note = cut(note, REASON);
    }

    pub fn response(&self, id: &str, response: &Response) -> Answer {
        match (id, response) {
            ("ok", Response::Clicked) => self.ready(),
            ("cancel", Response::Clicked) => Answer::Cancel,
            _ => Answer::Typing,
        }
    }

    pub fn key(&mut self, shell: &mut Shell, key: &Key) -> Answer {
        let answer = self.typed(key);
        self.show(shell);
        answer
    }

    fn typed(&mut self, key: &Key) -> Answer {
        match key.name {
            KeyName::Escape => return Answer::Cancel,
            KeyName::Enter => return self.ready(),
            // Набранное во время проверки ушло бы в никуда.
            _ if self.busy => {}
            KeyName::Backspace if key.mods.ctrl => self.secret.clear(),
            KeyName::Backspace => {
                self.secret.pop();
            }
            _ => {
                if let Some(text) = key.typed() {
                    self.secret.push_str(text);
                }
            }
        }
        Answer::Typing
    }

    fn ready(&self) -> Answer {
        if self.busy || self.secret.is_empty() {
            Answer::Typing
        } else {
            Answer::Ready
        }
    }
}

/// Одной строкой, не длиннее `max` знаков.
#[cfg(any(test, feature = "polkit"))]
fn cut(text: &str, max: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= max {
        return text;
    }
    let start: String = text.chars().take(max - 1).collect();
    format!("{}…", start.trim_end())
}

/// По словам на `lines` строк, слово длиннее строки — по знакам; не влезло
/// всё — последняя с «…».
fn wrap(text: &str, max: usize, lines: usize) -> Vec<String> {
    let mut out = vec![String::new()];
    for word in text.split_whitespace() {
        let last = out.last().map_or(0, |line| line.chars().count());
        if last > 0 && last + 1 + word.chars().count() > max {
            out.push(String::new());
        }
        for (i, c) in word.chars().enumerate() {
            let Some(line) = out.last_mut() else { continue };
            if i == 0 && !line.is_empty() {
                line.push(' ');
            }
            if line.chars().count() < max {
                line.push(c);
            } else {
                out.push(c.into());
            }
        }
    }
    if out.len() > lines {
        out.truncate(lines);
        if let Some(line) = out.last_mut() {
            if line.chars().count() >= max {
                line.pop();
            }
            line.push('…');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_is_wrapped_and_then_cut() {
        assert_eq!(
            cut("Применить  новую\nсистему", 48),
            "Применить новую систему"
        );
        assert_eq!(cut(&"я".repeat(200), 48).chars().count(), 48);
        assert_eq!(wrap("раз два три", 7, 2), ["раз два", "три"]);
        assert_eq!(wrap("раз два три четыре", 7, 2), ["раз два", "три…"]);
        assert_eq!(wrap("", 7, 2), [""]);
        assert_eq!(wrap("абвгд", 2, 2), ["аб", "в…"]);
        // Ни одно слово не пропадает молча.
        let long = "org.freedesktop.udisks2.filesystem-mount-system";
        assert_eq!(wrap(long, 44, 2).concat(), long);
    }

    #[test]
    fn keys_type_erase_and_answer() {
        let mut p = Prompt::new("Зачем", &[]);
        let key = |name| Key::new(name);
        assert_eq!(p.typed(&key(KeyName::Enter)), Answer::Typing, "пусто");
        p.secret.push_str("аб");
        p.typed(&key(KeyName::Backspace));
        assert_eq!(p.secret.chars(), 1);
        assert_eq!(p.typed(&key(KeyName::Enter)), Answer::Ready);
        p.busy = true;
        p.typed(&key(KeyName::Backspace));
        assert_eq!(p.secret.chars(), 1, "пока проверяют — не меняется");
        assert_eq!(p.typed(&key(KeyName::Enter)), Answer::Typing);
        assert_eq!(p.typed(&key(KeyName::Escape)), Answer::Cancel);
    }
}
