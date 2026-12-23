//! Свои шейдеры дополнений: как поверхность появляется и исчезает.
//!
//! Ядро говорит, что появилось, где и откуда (`Transition`), дополнение
//! отвечает, что нарисовать в этом кадре (`Effect`): форму на GLSL и числа
//! для неё. Форму и содержимое поверхности внутри неё рисует ядро.

use std::time::Duration;

use crate::{Point, Rect, Size, WindowId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Subject {
    Window(WindowId),
    /// Панель, лаунчер, уведомление (layer-shell).
    Layer,
    /// Меню или карточка, открытая от слоя.
    Popup,
}

/// Поверхность появляется или исчезает. Координаты — монитора, логические.
#[derive(Clone, Debug, PartialEq)]
pub struct Transition {
    pub subject: Subject,
    /// app-id окна или namespace слоя; у меню — слоя, от которого оно.
    pub name: String,
    pub opening: bool,
    /// Вся поверхность, с тенями и пустыми полями.
    pub rect: Rect,
    /// Видимые плашки внутри неё; хотя бы одна есть всегда.
    pub plates: Vec<Rect>,
    /// Плашки назвала сама программа (opaque region), а не ядро взяло всю
    /// поверхность.
    pub declared: bool,
    /// Откуда: пункт, от которого открыто меню, или соседнее окно. Сосед
    /// может ехать — каждый кадр место нынешнее.
    pub source: Option<Rect>,
    pub monitor: Size,
    /// Уходит, не успев появиться: сколько шло появление, если его рисовало
    /// дополнение.
    pub interrupted: Option<Duration>,
    /// Сколько прошло, с учётом замедления анимаций.
    pub elapsed: Duration,
}

/// Что нарисовать в этом кадре.
#[derive(Clone, Debug, PartialEq)]
pub struct Effect {
    /// Функции на GLSL ES 1.00; ядро добавляет к ним своё `main`:
    ///
    /// - `float shape(vec2 p)` — расстояние до края формы, внутри меньше 0;
    /// - `vec4 paint(vec2 p, float d)` — цвет формы, не умноженный на альфу;
    /// - `vec4 content(vec2 p, float d)` — содержимое поверхности, умноженное
    ///   на альфу; ложится поверх формы. Брать его — `vec4 picture(vec2 p)`:
    ///   за краем поверхности пусто, в `shape` и `paint` её нет.
    ///
    /// `p` — точка монитора в логических пикселях, `d` — ответ `shape`.
    /// Объявлено ядром: `uniform float pixel` — пикселей экрана в логическом.
    /// Один текст собирается один раз.
    pub shader: &'static str,
    /// Числа для шейдера, все и каждый кадр: имя (`"box[0]"` — элемент
    /// массива) и значение. Имена и виды у одного шейдера не меняются.
    pub uniforms: Vec<(&'static str, Uniform)>,
    /// Где рисовать форму: за этот прямоугольник она не выйдет.
    pub area: Rect,
    /// Рисовать ли содержимое: пока его не видно, снимать незачем.
    pub content: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Uniform {
    Float(f32),
    Vec2([f32; 2]),
    Vec4([f32; 4]),
}

impl From<f32> for Uniform {
    fn from(v: f32) -> Self {
        Self::Float(v)
    }
}

impl From<[f32; 2]> for Uniform {
    fn from(v: [f32; 2]) -> Self {
        Self::Vec2(v)
    }
}

impl From<[f32; 4]> for Uniform {
    fn from(v: [f32; 4]) -> Self {
        Self::Vec4(v)
    }
}

impl From<Point> for Uniform {
    fn from(p: Point) -> Self {
        Self::Vec2([p.x as f32, p.y as f32])
    }
}
