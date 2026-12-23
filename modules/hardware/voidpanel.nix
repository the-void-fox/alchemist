# Стрим-панель Mad Dog GK150K — драйвер VoidPanel (свой проект, вход `voidpanel`).
#
# Раскладка кнопок — здесь, оформление — из темы оболочки:
# modules/shell/themes/<тема>/voidpanel.nix (поверх этих настроек). Поэтому
# `bash-theme set` перекрашивает и панель: конфиг меняется, демон замечает это сам.
# Поля — как в config.toml, справка: config.example.toml в проекте.
# Посмотреть, как выйдет, без панели: `voidpanel preview`.
{
  config,
  lib,
  inputs,
  ...
}:

let
  cfg = config.custom.hardware.voidpanel;
  themeFile = ../shell/themes/${config.custom.shell.theme}/voidpanel.nix;
  theme = lib.optionalAttrs (builtins.pathExists themeFile) (import themeFile);

  # Громкость в процентах или «muted» — для условия на кнопке.
  volume = "wpctl get-volume @DEFAULT_AUDIO_SINK@ | awk '{ if ($3) print \"muted\"; else print int($2 * 100) }'";
  sal = import ../system/sal/lib.nix { inherit lib; };
in
{
  imports = [
    inputs.voidpanel.nixosModules.default
    (sal.system "оборудование" [
      {
        option = "hardware.voidpanel.enable";
        name = "Стрим-панель";
        help = "Драйвер VoidPanel для Mad Dog GK150K";
        kind = "toggle";
      }
    ])
  ];

  options.custom.hardware.voidpanel = {
    enable = lib.mkEnableOption "VoidPanel (стрим-панель)";
    keys = lib.mkOption {
      type = lib.types.attrsOf lib.types.attrs;
      default = { };
      description = "Личные кнопки панели; ключи заменяют одноимённые кнопки по умолчанию.";
    };
  };

  config.services.voidpanel = {
    enable = lib.mkDefault cfg.enable;
    settings = lib.recursiveUpdate {
      brightness = 80;
      start_page = "main";

      # Сон: через 5 минут, когда не трогали ни панель, ни ПК, и перед сном ПК.
      sleep = {
        page = "sleep";
        after = 300;
        brightness = 30;
      };

      page.main = {
        key = {
          "0" = {
            icon = "🖥";
            text = "Терминал";
            command = config.custom.apps.terminal.command;
          };
          "1" = {
            icon = "📁";
            text = "Файлы";
            command = config.custom.apps.fileManager.command;
          };

          # Звук: нажатие — выключить/включить, рядом — тише и громче.
          "10" = {
            widget = "command";
            run = volume;
            interval = 2;
            icon = "🔊";
            text = "{value}%";
            bar = true;
            command = "wpctl set-mute @DEFAULT_AUDIO_SINK@ toggle";
            when = [
              {
                equals = "muted";
                icon = "🔇";
                text = "выкл";
              }
            ];
          };
          "11" = {
            icon = "🔉";
            text = "−5%";
            command = "wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%-";
          };
          "12" = {
            icon = "🔊";
            text = "+5%";
            command = "wpctl set-volume -l 1.0 @DEFAULT_AUDIO_SINK@ 5%+";
          };

          "14" = {
            icon = "💤";
            text = "Сон";
            command = "voidpanel sleep";
          };
        } // cfg.keys;

        # Экранчик: часы, процессор, температура.
        side = {
          "0" = {
            widget = "clock";
            when = [
              {
                from = "22:00";
                to = "06:00";
                text = "🌙\n{value}";
              }
            ];
          };
          "1" = {
            widget = "cpu";
            bar = true;
          };
          "2" = {
            widget = "temp";
            when = [
              {
                from = 80;
                text = "🔥\n{value}°";
                background = "#5a1e1e";
              }
            ];
          };
        };
      };

      # Во сне — котик из темы nixi на весь средний ряд; другие темы ставят своё.
      page.sleep.span = [
        {
          keys = [
            5
            6
            7
            8
            9
          ];
          text = [
            "≽ ^• ⩊ •^ ≼"
            "≽ ^- ⩊ -^ ≼"
          ];
          delays = [
            4
            0.15
          ];
        }
      ];
    } theme;
  };
}
