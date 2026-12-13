# Alchemist — свой композитор (crates/alchemist): раскладку окон дают
# плагины. X11 — через xwayland-satellite, путь к нему зашит в пакет.
# Скриншоты и трансляция экрана — его wlr-screencopy через портал wlroots.
# Мониторы, клавиши и бездействие — в
# ~/.config/alchemist/config.toml, образец — crates/alchemist/config.toml.
{
  config,
  lib,
  pkgs,
  ...
}:

let
  # Сессия с выводом в журнал: journalctl --user -t alchemist
  session = pkgs.runCommand "alchemist-session" {
    passthru.providedSessions = [ "alchemist" ];
  } ''
    mkdir -p $out/share/wayland-sessions
    cat > $out/share/wayland-sessions/alchemist.desktop <<EOF
    [Desktop Entry]
    Name=Alchemist
    DesktopNames=alchemist
    Comment=Alchemist (журнал: journalctl --user -t alchemist)
    Exec=${pkgs.systemd}/bin/systemd-cat -t alchemist ${pkgs.alchemist}/bin/alchemist
    Type=Application
    EOF
  '';
in
{
  config = lib.mkIf (lib.elem "alchemist" config.custom.desktop.sessions) {
    environment.systemPackages = [
      pkgs.alchemist
      # Блокировщик по умолчанию ([idle] lock-command, Mod+Escape), пока нет
      # своего.
      pkgs.swaylock
    ];
    services.displayManager.sessionPackages = [ session ];

    # Alchemist запускает его сам, отдав systemd свой дисплей
    # (crates/alchemist/src/session.rs), и останавливает при выходе. Без
    # graphical-session.target молчат службы сеанса, а с xdg-desktop-portal
    # 1.22 и сами порталы (у них Requisite=).
    systemd.user.targets.alchemist-session = {
      description = "Сеанс Alchemist";
      bindsTo = [ "graphical-session.target" ];
      wants = [ "graphical-session-pre.target" ];
      after = [ "graphical-session-pre.target" ];
      before = [ "graphical-session.target" ];
    };

    # Снимки и трансляция экрана: Alchemist отдаёт картинку по
    # zwlr_screencopy, портал wlroots забирает её для браузеров, OBS и звонков.
    custom.desktop.wlrPortal.desktops = [ "alchemist" ];
    # Без своей службы PAM swaylock не проверит пароль и не разблокирует.
    security.pam.services.swaylock = { };
  };
}
