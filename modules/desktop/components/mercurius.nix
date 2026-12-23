# Mercurius — свои виджеты (crates/mercurius). Тема та же, что theme.toml в
# исходниках: custom.mercurius.settings собирается в
# /etc/xdg/mercurius/theme.toml, а выбранное в интерфейсе приходит из Соли
# (sal/mercurius.nix) с приоритетом ниже строк configuration.nix.
#
# Оболочка — панель (mercurius bar), лаунчер (mercurius launcher --daemon),
# обои (mercurius wallpaper), уведомления (mercurius notify) и указатель
# громкости (mercurius osd) — службы systemd сеанса: стартуют с его target и
# уходят вместе с ним. Экран блокировки (mercurius lock) — не служба: его
# запускает композитор (idle, действие lock); модуль заводит ему службу PAM
# mercurius-lock. Настройки ролей — bar.toml, launcher.toml и т. д. в
# /etc/xdg/mercurius, поверх — ~/.config/mercurius/ (образцы — в
# crates/mercurius). Выбранное в интерфейсе для роли — раздел с её именем в
# той же sal/mercurius.nix (bar.position): он идёт в settings роли, тоже ниже
# строк configuration.nix.
{
  config,
  lib,
  options,
  pkgs,
  ...
}:

let
  cfg = config.custom.mercurius;
  sal = import ../../system/sal/lib.nix { inherit lib; };
  toml = pkgs.formats.toml { };

  # Роли: у каждой свои settings и свой раздел в Соли. Этот же список — в
  # crates/mercurius/src/config.rs (ROLES).
  roles = [
    "bar"
    "launcher"
    "wallpaper"
    "notify"
    "osd"
    "lock"
  ];

  # Служба оболочки: живёт, пока жив сеанс; упала — поднимется.
  # KillMode=process: запущенное без композитора (запасной путь лаунчера)
  # остаётся жить, когда службу останавливают.
  shellService = description: args: {
    inherit description;
    partOf = [ cfg.target ];
    after = [ cfg.target ];
    wantedBy = [ cfg.target ];
    unitConfig.ConditionEnvironment = "WAYLAND_DISPLAY";
    # PATH — сеанса, а не узкий служебный (coreutils и systemd): лаунчеру
    # нужны команды и TryExec из .desktop, панели — wpctl.
    environment.PATH = lib.mkForce null;
    serviceConfig = {
      ExecStart = "${lib.getExe pkgs.mercurius} ${args}";
      Restart = "on-failure";
      RestartSec = 1;
      KillMode = "process";
    };
  };

  # Настройки роли: пусто — файла нет, действуют вшитые.
  roleConfig =
    name: settings:
    lib.mkIf (settings != { }) {
      source = toml.generate "mercurius-${name}" settings;
    };
in
{
  imports = [ (sal.moduleWith "mercurius" roles) ];

  options.custom.mercurius = {
    enable = lib.mkEnableOption "Mercurius: виджеты и их общую тему";
    settings = lib.mkOption {
      inherit (toml) type;
      default = { };
      example = {
        colors.accent = "#7aa2f7";
        font.size = 14;
        motion.default.enabled = false;
      };
      description = ''
        Тема, ключи как в crates/mercurius/theme.toml. Что задано здесь,
        закреплено: интерфейс показывает это, но не меняет. Свои умолчания
        модуль задаёт через lib.mkDefault — их интерфейс менять может.
      '';
    };

    target = lib.mkOption {
      type = lib.types.str;
      default = "alchemist-session.target";
      description = ''
        Target сеанса systemd, с которым запускаются панель и лаунчер. Под
        другим композитором — его target (graphical-session.target — во всех
        сеансах сразу).
      '';
    };

    bar = {
      enable = lib.mkEnableOption "панель Mercurius в сеансе (mercurius bar)";
      settings = lib.mkOption {
        inherit (toml) type;
        default = { };
        example = {
          position = "bottom";
          right = [
            "audio"
            "keyboard"
          ];
          clock.seconds = true;
        };
        description = ''
          bar.toml, ключи как в crates/mercurius/bar.toml. Свой
          ~/.config/mercurius/bar.toml — поверх.
        '';
      };
    };

    launcher = {
      enable = lib.mkEnableOption "лаунчер Mercurius в сеансе (mercurius launcher --daemon)";
      settings = lib.mkOption {
        inherit (toml) type;
        default = { };
        example = {
          terminal = [ "foot" ];
          symbols.enable = false;
        };
        description = ''
          launcher.toml, ключи как в crates/mercurius/launcher.toml. Свой
          ~/.config/mercurius/launcher.toml — поверх.
        '';
      };
    };

    wallpaper = {
      enable = lib.mkEnableOption "обои Mercurius в сеансе (mercurius wallpaper)";
      settings = lib.mkOption {
        inherit (toml) type;
        default = { };
        example = {
          kind = "image";
          image = {
            path = "~/Изображения/обои.png";
            gray = true;
          };
        };
        description = ''
          wallpaper.toml, ключи как в crates/mercurius/wallpaper.toml. Свой
          ~/.config/mercurius/wallpaper.toml — поверх.
        '';
      };
    };

    polkit.enable = lib.mkEnableOption ''
      агент polkit Mercurius в сеансе (mercurius polkit): окно пароля, когда
      программе нужно разрешение. Агент в сеансе может быть только один
    '';

    osd = {
      enable = lib.mkEnableOption "указатель громкости и яркости Mercurius в сеансе (mercurius osd)";
      settings = lib.mkOption {
        inherit (toml) type;
        default = { };
        example = {
          position = "top";
          volume-max = 150;
        };
        description = ''
          osd.toml, ключи как в crates/mercurius/osd.toml. Свой
          ~/.config/mercurius/osd.toml — поверх.
        '';
      };
    };

    lock = {
      enable = lib.mkEnableOption ''
        экран блокировки Mercurius (mercurius lock) и его службу PAM
        mercurius-lock. Без службы mercurius lock сеанс не запирает
      '';
      settings = lib.mkOption {
        inherit (toml) type;
        default = { };
        example = {
          layout = "side";
          seconds = true;
          power = [ "suspend" ];
        };
        description = ''
          lock.toml, ключи как в crates/mercurius/lock.toml. Свой
          ~/.config/mercurius/lock.toml — поверх.
        '';
      };
    };

    notify = {
      enable = lib.mkEnableOption "уведомления Mercurius в сеансе (mercurius notify)";
      settings = lib.mkOption {
        inherit (toml) type;
        default = { };
        example = {
          position = "bottom-right";
          timeout = 10;
        };
        description = ''
          notify.toml, ключи как в crates/mercurius/notify.toml. Свой
          ~/.config/mercurius/notify.toml — поверх.
        '';
      };
    };
  };

  config = lib.mkIf cfg.enable (
    lib.mkMerge [
      {
        environment.systemPackages = [ pkgs.mercurius ];
        environment.etc."xdg/mercurius/theme.toml".source =
          toml.generate "mercurius-theme.toml" cfg.settings;
        environment.etc."sal/mercurius.locks.json".text = builtins.toJSON (
          sal.locksWith roles options.custom.mercurius
        );
        # По нему sal freeze раскладывает строки по опциям ролей.
        environment.etc."sal/mercurius.sections.json".text = builtins.toJSON roles;
        # Шрифты темы: Geist и Martian Mono — текст и цифры, Cormorant —
        # крупные надписи (у всех трёх есть кириллица), Noto Sans Symbols и
        # JuliaMono — алхимические знаки (U+1F700) и планеты.
        fonts.packages = with pkgs; [
          geist-font
          martian-mono
          cormorant
          noto-fonts
          julia-mono
        ];
      }
      (lib.mkIf cfg.bar.enable {
        environment.etc."xdg/mercurius/bar.toml" = roleConfig "bar.toml" cfg.bar.settings;
        systemd.user.services.mercurius-bar = shellService "Панель Mercurius" "bar";
      })
      (lib.mkIf cfg.launcher.enable {
        environment.etc."xdg/mercurius/launcher.toml" = roleConfig "launcher.toml" cfg.launcher.settings;
        systemd.user.services.mercurius-launcher = shellService "Лаунчер Mercurius" "launcher --daemon";
      })
      (lib.mkIf cfg.wallpaper.enable {
        environment.etc."xdg/mercurius/wallpaper.toml" = roleConfig "wallpaper.toml" cfg.wallpaper.settings;
        systemd.user.services.mercurius-wallpaper = shellService "Обои Mercurius" "wallpaper";
      })
      (lib.mkIf cfg.osd.enable {
        environment.etc."xdg/mercurius/osd.toml" = roleConfig "osd.toml" cfg.osd.settings;
        systemd.user.services.mercurius-osd = shellService "Указатель громкости и яркости Mercurius" "osd";
      })
      (lib.mkIf cfg.polkit.enable {
        security.polkit.enable = true;
        systemd.user.services.mercurius-polkit = shellService "Агент polkit Mercurius" "polkit";
      })
      (lib.mkIf cfg.lock.enable {
        environment.etc."xdg/mercurius/lock.toml" = roleConfig "lock.toml" cfg.lock.settings;
        # Пароль проверяет PAM: обычная проверка пароля Unix, как у
        # swaylock. Сам экран — не служба: его запускает композитор, а перед
        # сном — mercurius sleep-lock (ключ before-sleep в lock.toml).
        security.pam.services.mercurius-lock = { };
        systemd.user.services.mercurius-sleep-lock = shellService "Блокировка Mercurius перед сном" "sleep-lock";
      })
      (lib.mkIf cfg.notify.enable {
        environment.etc."xdg/mercurius/notify.toml" = roleConfig "notify.toml" cfg.notify.settings;
        # Без файла активации D-Bus: в других сеансах уведомления — их
        # собственные (noctalia и т. п.), сюда их не перетягиваем.
        systemd.user.services.mercurius-notify =
          lib.recursiveUpdate (shellService "Уведомления Mercurius" "notify")
            {
              serviceConfig = {
                Type = "dbus";
                BusName = "org.freedesktop.Notifications";
              };
            };
      })
    ]
  );
}
