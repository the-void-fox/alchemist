# `today` — что с системой сегодня: коротко о машине и что сломалось.
#
# Проверки — ./today.sh, на bash. Показать их можно двумя способами:
#   today           текстом в терминале; вид — today.sh темы bash, а если его
#                   нет — строгий ./look.sh
#   voiddash today  окном VoidDash (modules/desktop/voiddash.nix): today
#                   отдаёт данные (`today --json`), рисует VoidDash, вид — из
#                   voiddash.nix темы. Это окно открывается при входе
#                   (custom.today.autostart).
{
  config,
  inputs,
  lib,
  pkgs,
  ...
}:

let
  cfg = config.custom.today;
  sal = import ../sal/lib.nix { inherit lib; };

  look = config.custom.voiddash.look.today;

  # Свой app-id — чтобы композитор открыл окно плавающим, а не колонкой.
  # Правила — в hyprstack/extra.lua и niri/config.kdl, а монитор — рядом, в их
  # default.nix; там он назван по имени.
  appId = "alchemist.today";

  today = pkgs.writeShellApplication {
    name = "today";
    runtimeInputs = with pkgs; [
      coreutils
      gawk
      gnugrep
      gnused
      networkmanager
      pciutils
      systemd
      util-linux
    ];
    runtimeEnv = {
      PACKAGES_DATE = toString inputs.nixpkgs.lastModified;
      REMIND_DAYS = toString config.custom.updates.remind;
    };
    # Без errexit: одна неудачная проверка не должна обрывать сводку.
    bashOptions = [ ];
    # Тема — первой: вид по умолчанию добавляет только то, чего в ней нет.
    text = ''
      ${config.custom.shell.pickTheme}
      # shellcheck source=/dev/null
      if [[ -f $__theme_dir/today.sh ]]; then source "$__theme_dir/today.sh"; fi
    ''
    + builtins.readFile ./look.sh
    + builtins.readFile ./today.sh;
  };
in
{
  imports = [
    (sal.system "сводка today" [
      {
        option = "today.autostart";
        name = "Окно при входе";
        help = "Коротко о машине и что сломалось";
        kind.choice = [
          [
            "всегда"
            "always"
          ]
          [
            "если сломалось"
            "problems"
          ]
          [
            "никогда"
            "off"
          ]
        ];
      }
    ])
  ];

  options.custom.today.autostart = lib.mkOption {
    type = lib.types.enum [
      "always"
      "problems"
      "off"
    ];
    default = "always";
    description = ''
      Окно с `today` при входе в сеанс: всегда, только когда что-то
      сломалось (`problems`) или никогда (`off`).
    '';
  };

  options.custom.today.monitor = lib.mkOption {
    type = lib.types.nullOr (lib.types.strMatching "[A-Za-z0-9-]+");
    default = null;
    example = "DP-1";
    description = ''
      Монитор, на котором это окно открывается (имя коннектора, как в
      custom.desktop.monitors). null — на том, где фокус.
    '';
  };

  config = {
    environment.systemPackages = [ today ];

    # Окно: шапка и сводка. Закрывается на q или SUPER+Q.
    programs.voiddash.settings.window.today.layout = [
      {
        type = "header";
        inherit (look) icon greetings subtitle;
      }
      {
        type = "report";
        inherit (look)
          title
          ok
          problems
          loading
          ;
        command = "${lib.getExe today} --json";
      }
    ];

    # От graphical-session.target: его поднимает любая сессия, и к этому
    # моменту композитор уже отдал systemd свой WAYLAND_DISPLAY. Терминал —
    # тот, что в custom.apps.terminal; как в нём открыть окно с app-id, знает
    # voiddash-window (modules/desktop/voiddash.nix).
    systemd.user.services.today = lib.mkIf (cfg.autostart != "off") {
      description = "Сводка today при входе";
      wantedBy = [ "graphical-session.target" ];
      partOf = [ "graphical-session.target" ];
      after = [ "graphical-session.target" ];
      # Без своего PATH: NixOS иначе вписывает в юнит голый coreutils/grep/
      # sed/systemd, и xdg-terminal-exec не видит ни awk, ни терминала
      # (TryExec в .desktop) — «No valid terminal entry». Так служба берёт
      # PATH сеанса, и окно today — такой же терминал, как по бинду.
      enableDefaultPath = false;
      serviceConfig = {
        # Код 1 у ExecCondition тихо отменяет запуск, а `today --check`
        # отвечает 1 как раз, когда что-то сломалось, — отсюда «!».
        ExecCondition = lib.mkIf (
          cfg.autostart == "problems"
        ) "${lib.getExe pkgs.bash} -c '! ${lib.getExe today} --check'";
        ExecStart = "${lib.getExe config.custom.voiddash.launcher} ${appId} today today";
      };
    };
  };
}
