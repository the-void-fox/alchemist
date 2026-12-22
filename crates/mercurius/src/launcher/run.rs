//! Команды: `>` и команда — выполнить её (`sh -c`) или в терминале. Без
//! `>` — если первое слово строки и есть программа из `PATH`, предложить
//! запустить её (ниже программ из .desktop). Имена из `PATH` дополняются
//! по Tab.

use std::{collections::BTreeSet, time::Instant};

use super::{
    Provider,
    item::{Action, Icon, Item, score},
};

/// Знак команды — приглашение оболочки, как в строке ввода.
const SIGN: &str = "❯";

pub struct Run {
    prefix: String,
    /// Имена программ из `PATH` и когда их собрали.
    programs: BTreeSet<String>,
    scanned: Option<Instant>,
}

impl Run {
    pub fn new(prefix: &str) -> Self {
        Self {
            prefix: prefix.into(),
            programs: BTreeSet::new(),
            scanned: None,
        }
    }
}

impl Provider for Run {
    fn name(&self) -> &'static str {
        "run"
    }

    fn prefix(&self) -> Option<&str> {
        Some(&self.prefix)
    }

    fn refresh(&mut self) {
        // PATH меняется редко: раз в минуту хватит.
        if self.scanned.is_some_and(|t| t.elapsed().as_secs() < 60) {
            return;
        }
        self.programs.clear();
        if let Some(path) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&path) {
                let Ok(read) = std::fs::read_dir(dir) else {
                    continue;
                };
                for entry in read.flatten() {
                    if let Some(name) = entry.file_name().to_str()
                        && !name.starts_with('.')
                    {
                        self.programs.insert(name.to_string());
                    }
                }
            }
        }
        self.scanned = Some(Instant::now());
    }

    fn query(&mut self, query: &str, exclusive: bool, out: &mut Vec<Item>) {
        let command = query.trim();
        let first = command.split_whitespace().next().unwrap_or("");
        if !exclusive {
            if !first.is_empty() && self.programs.contains(first) {
                out.push(
                    Item::new(command, "команда", shell(command, false))
                        .subtitle("Выполнить команду")
                        .icon(Icon::Glyph(SIGN.into()))
                        .score(0.35)
                        .key(format!("run:{command}")),
                );
            }
            return;
        }
        if command.is_empty() {
            out.push(
                Item::new(
                    "Введите команду",
                    "команда",
                    Action::Query(self.prefix.clone()),
                )
                .subtitle("Enter — выполнить, Shift+Enter — в терминале")
                .icon(Icon::Glyph(SIGN.into())),
            );
            return;
        }
        out.push(
            Item::new(command, "команда", shell(command, false))
                .subtitle("Выполнить")
                .icon(Icon::Glyph(SIGN.into()))
                .score(2.0)
                .key(format!("run:{command}")),
        );
        out.push(
            Item::new(command, "терминал", shell(command, true))
                .subtitle("Выполнить в терминале")
                .icon(Icon::Glyph(SIGN.into()))
                .score(1.9)
                .key(format!("run-term:{command}")),
        );
        // Пока набрано одно слово — подсказать программы из PATH.
        if !command.contains(' ') {
            let mut found: Vec<(f64, &String)> = self
                .programs
                .iter()
                .filter(|p| p.as_str() != command)
                .map(|p| (score(command, p), p))
                .filter(|(s, _)| *s >= 0.6)
                .collect();
            found.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.len().cmp(&b.1.len())));
            for (s, program) in found.into_iter().take(8) {
                out.push(
                    Item::new(program.as_str(), "команда", shell(program, false))
                        .icon(Icon::Glyph(SIGN.into()))
                        .score(s)
                        .complete(format!("{}{program} ", self.prefix)),
                );
            }
        }
    }
}

fn shell(command: &str, terminal: bool) -> Action {
    Action::Shell {
        command: command.into(),
        terminal,
    }
}
