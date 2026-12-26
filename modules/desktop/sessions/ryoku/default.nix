# Ryoku (ryoku.dev) — готовая оболочка поверх niri: панель, лаунчер, экран
# блокировки, обои, магазин тем и окно настроек. Hyprland с ней не ставится.
#
# При каждом входе Ryoku раскладывает свои файлы по ~/.config (niri, hypr,
# kitty, btop, fish, gtk и другие). Прежние он один раз копирует в
# ~/.local/state/ryoku/nix/backups.
#
# Настройки из интерфейса — его собственные (~/.config/ryoku), а мониторы,
# раскладка клавиатуры и правила окон ниже — из Nix.
{
  config,
  inputs,
  lib,
  pkgs,
  ...
}:

let
  inherit (config.custom.desktop) monitors sessions;

  outputs = lib.concatMapStrings (m: ''
    output "${m.name}" {
        mode "${m.mode}"
        scale ${m.scale}
        position x=${toString m.x} y=${toString m.y}
    }
  '') (lib.attrValues monitors);

  # niri читает этот файл последним: он сильнее и окна настроек Ryoku.
  user = ''
    input {
        keyboard {
            xkb {
                layout "us,ru"
            }
        }
    }

    binds {
        Mod+Z { switch-layout "next"; }
    }

    // Менеджеры паролей не попадают в запись экрана.
    window-rule {
        match app-id=r#"^org\.keepassxc\.KeePassXC$"#
        match app-id=r#"^org\.gnome\.World\.Secrets$"#
        block-out-from "screen-capture"
    }

    // Сводка today при входе — плавающим окном.
    window-rule {
        match app-id=r#"^alchemist\.today$"#
        open-floating true
        default-column-width { fixed 960; }
        default-window-height { fixed 720; }
    ${
      lib.optionalString (config.custom.today.monitor != null) ''
        open-on-output "${config.custom.today.monitor}"
      ''
    }}
  ''
  # Новости — не забирая фокус.
  + lib.optionalString (config.custom.news.monitor != null) ''

    window-rule {
        match app-id=r#"^alchemist\.news$"#
        open-on-output "${config.custom.news.monitor}"
        open-focused false
    }
  '';
in
{
  # Модуль лишь объявляет programs.ryoku.*, включается он ниже.
  imports = [ inputs.ryoku.nixosModules.default ];

  options.custom.desktop.ryoku.locate = lib.mkEnableOption ''
    определение места для Ryoku: погода — по IP-адресу (ipwho.is), праздники в
    календаре — по стране из языка системы (nagerholidays.com). Без него погода
    появится, когда в настройках Ryoku указан город
  '';

  config = lib.mkMerge [
    {
      custom.desktop.conflicts.ryoku = {
        hyprstack = "Ryoku при входе перезаписывает ~/.config/hypr";
      };
    }
    (lib.mkIf (lib.elem "ryoku" sessions) {
      programs.ryoku = {
        enable = true;
        hyperionNiriOnly.enable = true;
        defaultCompositor = "niri";

        # Программы — забота modules/apps, а не оболочки.
        optionalApps = [ ];
        # Помощник с ИИ по выделенному тексту.
        oniHelper.enable = false;

        # Ключ чужого кэша дал бы его хозяевам подменить любой пакет системы.
        # Цена — Ryoku собирается здесь.
        binaryCache.enable = false;

        # Обновляет систему только rebuild. Кнопка Ryoku собрала бы флейк из Git,
        # а там публичный пример: такая система не загрузится. В пустом каталоге
        # нет flake.lock, и кнопка честно отказывает.
        updateFlake = "${pkgs.emptyDirectory}";
      };

      # Ryoku предлагает fish; здесь bash со своими темами (modules/shell).
      users.defaultUserShell = pkgs.bashInteractive;

      systemd.user = {
        # Ставил бы при входе программу из ветки main на GitHub, мимо flake.lock.
        services.ryoku-hyperion-apps.enable = false;
        # Каждые 10 минут ходил бы в сеть с ключами Claude и Codex.
        timers.ryoku-ai-usage.enable = false;
        # Агент Bluetooth — только в сеансе Ryoku, у остальных свой.
        services.ryoku-bt-agent = {
          wantedBy = lib.mkForce [ "ryoku-session.target" ];
          partOf = [ "ryoku-session.target" ];
        };
      };

      # Без спроса Ryoku при каждом входе узнаёт город по IP, а выключателя у
      # него нет. Имена закрыты для всей системы: больше они ничему не нужны.
      networking.hosts = lib.mkIf (!config.custom.desktop.ryoku.locate) {
        "0.0.0.0" = [
          "ipwho.is"
          "nagerholidays.com"
        ];
      };

      # Ryoku ставит "always": знакомое устройство могло бы молча связаться заново.
      hardware.bluetooth.settings.General.JustWorksRepairing = "never";

      # Крышкой ноутбука ведает custom.hardware.lid.
      environment.etc."systemd/logind.conf.d/10-ryoku-lid.conf".enable = false;

      # Оба правила стоят раньше правил Ryoku, поэтому решают они.
      #
      # Страницы «Часовой пояс» и «Ryoku apps» правят /etc/nixos и от root зовут
      # nixos-rebuild switch — снова публичный пример (см. updateFlake), а путь у
      # них зашит. Запрещено совсем: поменять это можно в пульте.
      #
      # Менять DNS, Wi-Fi, Docker и экран входа Ryoku разрешает без пароля. Здесь
      # пароль спросят.
      security.polkit.extraConfig = lib.mkBefore ''
        polkit.addRule(function(action, subject) {
          if (action.id !== "org.freedesktop.policykit.exec") return;
          var program = action.lookup("program") || "";
          if (/-ryoku-save-(timezone|apps)$/.test(program)) return polkit.Result.NO;
          if (/\/ryoku-(dns|docker|wifi-backend|wifi-regdom|sddm-session|sddm-theme-apply)$/.test(program)) {
            return polkit.Result.AUTH_ADMIN;
          }
        });
      '';

      hm =
        { config, lib, ... }:
        {
          xdg.configFile = {
            "niri/user.kdl" = {
              text = user;
              force = true;
            };
            "niri/monitors_user.kdl" = {
              text = outputs;
              force = true;
            };
            # Эти файлы Ryoku заменяет своими; без force home-manager на
            # следующем rebuild отказался бы вернуть ссылки.
            "gtk-3.0/settings.ini".force = true;
            "gtk-4.0/settings.ini".force = true;
          };

          # Связку ключей не трогать: по умолчанию Ryoku завёл бы хранилище без
          # пароля, где секреты лежат открытым текстом. Дальше решает его окно
          # настроек, поэтому файл пишется один раз.
          home.activation.ryokuKeyring = lib.hm.dag.entryAfter [ "writeBoundary" ] ''
            keyring="${config.xdg.configHome}/ryoku/keyring.json"
            if [ ! -e "$keyring" ]; then
              run mkdir -p "$(dirname "$keyring")"
              run cp --no-preserve=mode ${pkgs.writeText "keyring.json" ''{"mode":"ask"}''} "$keyring"
            fi
          '';
        };
    })
  ];
}
