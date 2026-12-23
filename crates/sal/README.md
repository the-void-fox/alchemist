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
| Разделы | `/etc/sal/<программа>.sections.json` (там же) | части программы со своей опцией в Nix: по ним `freeze` раскладывает строки |

## Утилита

```sh
sal set mercurius colors.accent '#7aa2f7'
sal set mercurius font.size 14
sal set mercurius wallpaper.art.style orrery   # раздел части программы
sal get mercurius                # весь файл; --json — для jq
sal forget mercurius colors      # снова как в конфиге
sal freeze mercurius             # строки для configuration.nix
sal freeze mercurius --indent 4  # то же, со сдвигом на 4 пробела (до 80)
sal --state get alchemist        # память программы
sal watch mercurius              # строка на каждое изменение
```

Значение — данные Nix: `13`, `0.5`, `true`, `[ 1 2 ]`, `{ a = 1; }`,
`"текст"`. Что на Nix не похоже (`#7aa2f7`, `1.2.3`), записывается
строкой; `-s` — строкой в любом случае. Ключ — путь, как в Nix:
`windows."org.gnome.Nautilus".size`.

Если программа состоит из частей со своими настройками, у части — раздел в
том же файле, и ключи в нём устроены так же: `get`, `set`, `forget` и
закреплённое работают по пути `bar.position`, а `freeze` печатает раздел
строками для его опции:

```nix
custom.mercurius.settings = {
  stage = "albedo";
};
custom.mercurius.wallpaper.settings = {
  art.style = "orrery";
};
```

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

## Опции NixOS

Программа `system` — не программа, а сама система: ключ — путь опции под
`custom`. Менять можно то, что описал модуль:

```nix
imports = [
  (sal.system "терминал" [
    {
      option = "shell.theme";          # custom.shell.theme
      name = "Тема терминала";
      kind.choice = [ [ "nixi" "nixi" ] [ "hacker" "hacker" ] ];
    }
  ])
];
```

`sal` здесь — `import modules/system/sal/lib.nix`. Виды ручек те же, что у
плагинов Alchemist: `"toggle"`, `"text"`, `"color"`, `choice`, `number`,
`flags`.

`flags` — несколько из списка: значение — список строк (`listOf (enum …)`),
пишется в порядке описания. `min` рядом с `kind` не даёт выключить последние:

```nix
{
  option = "shell.parts";
  name = "Что в подсказке";
  kind.flags = [ [ "путь" "path" ] [ "ветка git" "branch" ] ];
  min = 1;
}
```

`fold = true` у ручек длинной группы сворачивает её под заголовок;
`needs = "apps.games.enable"` — опция, без которой группа ничего не значит:
пока та выключена, заголовок так и говорит.

`mercurius settings` рисует их в разделе «Система», ничего не зная о модуле,
выбор ложится в `sal/system.nix` и попадает в систему с `rebuild`; пока не
попал — строка говорит «ждёт rebuild». Что можно применить сразу, модуль
читает из Соли сам (тема терминала — при запуске bash).

```sh
sal set system shell.theme nixi
sal freeze system                # custom.shell.theme = "nixi";
```

Берутся только описанные опции: чужой ключ в `sal/system.nix` ни на что не
влияет. Защиту (USBGuard, Secure Boot, проверку модулей ядра) так не выносят: файл
Соли может переписать любая программа пользователя.
