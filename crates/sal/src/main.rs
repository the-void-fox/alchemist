//! sal — значения из интерфейса и память программ, из терминала.

use std::process::ExitCode;

use sal::{State, Value, Values};

const USAGE: &str = "\
sal — значения из интерфейса и память программ, на Nix

  sal get <программа> [ключ]             значение или весь файл
  sal set <программа> <ключ> <значение>  записать
  sal forget <программа> [ключ]          убрать значение; без ключа — все
  sal freeze <программа> [--indent N]    строки для configuration.nix
  sal path <программа>                   где лежит файл
  sal watch <программа>                  писать строку, когда файл меняют

  --state       память программы, а не значения из интерфейса
  -s, --string  значение — строка как есть
  --json        get печатает JSON, а не Nix
  --indent N    freeze сдвигает строки на N пробелов (0–80)

Значение — данные Nix: 13, 0.5, true, [ 1 2 ], { a = 1; }, \"текст\".
Что не разбирается как данные и не начинается со скобки или кавычки,
записывается строкой:
  sal set mercurius colors.accent '#7aa2f7'
  sal set mercurius wallpaper.art.style orrery
Ключ — путь, как в Nix: colors.accent, windows.\"org.gnome.Nautilus\".size.
";

/// Файл, с которым работаем: значения или память.
enum Target {
    Values(Values),
    State(State),
}

impl Target {
    fn all(&self) -> sal::Result<Value> {
        match self {
            Self::Values(v) => v.all(),
            Self::State(s) => s.all(),
        }
    }

    fn get(&self, key: &str) -> sal::Result<Option<Value>> {
        match self {
            Self::Values(v) => v.get(key),
            Self::State(s) => s.get(key),
        }
    }

    fn set(&self, key: &str, value: &Value) -> sal::Result<()> {
        match self {
            Self::Values(v) => v.set(key, value),
            Self::State(s) => s.set(key, value),
        }
    }

    fn forget(&self, key: Option<&str>) -> sal::Result<bool> {
        match (self, key) {
            (Self::Values(v), Some(key)) => v.forget(key),
            (Self::Values(v), None) => v.forget_all(),
            (Self::State(s), Some(key)) => s.forget(key),
            (Self::State(s), None) => s.forget_all(),
        }
    }

    fn freeze(&self) -> sal::Result<String> {
        match self {
            Self::Values(v) => v.freeze(),
            Self::State(s) => s.freeze(),
        }
    }

    fn path(&self) -> std::path::PathBuf {
        match self {
            Self::Values(v) => v.path(),
            Self::State(s) => s.path(),
        }
    }

    fn watch(&self) -> sal::Result<sal::Watch> {
        match self {
            Self::Values(v) => v.watch(),
            Self::State(s) => s.watch(),
        }
    }
}

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(code) => code,
        Err(message) => {
            eprintln!("sal: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: Vec<String>) -> Result<ExitCode, String> {
    let mut state = false;
    let mut string = false;
    let mut json = false;
    let mut indent = None;
    let mut words = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--state" => state = true,
            "-s" | "--string" => string = true,
            "--json" => json = true,
            "-h" | "--help" => {
                print!("{USAGE}");
                return Ok(ExitCode::SUCCESS);
            }
            "--indent" => {
                let value = args.next().ok_or("--indent нужно число пробелов")?;
                indent = Some(parse_indent(&value)?);
            }
            _ if arg.starts_with("--indent=") => {
                indent = Some(parse_indent(&arg["--indent=".len()..])?);
            }
            _ => words.push(arg),
        }
    }
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let (command, program, rest) = match words[..] {
        [command, program, ref rest @ ..] => (command, program, rest),
        _ => return Err(format!("нужны команда и программа\n\n{USAGE}")),
    };
    if indent.is_some() && command != "freeze" {
        return Err(format!("--indent только для freeze\n\n{USAGE}"));
    }
    let target = if state {
        Target::State(State::open(program).map_err(|e| e.to_string())?)
    } else {
        Target::Values(Values::open(program).map_err(|e| e.to_string())?)
    };
    let fail = |e: sal::Error| e.to_string();
    let show = |value: &Value| -> Result<String, String> {
        if json {
            Ok(value.to_string())
        } else {
            sal::to_nix(value).map_err(fail)
        }
    };
    match (command, rest) {
        ("get", []) => println!("{}", show(&target.all().map_err(fail)?)?),
        ("get", [key]) => match target.get(key).map_err(fail)? {
            Some(value) => println!("{}", show(&value)?),
            None => {
                eprintln!("sal: «{key}» не задано");
                return Ok(ExitCode::FAILURE);
            }
        },
        ("set", [key, text]) => {
            // Скобка или кавычка в начале — это точно Nix, и опечатка в нём
            // — ошибка, а не строка.
            let nix = text.trim_start().starts_with(['[', '{', '(', '"', '\'']);
            let value = match sal::from_nix(text) {
                _ if string => Value::String(text.to_string()),
                Ok(value) => value,
                Err(e) if nix => {
                    return Err(format!("значение, знак {}: {}", e.column, e.message));
                }
                Err(_) => Value::String(text.to_string()),
            };
            target.set(key, &value).map_err(fail)?;
        }
        ("forget", []) => {
            target.forget(None).map_err(fail)?;
        }
        ("forget", [key]) => {
            target.forget(Some(key)).map_err(fail)?;
        }
        ("freeze", []) => {
            let text = target.freeze().map_err(fail)?;
            print!("{}", sal::indent(&text, indent.unwrap_or(0)));
        }
        ("path", []) => println!("{}", target.path().display()),
        ("watch", []) => {
            let watch = target.watch().map_err(fail)?;
            loop {
                watch.wait(None).map_err(|e| e.to_string())?;
                println!("изменилось: {}", target.path().display());
            }
        }
        _ => return Err(format!("не понял: {}\n\n{USAGE}", words.join(" "))),
    }
    Ok(ExitCode::SUCCESS)
}

/// Число пробелов для `--indent`: от 0 до 80.
fn parse_indent(text: &str) -> Result<usize, String> {
    let spaces: usize = text
        .parse()
        .map_err(|_| format!("--indent: нужно число пробелов, а не «{text}»"))?;
    if spaces > 80 {
        return Err(format!("--indent: не больше 80 пробелов, дано {spaces}"));
    }
    Ok(spaces)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_indent() {
        assert_eq!(parse_indent("0"), Ok(0));
        assert_eq!(parse_indent("80"), Ok(80));
        assert!(parse_indent("81").unwrap_err().contains("80"));
        assert!(parse_indent("-1").unwrap_err().contains("«-1»"));
        assert!(parse_indent("два").unwrap_err().contains("«два»"));
        assert!(parse_indent("").is_err());
    }
}
