<p align="center"><img src="../../assets/transmutatio.svg" width="96" alt="Философский камень — алхимический знак превращения"></p>

# Transmutatio

Анимации, общие для композитора Alchemist и виджетов Mercurius: кривые, время
и плавные переходы. Поэтому `ease-out-cubic` или Безье в конфиге значат одно и
то же и для окна, и для кнопки.

- **Кривые**: `linear`, `ease-out-cubic`, `ease-out-quint`, `ease-out-expo`,
  `ease-in-out-cubic` или кубическая Безье `[x1, y1, x2, y2]`, как в CSS и
  Hyprland.
- **Пружина**: `curve = { spring = 0.6 }`. Число — затухание от 0.2 до 1:
  1 — приходит без проскока, меньше — проскакивает цель и качается. Встаёт
  за `duration`, как и всё остальное.
- **Настройки слоями** (`MotionConfig`): в каждом слое `enabled`, `duration`
  (мс), `curve`, `slowdown`. Следующий слой меняет только то, что задал, так
  что анимацию можно настроить для всего сразу, для вида и для одного
  виджета или окна.
- **`Tween`** — значение, которое едет к цели. Если цель сменилась на ходу,
  оно едет к новой с того места, где оказалось, а пружина — и с той же
  скоростью.

```rust
use std::time::Duration;
use transmutatio::{Motion, MotionConfig, Tween};

let all: MotionConfig = toml::from_str("duration = 200").unwrap();
let this_one: MotionConfig = toml::from_str("enabled = false").unwrap();
let motion = Motion::default().with([&all, &this_one]);

let mut value = Tween::new(0.0);
value.go(1.0, &motion, Duration::ZERO); // выключена — сразу на месте
assert_eq!(value.value(Duration::ZERO), 1.0);
```

## Лицензия

GPL-3.0-or-later.
