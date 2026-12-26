# Окно входа. ryoku — SDDM с темой Ryoku, под стать его экрану блокировки;
# regreet — greetd с ReGreet внутри cage, киоска на один экран.
{
  config,
  lib,
  pkgs,
  ...
}:

let
  cfg = config.custom.desktop;
  ryoku = lib.elem "ryoku" cfg.sessions;
in
{
  options.custom.desktop.greeter = lib.mkOption {
    type = lib.types.enum [
      "regreet"
      "ryoku"
    ];
    default = if ryoku then "ryoku" else "regreet";
    defaultText = "ryoku, если включена эта сессия, иначе regreet";
    description = "Окно входа. Вариант ryoku приходит вместе с сессией ryoku.";
  };

  config = lib.mkMerge [
    {
      assertions = [
        {
          assertion = cfg.greeter == "ryoku" -> ryoku;
          message = ''custom.desktop.greeter = "ryoku" требует сессию ryoku: тема входа — её часть.'';
        }
      ];
    }

    # Тему и список сессий SDDM задаёт модуль Ryoku.
    (lib.mkIf (cfg.greeter == "ryoku") {
      services.displayManager.sddm = {
        enable = true;
        wayland.enable = true;
      };
    })

    (lib.mkIf (cfg.greeter == "regreet") {
      services.displayManager.regreet = {
        enable = true;
        extraCss = ./assets/regreet.css;
        settings.GTK.application_prefer_dark_theme = true;
      };

      services.greetd.settings.default_session.command =
        "env GSK_RENDERER=ngl ${pkgs.cage}/bin/cage -s -- ${pkgs.regreet}/bin/regreet";

      # Обои читает regreet.css отсюда.
      environment.etc."greetd/wallpaper.jpg".source = cfg.wallpaper;

      users.users.greeter.extraGroups = [
        "video"
        "render"
        "input"
      ];
    })
  ];
}
