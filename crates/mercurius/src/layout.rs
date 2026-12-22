//! Раскладка: группы — ряды и колонки — вкладываются друг в друга, в них
//! стоят виджеты, распорки и разделители. Считает Taffy (flexbox).
//!
//! Отступы и промежутки по умолчанию берутся из темы (`[shape]`), так что
//! плотность всех программ меняется в одном месте.

use taffy::{
    AlignItems, AvailableSpace, Dimension, FlexDirection, LengthPercentage, LengthPercentageAuto,
    NodeId, Overflow, Size, Style, TaffyTree, compute_leaf_layout,
};
use vello_cpu::kurbo::Rect;

use crate::{theme::Shape, widget::Grow};

/// Куда идёт группа.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    /// Слева направо.
    Row,
    /// Сверху вниз.
    Column,
}

/// Как соседи стоят поперёк группы.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Start,
    Center,
    End,
    /// Растянуты на всю ширину колонки (высоту ряда), если сами не задали
    /// размер.
    Stretch,
}

/// Ряд или колонка. Что не задано, берётся из темы.
#[derive(Clone, Debug)]
pub struct Group {
    pub(crate) dir: Dir,
    gap: Option<f64>,
    /// Поперёк (слева и справа) и вдоль (сверху и снизу).
    padding: Option<(f64, f64)>,
    align: Option<Align>,
    grow: bool,
    share: bool,
    width: Option<f64>,
    height: Option<f64>,
    pub(crate) card: bool,
    shrinkable: bool,
    plate: bool,
    pub(crate) outline: bool,
    /// Прокручивается: имя, по которому `Ui` помнит смещение.
    pub(crate) scroll: Option<String>,
    pub(crate) items: Vec<Item>,
}

/// На скольких последних точках ширины содержимого плашка гаснет: видимых
/// модулей уже этого не бывает.
const PLATE_FADE: f64 = 8.0;

impl Group {
    pub fn row() -> Self {
        Self::new(Dir::Row)
    }

    pub fn column() -> Self {
        Self::new(Dir::Column)
    }

    fn new(dir: Dir) -> Self {
        Self {
            dir,
            gap: None,
            padding: None,
            align: None,
            grow: false,
            share: false,
            width: None,
            height: None,
            card: false,
            shrinkable: false,
            plate: false,
            outline: false,
            scroll: None,
            items: Vec::new(),
        }
    }

    /// Промежуток между соседями. По умолчанию — `spacing` из темы.
    pub fn gap(mut self, gap: f64) -> Self {
        self.gap = Some(gap);
        self
    }

    /// Отступ внутри по краям. По умолчанию 0, а у корня и карточки —
    /// `padding` из темы.
    pub fn padding(mut self, padding: f64) -> Self {
        self.padding = Some((padding, padding));
        self
    }

    /// Отступ слева и справа `x`, сверху и снизу `y`: у панели воздух по
    /// бокам, а высоту она отдаёт содержимому.
    pub fn inset(mut self, x: f64, y: f64) -> Self {
        self.padding = Some((x, y));
        self
    }

    /// Как стоят соседи поперёк. По умолчанию в ряду — посередине, в
    /// колонке — растянуты.
    pub fn align(mut self, align: Align) -> Self {
        self.align = Some(align);
        self
    }

    /// Забрать свободное место у родителя.
    pub fn grow(mut self) -> Self {
        self.grow = true;
        self
    }

    /// Делить место родителя поровну с такими же соседями, сколько бы ни
    /// было внутри: края панели одной ширины, и то, что между ними, — ровно
    /// посередине. Уже своего содержимого (без того, что сжимается, —
    /// [`Grow::shrink`]) группа не бывает: в тесноте середина сдвинется,
    /// зато ничто не ляжет друг на друга.
    pub fn share(mut self) -> Self {
        self.share = true;
        self
    }

    /// Группа может стать уже своего содержимого (по умолчанию — нет):
    /// те, кто внутри, сжимаются сами ([`Grow::shrink`]) или обрезаются. Для
    /// окон, содержимое которых должно влезать при любой ширине.
    pub fn shrinkable(mut self) -> Self {
        self.shrinkable = true;
        self
    }

    /// Карточка: подложка цвета `card` со скруглением и отступом внутри.
    pub fn card(mut self) -> Self {
        self.card = true;
        self
    }

    /// Плашка: подложка цвета `card` с рамкой `line`, шириной по
    /// содержимому. Пока в ней ничего не видно, её нет.
    pub fn plate(mut self) -> Self {
        self.plate = true;
        self
    }

    /// Насколько видна плашка, которая легла в `rect`: 0 — внутри пусто (или
    /// группа — не плашка), 1 — целиком. Содержимое схлопывается — плашка
    /// сжимается вместе с ним и под конец гаснет.
    pub(crate) fn plate_shown(&self, rect: Rect) -> f64 {
        if !self.plate {
            return 0.0;
        }
        let content = rect.width() - 2.0 * self.padding.map_or(0.0, |(x, _)| x);
        (content / PLATE_FADE).clamp(0.0, 1.0)
    }

    /// Рамка в точку цвета `line-strong` по краю карточки.
    pub fn outline(mut self) -> Self {
        self.outline = true;
        self
    }

    /// Прокручиваться по вертикали: содержимое раскладывается во всю свою
    /// высоту, группа показывает окно в него, лишнее обрезано. Крутят её
    /// колесо и тачпад над ней, PageUp/PageDown/Home/End и фокус
    /// клавиатуры, ушедший за край; полоса у правого края видна, пока
    /// крутят (анимации `scroll.move` и `scroll.bar`).
    ///
    /// Сама группа берёт столько места, сколько даст родитель (`grow`,
    /// растяжение поперёк ряда), а не по содержимому. `id` — её имя: по
    /// нему `Ui` помнит смещение между пересборками
    /// ([`crate::ui::Ui::rebuild`]), у каждой группы — своё.
    pub fn scroll(mut self, id: &str) -> Self {
        self.scroll = Some(id.into());
        self
    }

    /// Свой размер, точек: у плашки посреди пустого окна (лаунчер).
    pub fn width(mut self, width: f64) -> Self {
        self.width = Some(width);
        self
    }

    pub fn height(mut self, height: f64) -> Self {
        self.height = Some(height);
        self
    }

    /// Те же настройки, без содержимого.
    pub(crate) fn settings(&self) -> Self {
        Self {
            items: Vec::new(),
            ..self.clone()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Item {
    Widget(usize),
    Group(usize),
    /// Забирает свободное место: всё после неё — к дальнему краю.
    Spacer,
    /// Распорка с весом: свободное место между такими делится по весам
    /// (0.37 и 0.63 — плашка чуть выше середины). В сумме весов — не
    /// меньше 1, иначе flexbox раздаст не всё.
    Share(f32),
    /// Тонкая линия поперёк группы.
    Separator,
}

/// Где что оказалось, в точках окна.
#[derive(Debug, Default)]
pub(crate) struct Placed {
    pub widgets: Vec<Rect>,
    pub groups: Vec<Rect>,
    pub separators: Vec<Rect>,
    /// В какой группе каждый разделитель.
    pub separator_groups: Vec<usize>,
    /// Высота содержимого с отступами — у прокручиваемых групп.
    pub content: Vec<f64>,
}

/// Разложить: `groups[0]` — корень размером с окно; `sizes` и `grows` —
/// по виджетам.
pub(crate) fn compute(
    groups: &[Group],
    sizes: &[(f64, f64)],
    grows: &[Grow],
    shape: &Shape,
    size: (f64, f64),
) -> Placed {
    let mut build = Build {
        groups,
        sizes,
        grows,
        shape,
        tree: TaffyTree::new(),
        group_nodes: vec![None; groups.len()],
        children: vec![Vec::new(); groups.len()],
        // Больше окна виджет не бывает: панель задаёт высоту, не он.
        cap: {
            let (x, y) = groups[0].padding.unwrap_or((shape.padding, shape.padding));
            ((size.0 - 2.0 * x).max(0.0), (size.1 - 2.0 * y).max(0.0))
        },
    };
    let root = build.group(0, Some(size));
    let mut placed = Placed {
        widgets: vec![Rect::ZERO; sizes.len()],
        groups: vec![Rect::ZERO; groups.len()],
        separators: Vec::new(),
        separator_groups: Vec::new(),
        content: vec![0.0; groups.len()],
    };
    let space = Size {
        width: AvailableSpace::Definite(size.0 as f32),
        height: AvailableSpace::Definite(size.1 as f32),
    };
    // Виджет, который сжимается, — как текст: хочет свою ширину, но
    // согласен и на меньшую, вплоть до нуля.
    let done = build
        .tree
        .compute_layout_with_measure(root, space, |inputs, _, own, style| {
            let (w, h) = own.map_or((0.0, 0.0), |own| *own);
            compute_leaf_layout(
                inputs,
                style,
                |_, _| 0.0,
                |known, space| Size {
                    width: known.width.unwrap_or(match space.width {
                        AvailableSpace::Definite(max) => w.min(max),
                        AvailableSpace::MinContent => 0.0,
                        AvailableSpace::MaxContent => w,
                    }),
                    height: known.height.unwrap_or(h),
                },
            )
        });
    if done.is_ok() {
        build.place(0, (0.0, 0.0), &mut placed);
    }
    placed
}

/// Сколько места хочет всё содержимое корня, с его отступами: открыть
/// всплывающее ровно по нему.
pub(crate) fn natural(
    groups: &[Group],
    sizes: &[(f64, f64)],
    grows: &[Grow],
    shape: &Shape,
) -> (f64, f64) {
    let mut build = Build {
        groups,
        sizes,
        grows,
        shape,
        tree: TaffyTree::new(),
        group_nodes: vec![None; groups.len()],
        children: vec![Vec::new(); groups.len()],
        cap: (f64::INFINITY, f64::INFINITY),
    };
    let root = build.group(0, Some((0.0, 0.0)));
    let Ok(style) = build.tree.style(root).cloned() else {
        return (0.0, 0.0);
    };
    let auto = Style {
        size: Size::auto(),
        ..style
    };
    let space = Size {
        width: AvailableSpace::MaxContent,
        height: AvailableSpace::MaxContent,
    };
    let done = build.tree.set_style(root, auto).and_then(|()| {
        (build.tree).compute_layout_with_measure(root, space, |inputs, _, own, style| {
            let (w, h) = own.map_or((0.0, 0.0), |own| *own);
            compute_leaf_layout(
                inputs,
                style,
                |_, _| 0.0,
                |known, _| Size {
                    width: known.width.unwrap_or(w),
                    height: known.height.unwrap_or(h),
                },
            )
        })
    });
    if done.is_err() {
        return (0.0, 0.0);
    }
    let rect = build.rect(root, (0.0, 0.0));
    (rect.width(), rect.height())
}

struct Build<'a> {
    groups: &'a [Group],
    sizes: &'a [(f64, f64)],
    grows: &'a [Grow],
    shape: &'a Shape,
    /// У листьев, которые сжимаются, — их желаемый размер.
    tree: TaffyTree<(f32, f32)>,
    group_nodes: Vec<Option<NodeId>>,
    /// Узлы содержимого каждой группы, по порядку `items`.
    children: Vec<Vec<NodeId>>,
    cap: (f64, f64),
}

fn len(v: f64) -> LengthPercentage {
    LengthPercentage::length(v as f32)
}

impl Build<'_> {
    fn group(&mut self, g: usize, root: Option<(f64, f64)>) -> NodeId {
        let groups = self.groups;
        let group = &groups[g];
        let mut children = Vec::with_capacity(group.items.len());
        for item in &group.items {
            let style = match *item {
                Item::Widget(i) => {
                    let (w, h) = self.sizes[i];
                    let size = (w.min(self.cap.0), h.min(self.cap.1));
                    let mut style = leaf(size, self.grows[i], group.dir);
                    if self.grows[i].shrink {
                        style.size.width = Dimension::auto();
                        style.flex_shrink = 1.0;
                        let own = (size.0 as f32, size.1 as f32);
                        let node = self.tree.new_leaf_with_context(style, own);
                        children.push(node.expect("лист раскладки"));
                        continue;
                    }
                    style
                }
                Item::Group(c) => {
                    children.push(self.group(c, None));
                    continue;
                }
                Item::Spacer => Style {
                    flex_grow: 1.0,
                    ..Style::default()
                },
                Item::Share(weight) => Style {
                    flex_grow: weight.max(0.0),
                    ..Style::default()
                },
                Item::Separator => separator(group.dir),
            };
            children.push(self.tree.new_leaf(style).expect("лист раскладки"));
        }
        let gap = len(group.gap.unwrap_or(self.shape.spacing));
        let (pad_x, pad_y) = group.padding.unwrap_or(if root.is_some() || group.card {
            (self.shape.padding, self.shape.padding)
        } else {
            (0.0, 0.0)
        });
        let (pad_x, pad_y) = (len(pad_x), len(pad_y));
        let align = match group.align.unwrap_or(match group.dir {
            Dir::Row => Align::Center,
            Dir::Column => Align::Stretch,
        }) {
            Align::Start => AlignItems::START,
            Align::Center => AlignItems::CENTER,
            Align::End => AlignItems::END,
            Align::Stretch => AlignItems::STRETCH,
        };
        let style = Style {
            flex_direction: match group.dir {
                Dir::Row => FlexDirection::Row,
                Dir::Column => FlexDirection::Column,
            },
            align_items: align,
            gap: Size {
                width: gap,
                height: gap,
            },
            padding: taffy::Rect {
                left: pad_x,
                right: pad_x,
                top: pad_y,
                bottom: pad_y,
            },
            min_size: Size {
                width: match group.width {
                    _ if group.shrinkable => LengthPercentageAuto::length(0.0),
                    // У прокручиваемой нижний предел — не содержимое, а
                    // ноль: без этого колонка со своей шириной сжималась бы
                    // от каждого слова у соседей.
                    Some(w) if group.scroll.is_some() => LengthPercentageAuto::length(w as f32),
                    _ => LengthPercentageAuto::auto(),
                },
                height: LengthPercentageAuto::auto(),
            },
            // Прокручиваемая: своя высота — от родителя, содержимое
            // выходит за неё (место под полосу не берёт — она поверх).
            overflow: taffy::Point {
                x: Overflow::Visible,
                y: if group.scroll.is_some() {
                    Overflow::Scroll
                } else {
                    Overflow::Visible
                },
            },
            scrollbar_width: 0.0,
            // И не выше родителя, даже где он не растягивает детей.
            max_size: Size {
                width: LengthPercentageAuto::auto(),
                height: if group.scroll.is_some() {
                    LengthPercentageAuto::percent(1.0)
                } else {
                    LengthPercentageAuto::auto()
                },
            },
            flex_grow: if group.grow || group.share { 1.0 } else { 0.0 },
            flex_basis: if group.share {
                Dimension::length(0.0)
            } else {
                Dimension::auto()
            },
            size: match root {
                Some((w, h)) => Size {
                    width: Dimension::length(w as f32),
                    height: Dimension::length(h as f32),
                },
                None => Size {
                    width: group
                        .width
                        .map_or(Dimension::auto(), |w| Dimension::length(w as f32)),
                    height: group
                        .height
                        .map_or(Dimension::auto(), |h| Dimension::length(h as f32)),
                },
            },
            ..Style::default()
        };
        let node = self
            .tree
            .new_with_children(style, &children)
            .expect("группа раскладки");
        self.group_nodes[g] = Some(node);
        self.children[g] = children;
        node
    }

    fn rect(&self, node: NodeId, origin: (f64, f64)) -> Rect {
        let l = self.tree.layout(node).expect("посчитано");
        let x = origin.0 + f64::from(l.location.x);
        let y = origin.1 + f64::from(l.location.y);
        Rect::new(
            x,
            y,
            x + f64::from(l.size.width),
            y + f64::from(l.size.height),
        )
    }

    fn place(&self, g: usize, origin: (f64, f64), out: &mut Placed) {
        let Some(node) = self.group_nodes[g] else {
            return;
        };
        let rect = self.rect(node, origin);
        out.groups[g] = rect;
        let inner = (rect.x0, rect.y0);
        for (item, &child) in self.groups[g].items.iter().zip(&self.children[g]) {
            match *item {
                Item::Widget(i) => out.widgets[i] = self.rect(child, inner),
                Item::Group(c) => self.place(c, inner, out),
                Item::Separator => {
                    out.separators.push(self.rect(child, inner));
                    out.separator_groups.push(g);
                }
                Item::Spacer | Item::Share(_) => {}
            }
        }
        if self.groups[g].scroll.is_some() {
            let own = self.tree.layout(node).expect("посчитано");
            let bottom = (self.children[g].iter())
                .filter_map(|&c| self.tree.layout(c).ok())
                .map(|l| l.location.y + l.size.height)
                .fold(own.padding.top, f32::max);
            out.content[g] = f64::from(bottom + own.padding.bottom);
        }
    }
}

/// Виджет: свой размер; если растёт — вдоль группы забирает свободное
/// место, поперёк — растягивается.
fn leaf((w, h): (f64, f64), grow: Grow, dir: Dir) -> Style {
    let (along, across) = match dir {
        Dir::Row => (grow.x, grow.y),
        Dir::Column => (grow.y, grow.x),
    };
    let mut style = Style {
        size: Size {
            width: Dimension::length(w as f32),
            height: Dimension::length(h as f32),
        },
        flex_shrink: 0.0,
        ..Style::default()
    };
    if along {
        style.flex_grow = 1.0;
        style.flex_shrink = 1.0;
    }
    if across {
        style.align_self = Some(AlignItems::STRETCH);
        match dir {
            Dir::Row => {
                style.size.height = Dimension::auto();
                style.min_size.height = LengthPercentageAuto::length(h as f32);
            }
            Dir::Column => {
                style.size.width = Dimension::auto();
                style.min_size.width = LengthPercentageAuto::length(w as f32);
            }
        }
    }
    style
}

/// Разделитель: линия в точку толщиной поперёк группы.
fn separator(dir: Dir) -> Style {
    let (width, height) = match dir {
        Dir::Row => (Dimension::length(1.0), Dimension::auto()),
        Dir::Column => (Dimension::auto(), Dimension::length(1.0)),
    };
    Style {
        size: Size { width, height },
        align_self: Some(AlignItems::STRETCH),
        flex_shrink: 0.0,
        ..Style::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape() -> Shape {
        Shape {
            radius: 8.0,
            padding: 6.0,
            spacing: 8.0,
        }
    }

    #[test]
    fn nested_column_in_a_row() {
        // Корень-колонка: ряд (кнопка, распорка, кнопка), разделитель,
        // ползунок, который растягивается поперёк.
        let mut root = Group::column();
        root.items = vec![Item::Group(1), Item::Separator, Item::Widget(2)];
        let mut row = Group::row();
        row.items = vec![Item::Widget(0), Item::Spacer, Item::Widget(1)];
        let sizes = [(50.0, 20.0), (60.0, 20.0), (100.0, 16.0)];
        let grows = [Grow::NONE, Grow::NONE, Grow::X];
        let placed = compute(&[root, row], &sizes, &grows, &shape(), (300.0, 200.0));
        let [a, b, slider] = placed.widgets[..] else {
            panic!()
        };
        assert_eq!((a.x0, a.y0), (6.0, 6.0));
        // Распорка отодвинула вторую кнопку к правому краю.
        assert_eq!(b.x1, 300.0 - 6.0);
        // Разделитель — на всю ширину колонки, между рядом и ползунком.
        let line = placed.separators[0];
        assert_eq!((line.x0, line.x1, line.height()), (6.0, 294.0, 1.0));
        assert_eq!(line.y0, a.y1 + 8.0);
        assert_eq!(slider.y0, line.y1 + 8.0);
        assert_eq!((slider.x0, slider.x1), (6.0, 294.0));
    }

    #[test]
    fn fixed_size_plate_stays_centered() {
        // Плашка заданного размера посреди пустого окна: распорки по бокам.
        let mut root = Group::column().padding(0.0).align(Align::Center);
        root.items = vec![Item::Spacer, Item::Group(1), Item::Spacer];
        let mut plate = Group::column().width(100.0).height(40.0).card();
        plate.items = vec![Item::Widget(0)];
        let placed = compute(
            &[root, plate],
            &[(10.0, 10.0)],
            &[Grow::NONE],
            &shape(),
            (300.0, 200.0),
        );
        let r = placed.groups[1];
        assert_eq!((r.width(), r.height()), (100.0, 40.0));
        assert_eq!((r.x0, r.y0), (100.0, 80.0));
    }

    #[test]
    fn weighted_spacers_place_the_plate() {
        // Свободно 200 − 40 = 160 точек: сверху доля веса первой распорки.
        for (weight, top) in [(0.0, 0.0), (0.25, 40.0), (0.5, 80.0), (1.0, 160.0)] {
            let mut root = Group::column().gap(0.0).padding(0.0).align(Align::Center);
            root.items = vec![
                Item::Share(weight),
                Item::Group(1),
                Item::Share(1.0 - weight),
            ];
            let plate = Group::column().width(100.0).height(40.0).card();
            let placed = compute(&[root, plate], &[], &[], &shape(), (300.0, 200.0));
            let r = placed.groups[1];
            assert_eq!((r.y0, r.height()), (top, 40.0), "вес {weight}");
        }
    }

    #[test]
    fn shared_groups_split_evenly_whatever_inside() {
        // Ряд из трёх «поровну»: в первом широкий виджет, в третьем — нет.
        let mut root = Group::row().inset(10.0, 0.0).gap(0.0);
        root.items = vec![Item::Group(1), Item::Group(2), Item::Group(3)];
        let mut left = Group::row().share();
        left.items = vec![Item::Widget(0)];
        let mut middle = Group::row().share();
        middle.items = vec![Item::Spacer, Item::Widget(1), Item::Spacer];
        let right = Group::row().share();
        let groups = [root, left, middle, right];
        let placed = compute(
            &groups,
            &[(90.0, 20.0), (40.0, 20.0)],
            &[Grow::NONE, Grow::NONE],
            &shape(),
            (320.0, 30.0),
        );
        let widths: Vec<f64> = placed.groups[1..].iter().map(|r| r.width()).collect();
        assert_eq!(widths, vec![100.0, 100.0, 100.0]);
        // Середина — ровно посередине окна.
        assert_eq!(placed.widgets[1].center().x, 160.0);
    }

    /// Ряд панели: края поровну, середина — по содержимому; у каждой части
    /// — плашка с отступом 6. Ширины виджетов — по частям.
    fn islands(width: f64, left: &[f64], center: &[f64], right: &[f64], grow: Grow) -> Placed {
        let mut root = Group::row()
            .inset(10.0, 6.0)
            .gap(12.0)
            .align(Align::Stretch);
        root.items = vec![Item::Group(1), Item::Group(3), Item::Group(5)];
        let mut groups = vec![root];
        let mut sizes = Vec::new();
        let mut grows = Vec::new();
        for (i, part) in [left, center, right].into_iter().enumerate() {
            let row = || Group::row().gap(0.0).align(Align::Stretch);
            let mut side = if i == 1 { row() } else { row().share() };
            if i == 2 {
                side.items.push(Item::Spacer);
            }
            side.items.push(Item::Group(groups.len() + 1));
            let mut plate = row().inset(6.0, 0.0).plate();
            for (j, w) in part.iter().enumerate() {
                plate.items.push(Item::Widget(sizes.len()));
                sizes.push((*w, 20.0));
                // Последний в левой части — заголовок: сжимается.
                let last = i == 0 && j + 1 == part.len();
                grows.push(if last { grow } else { Grow::Y });
            }
            groups.extend([side, plate]);
        }
        compute(&groups, &sizes, &grows, &shape(), (width, 40.0))
    }

    const SHRINK: Grow = Grow {
        shrink: true,
        ..Grow::Y
    };

    #[test]
    fn plates_hug_their_content() {
        let p = islands(1000.0, &[40.0, 100.0], &[80.0], &[60.0, 60.0], SHRINK);
        let [left, center, right] = [p.groups[2], p.groups[4], p.groups[6]];
        // По содержимому, от своего края экрана, во всю высоту плашки.
        assert_eq!(left, Rect::new(10.0, 6.0, 10.0 + 152.0, 34.0));
        assert_eq!(right, Rect::new(990.0 - 132.0, 6.0, 990.0, 34.0));
        // Часы — ровно посередине, хотя края разные.
        assert_eq!(center, Rect::new(454.0, 6.0, 546.0, 34.0));
        // Модули — вплотную друг к другу и во всю высоту плашки: промежуток
        // у каждого свой, внутри.
        assert_eq!(p.widgets[0], Rect::new(16.0, 6.0, 56.0, 34.0));
        assert_eq!(p.widgets[1].x0, 56.0);
        assert_eq!(p.widgets[4].x1, right.x1 - 6.0);
    }

    #[test]
    fn long_title_shrinks_before_anything_moves() {
        let p = islands(600.0, &[40.0, 900.0], &[80.0], &[60.0], SHRINK);
        let (left, center) = (p.groups[2], p.groups[4]);
        assert_eq!(center.center().x, 300.0, "часы на месте");
        assert_eq!(left.x1, center.x0 - 12.0, "плашка — до середины");
        assert_eq!(p.widgets[0].width(), 40.0, "сжался только заголовок");
        assert_eq!(p.widgets[1].x1, left.x1 - 6.0);
    }

    #[test]
    fn tight_row_moves_the_middle_instead_of_overlapping() {
        // Справа больше, чем в половину экрана: часы уступают место.
        let p = islands(600.0, &[40.0, 200.0], &[80.0], &[300.0], SHRINK);
        let [left, center, right] = [p.groups[2], p.groups[4], p.groups[6]];
        assert_eq!(right.x1, 590.0, "за край экрана не вылезает");
        assert_eq!(right.width(), 312.0);
        assert!(left.x1 + 12.0 <= center.x0, "{left:?} {center:?}");
        assert!(center.x1 + 12.0 <= right.x0, "{center:?} {right:?}");
    }

    #[test]
    fn empty_plate_is_not_shown() {
        let plate = Group::row().inset(6.0, 0.0).plate();
        let shown = |w: f64| plate.plate_shown(Rect::new(0.0, 0.0, w, 28.0));
        assert_eq!(shown(12.0), 0.0, "одни отступы — плашки нет");
        assert_eq!(shown(16.0), 0.5, "схлопывается — гаснет");
        assert_eq!(shown(100.0), 1.0);
        let bare = Group::row().inset(6.0, 0.0);
        assert_eq!(bare.plate_shown(Rect::new(0.0, 0.0, 100.0, 28.0)), 0.0);
        // И в ряду: пустая сторона — без плашки, середина — на месте.
        let p = islands(600.0, &[], &[80.0], &[60.0], SHRINK);
        assert_eq!(plate.plate_shown(p.groups[2]), 0.0);
        assert_eq!(plate.plate_shown(p.groups[6]), 1.0);
        assert_eq!(p.groups[4].center().x, 300.0);
    }

    #[test]
    fn card_has_padding_and_grow_takes_the_rest() {
        let mut root = Group::column();
        root.items = vec![Item::Widget(0), Item::Group(1)];
        let mut card = Group::column().card().grow();
        card.items = vec![Item::Widget(1)];
        let sizes = [(40.0, 20.0), (40.0, 30.0)];
        let grows = [Grow::NONE, Grow::BOTH];
        let placed = compute(&[root, card], &sizes, &grows, &shape(), (200.0, 200.0));
        let card = placed.groups[1];
        assert_eq!((card.y0, card.y1), (6.0 + 20.0 + 8.0, 194.0));
        let list = placed.widgets[1];
        assert_eq!(list, card.inset(-6.0));
    }

    #[test]
    fn scroll_group_takes_the_parent_height_and_keeps_its_content() {
        // Ряд-корень высотой 200: справа — прокручиваемая колонка из пяти
        // виджетов по 60 и распорки в конце, она выше окна.
        let mut root = Group::row().padding(0.0);
        root.items = vec![Item::Group(1)];
        let mut page = Group::column()
            .grow()
            .padding(10.0)
            .gap(5.0)
            .align(Align::Stretch)
            .scroll("page");
        page.items = (0..5).map(Item::Widget).collect();
        page.items.push(Item::Spacer);
        let sizes = [(50.0, 60.0); 5];
        let placed = compute(
            &[root, page],
            &sizes,
            &[Grow::NONE; 5],
            &shape(),
            (300.0, 200.0),
        );
        assert_eq!(placed.groups[1], Rect::new(0.0, 0.0, 300.0, 200.0));
        // Виджеты не сжались: каждый своей высоты, один за другим.
        for (i, w) in placed.widgets.iter().enumerate() {
            assert_eq!(w.height(), 60.0, "{i}: {w:?}");
            assert_eq!(w.y0, 10.0 + i as f64 * 65.0);
        }
        // Содержимое: отступы, пять по 60 и четыре промежутка.
        assert_eq!(
            placed.content[1],
            10.0 + 5.0 * 60.0 + 4.0 * 5.0 + 5.0 + 10.0
        );

        // Колонка-корень: прокручиваемая с `grow` — до низа окна, не выше.
        let mut root = Group::column().padding(0.0).gap(0.0);
        root.items = vec![Item::Widget(0), Item::Group(1)];
        let mut page = Group::column().grow().padding(0.0).scroll("page");
        page.items = (1..6).map(Item::Widget).collect();
        let sizes = [(50.0, 40.0); 6];
        let placed = compute(
            &[root, page],
            &sizes,
            &[Grow::NONE; 6],
            &shape(),
            (300.0, 200.0),
        );
        assert_eq!((placed.groups[1].y0, placed.groups[1].y1), (40.0, 200.0));
        assert_eq!(placed.widgets[5].y1, 40.0 + 5.0 * 40.0 + 4.0 * 8.0);
    }

    #[test]
    fn panel_row_caps_tall_widgets() {
        let mut root = Group::row();
        root.items = vec![Item::Widget(0)];
        let placed = compute(
            &[root],
            &[(30.0, 50.0)],
            &[Grow::NONE],
            &shape(),
            (300.0, 40.0),
        );
        assert_eq!(placed.widgets[0].height(), 28.0);
    }
}
