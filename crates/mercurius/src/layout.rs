//! Раскладка: группы — ряды и колонки — вкладываются друг в друга, в них
//! стоят виджеты, распорки и разделители. Считает Taffy (flexbox).
//!
//! Отступы и промежутки по умолчанию берутся из темы (`[shape]`), так что
//! плотность всех программ меняется в одном месте.

use taffy::{
    AlignItems, AvailableSpace, Dimension, FlexDirection, LengthPercentage, LengthPercentageAuto,
    NodeId, Size, Style, TaffyTree,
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
    pub(crate) outline: bool,
    pub(crate) items: Vec<Item>,
}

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
            outline: false,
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
    /// было внутри: края панели одной ширины, и середина — ровно посередине.
    pub fn share(mut self) -> Self {
        self.share = true;
        self
    }

    /// Карточка: подложка цвета `card` со скруглением и отступом внутри.
    pub fn card(mut self) -> Self {
        self.card = true;
        self
    }

    /// Рамка в точку цвета `line-strong` по краю карточки.
    pub fn outline(mut self) -> Self {
        self.outline = true;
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
    };
    let space = Size {
        width: AvailableSpace::Definite(size.0 as f32),
        height: AvailableSpace::Definite(size.1 as f32),
    };
    if build.tree.compute_layout(root, space).is_ok() {
        build.place(0, (0.0, 0.0), &mut placed);
    }
    placed
}

struct Build<'a> {
    groups: &'a [Group],
    sizes: &'a [(f64, f64)],
    grows: &'a [Grow],
    shape: &'a Shape,
    tree: TaffyTree<()>,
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
                    leaf(size, self.grows[i], group.dir)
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
            flex_grow: if group.grow || group.share { 1.0 } else { 0.0 },
            flex_basis: if group.share {
                Dimension::length(0.0)
            } else {
                Dimension::auto()
            },
            // Поровну — значит поровну, даже если внутри тесно.
            min_size: if group.share {
                Size {
                    width: LengthPercentageAuto::length(0.0),
                    height: LengthPercentageAuto::length(0.0),
                }
            } else {
                Size::auto()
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
                Item::Separator => out.separators.push(self.rect(child, inner)),
                Item::Spacer | Item::Share(_) => {}
            }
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
            &[(200.0, 20.0), (40.0, 20.0)],
            &[Grow::NONE, Grow::NONE],
            &shape(),
            (320.0, 30.0),
        );
        let widths: Vec<f64> = placed.groups[1..].iter().map(|r| r.width()).collect();
        assert_eq!(widths, vec![100.0, 100.0, 100.0]);
        // Середина — ровно посередине окна.
        assert_eq!(placed.widgets[1].center().x, 160.0);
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
