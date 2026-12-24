# Alchemist — свой композитор (crates/alchemist): раскладку окон дают
# плагины. X11 — через xwayland-satellite, путь к нему зашит в пакет.
# Скриншоты и трансляция экрана — его wlr-screencopy через портал wlroots.
# Конфиг — слоями (crates/alchemist/src/config.rs): custom.alchemist.settings
# собирается в /etc/xdg/alchemist/config.toml, поверх —
# ~/.config/alchemist/config.toml (там мониторы, клавиши, бездействие;
# образец — crates/alchemist/config.toml), поверх — выбор из интерфейса
# (Соль, sal/alchemist.nix). Он же приходит и сюда, с приоритетом ниже
# строк configuration.nix.
{
  config,
  lib,
  options,
  pkgs,
  ...
}:

let
  cfg = config.custom.alchemist;
  sal = import ../../../system/sal/lib.nix { inherit lib; };
  toml = pkgs.formats.toml { };

  # Сессия с выводом в журнал: journalctl --user -t alchemist
  session =
    pkgs.runCommand "alchemist-session"
      {
        passthru.providedSessions = [ "alchemist" ];
      }
      ''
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
  imports = [ (sal.module "alchemist") ];

  options.custom.alchemist.settings = lib.mkOption {
    inherit (toml) type;
    default = { };
    example = {
      animations.default.enabled = false;
      input.focus-follows-mouse = false;
    };
    description = ''
      Конфиг Alchemist, ключи как в crates/alchemist/config.toml. Что задано
      здесь, закреплено: интерфейс показывает это, но не меняет. Своя таблица
      в ~/.config/alchemist/config.toml заменяет одноимённую отсюда целиком.
    '';
  };

  config = lib.mkIf (lib.elem "alchemist" config.custom.desktop.sessions) {
    environment.etc."xdg/alchemist/config.toml" = lib.mkIf (cfg.settings != { }) {
      source = toml.generate "alchemist-config.toml" cfg.settings;
    };
    environment.etc."sal/alchemist.locks.json".text = builtins.toJSON (
      sal.locks options.custom.alchemist.settings
    );

    # Оболочка сеанса: панель, лаунчер (Mod+D), обои, уведомления, указатель
    # громкости, агент polkit и экран блокировки Mercurius (плагин idle: lock-command,
    # Mod+Escape).
    # Выключить — custom.mercurius.bar.enable = false и т. п.
    custom.mercurius = {
      enable = lib.mkDefault true;
      bar.enable = lib.mkDefault true;
      launcher.enable = lib.mkDefault true;
      wallpaper.enable = lib.mkDefault true;
      notify.enable = lib.mkDefault true;
      osd.enable = lib.mkDefault true;
      polkit.enable = lib.mkDefault true;
      lock.enable = lib.mkDefault true;
    };

    environment.systemPackages = [
      pkgs.alchemist
      # Запасной блокировщик: свой — mercurius lock; swaylock — если свой
      # выключен или нужен с другой консоли.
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
