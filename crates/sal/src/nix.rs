//! Подмножество Nix, в котором Соль хранит данные: наборы, строки, числа,
//! `true`, `false`, `null` и списки. Текст читается и правится через rnix:
//! меняется только нужное значение, комментарии и ручное форматирование
//! остаются на месте.

use std::ops::Range;

use rnix::SyntaxKind::{NODE_ATTRPATH_VALUE, TOKEN_COMMENT, TOKEN_WHITESPACE};
use rnix::ast::{self, Expr, HasEntry, InterpolPart};
use rnix::{SyntaxNode, TextRange};
use rowan::ast::AstNode;
use serde_json::{Map, Number, Value};

use crate::key;

/// Длина строки, до которой список или набор пишется в одну строку.
const WIDTH: usize = 72;

/// Ошибка в тексте файла: где и что.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxError {
    /// Строка, с единицы.
    pub line: usize,
    /// Знак в строке, с единицы.
    pub column: usize,
    pub message: String,
}

/// Место в тексте, где не данные, и почему.
struct Bad {
    offset: usize,
    message: String,
}

impl Bad {
    fn new(node: &SyntaxNode, message: impl Into<String>) -> Self {
        Self {
            offset: span(node.text_range()).start,
            message: message.into(),
        }
    }

    fn at(self, text: &str) -> SyntaxError {
        let before = &text[..self.offset.min(text.len())];
        let line_start = before.rfind('\n').map_or(0, |i| i + 1);
        SyntaxError {
            line: before.matches('\n').count() + 1,
            column: before[line_start..].chars().count() + 1,
            message: self.message,
        }
    }
}

/// Файл Соли: текст как есть и данные из него.
pub(crate) struct Doc {
    text: String,
    /// `None` — в файле одни комментарии.
    root: Option<rnix::Root>,
    value: Value,
}

impl Doc {
    /// Разбирает текст. Ошибка, если это не Nix или в нём не одни данные.
    pub fn parse(text: impl Into<String>) -> Result<Self, SyntaxError> {
        let text = text.into();
        // rnix не принимает пустой текст, а файл из одной шапки — это
        // пустой набор.
        let trivia = [TOKEN_WHITESPACE, TOKEN_COMMENT];
        if rnix::tokenize(&text).all(|(kind, _)| trivia.contains(&kind)) {
            let value = Value::Object(Map::new());
            return Ok(Self {
                text,
                root: None,
                value,
            });
        }
        let root = parse(&text)?;
        let value = match root.expr() {
            Some(expr @ Expr::AttrSet(_)) => to_value(&expr).map_err(|bad| bad.at(&text))?,
            Some(expr) => {
                return Err(Bad::new(expr.syntax(), "файл должен быть набором { … }").at(&text));
            }
            None => {
                return Err(Bad {
                    offset: 0,
                    message: "пусто".into(),
                }
                .at(&text));
            }
        };
        Ok(Self {
            text,
            root: Some(root),
            value,
        })
    }

    /// Новый файл: только комментарий-шапка, данных ещё нет.
    pub fn new(header: &str) -> Self {
        Self::parse(header).expect("шапка — только комментарии")
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Всё, что в файле, одним набором.
    pub fn value(&self) -> &Value {
        &self.value
    }

    pub fn get(&self, key: &[String]) -> Option<&Value> {
        key.iter()
            .try_fold(&self.value, |node, part| node.get(part))
    }

    /// Записывает значение. Если оно уже было, меняется только оно само, на
    /// своём месте. Если нет — добавляется строкой в конец набора.
    pub fn set(&mut self, key: &[String], value: &Value) -> Result<(), String> {
        render(value, "")?;
        loop {
            let Some(top) = self.top() else {
                let mut text = self.text.trim_end().to_string();
                if !text.is_empty() {
                    text.push('\n');
                }
                text += &format!("{{\n  {}\n}}\n", binding(key, value, "  ")?);
                return self.replace(text);
            };
            let found = Found::new(&top, key);
            if let ([binding], [], []) = (&found.exact[..], &found.under[..], &found.blockers[..]) {
                let indent = line_indent(&self.text, span(binding.syntax().text_range()).start);
                let old = binding.value().ok_or("значение без текста")?;
                return self.edit(span(old.syntax().text_range()), &render(value, &indent)?);
            }
            // Старое место ключа: убрать всё, что ему мешает, по одному, и
            // посмотреть заново.
            let stale = (found.exact.iter())
                .chain(&found.under)
                .chain(&found.blockers)
                .next()
                .cloned();
            if let Some(binding) = stale {
                self.remove(&binding)?;
                continue;
            }
            let (set, depth) = found.target;
            return self.insert(&set, &key[depth..], value);
        }
    }

    /// Убирает значение и всё, что под ним. Набор, ставший из-за этого
    /// пустым, убирается тоже. Возвращает, было ли что убирать.
    pub fn forget(&mut self, key: &[String]) -> Result<bool, String> {
        let mut any = false;
        while let Some(top) = self.top() {
            let found = Found::new(&top, key);
            let Some(binding) = found.exact.iter().chain(&found.under).next().cloned() else {
                break;
            };
            self.remove(&binding)?;
            any = true;
        }
        Ok(any)
    }

    fn top(&self) -> Option<ast::AttrSet> {
        match self.root.as_ref()?.expr()? {
            Expr::AttrSet(set) => Some(set),
            _ => None,
        }
    }

    /// Вставляет `путь = значение;` последней строкой набора.
    fn insert(&mut self, set: &ast::AttrSet, rel: &[String], value: &Value) -> Result<(), String> {
        let open = set.l_curly_token().ok_or("набор без {")?;
        let close = set.r_curly_token().ok_or("набор без }")?;
        let open = span(open.text_range()).end;
        let close = span(close.text_range()).start;
        let close_line = self.text[..close].rfind('\n').map(|i| i + 1);
        match close_line {
            // `}` на своей строке: новая строка перед ней.
            Some(line) if line > open && self.text[line..close].trim().is_empty() => {
                let first = set
                    .entries()
                    .next()
                    .map(|e| span(e.syntax().text_range()).start);
                let indent = match first {
                    Some(at)
                        if line_indent(&self.text, at).len() == at - line_start(&self.text, at) =>
                    {
                        line_indent(&self.text, at)
                    }
                    _ => format!("{}  ", &self.text[line..close]),
                };
                let binding = binding(rel, value, &indent)?;
                self.edit(line - 1..line - 1, &format!("\n{indent}{binding}"))
            }
            // Набор в одну строку: дописать перед `}`.
            _ => {
                let indent = line_indent(&self.text, close);
                let binding = binding(rel, value, &indent)?;
                let pad = if self.text[..close].ends_with(char::is_whitespace) {
                    ""
                } else {
                    " "
                };
                self.edit(close..close, &format!("{pad}{binding} "))
            }
        }
    }

    /// Убирает привязку вместе с её строкой и комментарием в конце строки.
    fn remove(&mut self, binding: &ast::AttrpathValue) -> Result<(), String> {
        // Привязка внутри `a = { … };`: если набор опустеет, убрать и `a`.
        // Начало `a` правка не сдвинет: оно раньше.
        let parent = (binding.syntax().parent())
            .and_then(|set| set.parent())
            .filter(|node| node.kind() == NODE_ATTRPATH_VALUE)
            .map(|node| span(node.text_range()).start);
        self.edit(
            line_span(&self.text, span(binding.syntax().text_range())),
            "",
        )?;
        let Some(at) = parent else { return Ok(()) };
        let root = self.root.as_ref().ok_or("файл опустел")?;
        let parent = (root.syntax().descendants())
            .filter(|node| node.kind() == NODE_ATTRPATH_VALUE)
            .find(|node| span(node.text_range()).start == at)
            .and_then(ast::AttrpathValue::cast);
        if let Some(parent) = parent
            && let Some(set) = parent.value().as_ref().and_then(as_set)
            && set.entries().next().is_none()
            && !set
                .syntax()
                .children_with_tokens()
                .any(|t| t.kind() == TOKEN_COMMENT)
        {
            return self.remove(&parent);
        }
        Ok(())
    }

    fn edit(&mut self, range: Range<usize>, with: &str) -> Result<(), String> {
        let mut text = std::mem::take(&mut self.text);
        text.replace_range(range, with);
        self.replace(text)
    }

    fn replace(&mut self, text: String) -> Result<(), String> {
        let doc = Self::parse(text).map_err(|e| {
            format!(
                "правка сломала файл ({}:{}: {})",
                e.line, e.column, e.message
            )
        })?;
        *self = doc;
        Ok(())
    }
}

/// Где в файле ключ: привязки ровно к нему, под ним и мешающие (над ним, но
/// не набор), и самый глубокий набор на пути, куда его вписать.
struct Found {
    exact: Vec<ast::AttrpathValue>,
    under: Vec<ast::AttrpathValue>,
    blockers: Vec<ast::AttrpathValue>,
    target: (ast::AttrSet, usize),
}

impl Found {
    fn new(top: &ast::AttrSet, key: &[String]) -> Self {
        let mut found = Self {
            exact: Vec::new(),
            under: Vec::new(),
            blockers: Vec::new(),
            target: (top.clone(), 0),
        };
        found.walk(top, &[], key);
        found
    }

    fn walk(&mut self, set: &ast::AttrSet, base: &[String], key: &[String]) {
        for binding in set.attrpath_values() {
            let Ok(rel) = attrpath(&binding) else {
                continue;
            };
            let full: Vec<String> = base.iter().cloned().chain(rel).collect();
            if full == key {
                self.exact.push(binding);
            } else if full.starts_with(key) {
                self.under.push(binding);
            } else if key.starts_with(&full) {
                match binding.value().as_ref().and_then(as_set) {
                    Some(inner) => {
                        if full.len() > self.target.1 {
                            self.target = (inner.clone(), full.len());
                        }
                        self.walk(&inner, &full, key);
                    }
                    None => self.blockers.push(binding),
                }
            }
        }
    }
}

/// Набор, в том числе в скобках.
fn as_set(expr: &Expr) -> Option<ast::AttrSet> {
    match expr {
        Expr::AttrSet(set) => Some(set.clone()),
        Expr::Paren(paren) => as_set(&paren.expr()?),
        _ => None,
    }
}

/// Значение из выражения, если это данные.
fn to_value(expr: &Expr) -> Result<Value, Bad> {
    Ok(match expr {
        Expr::AttrSet(set) => {
            if set.rec_token().is_some() {
                return Err(Bad::new(set.syntax(), "rec нельзя: только данные"));
            }
            let mut map = Map::new();
            for entry in set.entries() {
                let binding = match entry {
                    ast::Entry::Inherit(inherit) => {
                        return Err(Bad::new(inherit.syntax(), "inherit нельзя: только данные"));
                    }
                    ast::Entry::AttrpathValue(binding) => binding,
                };
                let path = attrpath(&binding)?;
                let value = binding
                    .value()
                    .ok_or_else(|| Bad::new(binding.syntax(), "нет значения"))?;
                insert(&mut map, &path, to_value(&value)?).map_err(|()| {
                    let message = format!("«{}» задано дважды", key::render(&path));
                    Bad::new(binding.syntax(), message)
                })?;
            }
            Value::Object(map)
        }
        Expr::Str(s) => Value::String(string_value(s)?),
        Expr::Literal(literal) => number(literal, false)?,
        Expr::Ident(ident) => match ident.syntax().text().to_string().as_str() {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            "null" => Value::Null,
            name => {
                let message = format!("«{name}» — имя, а не значение; строку возьмите в кавычки");
                return Err(Bad::new(ident.syntax(), message));
            }
        },
        Expr::List(list) => {
            let mut items = Vec::new();
            for item in list.items() {
                items.push(to_value(&item)?);
            }
            Value::Array(items)
        }
        Expr::Paren(paren) => to_value(
            &paren
                .expr()
                .ok_or_else(|| Bad::new(paren.syntax(), "пустые скобки"))?,
        )?,
        Expr::UnaryOp(op) if op.operator() == Some(ast::UnaryOpKind::Negate) => match op.expr() {
            Some(Expr::Literal(literal)) => number(&literal, true)?,
            _ => return Err(Bad::new(op.syntax(), "минус — только перед числом")),
        },
        other => return Err(Bad::new(other.syntax(), forbidden(other))),
    })
}

fn forbidden(expr: &Expr) -> &'static str {
    match expr {
        Expr::Lambda(_) => "функции нельзя: только данные",
        Expr::Apply(_) => "вызовы нельзя (import, функции): только данные",
        Expr::LetIn(_) | Expr::LegacyLet(_) => "let нельзя: только данные",
        Expr::With(_) => "with нельзя: только данные",
        Expr::Select(_) => "ссылки на другие значения нельзя: только данные",
        Expr::PathAbs(_) | Expr::PathRel(_) | Expr::PathHome(_) | Expr::PathSearch(_) => {
            "пути нельзя; если это строка, возьмите её в кавычки"
        }
        _ => "здесь не данные: можно наборы, строки, числа, true, false, null и списки",
    }
}

fn number(literal: &ast::Literal, negative: bool) -> Result<Value, Bad> {
    let too_big = || Bad::new(literal.syntax(), "число не помещается");
    Ok(match literal.kind() {
        ast::LiteralKind::Integer(int) => {
            let int = int.value().map_err(|_| too_big())?;
            Value::Number(if negative { -int } else { int }.into())
        }
        ast::LiteralKind::Float(float) => {
            let float = float.value().map_err(|_| too_big())?;
            let float = if negative { -float } else { float };
            Value::Number(Number::from_f64(float).ok_or_else(too_big)?)
        }
        ast::LiteralKind::Uri(_) => {
            return Err(Bad::new(literal.syntax(), "адрес пишите в кавычках"));
        }
    })
}

fn string_value(s: &ast::Str) -> Result<String, Bad> {
    let mut out = String::new();
    for part in s.normalized_parts() {
        match part {
            InterpolPart::Literal(text) => out += &text,
            InterpolPart::Interpolation(_) => {
                return Err(Bad::new(s.syntax(), "${…} в строке нельзя: только данные"));
            }
        }
    }
    Ok(out)
}

fn attrpath(binding: &ast::AttrpathValue) -> Result<Vec<String>, Bad> {
    let path = binding
        .attrpath()
        .ok_or_else(|| Bad::new(binding.syntax(), "нет имени"))?;
    path.attrs()
        .map(|attr| match attr {
            ast::Attr::Ident(ident) => Ok(ident.syntax().text().to_string()),
            ast::Attr::Str(s) => string_value(&s),
            ast::Attr::Dynamic(d) => {
                Err(Bad::new(d.syntax(), "${…} в имени нельзя: только данные"))
            }
        })
        .collect()
}

/// Кладёт значение по пути, сливая наборы, как это делает Nix. `Err` —
/// значение по этому пути уже есть.
fn insert(map: &mut Map<String, Value>, path: &[String], value: Value) -> Result<(), ()> {
    let (first, rest) = path.split_first().ok_or(())?;
    if !rest.is_empty() {
        let slot = (map.entry(first.clone())).or_insert_with(|| Value::Object(Map::new()));
        return match slot {
            Value::Object(inner) => insert(inner, rest, value),
            _ => Err(()),
        };
    }
    match (map.get_mut(first), value) {
        (None, value) => {
            map.insert(first.clone(), value);
            Ok(())
        }
        (Some(Value::Object(old)), Value::Object(new)) => {
            for (key, value) in new {
                insert(old, &[key], value)?;
            }
            Ok(())
        }
        _ => Err(()),
    }
}

/// Значение из строки утилиты: данные Nix (`42`, `true`, `[ 1 2 ]`,
/// `"текст"`).
pub(crate) fn parse_value(text: &str) -> Result<Value, SyntaxError> {
    match parse(text)?.expr() {
        Some(expr) => to_value(&expr).map_err(|bad| bad.at(text)),
        None => Err(Bad {
            offset: 0,
            message: "пусто".into(),
        }
        .at(text)),
    }
}

/// Разбор Nix. Ошибку rnix пересказывает по-русски, с местом.
fn parse(text: &str) -> Result<rnix::Root, SyntaxError> {
    use rnix::ParseError::*;
    let parse = rnix::Root::parse(text);
    let Some(error) = parse.errors().first() else {
        return Ok(parse.tree());
    };
    let (offset, message) = match error {
        Unexpected(r)
        | UnexpectedExtra(r)
        | UnexpectedWanted(_, r, _)
        | UnexpectedDoubleBind(r)
        | DuplicatedArgs(r, _) => {
            let what = &text[span(*r)];
            let hint = if what == "-" {
                ": отрицательное число в списке возьмите в скобки, (-1)"
            } else {
                ""
            };
            (
                span(*r).start,
                format!("ошибка в Nix: не ждал «{what}»{hint}"),
            )
        }
        UnexpectedEOF | UnexpectedEOFWanted(_) => {
            (text.len(), "ошибка в Nix: текст обрывается".into())
        }
        other => (0, format!("ошибка в Nix ({other})")),
    };
    Err(Bad { offset, message }.at(text))
}

/// Строка Nix в кавычках.
pub(crate) fn string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => out += "\\\"",
            '\\' => out += "\\\\",
            '\n' => out += "\\n",
            '\t' => out += "\\t",
            '\r' => out += "\\r",
            '$' if chars.peek() == Some(&'{') => out += "\\$",
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Значение текстом Nix. `indent` — отступ строки, где оно стоит:
/// вложенные строки получают на два пробела больше.
pub(crate) fn render(value: &Value, indent: &str) -> Result<String, String> {
    let inner = format!("{indent}  ");
    Ok(match value {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => number_text(n)?,
        Value::String(s) => string(s),
        Value::Array(items) if items.is_empty() => "[ ]".into(),
        Value::Array(items) => {
            let items = (items.iter())
                .map(|item| {
                    let text = render(item, &inner)?;
                    // `[ -1 ]` Nix не примет: минус в списке — в скобках.
                    Ok(if text.starts_with('-') {
                        format!("({text})")
                    } else {
                        text
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            let line = format!("[ {} ]", items.join(" "));
            if fits(&line, indent) {
                line
            } else {
                let mut out = "[\n".to_string();
                for item in items {
                    out += &format!("{inner}{item}\n");
                }
                out + indent + "]"
            }
        }
        Value::Object(map) if map.is_empty() => "{ }".into(),
        Value::Object(map) => {
            let bindings = (map.iter())
                .map(|(key, value)| binding(std::slice::from_ref(key), value, &inner))
                .collect::<Result<Vec<_>, String>>()?;
            let line = format!("{{ {} }}", bindings.join(" "));
            if fits(&line, indent) {
                line
            } else {
                let mut out = "{\n".to_string();
                for binding in bindings {
                    out += &format!("{inner}{binding}\n");
                }
                out + indent + "}"
            }
        }
    })
}

fn fits(line: &str, indent: &str) -> bool {
    !line.contains('\n') && indent.len() + line.chars().count() <= WIDTH
}

/// Строка `путь = значение;`. Цепочка наборов из одного ключа
/// сворачивается в путь: не `a = { b = { c = 1; }; }`, а `a.b.c = 1`.
fn binding(path: &[String], mut value: &Value, indent: &str) -> Result<String, String> {
    let mut path = path.to_vec();
    while let Value::Object(map) = value
        && let [(key, next)] = map.iter().collect::<Vec<_>>()[..]
    {
        path.push(key.clone());
        value = next;
    }
    Ok(format!(
        "{} = {};",
        key::render(&path),
        render(value, indent)?
    ))
}

fn number_text(n: &Number) -> Result<String, String> {
    if let Some(int) = n.as_i64() {
        return Ok(int.to_string());
    }
    let float = n.as_f64().filter(|f| f.is_finite() && !n.is_u64());
    let float = float.ok_or_else(|| format!("число {n} не помещается в Nix"))?;
    // Nix читает дробь только с точкой: `1e20` для него не число.
    let mut text = float.to_string();
    if !text.contains('.') {
        text += ".0";
    }
    Ok(text)
}

/// Сдвиг текста вправо: `spaces` пробелов перед каждой непустой строкой.
/// Пустые строки остаются пустыми, без хвостовых пробелов. Строка Nix
/// печатается в кавычках с `\n` внутри, так что перевод строки внутри
/// значения сдвиг не трогает: меняется только отступ.
pub(crate) fn indent(text: &str, spaces: usize) -> String {
    let pad = " ".repeat(spaces);
    (text.split('\n'))
        .map(|line| {
            if line.is_empty() {
                String::new()
            } else {
                format!("{pad}{line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Строки для конфига: каждое значение — `путь = значение;`. С `option` —
/// внутри `option = { … };`.
pub(crate) fn freeze(value: &Value, option: Option<&str>) -> Result<String, String> {
    let flat = flatten(value);
    let Some(option) = option else {
        return (flat.iter())
            .map(|(path, value)| Ok(format!("{} = {};\n", key::render(path), render(value, "")?)))
            .collect();
    };
    if flat.is_empty() {
        return Ok(format!("{option} = {{ }};\n"));
    }
    let mut out = format!("{option} = {{\n");
    for (path, value) in flat {
        out += &format!("  {} = {};\n", key::render(&path), render(value, "  ")?);
    }
    Ok(out + "};\n")
}

/// Все значения плоско, путями до листьев: для `freeze`.
pub(crate) fn flatten(value: &Value) -> Vec<(Vec<String>, &Value)> {
    fn walk<'a>(path: &mut Vec<String>, value: &'a Value, out: &mut Vec<(Vec<String>, &'a Value)>) {
        match value {
            Value::Object(map) if !map.is_empty() => {
                for (key, value) in map {
                    path.push(key.clone());
                    walk(path, value, out);
                    path.pop();
                }
            }
            _ => out.push((path.clone(), value)),
        }
    }
    let mut out = Vec::new();
    if let Value::Object(map) = value {
        for (key, value) in map {
            walk(&mut vec![key.clone()], value, &mut out);
        }
    }
    out
}

fn span(range: TextRange) -> Range<usize> {
    usize::from(range.start())..usize::from(range.end())
}

fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |i| i + 1)
}

/// Отступ строки, в которой стоит `at`.
fn line_indent(text: &str, at: usize) -> String {
    let line = &text[line_start(text, at)..];
    line.chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect()
}

/// Что вырезать вместе с привязкой: всю строку, если на ней больше ничего
/// нет (кроме комментария в конце), иначе саму привязку и пробелы после.
fn line_span(text: &str, range: Range<usize>) -> Range<usize> {
    let start = line_start(text, range.start);
    let end = text[range.end..]
        .find('\n')
        .map_or(text.len(), |i| range.end + i);
    let after = text[range.end..end].trim_start();
    if text[start..range.start].trim().is_empty() && (after.is_empty() || after.starts_with('#')) {
        start..(end + 1).min(text.len())
    } else {
        let rest = &text[range.end..];
        range.start..range.end + rest.len() - rest.trim_start_matches([' ', '\t']).len()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn k(key: &str) -> Vec<String> {
        key::parse(key).unwrap()
    }

    fn doc(text: &str) -> Doc {
        Doc::parse(text).unwrap_or_else(|e| panic!("{e:?}\n{text}"))
    }

    fn set(text: &str, key: &str, value: Value) -> String {
        let mut doc = doc(text);
        doc.set(&k(key), &value).unwrap();
        assert_eq!(doc.get(&k(key)), Some(&value), "{}", doc.text());
        doc.text().to_string()
    }

    fn forget(text: &str, key: &str) -> String {
        let mut doc = doc(text);
        doc.forget(&k(key)).unwrap();
        assert_eq!(doc.get(&k(key)), None);
        doc.text().to_string()
    }

    #[test]
    fn reads_data() {
        let d = doc(r#"
            # комментарий
            {
              a.b = 1;
              a = { c = -2.5; "d e" = [ 1 (-2) "x" ]; };
              s = "кав\"ычки \${не вставка} \n";
              t = ''
                две
                строки
              '';
              n = null; y = true; f = false;
              e = { };
              p = ({ q = 0.5; });
            }
        "#);
        assert_eq!(
            d.value(),
            &json!({
                "a": { "b": 1, "c": -2.5, "d e": [1, -2, "x"] },
                "s": "кав\"ычки ${не вставка} \n",
                "t": "две\nстроки\n",
                "n": null, "y": true, "f": false,
                "e": {},
                "p": { "q": 0.5 },
            })
        );
        assert_eq!(doc("").value(), &json!({}));
        assert_eq!(doc("# только шапка\n").value(), &json!({}));
    }

    #[test]
    fn rejects_code_with_place() {
        for (text, line, word) in [
            ("{\n  a = import ./x.nix;\n}", 2, "вызовы"),
            ("{ a = x: x; }", 1, "функции"),
            ("{\n\n  a = let b = 1; in b; }", 3, "let"),
            ("{ a = ./path; }", 1, "пути"),
            ("{ a = \"${b}\"; }", 1, "${…}"),
            ("{ ${a} = 1; }", 1, "${…}"),
            ("rec { a = 1; }", 1, "rec"),
            ("{ inherit a; }", 1, "inherit"),
            ("{ a = with b; c; }", 1, "with"),
            ("{ a = b.c; }", 1, "ссылки"),
            ("{ a = yes; }", 1, "имя"),
            ("{ a = 1 + 1; }", 1, "не данные"),
            ("{ a = [ -1 ]; }", 1, "скобки"),
            ("{\n  a = 1;\n", 3, "обрывается"),
            ("{ a = 1; a = 2; }", 1, "дважды"),
            ("{ a = 1; a.b = 2; }", 1, "дважды"),
            ("[ 1 ]", 1, "набором"),
            ("{ a = 1 }", 1, "Nix"),
        ] {
            let error = Doc::parse(text)
                .err()
                .unwrap_or_else(|| panic!("принято: {text}"));
            assert_eq!(error.line, line, "{text}: {error:?}");
            assert!(error.message.contains(word), "{text}: {error:?}");
        }
    }

    #[test]
    fn set_creates_a_file() {
        let header = "# шапка\n";
        let mut d = Doc::new(header);
        d.set(&k("colors.accent"), &json!("#7aa2f7")).unwrap();
        assert_eq!(d.text(), "# шапка\n{\n  colors.accent = \"#7aa2f7\";\n}\n");
        d.set(&k("font.size"), &json!(13)).unwrap();
        assert_eq!(
            d.text(),
            "# шапка\n{\n  colors.accent = \"#7aa2f7\";\n  font.size = 13;\n}\n"
        );
    }

    #[test]
    fn set_keeps_comments_and_place() {
        let text = "\
# мой файл
{
  # акцент
  colors.accent = \"#000000\"; # тёмный
  font.size   =   13;
}
";
        assert_eq!(
            set(text, "colors.accent", json!("#7aa2f7")),
            text.replace("#000000", "#7aa2f7")
        );
        assert_eq!(set(text, "font.size", json!(14)), text.replace("13", "14"));
    }

    #[test]
    fn set_goes_into_an_existing_set() {
        let text = "{\n  colors = {\n    focus = \"#111\";\n  };\n}\n";
        assert_eq!(
            set(text, "colors.accent", json!("#222")),
            "{\n  colors = {\n    focus = \"#111\";\n    accent = \"#222\";\n  };\n}\n"
        );
        assert_eq!(
            set("{ a = { b = 1; }; }", "a.c", json!(2)),
            "{ a = { b = 1; c = 2; }; }"
        );
        assert_eq!(set("{}", "a", json!(1)), "{ a = 1; }");
        assert_eq!(set("{ }", "a", json!(1)), "{ a = 1; }");
        assert_eq!(set("{\n}\n", "a", json!(1)), "{\n  a = 1;\n}\n");
    }

    #[test]
    fn set_replaces_what_is_in_the_way() {
        // Над ключом — не набор: заменить его набором.
        assert_eq!(
            set("{\n  a = 1;\n}\n", "a.b", json!(2)),
            "{\n  a.b = 2;\n}\n"
        );
        // Под ключом несколько строк: все уходят, ключ — одной строкой.
        assert_eq!(
            set(
                "{\n  a.x = 1;\n  b = 0;\n  a.y = 2;\n}\n",
                "a",
                json!({ "z": 3 })
            ),
            "{\n  b = 0;\n  a.z = 3;\n}\n"
        );
        // Набор целиком меняется на месте.
        assert_eq!(
            set("{\n  a = { x = 1; };\n}\n", "a", json!({ "y": 2 })),
            "{\n  a = { y = 2; };\n}\n"
        );
    }

    #[test]
    fn forget_removes_lines_and_empty_sets() {
        let text = "\
{
  # акцент
  colors.accent = \"#000\"; # тёмный
  font = {
    size = 13;
  };
  b = 1;
}
";
        assert_eq!(
            forget(text, "colors.accent"),
            "{\n  # акцент\n  font = {\n    size = 13;\n  };\n  b = 1;\n}\n"
        );
        assert_eq!(
            forget(text, "font.size"),
            "{\n  # акцент\n  colors.accent = \"#000\"; # тёмный\n  b = 1;\n}\n"
        );
        assert_eq!(forget("{ a = 1; b = 2; }", "a"), "{ b = 2; }");
        assert_eq!(forget("{ a.x = 1; a.y = 2; b = 3; }", "a"), "{ b = 3; }");
        // Пустой набор, который был до нас, остаётся.
        assert_eq!(forget("{ e = { }; a = 1; }", "a"), "{ e = { }; }");
        let mut d = doc("{ a = 1; }");
        assert!(!d.forget(&k("b")).unwrap());
        assert!(!d.forget(&k("a.b")).unwrap());
    }

    #[test]
    fn renders_what_nix_reads() {
        for (value, text) in [
            (json!(1.0), "1.0"),
            (json!(0.5), "0.5"),
            (json!(1e20), "100000000000000000000.0"),
            (json!(-3), "-3"),
            (json!([-1, 2.5, -0.5]), "[ (-1) 2.5 (-0.5) ]"),
            (json!("a${b}$c\\\"\n"), r#""a\${b}$c\\\"\n""#),
            (json!({ "a": { "b": { "c": 1 } } }), "{ a.b.c = 1; }"),
            (
                json!({ "org.gnome.Nautilus": [800, 600] }),
                r#"{ "org.gnome.Nautilus" = [ 800 600 ]; }"#,
            ),
            (json!({}), "{ }"),
            (json!([]), "[ ]"),
        ] {
            assert_eq!(render(&value, "").unwrap(), text);
            assert_eq!(parse_value(text).unwrap(), value, "{text}");
        }
        assert!(render(&json!(u64::MAX), "").is_err());
        let long = json!({ "a": "x".repeat(40), "b": "y".repeat(40) });
        assert_eq!(
            render(&long, "  ").unwrap(),
            format!(
                "{{\n    a = \"{}\";\n    b = \"{}\";\n  }}",
                "x".repeat(40),
                "y".repeat(40)
            )
        );
    }

    #[test]
    fn flattens_for_freeze() {
        let value = json!({ "a": { "b": 1, "c": { "d": [1] } }, "e": {} });
        let flat: Vec<_> = (flatten(&value).into_iter())
            .map(|(path, value)| (key::render(&path), value.clone()))
            .collect();
        assert_eq!(
            flat,
            [
                ("a.b".to_string(), json!(1)),
                ("a.c.d".to_string(), json!([1])),
                ("e".to_string(), json!({}))
            ]
        );
    }

    #[test]
    fn indents_lines_and_keeps_values() {
        let value = json!({
            "s": "первая\nвторая",
            "l": [1, 2],
            "big": { "x": "y".repeat(40), "z": "w".repeat(40) },
            "e": {}
        });
        let text = format!("{}\n", freeze(&value, None).unwrap());
        let shifted = indent(&text, 4);
        assert!(
            shifted
                .lines()
                .all(|l| l.is_empty() || l.starts_with("    "))
        );
        assert!(!shifted.lines().any(|l| l.ends_with(' ')));
        assert!(shifted.ends_with(";\n\n"));
        assert_eq!(indent(&text, 0), text);
        assert_eq!(indent("a\n\nb", 2), "  a\n\n  b");
        let back = parse_value(&format!("{{\n{shifted}}}")).unwrap();
        assert_eq!(back, value);
    }
}
