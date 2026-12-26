# Самое нужное для композиторов без своей оболочки (niri, mango, driftwm):
# лаунчер и история буфера — rofi, уведомления — mako, блокировка — swaylock.
# Композитор зовёт одну команду, desktop-basics; включают её сами сессии.
{
  config,
  lib,
  pkgs,
  ...
}:

{
  options.custom.desktop.basics.enable = lib.mkEnableOption "лаунчер, уведомления и блокировку без оболочки";

  config = lib.mkIf config.custom.desktop.basics.enable {
    environment.systemPackages = [
      pkgs.wl-clipboard
      (pkgs.writeShellApplication {
        name = "desktop-basics";
        runtimeInputs = with pkgs; [
          cliphist
          mako
          rofi
          swaylock
          wl-clipboard
        ];
        text = ''
          case ''${1:-} in
            start)
              mako &
              exec wl-paste --watch cliphist store
              ;;
            launcher) exec rofi -show drun ;;
            clipboard)
              picked=$(cliphist list | rofi -dmenu) || exit 0
              cliphist decode <<<"$picked" | wl-copy
              ;;
            lock) exec swaylock -f -c 000000 ;;
            *)
              echo "desktop-basics start|launcher|clipboard|lock" >&2
              exit 1
              ;;
          esac
        '';
      })
    ];

    # Без своей службы PAM swaylock не проверит пароль и не разблокирует.
    security.pam.services.swaylock = { };
  };
}
