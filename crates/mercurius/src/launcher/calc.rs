//! Калькулятор: выражение в строке — ответ первой строкой, Enter копирует.
//!
//! Свой разбор, без сети и без чужих библиотек: `+ - * / ^`, скобки,
//! `%` (процент после числа, остаток между числами), `!` (факториал),
//! функции (sqrt, sin, ln, log, round…), константы (pi, e, tau), числа
//! `0x`, `0b`, `1e3` и с запятой (`2,5`). Между числом и скобкой или
//! функцией умножение можно не писать: `2pi`, `3(1+2)`.

use super::{
    Provider,
    item::{Action, Icon, Item},
};

pub struct Calc;

impl Provider for Calc {
    fn name(&self) -> &'static str {
        "calc"
    }

    fn query(&mut self, query: &str, exclusive: bool, out: &mut Vec<Item>) {
        let text = query.trim();
        if text.is_empty() {
            if exclusive {
                out.push(
                    Item::new("Введите выражение", "вычисление", Action::Query("=".into()))
                        .subtitle("2^10, sqrt(2), 15% * 80, 0xff + 1, 7!")
                        .icon(Icon::Glyph("🜔".into())),
                );
            }
            return;
        }
        // Без префикса — только то, что похоже на вычисление: есть цифра или
        // константа и есть действие. Иначе «e» станет числом Эйлера.
        if !exclusive && !looks_like_math(text) {
            return;
        }
        match eval(text) {
            Ok(value) => {
                let shown = format(value);
                let mut item = Item::new(
                    format!("= {shown}"),
                    "вычисление",
                    Action::Copy(shown.clone()),
                )
                .subtitle(format!("{text}  ·  Enter — скопировать"))
                .icon(Icon::Glyph("🜔".into()))
                .score(if exclusive { 2.0 } else { 1.5 })
                .complete(format!("={shown}"));
                if value.fract() == 0.0 && value.abs() < 9.0e15 && value.abs() >= 16.0 {
                    let n = value as i64;
                    let sign = if n < 0 { "-" } else { "" };
                    item = item.subtitle(format!(
                        "{text}  ·  {sign}0x{:x}  ·  {sign}0b{:b}",
                        n.unsigned_abs(),
                        n.unsigned_abs()
                    ));
                }
                out.push(item);
            }
            Err(e) if exclusive => out.push(
                Item::new("…", "вычисление", Action::Query(format!("={text}")))
                    .subtitle(e)
                    .icon(Icon::Glyph("🜔".into())),
            ),
            Err(_) => {}
        }
    }
}

/// Похоже ли на выражение, а не на название программы.
fn looks_like_math(text: &str) -> bool {
    let has_digit = text.chars().any(|c| c.is_ascii_digit());
    let has_op = text.chars().any(|c| "+-*/^%!()×÷−√".contains(c));
    let lower = text.to_lowercase();
    let has_func = FUNCS
        .iter()
        .any(|(name, _)| lower.contains(&format!("{name}(")));
    (has_digit && (has_op || has_func)) || (has_func && lower.ends_with(')'))
}

/// Число — коротко: без лишних нулей, до 12 значащих цифр, большие и
/// крошечные — с порядком.
pub fn format(value: f64) -> String {
    if value.is_nan() {
        return "не число".into();
    }
    if value.is_infinite() {
        return if value > 0.0 {
            "∞".into()
        } else {
            "−∞".into()
        };
    }
    if value == 0.0 {
        return "0".into();
    }
    let abs = value.abs();
    if !(1e-6..1e15).contains(&abs) {
        let s = format!("{value:.10e}");
        let (mantissa, exp) = s.split_once('e').unwrap_or((&s, "0"));
        let mantissa = mantissa.trim_end_matches('0').trim_end_matches('.');
        return format!("{mantissa}e{exp}");
    }
    let digits = 12 - (abs.log10().floor() as i32 + 1).max(0);
    let s = format!("{value:.*}", digits.clamp(0, 12) as usize);
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

type Func = fn(&[f64]) -> Result<f64, String>;

const FUNCS: &[(&str, Func)] = &[
    ("sqrt", |a| one(a).map(f64::sqrt)),
    ("cbrt", |a| one(a).map(f64::cbrt)),
    ("abs", |a| one(a).map(f64::abs)),
    ("sin", |a| one(a).map(f64::sin)),
    ("cos", |a| one(a).map(f64::cos)),
    ("tan", |a| one(a).map(f64::tan)),
    ("asin", |a| one(a).map(f64::asin)),
    ("acos", |a| one(a).map(f64::acos)),
    ("atan", |a| one(a).map(f64::atan)),
    ("sinh", |a| one(a).map(f64::sinh)),
    ("cosh", |a| one(a).map(f64::cosh)),
    ("tanh", |a| one(a).map(f64::tanh)),
    ("ln", |a| one(a).map(f64::ln)),
    ("log", |a| match a {
        [x] => Ok(x.log10()),
        [x, base] => Ok(x.log(*base)),
        _ => Err("log(x) или log(x, основание)".into()),
    }),
    ("log2", |a| one(a).map(f64::log2)),
    ("exp", |a| one(a).map(f64::exp)),
    ("floor", |a| one(a).map(f64::floor)),
    ("ceil", |a| one(a).map(f64::ceil)),
    ("round", |a| match a {
        [x] => Ok(x.round()),
        [x, n] => {
            let k = 10f64.powi(*n as i32);
            Ok((x * k).round() / k)
        }
        _ => Err("round(x) или round(x, знаков)".into()),
    }),
    ("min", |a| {
        a.iter()
            .copied()
            .reduce(f64::min)
            .ok_or_else(|| "min() без чисел".into())
    }),
    ("max", |a| {
        a.iter()
            .copied()
            .reduce(f64::max)
            .ok_or_else(|| "max() без чисел".into())
    }),
    ("deg", |a| one(a).map(f64::to_degrees)),
    ("rad", |a| one(a).map(f64::to_radians)),
];

fn one(args: &[f64]) -> Result<f64, String> {
    match args {
        [x] => Ok(*x),
        _ => Err("функции нужно одно число".into()),
    }
}

/// Посчитать выражение.
pub fn eval(text: &str) -> Result<f64, String> {
    let tokens = lex(text)?;
    let mut p = Parser { tokens, at: 0 };
    let value = p.expr()?;
    if p.at < p.tokens.len() {
        return Err(format!("лишнее: {:?}", p.tokens[p.at]));
    }
    Ok(value)
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Num(f64),
    Name(String),
    Op(char),
    Open,
    Close,
    Comma,
}

fn lex(text: &str) -> Result<Vec<Token>, String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            ' ' | '\t' | '_' => i += 1,
            '0' if matches!(chars.get(i + 1), Some('x' | 'X' | 'b' | 'B')) => {
                let radix = if matches!(chars[i + 1], 'x' | 'X') {
                    16
                } else {
                    2
                };
                let start = i + 2;
                let mut end = start;
                while end < chars.len() && chars[end].is_digit(radix) {
                    end += 1;
                }
                let digits: String = chars[start..end].iter().collect();
                let n = i64::from_str_radix(&digits, radix)
                    .map_err(|_| format!("«{text}» — не число"))?;
                out.push(Token::Num(n as f64));
                i = end;
            }
            c if c.is_ascii_digit() || c == '.' || (c == ',' && digit_at(&chars, i + 1)) => {
                let mut s = String::new();
                while i < chars.len() {
                    let c = chars[i];
                    if c.is_ascii_digit() {
                        s.push(c);
                    } else if (c == '.' || c == ',') && digit_at(&chars, i + 1) && !s.contains('.')
                    {
                        // Десятичная запятая; запятая между аргументами функции
                        // идёт с пробелом или без цифры следом.
                        s.push('.');
                    } else if (c == 'e' || c == 'E')
                        && (digit_at(&chars, i + 1)
                            || (matches!(chars.get(i + 1), Some('-' | '+'))
                                && digit_at(&chars, i + 2)))
                    {
                        s.push('e');
                        i += 1;
                        s.push(chars[i]);
                    } else {
                        break;
                    }
                    i += 1;
                }
                out.push(Token::Num(
                    s.parse().map_err(|_| format!("«{s}» — не число"))?,
                ));
            }
            c if c.is_alphabetic() || c == 'π' || c == 'τ' => {
                let mut s = String::new();
                while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == 'π') {
                    s.push(chars[i]);
                    i += 1;
                }
                out.push(Token::Name(s.to_lowercase()));
            }
            '√' => {
                out.push(Token::Name("sqrt".into()));
                i += 1;
            }
            '+' | '-' | '*' | '/' | '^' | '%' | '!' => {
                out.push(Token::Op(c));
                i += 1;
            }
            '×' | '·' => {
                out.push(Token::Op('*'));
                i += 1;
            }
            '÷' | ':' => {
                out.push(Token::Op('/'));
                i += 1;
            }
            '−' | '–' => {
                out.push(Token::Op('-'));
                i += 1;
            }
            '(' => {
                out.push(Token::Open);
                i += 1;
            }
            ')' => {
                out.push(Token::Close);
                i += 1;
            }
            ',' | ';' => {
                out.push(Token::Comma);
                i += 1;
            }
            other => return Err(format!("«{other}» здесь непонятен")),
        }
    }
    Ok(out)
}

fn digit_at(chars: &[char], i: usize) -> bool {
    chars.get(i).is_some_and(char::is_ascii_digit)
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    fn next(&mut self) -> Option<Token> {
        let t = self.tokens.get(self.at).cloned();
        self.at += 1;
        t
    }

    /// Сумма: слагаемые через + и -.
    fn expr(&mut self) -> Result<f64, String> {
        let mut value = self.term()?;
        while let Some(Token::Op(op @ ('+' | '-'))) = self.peek().cloned() {
            self.at += 1;
            let rhs = self.term()?;
            value = if op == '+' { value + rhs } else { value - rhs };
        }
        Ok(value)
    }

    /// Произведение: * / % (остаток) и умножение без знака.
    fn term(&mut self) -> Result<f64, String> {
        let mut value = self.unary()?;
        loop {
            match self.peek().cloned() {
                Some(Token::Op(op @ ('*' | '/' | '%'))) => {
                    self.at += 1;
                    let rhs = self.unary()?;
                    value = match op {
                        '*' => value * rhs,
                        '/' => value / rhs,
                        _ => value.rem_euclid(rhs),
                    };
                }
                // 2pi, 3(1+2), 2sqrt(2)
                Some(Token::Open | Token::Name(_) | Token::Num(_)) => {
                    let rhs = self.unary()?;
                    value *= rhs;
                }
                _ => return Ok(value),
            }
        }
    }

    fn unary(&mut self) -> Result<f64, String> {
        match self.peek() {
            Some(Token::Op('-')) => {
                self.at += 1;
                Ok(-self.unary()?)
            }
            Some(Token::Op('+')) => {
                self.at += 1;
                self.unary()
            }
            _ => self.power(),
        }
    }

    /// Степень — справа налево: 2^3^2 = 2^9.
    fn power(&mut self) -> Result<f64, String> {
        let base = self.postfix()?;
        if let Some(Token::Op('^')) = self.peek() {
            self.at += 1;
            let exp = self.unary()?;
            return Ok(base.powf(exp));
        }
        Ok(base)
    }

    /// После числа: ! — факториал, % — процент (если дальше не число).
    fn postfix(&mut self) -> Result<f64, String> {
        let mut value = self.atom()?;
        loop {
            match self.peek() {
                Some(Token::Op('!')) => {
                    self.at += 1;
                    value = factorial(value)?;
                }
                Some(Token::Op('%')) => {
                    let operand_follows = matches!(
                        self.tokens.get(self.at + 1),
                        Some(Token::Num(_) | Token::Name(_) | Token::Open)
                    );
                    if operand_follows {
                        return Ok(value);
                    }
                    self.at += 1;
                    value /= 100.0;
                }
                _ => return Ok(value),
            }
        }
    }

    fn atom(&mut self) -> Result<f64, String> {
        match self.next() {
            Some(Token::Num(n)) => Ok(n),
            Some(Token::Open) => {
                let value = self.expr()?;
                match self.next() {
                    Some(Token::Close) => Ok(value),
                    _ => Err("не закрыта скобка".into()),
                }
            }
            Some(Token::Name(name)) => match name.as_str() {
                "pi" | "π" => Ok(std::f64::consts::PI),
                "tau" | "τ" => Ok(std::f64::consts::TAU),
                "e" => Ok(std::f64::consts::E),
                "phi" => Ok(1.618_033_988_749_895),
                _ => {
                    let func = FUNCS
                        .iter()
                        .find(|(n, _)| *n == name)
                        .map(|(_, f)| *f)
                        .ok_or_else(|| format!("«{name}» — неизвестно"))?;
                    let args = if let Some(Token::Open) = self.peek() {
                        self.at += 1;
                        let mut args = Vec::new();
                        if self.peek() != Some(&Token::Close) {
                            loop {
                                args.push(self.expr()?);
                                match self.next() {
                                    Some(Token::Comma) => continue,
                                    Some(Token::Close) => break,
                                    _ => return Err("не закрыта скобка".into()),
                                }
                            }
                        } else {
                            self.at += 1;
                        }
                        args
                    } else {
                        // sqrt 2, √2
                        vec![self.postfix()?]
                    };
                    func(&args)
                }
            },
            Some(t) => Err(format!("{t:?} здесь не к месту")),
            None => Err("выражение не закончено".into()),
        }
    }
}

fn factorial(n: f64) -> Result<f64, String> {
    if n < 0.0 || n.fract() != 0.0 {
        return Err("факториал — только целого неотрицательного".into());
    }
    if n > 170.0 {
        return Ok(f64::INFINITY);
    }
    Ok((1..=n as u64).map(|k| k as f64).product())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(text: &str) -> f64 {
        eval(text).unwrap_or_else(|e| panic!("{text}: {e}"))
    }

    #[test]
    fn arithmetic_and_precedence() {
        assert_eq!(ok("2+2*2"), 6.0);
        assert_eq!(ok("(2+2)*2"), 8.0);
        assert_eq!(ok("2^3^2"), 512.0);
        assert_eq!(ok("-2^2"), -4.0);
        assert_eq!(ok("10 % 3"), 1.0);
        assert_eq!(ok("15% * 80"), 12.0);
        assert_eq!(ok("200 * 15%"), 30.0);
        assert_eq!(ok("5!"), 120.0);
        assert_eq!(ok("7 ÷ 2"), 3.5);
        assert_eq!(ok("2,5 + 0.5"), 3.0);
        assert_eq!(ok("1e3 + 1"), 1001.0);
        assert_eq!(ok("0xff + 0b1"), 256.0);
    }

    #[test]
    fn functions_constants_and_implicit_multiplication() {
        assert!((ok("2pi") - std::f64::consts::TAU).abs() < 1e-12);
        assert_eq!(ok("3(1+2)"), 9.0);
        assert_eq!(ok("sqrt(16)"), 4.0);
        assert_eq!(ok("√16"), 4.0);
        assert_eq!(ok("max(1, 5, 3)"), 5.0);
        assert_eq!(ok("round(2.71828, 2)"), 2.72);
        assert_eq!(ok("log(1000)"), 3.0);
        assert!(eval("2+").is_err());
        assert!(eval("(2").is_err());
        assert!(eval("foo(2)").is_err());
    }

    #[test]
    fn numbers_print_short() {
        assert_eq!(format(0.1 + 0.2), "0.3");
        assert_eq!(format(1.0 / 3.0), "0.333333333333");
        assert_eq!(format(1024.0), "1024");
        assert_eq!(format(1e20), "1e20");
        assert_eq!(format(-2.5), "-2.5");
    }

    #[test]
    fn only_math_without_prefix() {
        assert!(looks_like_math("2+2"));
        assert!(looks_like_math("sqrt(2)"));
        assert!(!looks_like_math("firefox"));
        assert!(!looks_like_math("e"));
        assert!(!looks_like_math("steam 2"));
    }
}
