# mango — тайлинг на тегах (dwl на wlroots): набор раскладок на выбор и
# обзор окон. Лаунчер и уведомления — components/basics.nix.
{
  config,
  inputs,
  lib,
  pkgs,
  ...
}:

let
  # mango 0.14.4 из замороженного nixpkgs: с 0.16 сменился формат конфига, и
  # config.conf не проходит проверку (exec-once, tagrule, monitorrule и ещё
  # два десятка ключей — «Unknown keyword»).
  mango = inputs.nixpkgs-mango.legacyPackages.${pkgs.stdenv.hostPlatform.system}.mango;

  # Та же сессия, что в пакете, но с выводом в журнал: journalctl --user -t mango
  session = pkgs.symlinkJoin {
    name = "mango-session";
    paths = [ mango ];
    postBuild = ''
      rm -f $out/share/wayland-sessions/mango.desktop
      cat > $out/share/wayland-sessions/mango.desktop <<EOF
      [Desktop Entry]
      Name=Mango
      DesktopNames=mango;wlroots
      Comment=mango (журнал: journalctl --user -t mango)
      Exec=${pkgs.systemd}/bin/systemd-cat -t mango ${mango}/bin/mango
      Type=Application
      EOF
    '';
    # sessionPackages берёт только пакеты с этим атрибутом, а symlinkJoin его
    # не наследует.
    passthru.providedSessions = [ "mango" ];
  };

  layout = pkgs.writeShellApplication {
    name = "mango-layout";
    runtimeInputs = [
      mango # mmsg
      pkgs.gawk
      pkgs.rofi
    ];
    text = builtins.readFile ./mango-layout.sh;
  };

  inherit (config.custom.desktop) cursor;

  # Координаты у mango только неотрицательные: раскладка сдвигается так,
  # чтобы самый левый и самый верхний край пришлись на ноль.
  monitors = lib.attrValues config.custom.desktop.monitors;
  shift = axis: -(lib.foldl' lib.min 0 (map (m: m.${axis}) monitors));
  monitorRules = lib.concatMapStrings (
    m:
    "monitorrule=name:${m.name},width:${toString m.width},height:${toString m.height},"
    + "refresh:${toString m.hz},x:${toString (m.x + shift "x")},y:${toString (m.y + shift "y")},"
    + "scale:${m.scale}\n"
  ) monitors;
in
{
  config = lib.mkIf (lib.elem "mango" config.custom.desktop.sessions) {
    custom.desktop = {
      basics.enable = true;
      screenshot.enable = true;
      wlrPortal.desktops = [ "mango" ]; # mango сам выставляет XDG_CURRENT_DESKTOP=mango
    };

    services.displayManager.sessionPackages = [ session ];

    environment.systemPackages = [
      mango
      layout
      pkgs.brightnessctl # клавиши яркости из config.conf
      pkgs.playerctl # медиаклавиши из config.conf
    ];

    hm = {
      xdg.configFile = {
        "mango/config.conf" = {
          force = true;
          text = ''
            cursor_theme=${cursor.name}
            cursor_size=${toString cursor.size}
            ${monitorRules}
          ''
          + builtins.readFile ./config.conf;
        };

        # Тема rofi — для любого его вызова, не только меню раскладок.
        "rofi/config.rasi" = {
          source = ./rofi.rasi;
          force = true;
        };
      };
    };
  };
}
