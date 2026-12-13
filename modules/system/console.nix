{
  config,
  lib,
  pkgs,
  ...
}:

{
  # В шрифте ядра нет кириллицы, и русская локаль в TTY шла ромбиками.
  # Terminus «v» — с кириллицей, 24 px читаются и на 1440p. Раскладка как в
  # Hyprland: CapsLock переключает us/ru. Нужны и при kmscon: им пользуются
  # initrd с паролем LUKS, ранняя загрузка и запасной agetty ниже.
  console = {
    packages = [ pkgs.terminus_font ];
    font = "ter-v24n";
    keyMap = "ruwin_cplk-UTF-8";
  };

  # F2 — kmscon: TTF-шрифт, весь Unicode, раскладки xkb. Сколько консолей и
  # какая занята всегда, решает logind (NAutoVTs, ReserveVT в
  # security/policies.nix); kmscon встаёт на место autovt@ на каждой из них.
  # hwaccel выключен: консоли хватает программной отрисовки, а GL на NVIDIA —
  # лишний повод не подняться.
  #
  # JuliaMono: в нём есть всё, что рисуют темы bash и rebuild, кроме японского
  # и эмодзи, — промпт с ⩊, рамки, Брайль. Добирать недостающее из других
  # шрифтов kmscon умеет плохо: подгоняет их по высоте строки, и ⩊ из
  # Noto Sans Math (у математических шрифтов строка огромная) сжимался в
  # точку. Значки Nerd Font есть только в пропатченных шрифтах, где нет ⩊,
  # поэтому они — отдельным шрифтом. Шрифты из ~/.local/share/fonts kmscon
  # не видит: он работает от root.
  fonts.packages = with pkgs; [
    julia-mono
    nerd-fonts.symbols-only
  ];

  services.kmscon = {
    enable = true;
    config = {
      font-name = "JuliaMono";
      font-size = 14;
      xkb-layout = "us,ru";
      xkb-options = "grp:caps_toggle";
    };
  };

  # F3 — запасной agetty, если kmscon не поднимется. Свой откат у kmscon
  # (OnFailure=getty@%i) здесь не работает: модуль kmscon глушит
  # getty@.service целиком. tty3 выше NAutoVTs, так что logind его не займёт.
  systemd.services.fallback-getty = {
    description = "Запасной agetty на tty3";
    after = [
      "systemd-user-sessions.service"
      "plymouth-quit-wait.service"
      "getty-pre.target"
    ];
    before = [
      "getty.target"
      "rescue.service"
    ];
    conflicts = [ "rescue.service" ];
    wantedBy = [ "getty.target" ];
    unitConfig = {
      IgnoreOnIsolate = true;
      ConditionPathExists = "/dev/tty0";
    };
    # Иначе switch убьёт сессию, открытую на этой консоли.
    restartIfChanged = false;
    serviceConfig = {
      ExecStart = "-${lib.getExe' pkgs.util-linux "agetty"} --login-program ${config.services.getty.loginProgram} --noclear --keep-baud tty3 115200,38400,9600 $TERM";
      Type = "idle";
      Restart = "always";
      RestartSec = 0;
      UtmpIdentifier = "tty3";
      TTYPath = "/dev/tty3";
      TTYReset = true;
      TTYVHangup = true;
      TTYVTDisallocate = true;
      StandardInput = "tty";
      StandardOutput = "tty";
      IgnoreSIGPIPE = false;
      SendSIGHUP = true;
    };
  };
}
