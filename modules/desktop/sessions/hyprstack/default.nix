# hyprstack — оболочка над Hyprland: панель, лаунчер, свои диалоги и порталы.
# Hyprland ставит её же модуль, отдельный вход для него не нужен.
{
  config,
  inputs,
  lib,
  pkgs,
  ...
}:

let
  apps = config.custom.apps;
  inherit (config.custom.desktop) wallpaper;

  # ID темы hyprstack — имя файла, если оно вида hyprstack-custom-<16 hex>,
  # иначе sha256 от имени (catalogue() в shell/assets/theme_manager.py).
  # Отсюда «нечитаемые» имена: только так ID предсказуем.
  #   …0c0c0c0cfafafafa — Monochrome: ни одной цветной роли;
  #   …0d0d0d0dfbfbfbfb — Monochrome Signal: цветные ошибка, успех и ANSI.
  themes = lib.mapAttrs' (
    file: _: lib.nameValuePair (lib.removeSuffix ".json" file) ./themes/${file}
  ) (builtins.readDir ./themes);
  theme = "hyprstack-custom-0c0c0c0cfafafafa";
  css = import ./colors.nix themes.${theme};

  vars = import ./vars.nix {
    inherit apps;
    inherit (config.custom.desktop) cursor;
    editor = config.environment.variables.EDITOR;
  };

  # Общее с остальной системой — из Nix: переменные (через PAM они тоже
  # приходят, а так гарантированно доходят до всего, что запускает композитор)
  # и мониторы из пульта.
  fromNix = ''
    hl.env("TERMINAL", "${apps.terminal.command}")
    hl.env("BROWSER", "${apps.browser.command}")
  ''
  + lib.concatMapStrings (m: ''
    hl.monitor({ output = "${m.name}", mode = "${m.mode}", position = "${m.position}", scale = ${m.scale} })
  '') (lib.attrValues config.custom.desktop.monitors)
  + todayRule
  + newsRule
  + autostart;

  # Окна при входе — каждое на свой монитор из пульта; остальное о today — в
  # extra.lua.
  todayRule = lib.optionalString (config.custom.today.monitor != null) ''
    hl.window_rule({ name = "alchemist-today-monitor", match = { class = "^alchemist\\.today$" },
        monitor = "${config.custom.today.monitor}" })
  '';

  # Новости — не забирая фокус. Одного no_initial_focus мало: правило monitor
  # без silent само переводит фокус на тот монитор, и всё, что открывается
  # следом, уходит туда же. Ширина — обычная колонка в пол-экрана: maximize
  # раскладка hyprstack сбрасывает у любого окна в колонке, а во всю ширину —
  # SUPER+R.
  newsRule = lib.optionalString (config.custom.news.monitor != null) ''
    hl.window_rule({ name = "alchemist-news", match = { class = "^alchemist\\.news$" },
        monitor = "${config.custom.news.monitor} silent", no_initial_focus = true })
  '';

  # Автозапуск из пульта. Номер стола — местный, как на панели; в номер
  # Hyprland его переводит сама hyprstack (workspace_base). Правило живёт
  # минуту, так что окна, открытые потом руками, ложатся как обычно.
  #
  # Правило exec_cmd узнаёт окно по метке в окружении его процесса или по
  # номеру процесса. Некоторые браузеры стирают окружение, а окно открывает
  # не тот процесс, что запускали (обёртка, песочница flatpak), — и окно остаётся где
  # попало. Для таких в пульте задают class.
  #
  # hyprland.start приходит с первым кадром первого монитора, а второй (HDMI
  # просыпается дольше) к этому времени может ещё не подключиться. Без него
  # workspace_base даёт 0, и окна уходят на столы первого монитора. Поэтому
  # программу запускаем, когда её монитор уже есть: сразу или после
  # monitor.added, когда hyprstack вернёт на него его столы (через 100 мс).
  # Монитор так и не появился (система на другой машине) — через 8 с
  # запускаем как есть.
  autostart = lib.optionalString (config.custom.desktop.autostart != { }) ''
    hl.on("hyprland.start", function()
        local layouts = hyprstack_layouts
        local waiting = {
    ${
      lib.concatStrings (
        lib.mapAttrsToList (
          monitor: apps:
          lib.concatStrings (
            lib.mapAttrsToList (number: app: ''
              { monitor = "${monitor}", number = ${number}, command = ${builtins.toJSON app.command}${
                lib.optionalString (app.class != null) ", class = ${builtins.toJSON app.class}"
              } },
            '') apps
          )
        ) config.custom.desktop.autostart
      )
    }    }

        local function launch(app)
            local base = layouts and layouts.workspace_base and layouts.workspace_base(app.monitor) or 0
            local rule = { workspace = (base + app.number) .. " silent", maximize = true }
            if app.class then
                rule.match = { class = app.class }
                local placed = hl.window_rule(rule)
                hl.timer(function() placed:set_enabled(false) end, { timeout = 60000, type = "oneshot" })
                hl.exec_cmd(app.command)
            else
                hl.exec_cmd(app.command, rule)
            end
        end

        local function release(all)
            local rest = {}
            for _, app in ipairs(waiting) do
                if all or hl.get_monitor(app.monitor) then launch(app) else rest[#rest + 1] = app end
            end
            waiting = rest
        end

        release(false)
        if #waiting > 0 then
            hl.on("monitor.added", function()
                hl.timer(function() release(false) end, { timeout = 300, type = "oneshot" })
            end)
            hl.timer(function() release(true) end, { timeout = 8000, type = "oneshot" })
        end
    end)
  '';
in
{
  # Модуль лишь объявляет programs.hyprstack.*, включается он ниже.
  imports = [ inputs.hyprstack.nixosModules.default ];

  config = lib.mkIf (lib.elem "hyprstack" config.custom.desktop.sessions) {
    programs.hyprstack.enable = true;

    # Апстримный hyprstack лишь PartOf= к graphical-session.target, но сам его
    # не поднимает, а вручную этот target не запустить. Без него молчит всё,
    # что он запускает: уведомления USBGuard, а с xdg-desktop-portal 1.22 и
    # сами порталы (у них Requisite=). В ветке portals это уже исправлено,
    # повтор здесь — для сборки из апстрима.
    systemd.user.services.hyprstack-session = {
      wants = [ "graphical-session.target" ];
      before = [ "graphical-session.target" ];
    };

    # Порталы — явно. Секция в нижнем регистре: XDG_CURRENT_DESKTOP=Hyprland
    # превращается в hyprland-portals.conf.
    #
    # xdg-desktop-portal-gnome сюда не годится: у него Requisite=
    # graphical-session.target, и пока hyprstack этот target не поднимал (см.
    # hyprstack-session выше), портал падал с «Dependency failed», и выбор
    # файла пропадал во всех программах.
    xdg.portal.config.hyprland = {
      default = [ "gtk" ];
      # Отвечает сама оболочка (её backend живёт в процессе hyprstack-shell);
      # gtk — запасной, пока она не запущена.
      "org.freedesktop.impl.portal.FileChooser" = [
        "hyprstack"
        "gtk"
      ];
      "org.freedesktop.impl.portal.Settings" = [
        "hyprstack"
        "gtk"
      ];
      # Захват экрана умеет только реализация hyprland.
      "org.freedesktop.impl.portal.ScreenCast" = [ "hyprland" ];
      "org.freedesktop.impl.portal.Screenshot" = [ "hyprland" ];
      "org.freedesktop.impl.portal.Secret" = [ "gnome-keyring" ];
      # gtk пересылает уведомления штатному демону, то есть всё той же оболочке.
      "org.freedesktop.impl.portal.Notification" = [ "gtk" ];
      "org.freedesktop.impl.portal.Access" = [ "gtk" ];
    };

    hm =
      { config, lib, ... }:
      {
        imports = [ inputs.hyprstack.homeManagerModules.default ];

        # extraConfig подключается последним — после keybinds.lua и layouts.lua,
        # поэтому перебивает любой бинд.
        programs.hyprstack = {
          enable = true;
          extraConfig = fromNix + builtins.readFile ./extra.lua;
        };

        gtk.gtk3.extraCss = css.gtk3;
        gtk.gtk4.extraCss = css.gtk4;

        xdg.configFile = {
          # force: hyprstack при первом запуске кладёт сюда свой файл, и
          # home-manager отказался бы его заменить.
          "hyprstack/hypr-vars.lua" = {
            text = "return " + lib.generators.toLua { } vars + "\n";
            force = true;
          };
          "gtk-3.0/gtk.css".force = true;
          "gtk-4.0/gtk.css".force = true;
        }
        // lib.mapAttrs' (
          id: file: lib.nameValuePair "hyprstack/themes/${id}.json" { source = file; }
        ) themes;

        # Файловый диалог hyprstack просит иконку по MIME-типу, а запасной —
        # application-x-zerosize (имя из KDE). В Adwaita нет ни того ни другого,
        # и на месте иконок были фиолетово-чёрные заглушки. Хватает одной
        # запасной рядом с темой: иконки ищутся во всех XDG_DATA_DIRS, а правка
        # самого пакета выбила бы из кэша 217 зависимых.
        xdg.dataFile."icons/Adwaita/scalable/mimetypes/application-x-zerosize.svg".source =
          "${pkgs.adwaita-icon-theme}/share/icons/Adwaita/scalable/mimetypes/text-x-generic.svg";

        # Выбранная тема — состояние пользователя (state/scheme.json), её же
        # меняет GUI, поэтому применяется один раз, а не на каждый rebuild.
        # Вручную: hyprstack scheme set -n <ID темы> -m dark
        home.activation.hyprstackTheme = lib.hm.dag.entryAfter [ "linkGeneration" ] ''
          marker="${config.xdg.stateHome}/hyprstack/.monochrome-applied"
          if [ ! -e "$marker" ]; then
            if run ${lib.getExe' config.programs.hyprstack.package "hyprstack"} scheme set -n ${theme} -m dark; then
              run mkdir -p "$(dirname "$marker")"
              run touch "$marker"
            else
              warnEcho "hyprstack: не удалось применить тему ${theme}, примени вручную"
            fi
          fi
        '';

        # Обои тоже выбирают в GUI, и hyprstack помнит путь к файлу. Ставим
        # свои, только если того файла больше нет (или обои не выбирались):
        # иначе пропавшая картинка оставляла чёрный экран. -N — не перекрашивать
        # схему под обои.
        home.activation.hyprstackWallpaper = lib.hm.dag.entryAfter [ "linkGeneration" ] ''
          current=$(cat "${config.xdg.stateHome}/hyprstack/wallpaper/path.txt" 2>/dev/null || true)
          if [ ! -e "$current" ]; then
            run ${lib.getExe' config.programs.hyprstack.package "hyprstack"} wallpaper -N -f ${wallpaper} \
              || warnEcho "hyprstack: не удалось поставить обои, вручную: hyprstack wallpaper -f ${wallpaper}"
          fi
        '';
      };
  };
}
