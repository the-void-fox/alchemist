//! Рабочий стол: его окна и его макеты.
//!
//! Макет раскладывает окна стола, кроме двух случаев, которые ядро ведёт само,
//! одинаково для любого макета: плавающие окна (поверх макета, макет о них
//! не знает) и окно, закрывшее собой стол (полноэкранное или развёрнутое):
//! пока оно есть, окна макета спрятаны.

use std::collections::HashMap;

use alchemist_api::{
    Anchor, Command, Ctx, Direction, Edges, Hint, Insets, Layout, MIN_SIZE, Place, Placement,
    Point, Rect, Response, Settings, Size, TabBar, WindowId, WindowInfo, neighbor,
};

/// То, что макету нужно знать о мониторе и окнах.
pub struct Env<'a> {
    /// Свободная часть монитора; от её угла считаются места окон.
    pub area: Rect,
    /// Весь монитор, в тех же координатах (панели — за краем `area`).
    pub full: Rect,
    pub sizes: &'a dyn Fn(WindowId) -> Size,
    /// Место под украшения вокруг окон макета (`Extension::insets`).
    pub insets: Insets,
}

impl Env<'_> {
    fn ctx(&self, focused: Option<WindowId>) -> Ctx<'_> {
        Ctx::new(self.area, focused, self.sizes)
    }
}

/// Окно закрывает собой стол.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cover {
    /// Весь монитор, поверх панелей.
    Fullscreen,
    /// Всё место, кроме панелей.
    Maximized,
}

/// Как окно стоит на столе. Переезжает на другой стол таким же.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Kind {
    pub floating: bool,
    pub cover: Option<Cover>,
    /// Место, если окно плавает.
    pub place: Place,
}

/// Плавающее окно.
#[derive(Clone, Copy, Debug)]
struct Floating {
    id: WindowId,
    place: Place,
    /// Держать целиком на мониторе: место пришло из памяти, правила или с
    /// другого монитора. Сдвинули сами — стоит, где поставили.
    fit: bool,
    /// Тянут за край.
    resizing: bool,
}

impl Floating {
    fn new(id: WindowId, place: Place) -> Self {
        Self {
            id,
            place,
            fit: true,
            resizing: false,
        }
    }
}

/// Окно макета, которое тащат мышью: макет его уже отдал, оно едет за
/// курсором поверх всех и встанет туда, куда его бросят.
#[derive(Clone, Copy, Debug)]
struct Lifted {
    id: WindowId,
    rect: Rect,
    /// Сосед в макете до подъёма: бросили мимо окон — встанет рядом с ним.
    before: Option<WindowId>,
    /// Стояло первым: соседа перед ним не было.
    first: bool,
}

/// Шаг, на который команда move двигает плавающее окно: доля монитора.
const NUDGE: i32 = 20;

pub struct Workspace {
    /// Имя стола, если его завело дополнение (спецстол «music»).
    pub name: Option<String>,
    /// Дополнение, что завело стол. Выключат плагин — окна со стола уйдут
    /// на стол в фокусе, а сам стол останется пустым: включат снова — стол
    /// с тем же именем достанется ему же.
    pub owner: Option<&'static str>,
    /// Имя текущего макета.
    pub layout: String,
    /// Макеты, в которых стол уже побывал: вернёшься в макет — окна в нём
    /// стоят как стояли.
    layouts: HashMap<String, Box<dyn Layout>>,
    /// Окна стола в порядке появления.
    pub windows: Vec<WindowId>,
    pub focused: Option<WindowId>,
    /// Последнее окно макета в фокусе: с ним работают команды макета, пока
    /// фокус на плавающем, и к нему возвращается фокус.
    tiled_focus: Option<WindowId>,
    /// Плавающие окна, снизу вверх.
    floating: Vec<Floating>,
    /// Окно, закрывшее собой стол.
    pub cover: Option<(WindowId, Cover)>,
    lifted: Option<Lifted>,
}

impl Workspace {
    pub fn new(name: &str, layout: Box<dyn Layout>) -> Self {
        Self {
            name: None,
            owner: None,
            layout: name.to_string(),
            layouts: HashMap::from([(name.to_string(), layout)]),
            windows: Vec::new(),
            focused: None,
            tiled_focus: None,
            floating: Vec::new(),
            cover: None,
            lifted: None,
        }
    }

    fn current(&mut self) -> &mut dyn Layout {
        self.layouts
            .get_mut(&self.layout)
            .expect("текущий макет всегда создан")
            .as_mut()
    }

    /// Новые настройки макету `name`, если стол в нём бывал.
    pub fn configure_layout(&mut self, name: &str, settings: &Settings) -> Result<(), String> {
        match self.layouts.get_mut(name) {
            Some(layout) => layout.configure(settings),
            None => Ok(()),
        }
    }

    pub fn has_layout(&self, name: &str) -> bool {
        self.layouts.contains_key(name)
    }

    /// Забыть, как окна стояли в макете `name`: его плагин выключили.
    /// Текущий макет не забывается.
    pub fn forget_layout(&mut self, name: &str) {
        if self.layout != name {
            self.layouts.remove(name);
        }
    }

    /// Окно вынуто из макета и едет за мышью.
    pub fn is_lifted(&self, id: WindowId) -> bool {
        self.lifted.is_some_and(|l| l.id == id)
    }

    pub fn is_floating(&self, id: WindowId) -> bool {
        self.floating.iter().any(|f| f.id == id)
    }

    fn floating(&self, id: WindowId) -> Option<&Floating> {
        self.floating.iter().find(|f| f.id == id)
    }

    fn floating_mut(&mut self, id: WindowId) -> Option<&mut Floating> {
        self.floating.iter_mut().find(|f| f.id == id)
    }

    pub fn kind(&self, id: WindowId) -> Kind {
        let floating = self.floating(id);
        Kind {
            floating: floating.is_some(),
            cover: self.cover.filter(|(c, _)| *c == id).map(|(_, c)| c),
            place: floating.map(|f| f.place).unwrap_or_default(),
        }
    }

    /// Место плавающего окна.
    pub fn place(&self, id: WindowId) -> Option<Place> {
        self.floating(id).map(|f| f.place)
    }

    /// Какой размер просить у плавающего окна и тянут ли его за край.
    pub fn request(&self, id: WindowId) -> Option<(Option<Size>, bool)> {
        self.floating(id).map(|f| (f.place.request(), f.resizing))
    }

    /// Новое окно; фокус — ему. Окно в макете открывает стол, закрытый
    /// другим окном: иначе его не было бы видно.
    pub fn add(&mut self, info: &WindowInfo, env: &Env, kind: Kind) {
        self.windows.push(info.id);
        if kind.floating {
            let place = kind.place.fitted(env.area);
            self.floating.push(Floating::new(info.id, place));
        } else {
            let ctx = env.ctx(self.tiled_focus);
            self.current().add(info, &ctx);
        }
        self.focus(info.id);
        if let Some(cover) = kind.cover {
            self.cover = Some((info.id, cover));
        }
    }

    /// Окно пришло без спроса: закреплённое переехало вместе со сменой
    /// стола. Плавающее встаёт поверх остальных, а фокус ему — только если
    /// на столе его ни у кого не было.
    pub fn adopt(&mut self, info: &WindowInfo, env: &Env, kind: Kind) {
        let focused = self.focused;
        self.add(info, env, kind);
        if kind.floating && focused.is_some() {
            self.focused = focused;
        }
    }

    /// Окно закрылось или уходит. Возвращает, как оно стояло.
    pub fn remove(&mut self, id: WindowId, env: &Env) -> Kind {
        let kind = self.kind(id);
        self.windows.retain(|&w| w != id);
        if kind.cover.is_some() {
            self.cover = None;
        }
        let lifted = self.is_lifted(id);
        if lifted {
            // Макет его уже отдал; фокус макета — соседу, у которого стояло.
            let before = self.lifted.take().and_then(|l| l.before);
            if self.tiled_focus == Some(id) {
                self.tiled_focus = before
                    .filter(|b| self.windows.contains(b) && !self.is_floating(*b))
                    .or_else(|| self.tiled().last().copied());
            }
        }
        if kind.floating {
            self.floating.retain(|f| f.id != id);
        } else if !lifted {
            let ctx = env.ctx(self.tiled_focus);
            let next = self.current().remove(id, &ctx);
            if self.tiled_focus == Some(id) {
                self.tiled_focus = next
                    .filter(|n| self.windows.contains(n) && !self.is_floating(*n))
                    .or_else(|| self.tiled().last().copied());
                if let Some(next) = self.tiled_focus {
                    self.current().focus(next);
                }
            }
        }
        if self.focused == Some(id) {
            // Ушло плавающее — фокус следующему плавающему, иначе — окну макета.
            let top = self.floating.last().map(|f| f.id);
            self.focused = if kind.floating {
                top.or(self.tiled_focus)
            } else {
                self.tiled_focus.or(top)
            };
            if let Some(next) = self.focused {
                self.focus(next);
            }
        }
        kind
    }

    fn tiled(&self) -> Vec<WindowId> {
        self.windows
            .iter()
            .copied()
            .filter(|&id| !self.is_floating(id) && !self.is_lifted(id))
            .collect()
    }

    /// Фокус окну: плавающее всплывает наверх, окно макета открывает стол,
    /// закрытый другим окном.
    pub fn focus(&mut self, id: WindowId) {
        self.focused = Some(id);
        if let Some(i) = self.floating.iter().position(|f| f.id == id) {
            let window = self.floating.remove(i);
            self.floating.push(window);
            return;
        }
        self.tiled_focus = Some(id);
        self.current().focus(id);
        if self.cover.is_some_and(|(c, _)| c != id) {
            self.cover = None;
        }
    }

    /// Фокус от наведения курсора: окна не всплывают и не двигаются.
    pub fn hover(&mut self, id: WindowId) {
        self.focused = Some(id);
        if !self.is_floating(id) {
            self.tiled_focus = Some(id);
        }
    }

    /// Закрыть стол окном `id` или открыть обратно (`None`).
    pub fn set_cover(&mut self, id: WindowId, cover: Option<Cover>) {
        match cover {
            Some(cover) => self.cover = Some((id, cover)),
            None if self.cover.is_some_and(|(c, _)| c == id) => self.cover = None,
            None => {}
        }
    }

    /// Окно из макета — плавать, плавающее — обратно в макет.
    pub fn toggle_floating(&mut self, info: &WindowInfo, env: &Env) {
        let id = info.id;
        if self.is_floating(id) {
            self.floating.retain(|f| f.id != id);
            let ctx = env.ctx(self.tiled_focus);
            self.current().add(info, &ctx);
        } else if self.windows.contains(&id) {
            let ctx = env.ctx(self.tiled_focus);
            self.current().remove(id, &ctx);
            if self.tiled_focus == Some(id) {
                self.tiled_focus = self.tiled().last().copied();
            }
            self.floating.push(Floating::new(id, Place::default()));
        }
        self.focus(id);
    }

    pub fn command(&mut self, command: &Command, env: &Env) -> Response {
        if let Some(id) = self.focused
            && self.is_floating(id)
        {
            return self.floating_command(id, command, env);
        }
        let ctx = env.ctx(self.focused);
        let mut response = self.current().command(command, &ctx);
        // Макет дальше идти не может — может, там плавающее окно.
        if let (Response::Ignored, Command::Focus(dir), Some(id)) =
            (response, command, self.focused)
            && let Some(next) = self.nearest(id, *dir, env, true)
        {
            response = Response::Focus(next);
        }
        if let Response::Focus(id) = response
            && self.windows.contains(&id)
        {
            self.focus(id);
        }
        response
    }

    /// Команды плавающему окну ведёт ядро: фокус — к ближайшему окну на
    /// экране, move — сдвиг, center — в середину, grow — больше или меньше
    /// с теми же пропорциями.
    fn floating_command(&mut self, id: WindowId, command: &Command, env: &Env) -> Response {
        match command {
            Command::Focus(dir) => match self.nearest(id, *dir, env, false) {
                Some(next) => {
                    self.focus(next);
                    Response::Focus(next)
                }
                None => Response::Ignored,
            },
            Command::Move(dir) => {
                let size = (env.sizes)(id);
                let step = dir.delta();
                let from = self.floating_loc(id, env, size);
                let to = Point::new(
                    from.x + step.x * env.area.w / NUDGE,
                    from.y + step.y * env.area.h / NUDGE,
                );
                self.move_floating(id, to, env);
                Response::Done
            }
            Command::Custom { name, .. } if name == "center" => {
                if let Some(f) = self.floating_mut(id) {
                    (f.place.x, f.place.y) = (None, None);
                }
                Response::Done
            }
            Command::Custom { name, args } if name == "grow" => {
                match args.first().and_then(|a| a.parse::<f64>().ok()) {
                    Some(step) => self.grow(id, step, env),
                    None => Response::Ignored,
                }
            }
            _ => Response::Ignored,
        }
    }

    /// Ширина больше на долю `step` от ширины монитора, высота — в той же
    /// пропорции. Отступы прежние: окно в углу растёт из угла.
    fn grow(&mut self, id: WindowId, step: f64, env: &Env) -> Response {
        let actual = (env.sizes)(id);
        let Some(f) = self.floating_mut(id) else {
            return Response::Ignored;
        };
        let size = f.place.size_or(actual);
        if size.w <= 0 || size.h <= 0 {
            return Response::Ignored;
        }
        let w = f64::from(size.w) + step * f64::from(env.area.w);
        let scale = w / f64::from(size.w);
        let new = |v: f64, max: i32| (v.round() as i32).clamp(MIN_SIZE, max.max(MIN_SIZE));
        f.place.size = Size::new(
            new(w, env.area.w),
            new(f64::from(size.h) * scale, env.area.h),
        );
        Response::Done
    }

    /// Окно тянут за края `edges`; когда взяли, оно стояло в `from`. Край
    /// напротив стоит на месте. `limits` — наименьший и наибольший размер,
    /// которые просит само окно (0 — не просит).
    pub fn resize(
        &mut self,
        id: WindowId,
        edges: Edges,
        from: Rect,
        delta: Point,
        limits: (Size, Size),
        env: &Env,
    ) -> bool {
        if !self.is_floating(id) {
            // Окно макета: границы двигает макет.
            if !self.windows.contains(&id) || self.is_lifted(id) {
                return false;
            }
            let ctx = env.ctx(self.tiled_focus);
            return self.current().resize(
                id,
                edges,
                env.insets.grow(edges.apply(from, delta)),
                &ctx,
            );
        }
        let Some(f) = self.floating_mut(id) else {
            return false;
        };
        let (min, max) = limits;
        let side = |len: i32, delta: i32, grow: bool, shrink: bool, min: i32, max: i32| {
            let len = match (grow, shrink) {
                (true, _) => len + delta,
                (_, true) => len - delta,
                _ => len,
            };
            let len = len.max(min.max(MIN_SIZE));
            if max > 0 {
                len.min(max.max(MIN_SIZE))
            } else {
                len
            }
        };
        f.place.size = Size::new(
            side(from.w, delta.x, edges.right, edges.left, min.w, max.w),
            side(from.h, delta.y, edges.bottom, edges.top, min.h, max.h),
        );
        let area = env.area;
        let start = |at: i32, origin: i32| Anchor::Start(at - origin);
        let end = |at: i32, len: i32, origin: i32, area_len: i32| {
            Anchor::End(origin + area_len - at - len)
        };
        f.place.x = Some(if edges.left {
            end(from.x, from.w, area.x, area.w)
        } else {
            start(from.x, area.x)
        });
        f.place.y = Some(if edges.top {
            end(from.y, from.h, area.y, area.h)
        } else {
            start(from.y, area.y)
        });
        f.fit = false;
        f.resizing = true;
        true
    }

    /// Отпустили: место снова держится за ближайший край.
    pub fn resize_done(&mut self, id: WindowId, env: &Env) {
        let actual = (env.sizes)(id);
        if let Some(f) = self.floating_mut(id) {
            f.resizing = false;
            let size = f.place.size_or(actual);
            let loc = f.place.resolve(env.area, size, false);
            f.place.set_loc(loc, size, env.area);
        }
    }

    /// Ближайшее видимое окно в сторону `dir`. `only_floating` — макет уже
    /// искал среди своих.
    fn nearest(
        &mut self,
        from: WindowId,
        dir: Direction,
        env: &Env,
        only_floating: bool,
    ) -> Option<WindowId> {
        let rects: Vec<(WindowId, Rect)> = self
            .arrange(env)
            .into_iter()
            .filter(|p| p.id == from || !only_floating || self.is_floating(p.id))
            .map(|p| {
                let size = p.size.unwrap_or_else(|| (env.sizes)(p.id));
                (p.id, Rect::new(p.loc.x, p.loc.y, size.w, size.h))
            })
            .collect();
        neighbor(&rects, from, dir)
    }

    fn floating_loc(&self, id: WindowId, env: &Env, size: Size) -> Point {
        self.floating(id).map_or_else(
            || centered(env.area, size),
            |f| f.place.resolve(env.area, size, f.fit),
        )
    }

    fn move_floating(&mut self, id: WindowId, to: Point, env: &Env) {
        let size = (env.sizes)(id);
        if let Some(f) = self.floating_mut(id) {
            f.place.set_loc(to, size, env.area);
            f.fit = false;
        }
    }

    /// Вынуть окно макета, чтобы тащить мышью: соседи сдвигаются, окно —
    /// поверх всех, размер прежний (`rect`). Окно, закрывшее стол, не
    /// вынимается.
    pub fn lift(&mut self, id: WindowId, rect: Rect, env: &Env) -> bool {
        let covered = self.cover.is_some_and(|(c, _)| c == id);
        if covered || self.lifted.is_some() || self.is_floating(id) || !self.windows.contains(&id) {
            return false;
        }
        let order = self.current().windows();
        let first = order.first() == Some(&id);
        let before = order
            .iter()
            .position(|&w| w == id)
            .and_then(|i| i.checked_sub(1))
            .map(|i| order[i])
            .or_else(|| order.iter().copied().find(|&w| w != id));
        let ctx = env.ctx(self.tiled_focus);
        let next = self.current().remove(id, &ctx);
        if self.tiled_focus == Some(id) {
            self.tiled_focus = next.filter(|n| *n != id);
        }
        self.lifted = Some(Lifted {
            id,
            rect,
            before,
            first,
        });
        true
    }

    /// Окно макета под точкой `at` (координаты `env.area`), кроме `except`.
    fn tiled_at(&mut self, at: Point, except: WindowId, env: &Env) -> Option<WindowId> {
        let ctx = env.ctx(self.tiled_focus);
        self.current()
            .arrange(&ctx)
            .into_iter()
            .rev()
            .filter(|p| p.id != except)
            .find(|p| {
                let size = p.size.unwrap_or_else(|| (env.sizes)(p.id));
                let r = Rect::from_parts(p.loc, size);
                at.x >= r.x && at.x < r.x + r.w && at.y >= r.y && at.y < r.y + r.h
            })
            .map(|p| p.id)
    }

    /// Окно, вынутое из макета (этого стола или другого), бросили в точку
    /// `at`: макет ставит его туда, а не умеет — рядом с окном под точкой.
    pub fn land(&mut self, info: &WindowInfo, at: Point, env: &Env) {
        let id = info.id;
        let lifted = self.lifted.take_if(|l| l.id == id);
        let before = lifted.and_then(|l| l.before);
        if !self.windows.contains(&id) {
            self.windows.push(id);
        }
        let target = self
            .tiled_at(at, id, env)
            .or(before)
            .or(self.tiled_focus)
            .filter(|&t| t != id);
        let ctx = env.ctx(target);
        let layout = self.current();
        if !layout.insert_at(info, at, &ctx) {
            layout.add(info, &ctx);
            // Макет, где окна стоят где угодно, — там, где отпустили.
            if let Some(l) = lifted {
                self.drag(id, Point::new(l.rect.x, l.rect.y), env);
            }
        }
        self.focus(id);
    }

    /// Окно тащат, а стол под ним сменился: принять его с прежнего стола
    /// так, чтобы оно ехало дальше. Окно макета макету не отдаётся — встанет,
    /// когда отпустят; `rect` — где оно сейчас.
    pub fn carry(&mut self, info: &WindowInfo, rect: Rect, kind: Kind, env: &Env) {
        let id = info.id;
        if kind.floating {
            self.add(info, env, kind);
            self.move_floating(id, Point::new(rect.x, rect.y), env);
            return;
        }
        self.windows.push(id);
        self.lifted = Some(Lifted {
            id,
            rect,
            before: self.tiled_focus,
            first: false,
        });
        self.focused = Some(id);
    }

    /// Вынутое окно — обратно, рядом с соседом, у которого стояло.
    pub fn put_back(&mut self, info: &WindowInfo, env: &Env) {
        let Some(lifted) = self.lifted.take_if(|l| l.id == info.id) else {
            return;
        };
        let ctx = env.ctx(lifted.before.or(self.tiled_focus));
        let layout = self.current();
        // Стояло первым — туда же: бросить далеко левее всех окон. Макет, который
        // по точке не ставит, добавит его рядом с соседом.
        let far_left = Point::new(lifted.rect.x - 100_000, lifted.rect.y + lifted.rect.h / 2);
        if !(lifted.first && layout.insert_at(info, far_left, &ctx)) {
            layout.add(info, &ctx);
        }
        if self.focused == Some(info.id) {
            self.focus(info.id);
        }
    }

    pub fn drag(&mut self, id: WindowId, to: Point, env: &Env) -> bool {
        if let Some(lifted) = self.lifted.as_mut().filter(|l| l.id == id) {
            (lifted.rect.x, lifted.rect.y) = (to.x, to.y);
            return true;
        }
        if self.is_floating(id) {
            self.move_floating(id, to, env);
            return true;
        }
        let ctx = env.ctx(self.focused);
        let to = Point::new(to.x - env.insets.left, to.y - env.insets.top);
        self.current().drag(id, to, &ctx)
    }

    /// Где стоят окна, снизу вверх: макет, над ним плавающие, а окно,
    /// закрывшее стол, — вместо макета (или над всеми, если само плавало).
    pub fn arrange(&mut self, env: &Env) -> Vec<Placement> {
        let cover = self.cover.map(|(id, cover)| {
            let rect = match cover {
                Cover::Fullscreen => env.full,
                Cover::Maximized => env.insets.shrink(env.area),
            };
            (id, Placement::tiled(id, rect))
        });
        let mut placements = match cover {
            Some((id, placement)) if !self.is_floating(id) => vec![placement],
            Some(_) => Vec::new(),
            None => {
                let ctx = env.ctx(self.tiled_focus);
                let mut placements = self.current().arrange(&ctx);
                // Макету — окно вместе с украшениями, окну — остальное.
                for p in &mut placements {
                    if let Some(size) = p.size {
                        let rect = env.insets.shrink(Rect::from_parts(p.loc, size));
                        *p = Placement::tiled(p.id, rect);
                    }
                }
                placements
            }
        };
        for f in &self.floating {
            if cover.is_some_and(|(c, _)| c == f.id) {
                continue;
            }
            let size = (env.sizes)(f.id);
            let loc = f.place.resolve(env.area, size, f.fit);
            placements.push(Placement::floating(f.id, loc));
        }
        if let Some((id, placement)) = cover
            && self.is_floating(id)
        {
            placements.push(placement);
        }
        if let Some(lifted) = self.lifted {
            placements.push(Placement::tiled(lifted.id, lifted.rect));
        }
        placements
    }

    /// Куда макет поставит окно, брошенное в `at`. Стол закрыт окном во
    /// весь экран — подсказки нет.
    pub fn drop_hint(&mut self, at: Point, env: &Env) -> Option<Hint> {
        if self.cover.is_some() {
            return None;
        }
        let ctx = env.ctx(self.tiled_focus);
        self.current().drop_hint(at, &ctx)
    }

    /// Полоски вкладок макета после `arrange`. Окно во весь экран или
    /// развёрнутое закрывает макет — и полоски.
    pub fn tab_bars(&self) -> Vec<TabBar> {
        if self.cover.is_some() {
            return Vec::new();
        }
        self.layouts
            .get(&self.layout)
            .map(|l| l.tab_bars())
            .unwrap_or_default()
    }

    /// Переключить стол на макет `name`. `fresh` — его новый экземпляр,
    /// если на этом столе такого макета ещё не было.
    pub fn switch(
        &mut self,
        name: &str,
        fresh: Option<Box<dyn Layout>>,
        info: &dyn Fn(WindowId) -> WindowInfo,
        env: &Env,
    ) {
        if name == self.layout {
            return;
        }
        // Порядок окон в старом макете — его получит новый.
        let order = self.current().windows();
        if let Some(fresh) = fresh {
            self.layouts.entry(name.to_string()).or_insert(fresh);
        }
        self.layout = name.to_string();

        // Плавающих макет не знает.
        let windows = self.tiled();
        let focused = self.tiled_focus;
        let layout = self.current();
        let known = layout.windows();
        // Пока стол был в другом макете, окна открывались и закрывались.
        for &id in &known {
            if !windows.contains(&id) {
                layout.remove(id, &env.ctx(focused));
            }
        }
        // Новые окна — по одному, каждое рядом с предыдущим: так сохраняется
        // порядок, а не всё лепится к окну в фокусе.
        let mut previous = None;
        for id in order
            .into_iter()
            .filter(|id| !known.contains(id) && windows.contains(id))
        {
            layout.add(&info(id), &env.ctx(previous));
            previous = Some(id);
        }
        if let Some(id) = focused {
            layout.focus(id);
        }
    }
}

/// Окно размера `size` посередине `area`.
fn centered(area: Rect, size: Size) -> Point {
    Point::new(
        area.x + (area.w - size.w) / 2,
        area.y + (area.h - size.h) / 2,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(_: WindowId) -> Size {
        Size::new(100, 100)
    }

    fn env() -> Env<'static> {
        Env {
            area: Rect::new(0, 0, 1000, 600),
            full: Rect::new(0, -30, 1000, 630),
            sizes: &size,
            insets: Insets::default(),
        }
    }

    fn layout(plugin: &alchemist_api::Plugin) -> Box<dyn Layout> {
        (plugin.layout().unwrap())(&Settings::default()).unwrap()
    }

    /// Макет считает окно вместе с рамкой, окно получает остальное; во весь
    /// экран рамки нет.
    #[test]
    fn insets_leave_room_for_decorations() {
        let mut ws = Workspace::new("tiling", layout(&alchemist_tiling::PLUGIN));
        ws.add(&WindowInfo::new(WindowId(1)), &env(), Kind::default());
        let plain = ws.arrange(&env())[0];
        let insets = Insets {
            top: 6,
            right: 1,
            bottom: 1,
            left: 1,
        };
        let framed = Env { insets, ..env() };
        let rect = |p: Placement| Rect::from_parts(p.loc, p.size.unwrap());
        assert_eq!(rect(ws.arrange(&framed)[0]), insets.shrink(rect(plain)));
        ws.cover = Some((WindowId(1), Cover::Fullscreen));
        assert_eq!(rect(ws.arrange(&framed)[0]), framed.full);
        ws.cover = Some((WindowId(1), Cover::Maximized));
        assert_eq!(rect(ws.arrange(&framed)[0]), insets.shrink(framed.area));
    }

    #[test]
    fn lifted_window_rides_on_top_and_lands_where_dropped() {
        let mut ws = Workspace::new("scrolling", layout(&alchemist_scrolling::PLUGIN));
        for id in 1..=3 {
            ws.add(&WindowInfo::new(WindowId(id)), &env(), Kind::default());
        }
        ws.focus(WindowId(1));
        let rect = Rect::new(8, 8, 488, 584);
        assert!(ws.lift(WindowId(1), rect, &env()));
        assert!(!ws.lift(WindowId(1), rect, &env()));
        assert_eq!(ws.current().windows(), vec![WindowId(2), WindowId(3)]);
        // Едет поверх всех, прежнего размера.
        assert!(ws.drag(WindowId(1), Point::new(300, 40), &env()));
        let top = *ws.arrange(&env()).last().unwrap();
        assert_eq!(
            top,
            Placement::tiled(WindowId(1), Rect::new(300, 40, 488, 584))
        );
        // Бросили правее середины последней колонки — встаёт в конец.
        ws.land(&WindowInfo::new(WindowId(1)), Point::new(990, 300), &env());
        assert!(!ws.is_lifted(WindowId(1)));
        assert_eq!(
            ws.current().windows(),
            vec![WindowId(2), WindowId(3), WindowId(1)]
        );
        assert_eq!(ws.focused, Some(WindowId(1)));
        // Закрылось, пока его тащили, — макет его не ищет.
        assert!(ws.lift(WindowId(2), rect, &env()));
        ws.remove(WindowId(2), &env());
        // Окна стола — в порядке появления.
        assert_eq!(ws.windows, vec![WindowId(1), WindowId(3)]);
        assert_eq!(ws.current().windows(), vec![WindowId(3), WindowId(1)]);
    }

    /// Окно тащат, а стол сменился: оно едет дальше уже на новом столе.
    #[test]
    fn dragged_window_is_carried_to_another_workspace() {
        let mut from = Workspace::new("scrolling", layout(&alchemist_scrolling::PLUGIN));
        for id in 1..=2 {
            from.add(&WindowInfo::new(WindowId(id)), &env(), Kind::default());
        }
        let mut to = Workspace::new("scrolling", layout(&alchemist_scrolling::PLUGIN));
        to.add(&WindowInfo::new(WindowId(3)), &env(), Kind::default());
        let (id, info) = (WindowId(2), WindowInfo::new(WindowId(2)));
        let rect = Rect::new(300, 40, 488, 584);
        assert!(from.lift(id, rect, &env()));
        // Нажали на окно — фокус ему.
        from.focus(id);

        let kind = from.remove(id, &env());
        to.carry(&info, rect, kind, &env());
        assert_eq!(from.focused, Some(WindowId(1)), "фокус — оставшемуся");
        assert!(to.is_lifted(id));
        assert_eq!(to.focused, Some(id));
        assert_eq!(
            *to.arrange(&env()).last().unwrap(),
            Placement::tiled(id, rect)
        );
        assert!(to.drag(id, Point::new(700, 40), &env()));
        to.land(&info, Point::new(990, 300), &env());
        assert_eq!(to.current().windows(), vec![WindowId(3), id]);

        // Плавающее — плавает и там, на том же месте.
        let floating = Kind {
            floating: true,
            ..Kind::default()
        };
        let info = WindowInfo::new(WindowId(4));
        from.add(&info, &env(), floating);
        let kind = from.remove(WindowId(4), &env());
        to.carry(&info, Rect::new(120, 60, 300, 200), kind, &env());
        let top = *to.arrange(&env()).last().unwrap();
        assert_eq!(top, Placement::floating(WindowId(4), Point::new(120, 60)));
    }

    #[test]
    fn carried_window_lands_under_the_pointer_in_floating_layout() {
        let mut ws = Workspace::new("floating", layout(&alchemist_floating::PLUGIN));
        let info = WindowInfo::new(WindowId(1));
        let rect = Rect::new(320, 90, 400, 300);
        ws.carry(&info, rect, Kind::default(), &env());
        ws.land(&info, Point::new(400, 100), &env());
        assert_eq!(ws.arrange(&env())[0].loc, Point::new(320, 90));
    }

    #[test]
    fn switching_keeps_order_focus_and_old_arrangement() {
        let mut ws = Workspace::new("tiling", layout(&alchemist_tiling::PLUGIN));
        for id in 1..=3 {
            ws.add(&WindowInfo::new(WindowId(id)), &env(), Kind::default());
        }
        ws.focus(WindowId(1));
        let tiled = ws.arrange(&env());

        let info = |id| WindowInfo::new(id);
        ws.switch(
            "scrolling",
            Some(layout(&alchemist_scrolling::PLUGIN)),
            &info,
            &env(),
        );
        assert_eq!(
            ws.current().windows(),
            vec![WindowId(1), WindowId(2), WindowId(3)]
        );
        assert_eq!(ws.focused, Some(WindowId(1)));

        // Окно закрылось, пока стол был в другом макете.
        ws.remove(WindowId(3), &env());
        ws.switch("tiling", None, &info, &env());
        assert_eq!(ws.current().windows(), vec![WindowId(1), WindowId(2)]);
        assert_eq!(ws.arrange(&env())[0], tiled[0]);
    }

    #[test]
    fn closing_focused_window_moves_focus() {
        let mut ws = Workspace::new("scrolling", layout(&alchemist_scrolling::PLUGIN));
        for id in 1..=2 {
            ws.add(&WindowInfo::new(WindowId(id)), &env(), Kind::default());
        }
        ws.remove(WindowId(2), &env());
        assert_eq!(ws.focused, Some(WindowId(1)));
        ws.remove(WindowId(1), &env());
        assert_eq!(ws.focused, None);
    }

    fn ids(placements: &[Placement]) -> Vec<u64> {
        placements.iter().map(|p| p.id.0).collect()
    }

    #[test]
    fn floating_windows_sit_above_the_layout_and_outside_it() {
        let mut ws = Workspace::new("tiling", layout(&alchemist_tiling::PLUGIN));
        ws.add(&WindowInfo::new(WindowId(1)), &env(), Kind::default());
        let dialog = Kind {
            floating: true,
            ..Kind::default()
        };
        ws.add(&WindowInfo::new(WindowId(2)), &env(), dialog);
        ws.add(&WindowInfo::new(WindowId(3)), &env(), Kind::default());
        let placements = ws.arrange(&env());
        assert_eq!(ids(&placements), vec![1, 3, 2]);
        // Плавающее — посередине, размер выбирает само.
        let floating = placements[2];
        assert_eq!(floating.loc, Point::new(450, 250));
        assert_eq!(floating.size, None);
        assert!(!ws.current().windows().contains(&WindowId(2)));

        // Ушло плавающее в фокусе — фокус окну макета.
        ws.focus(WindowId(2));
        assert_eq!(ws.remove(WindowId(2), &env()), dialog);
        assert_eq!(ws.focused, Some(WindowId(3)));

        // Туда и обратно.
        ws.toggle_floating(&WindowInfo::new(WindowId(3)), &env());
        assert!(ws.is_floating(WindowId(3)));
        assert_eq!(ws.current().windows(), vec![WindowId(1)]);
        ws.toggle_floating(&WindowInfo::new(WindowId(3)), &env());
        assert!(!ws.is_floating(WindowId(3)));
        assert_eq!(ws.current().windows().len(), 2);
    }

    #[test]
    fn floating_commands_and_drag() {
        let mut ws = Workspace::new("scrolling", layout(&alchemist_scrolling::PLUGIN));
        let floating = Kind {
            floating: true,
            ..Kind::default()
        };
        ws.add(&WindowInfo::new(WindowId(1)), &env(), floating);
        let moved = ws.command(&Command::Move(Direction::Right), &env());
        assert_eq!(moved, Response::Done);
        assert_eq!(ws.arrange(&env())[0].loc, Point::new(500, 250));
        assert!(ws.drag(WindowId(1), Point::new(10, 20), &env()));
        assert_eq!(ws.arrange(&env())[0].loc, Point::new(10, 20));
        let center = Command::Custom {
            name: "center".into(),
            args: vec![],
        };
        ws.command(&center, &env());
        assert_eq!(ws.arrange(&env())[0].loc, Point::new(450, 250));
    }

    #[test]
    fn cover_hides_the_layout_until_another_window_takes_focus() {
        let mut ws = Workspace::new("tiling", layout(&alchemist_tiling::PLUGIN));
        for id in 1..=2 {
            ws.add(&WindowInfo::new(WindowId(id)), &env(), Kind::default());
        }
        ws.set_cover(WindowId(1), Some(Cover::Fullscreen));
        let placements = ws.arrange(&env());
        assert_eq!(placements, vec![Placement::tiled(WindowId(1), env().full)]);

        ws.set_cover(WindowId(1), Some(Cover::Maximized));
        assert_eq!(ws.arrange(&env())[0].size, Some(Size::new(1000, 600)));

        // Плавающий диалог — поверх, стол остаётся закрытым.
        let dialog = Kind {
            floating: true,
            ..Kind::default()
        };
        ws.add(&WindowInfo::new(WindowId(3)), &env(), dialog);
        assert_eq!(ids(&ws.arrange(&env())), vec![1, 3]);

        // Фокус другому окну макета — стол открыт.
        ws.focus(WindowId(2));
        assert_eq!(ws.cover, None);
        assert_eq!(ids(&ws.arrange(&env())), vec![1, 2, 3]);

        // Переезжает таким же.
        ws.set_cover(WindowId(2), Some(Cover::Fullscreen));
        let kind = ws.remove(WindowId(2), &env());
        assert_eq!(kind.cover, Some(Cover::Fullscreen));
        assert_eq!(ws.cover, None);
    }

    #[test]
    fn resize_keeps_the_opposite_edge() {
        let mut ws = Workspace::new("scrolling", layout(&alchemist_scrolling::PLUGIN));
        let floating = Kind {
            floating: true,
            ..Kind::default()
        };
        ws.add(&WindowInfo::new(WindowId(1)), &env(), floating);
        // Окно 100×100 посередине, в (450, 250). Тянем левый верхний угол.
        let corner = Edges {
            left: true,
            top: true,
            ..Edges::default()
        };
        let from = Rect::new(450, 250, 100, 100);
        let free = (Size::default(), Size::default());
        assert!(ws.resize(
            WindowId(1),
            corner,
            from,
            Point::new(-50, -50),
            free,
            &env()
        ));
        let big = Size::new(150, 150);
        assert_eq!(ws.request(WindowId(1)), Some((Some(big), true)));
        // Правый нижний угол стоит где стоял.
        let sizes = |_: WindowId| big;
        let env150 = Env {
            sizes: &sizes,
            ..env()
        };
        assert_eq!(ws.arrange(&env150)[0].loc, Point::new(400, 200));
        ws.resize_done(WindowId(1), &env150);
        assert_eq!(ws.request(WindowId(1)), Some((Some(big), false)));
        assert_eq!(ws.arrange(&env150)[0].loc, Point::new(400, 200));

        // Меньше, чем просит окно, не сжать.
        let right = Edges {
            right: true,
            ..Edges::default()
        };
        let from = Rect::new(400, 200, 150, 150);
        let limits = (Size::new(60, 0), Size::default());
        ws.resize(
            WindowId(1),
            right,
            from,
            Point::new(-500, 0),
            limits,
            &env150,
        );
        assert_eq!(ws.place(WindowId(1)).unwrap().size, Size::new(60, 150));
    }

    #[test]
    fn grow_keeps_the_corner_and_the_place_travels() {
        let mut ws = Workspace::new("scrolling", layout(&alchemist_scrolling::PLUGIN));
        let pip = Kind {
            floating: true,
            place: Place {
                x: Some(Anchor::End(16)),
                y: Some(Anchor::End(16)),
                size: Size::new(100, 50),
            },
            ..Kind::default()
        };
        ws.add(&WindowInfo::new(WindowId(1)), &env(), pip);
        assert_eq!(ws.arrange(&env())[0].loc, Point::new(884, 484));
        let grow = Command::Custom {
            name: "grow".into(),
            args: vec!["+0.1".into()],
        };
        assert_eq!(ws.command(&grow, &env()), Response::Done);
        assert_eq!(ws.place(WindowId(1)).unwrap().size, Size::new(200, 100));

        // На другой стол — с тем же местом. Монитор меньше: размер ужат,
        // окно целиком на мониторе.
        let kind = ws.remove(WindowId(1), &env());
        assert_eq!(kind.place.x, Some(Anchor::End(16)));
        let area = Rect::new(0, 0, 150, 80);
        let small = Env {
            area,
            full: area,
            sizes: &size,
            insets: Insets::default(),
        };
        let mut other = Workspace::new("scrolling", layout(&alchemist_scrolling::PLUGIN));
        other.add(&WindowInfo::new(WindowId(1)), &small, kind);
        assert_eq!(other.place(WindowId(1)).unwrap().size, Size::new(150, 80));
        assert_eq!(other.arrange(&small)[0].loc, Point::new(34, 0));
        // Сдвинули сами — можно и за край.
        other.drag(WindowId(1), Point::new(-30, 10), &small);
        assert_eq!(other.arrange(&small)[0].loc, Point::new(-30, 10));
    }
}
