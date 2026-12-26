<p align="center"><img src="assets/logo.svg" width="96" alt="Символ алхимической серы"></p>

<h1 align="center">Alchemist</h1>

<p align="center">Свой рабочий стол на Rust поверх укреплённой NixOS</p>

В одном репозитории три части, которые растут вместе:

- **композитор Alchemist** (Smithay). Раскладку окон дают плагины: колонки как
  в niri, тайлинг как в Hyprland, плавающие окна. Есть спецстолы, обзор,
  память окон, закреплённые окна и анимации — настраиваются слоями, вплоть до
  одного окна;
- **оболочка Mercurius** — своя библиотека виджетов (smithay-client-toolkit,
  Parley, vello_cpu, AccessKit) и программы на ней: панель с треем, лаунчер,
  процедурные обои, уведомления, указатель громкости и яркости. Монохром,
  воздух и алхимические знаки;
- **конфигурация NixOS** для переносной системы на съёмном SSD: LUKS, Secure
  Boot (lanzaboote), укреплённое ядро, USBGuard, DNS через dnscrypt-proxy и
  несколько Wayland-сессий на выбор.

Вокруг них — Соль (Sal): запоминает выбор из интерфейса в Nix-файле, который
можно просто перенести в конфиг; и transmutatio — кривые и анимации, общие у
композитора и оболочки. Каждая возможность выключается: cargo-фичей при сборке
и ключом в конфиге. Комментарии и документация — по-русски.

## Состав

| Часть | Где | Что есть |
|---|---|---|
| Композитор | [crates/alchemist](crates/alchemist/README.md), [plugins/](plugins) | макеты-плагины, спецстолы, обзор, переключатель окон, память окон, бездействие, анимации, IPC, XWayland |
| API плагинов | [crates/alchemist-api](crates/alchemist-api) | трейты макетов и дополнений |
| Оболочка | [crates/mercurius](crates/mercurius/README.md) | панель (столы, часы, звук, сеть, трей, «не беспокоить»…), лаунчер, обои, уведомления, OSD |
| Соль | [crates/sal](crates/sal) | выбор из интерфейса и память программ, слои настроек, слежка за файлами |
| Анимации | [crates/transmutatio](crates/transmutatio) | кривые, Безье, пружины, слои Motion, Tween |
| Система | [modules/](modules), [pkgs/](pkgs) | NixOS: безопасность, переносимость, сессии, программы |

Что ещё не сделано — [TASKS.md](TASKS.md) (ближайшие задачи) и
[ROADMAP.md](ROADMAP.md) (общий список со сравнением с niri, Hyprland и
другими).

## Попробовать

Композитор окном внутри текущего сеанса Wayland, с терминалом внутри:

```bash
nix run github:the-void-fox/alchemist#alchemist -- -- foot
```

Оболочку — внутри него или под любым композитором с wlr-layer-shell:

```bash
nix run github:the-void-fox/alchemist#mercurius -- bar        # панель
nix run github:the-void-fox/alchemist#mercurius -- launcher   # лаунчер
nix run github:the-void-fox/alchemist#mercurius -- wallpaper  # обои
nix run github:the-void-fox/alchemist#mercurius -- gallery    # все виджеты
```

Целиком, как сеанс в окне входа, — через конфигурацию NixOS (ниже).

## Разработка

```bash
nix develop .#alchemist      # Rust и библиотеки для композитора и оболочки
cargo fmt --all
cargo clippy --all-targets
cargo test
nix flake check              # всё, что проверяет CI
```

Как устроена работа и что нельзя делать — [AGENTS.md](AGENTS.md): правила
общие для людей и агентов. Изменения — только пулл-реквестами, по коммиту на задачу.

## Конфигурация NixOS

Это конфигурация, а не дистрибутив. Удобнее брать модули по одному; полный
флейк можно собрать на своей машине после создания локального пульта.

### Где что

```text
configuration.example.nix  публичный пример; копируется в личный configuration.nix
hardware-configuration.example.nix  пример для оценки, не для реального диска
flake.nix                 входы, система, проверки, formatter и devShell rust
ROADMAP.md                что ещё сделать: общий список с образцами
TASKS.md                  ближайшие задачи, по порядку
AGENTS.md                 правила работы для людей и агентов
Cargo.toml                Rust-воркспейс композитора и виджетов
crates/
  alchemist/              композитор: ядро, вывод на мониторы, встроенный конфиг
  alchemist-api/          API плагинов
  mercurius/              виджеты и оболочка: панель, лаунчер, обои, уведомления, OSD
  transmutatio/           анимации и кривые, общие у Alchemist и Mercurius
  sal/                    Соль: выбор из интерфейса и память программ на Nix
plugins/                  плагины: макеты scrolling, tiling, floating; дополнения special, pin, memory, idle
assets/                   логотип и значки крейтов
modules/
  system/                 загрузка, nix, сеть, VPN, пользователь, rebuild, today
  hardware/               переносимость, CPU/IOMMU, диск, видео, периферия
  security/               ядро, sudo/polkit/PAM, USBGuard, резервные копии
  desktop/                сессии, окно входа, приложения по умолчанию, мониторы
  apps/                   программы по назначению и отдельные переключатели
  shell/                  bash, темы и алиасы
pkgs/                     свои пакеты и оверлей
tests/                    Python/Bash-тесты и NixOS VM smoke test
```

Сессия приносит только своё. Например, rofi с mako и портал wlroots включаются
только сессиями, которым они нужны.

## Первый запуск

1. Клонируй репозиторий в каталог, которым владеет обычный пользователь. Для
   `/etc/nixos` это тоже важно: `rebuild` не должен запускаться от root.
2. Скопируй пример, не коммить личный файл:

   ```bash
   cp configuration.example.nix configuration.nix
   sudo nixos-generate-config --show-hardware-config > hardware-configuration.nix
   ```

   В новом `configuration.nix` замени импорт `./hardware-configuration.example.nix`
   на `./hardware-configuration.nix`. Если генератор создал свой `configuration.nix`,
   не переписывай им личный пульт поверх примера.
3. Задай `custom.user`, `networking.hostName`, `custom.hardware.luksName` и
   `custom.hardware.cpuVendor` (`auto`, `intel`, `amd` или `other`). Имя LUKS —
   имя в `/dev/mapper`, не UUID. В `hardware-configuration.nix` можно связать
   его с опцией, как в примере, чтобы не дублировать имя. Для Radeon задай
   `custom.hardware.gpuVendor = "amd"`; NVIDIA Optimus — отдельный opt-in с
   `custom.hardware.nvidia.enable` и PCI ID из `lspci`.
4. Если Secure Boot ещё не настроен, оставь `custom.secureBoot.enable = false`.
   Ключи lanzaboote лежат в `/etc/secureboot`; включай Secure Boot только после
   создания ключей и их регистрации в прошивке.
5. `users.mutableUsers = false`, поэтому пароль должен существовать до первого
   `switch`. Без него вход под пользователем будет невозможен:

   ```bash
   sudo install -d -m 700 /persist/secrets
   umask 077
   nix shell nixpkgs#mkpasswd -c mkpasswd -m yescrypt |
     sudo tee /persist/secrets/<пользователь>-password >/dev/null
   sudo chmod 600 /persist/secrets/<пользователь>-password
   ```

   Хэш пароля не хранится в Git. `root` закрыт; заранее проверь, что можешь
   войти под пользователем, и держи доступ к консоли восстановления.
6. Настрой мониторы, автозапуск, часовой пояс, локаль и пути локальных проектов
   только в `configuration.nix`. Публичные значения по умолчанию — `UTC` и
   `en_US.UTF-8`.
7. Сначала `rebuild build`, затем `rebuild test` или `rebuild boot`. Только
   после проверки — `rebuild switch`.

## Права репозитория

То же из окна — «Настройки» → «Система» → «Пересобрать»: сначала сборка без
прав, потом пароль. Выключить кнопку: `custom.rebuild.window = false;`.

`rebuild` собирает от пользователя, а `sudo` нужен только для активации. Ему
нужны чтение/запись в рабочую копию, включая личный пульт, и доступ к Git для
проверки индекса. Не запускай `rebuild` через `sudo` и не делай `chmod 777`.

Если репозиторий находится в `/etc/nixos`, владелец должен быть твоим
пользователем. Для уже существующего dedicated checkout можно исправить права
один раз: `sudo chown -R "$(id -un):$(id -gn)" /etc/nixos`. Не отключай
`safe.directory` вместо исправления владельца. Если клон находится в другом
каталоге, задай `custom.repo = "/path/to/alchemist";` в личном пульте.

`configuration.nix`, `hardware-configuration.nix` и USB-правила игнорируются
Git. Обычный `nixos-rebuild --flake .#nixos` в Git-рабочей копии их не увидит и
может выбрать публичный пример. Используй `rebuild`: он делает временный снимок
без `.git`, копирует только Git-видимые файлы, три явно разрешённых личных
файла и значения Соли из `sal/`, затем удаляет снимок. Никаких `git add -A` и автоматических коммитов.

## Переключатели программ

Категории по умолчанию выключены, чтобы публичный флейк не утверждал, что у
тебя установлен личный набор ПО. Внутри включённой категории отдельные
программы по умолчанию включены; тяжёлые или сетевые функции — явный opt-in.
Основные консольные утилиты остаются доступными для алиасов, но у каждой есть
свой переключатель.

```nix
custom.apps.ai.enable = true;
custom.apps.ai.ollama.enable = false; # остальные AI-программы остаются
custom.apps.files.enable = true;
custom.apps.files.syncthing.enable = false;
custom.apps.games.enable = true;
custom.apps.games.sunshine.enable = true; # порты только в tailscale0
custom.apps.dev.enable = true;
custom.apps.dev.redot-mcp.enable = true; # тяжёлая сборка, opt-in
custom.apps.tools.enable = true;
custom.apps.tools.xmrig.enable = false; # майнер не запускается автоматически
```

| Категория | Примеры отдельных опций |
|---|---|
| `custom.apps.ai` | `ollama`, `koboldcpp`, `lmstudio`, `simplexity` |
| `custom.apps.dev` | `direnv`, `podman`, `rust`, `python`, `gh`, `vscodium`, `redot`, `redot-mcp` |
| `custom.apps.games` | `steam`, `gamemode`, `wine`, `umu`, `prismlauncher`, `sunshine` |
| `custom.apps.media` | `krita`, `gimp`, `kdenlive`, `obs`, `audacity`, `artcraft.photocraft` |
| `custom.apps.social` | `ayugram`, `void-connect`, `vesktop`, `rustdesk` |
| `custom.apps.files` | `nautilus-terminal`, `sushi`, `gvfs`, `ranger`, `syncthing`, `fragments`; `code-nautilus` требует VSCodium |
| `custom.apps.tools` | `micro`, `bat`, `eza`, `fd`, `neovim`, `obsidian`, `monero-gui`, `xmrig` |
| `custom.apps.votv` | отдельная категория; требует `games.enable` и `games.umu.enable` |

`custom.apps.flatpak.enable = false` отключает Flatpak целиком; отдельные
Flatpak-приложения тогда не устанавливаются. `custom.apps.appimage.enable`
управляет `appimage-run`. Полный список опций — в `modules/apps/`.

## Команды

| Команда | Что делает |
|---|---|
| `rebuild` | собрать и применить; коммита по умолчанию нет |
| `rebuild build` / `test` / `boot` | только собрать / применить до перезагрузки / со следующей загрузки |
| `rebuild --commit --commit-path <файл>` | после switch/boot закоммитить только явно указанный подготовленный файл |
| `rebuild -m "текст" --commit-path <файл>` | то же, с текстом коммита; `--commit-path` можно повторять |
| `rebuild --no-commit` | подавить `autoCommit` и `-m` |
| `update` (`rebuild --update`) | обновить входы и пересобрать; лучше сначала `rebuild build --update` |
| `update --check` | сравнить входы без записи `flake.lock` и пересборки |
| `rebuild -l hyprstack` | локальная копия входа из `custom.rebuild.localInputs` |
| `rebuild -H` | одна тяжёлая сборка на все ядра |
| `desktop-env list` / `add` / `remove` / `set` | сессии в окне входа; читает актуальный пульт |
| `bash-theme list` / `set` | тема терминала: сразу, через Соль; строка `custom.shell.theme` в пульте сильнее |
| `diag > ~/diag.txt` | состояние системы одним текстом |
| `space-report` / `space-report --all` | размеры Nix и Flatpak-приложений |
| `today` | сводка системы и проблем; `--check` и `--json` тоже доступны |
| `vpn` | маршрут, туннели и прокси |
| `secureboot-backup <каталог>` | шифрованная копия ключей Secure Boot |
| `luks-header-backup <каталог> [раздел]` | шифрованная копия заголовка LUKS |
| `nix fmt` | форматирование Nix |
| `nix develop /etc/nixos#rust` | окружение для Rust с графикой |
| `votv` / `votv update` | игра через Proton; обновления требуют закреплённый SHA-256 |

Для коммита сначала `git add -- <файл>`, затем `rebuild switch --commit
--commit-path <файл>`. Чужие staged-файлы не попадают в коммит и остаются в
индексе. `--commit-path` принимает отдельные файлы, не каталоги; игнорируемые
и личные файлы запрещены. `custom.rebuild.autoCommit = true` опционален и тоже
требует `custom.rebuild.commitPaths` или `--commit-path`.

## Проверки перед switch

```bash
nix flake check
nix eval .#nixosConfigurations.example.config.system.build.toplevel.drvPath
nix build .#alchemist           # композитор и его тесты
nix build .#mercurius           # виджеты и их тесты
rebuild build
rebuild test
```

`nix flake check` оценивает публичный пример, Intel/AMD, Secure Boot и отдельные
переключатели; запускает Python/Bash/ShellCheck и VM smoke test с systemd-boot.
VM использует TCG, если KVM недоступен. Для реальной машины `rebuild build`
обязательно: он включает личный пульт и железо. `rebuild test` применяет
конфигурацию до перезагрузки; `rebuild boot` ставит её только на следующую
загрузку. После проверки можно `rebuild switch`.

Откат: `sudo nixos-rebuild switch --rollback` или выбери предыдущее поколение в
загрузчике. Список поколений: `sudo nix-env --list-generations --profile
/nix/var/nix/profiles/system`. Если система не загрузилась, используй меню
загрузчика и `journalctl -b -1 -e` после входа.

## Проверка и восстановление резервных копий

- `luks-header-backup <каталог> [раздел]` сначала создаёт **несуществующий**
  временный путь для `cryptsetup`, затем шифрует заголовок GPG. Проверка:
  `gpg --decrypt '<копия>' >/dev/null`. Копия должна лежать отдельно от диска.
- Перед восстановлением проверь устройство: `lsblk -f` и
  `sudo cryptsetup luksUUID /dev/<раздел>`. Восстановление не туда разрушит
  заголовок. Расшифруй в защищённый временный файл (`umask 077`), затем:
  `sudo cryptsetup luksHeaderRestore /dev/<раздел> --header-backup-file "$tmp"`.
  После этого `shred -u "$tmp"`. Старый пароль остаётся действительным с
  резервной копией заголовка — защищай и её, и пароль.
- `secureboot-backup <каталог>` шифрует `/etc/secureboot`. Проверка:
  `gpg --decrypt '<копия>' | tar -tzf -`. Для восстановления распакуй в
  `/etc/secureboot` только после проверки архива и прав, затем проверь
  `sudo sbctl verify` и регистрацию ключей в прошивке.
- Регулярно проверяй расшифровку и держи пароль GPG отдельно от носителя.

## USBGuard и VotV

USBGuard по умолчанию блокирует новые устройства. «Разрешить» действует на
текущий экземпляр; «Разрешить навсегда» пишет правило в игнорируемый
`modules/security/usbguard/allowed.rules`. Если есть `serial` или `hash`, правило
привязывается к нему. Без них постоянное правило по одному `vendor:product`
разрешит все экземпляры модели; оно отключено по умолчанию. Явный opt-in:
`custom.security.usbguard.allowBroadRules = true`. Старые широкие правила в
личном файле остаются действительными, пока ты их не заменишь.

VotV не запускает скачанный YeetPatch без SHA-256. Для `install`, `update` и
`yeetpatch` задай `custom.apps.votv.yeetpatchHash = "<64 hex>";` и, по
возможности, закреплённый URL версии. Хэш должен быть получен из доверенного
источника; `sha256sum archive.tar` полезен только после независимой проверки
источника. `votv play` уже установленной игры не требует загрузки патчера.

## Приватность и история

Личные файлы исключены из будущих коммитов: `configuration.nix`,
`hardware-configuration.nix`, `modules/security/usbguard/allowed.rules`,
`private/`, `sal/` (выбор из интерфейсов программ), `*.local.nix`, `.env*`, ключи и резервные копии. Проверь:
`git check-ignore -v configuration.nix`. Если файл уже был в Git, одного
`.gitignore` недостаточно: `git rm --cached -- <файл>` снимает его с учёта, но
оставляет на диске. Перед переносом ветки сохрани личные файлы отдельно.

Удаление из текущего дерева не удаляет данные из истории, старых тегов, forks,
кэшей GitHub или уже скачанных клонов. Если в истории были секреты, сначала
отзови/смени их. Переписывание истории требует отдельного согласования,
резервной копии, согласования с участниками и последующего force-push; нельзя
гарантировать удаление уже опубликованных копий. В этой ветке история не
переписывалась.

## Лицензия

GPL-3.0 — текст в [LICENSE](LICENSE).
