# Рабочий стол. Сессия — каталог в ./sessions; включаются они списком
# custom.desktop.sessions в пульте. Общие детали (basics, портал wlroots,
# скриншоты) лежат в ./components и включаются только сессиями, которым нужны.
{
  config,
  lib,
  pkgs,
  ...
}:

let
  available = lib.attrNames (
    lib.filterAttrs (_: type: type == "directory") (builtins.readDir ./sessions)
  );

  sal = import ../system/sal/lib.nix { inherit lib; };

  inherit (config.custom.desktop) sessions;
  conflicts = lib.concatLists (
    lib.mapAttrsToList (
      a: lib.mapAttrsToList (b: why: { inherit a b why; })
    ) config.custom.desktop.conflicts
  );

  # Строка автозапуска: просто команда или команда с классом окна.
  app = lib.types.coercedTo lib.types.str (command: { inherit command; }) (
    lib.types.submodule {
      options = {
        command = lib.mkOption {
          type = lib.types.str;
          description = "Команда.";
        };
        class = lib.mkOption {
          type = lib.types.nullOr lib.types.str;
          default = null;
          description = ''
            Класс окна, регулярное выражение на всё имя; у открытого окна его
            покажет `hyprctl clients`. null — узнавать окно по команде.
          '';
        };
      };
    }
  );
in
{
  imports = [
    ./apps.nix
    ./greeter.nix
    ./monitors.nix
    ./theme.nix
    ./voiddash.nix
    ./components/mercurius.nix
    ./components/basics.nix
    ./components/screenshot
    ./components/wlr-portal.nix
    (sal.system "вход" [
      {
        option = "desktop.sessions";
        name = "Сеансы";
        help = "Что предлагает экран входа";
        kind.flags = map (name: [
          (lib.toSentenceCase name)
          name
        ]) available;
        # Без единого сеанса войти будет не во что.
        min = 1;
      }
    ])
  ]
  ++ map (name: ./sessions/${name}) available;

  options.custom.desktop.autostart = lib.mkOption {
    type = lib.types.attrsOf (lib.types.attrsOf app);
    default = { };
    example = {
      DP-1."1" = "firefox";
      DP-1."2" = {
        command = "foot";
        class = "foot";
      };
    };
    description = ''
      Что запускать при входе: монитор → номер стола на нём → команда. Окна
      открываются развёрнутыми. Поддерживает hyprstack.

      Программе, которая открылась не там, нужен ещё и class: по одной
      команде Hyprland узнаёт не всякое окно.
    '';
  };

  # Сессия объявляет это сама, даже выключенная: desktop-env должен знать о
  # несовместимости раньше, чем её включат.
  options.custom.desktop.conflicts = lib.mkOption {
    type = lib.types.attrsOf (lib.types.attrsOf lib.types.str);
    default = { };
    example.ryoku.hyprstack = "оба пишут в ~/.config/hypr";
    description = ''
      Какие сессии нельзя включить вместе: сессия → другая сессия → почему.
      Достаточно объявить с одной стороны.
    '';
  };

  options.custom.desktop.sessions = lib.mkOption {
    type = lib.types.nonEmptyListOf (lib.types.enum available);
    description = "Сессии в окне входа. Доступны: ${lib.concatStringsSep ", " available}.";
  };

  config = {
    # Последний рубеж: список могли поменять руками или из окна настроек.
    assertions = map (c: {
      assertion = !(lib.elem c.a sessions && lib.elem c.b sessions);
      message = "Сессии ${c.a} и ${c.b} несовместимы: ${c.why}. Оставь одну: desktop-env set …";
    }) conflicts;

    environment.systemPackages = [
      (pkgs.writeShellApplication {
        name = "desktop-env";
        runtimeInputs = with pkgs; [
          coreutils
          gawk
          gnused
          pkgs.sal
        ];
        runtimeEnv = {
          PANEL = "${config.custom.repo}/configuration.nix";
          AVAILABLE = available;
          CURRENT = sessions;
          CONFLICTS = map (c: "${c.a}|${c.b}|${c.why}") conflicts;
        };
        text = builtins.readFile ../system/rebuild/ui.sh + builtins.readFile ./desktop-env.sh;
      })
    ];

    # Electron и Chromium — нативно в Wayland, а не через XWayland с размытым
    # текстом. NIXOS_OZONE_WL понимают обёртки nixpkgs, ELECTRON_* — всё
    # остальное (AppImage, Flatpak).
    environment.sessionVariables = {
      NIXOS_OZONE_WL = "1";
      ELECTRON_OZONE_PLATFORM_HINT = "wayland";
      ELECTRON_ENABLE_WAYLAND_IME = "1";
    };

    # Маршруты порталов каждая сессия задаёт себе сама (xdg.portal.config.<имя>).
    # Общий config.common со звёздочкой перекрывал бы их и отдавал выбор случаю.
    xdg.portal = {
      enable = true;
      extraPortals = [ pkgs.xdg-desktop-portal-gtk ];
    };
  };
}
