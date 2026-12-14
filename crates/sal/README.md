<p align="center"><img src="../../assets/sal.svg" width="96" alt="Символ алхимической соли"></p>

# Соль (Sal)

Соль запоминает то, что пользователь выбрал в интерфейсе, и то, что
программы помнят сами. Пишет она на Nix, только данными, поэтому выбор из
интерфейса переносится в `configuration.nix` простым копированием. Почему
устроено именно так — в [DESIGN.md](DESIGN.md).

```nix
# Соль: значения, выбранные в интерфейсе (mercurius).
# Можно править руками, но только данные: без let, функций и import.
# Перенести в конфиг: sal freeze mercurius
{
  colors.accent = "#7aa2f7";
  motion.default.enabled = false;
}
```

## Что где

| | Файл | Что там |
|---|---|---|
| Значения | `$SAL_DIR/<программа>.nix`, без `SAL_DIR` — `~/.config/sal/` | выбор в интерфейсе: перекрывает конфиг программы |
| Память | `~/.local/state/<программа>/state.nix` | что программа запомнила сама; стереть не страшно |
| Закреплённое | `/etc/sal/<программа>.locks.json` (`SAL_LOCKS_DIR`) | ключи, заданные в конфиге Nix, и где: Соль их не меняет |

## Утилита

```sh
sal set mercurius colors.accent '#7aa2f7'
sal set mercurius font.size 14
sal get mercurius                # весь файл; --json — для jq
sal forget mercurius colors      # снова как в конфиге
sal freeze mercurius             # строки для configuration.nix
sal --state get alchemist        # память программы
sal watch mercurius              # строка на каждое изменение
```

Значение — данные Nix: `13`, `0.5`, `true`, `[ 1 2 ]`, `{ a = 1; }`,
`"текст"`. Что на Nix не похоже (`#7aa2f7`, `1.2.3`), записывается
строкой; `-s` — строкой в любом случае. Ключ — путь, как в Nix:
`windows."org.gnome.Nautilus".size`.

## Библиотека

```rust
let values = sal::Values::open("mercurius")?;
values.set("colors.accent", "#7aa2f7")?;
let accent: Option<String> = values.get("colors.accent")?;
let all = values.all()?;           // всё одним набором, поверх конфига
let mut watch = values.watch()?;   // AsFd: в любой цикл событий
if watch.changed()? { /* перечитать */ }
```

Значения идут через serde. Чужие правки в файле — комментарии, порядок,
отступы — остаются: Соль меняет только текст нужного значения. Если в
файле окажется не одни данные (`import`, `let`, функции), Соль его не
тронет и скажет, на какой он строке.

## Лицензия

GPL-3.0-or-later.
