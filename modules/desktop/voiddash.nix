# Окна VoidDash — свой проект, вход `voiddash`: сводка today и новости.
#
# Что в окне и где — описано на Nix: today — в modules/system/today, новости —
# в modules/system/news. Рисует их программа на Rust (ratatui). Вид — из темы
# оболочки: modules/shell/themes/<тема>/voiddash.nix поверх строгого вида
# ниже, поэтому `bash-theme set` перекрашивает и эти окна.
#
# Посмотреть окно, не открывая: `voiddash news --dump 100x30`.
{
  config,
  lib,
  pkgs,
  inputs,
  ...
}:

let
  themeFile = ../shell/themes/${config.custom.shell.theme}/voiddash.nix;
  themeLook = lib.optionalAttrs (builtins.pathExists themeFile) (import themeFile);

  # Строгий вид — как у `today` без темы (modules/system/today/look.sh).
  # Тема заменяет из него только то, что задаёт сама.
  strict = {
    theme = {
      border = "rounded";
      colors = {
        text = "reset";
        dim = "248";
        accent = "117";
        title = "117";
        value = "reset";
        ok = "156";
        warn = "229";
        error = "203";
        hint = "248";
        border = "240";
        focus = "117";
        selected_fg = "black";
        selected_bg = "117";
      };
      symbols = {
        ok = "✓";
        error = "✗";
        note = "•";
        hint = "→";
        new = "●";
        selected = "▌";
      };
    };

    # Тексты окон. greetings — одно случайное при каждом открытии; в них и в
    # subtitle подставляются {date} и {time}, в problems — {count}.
    today = {
      icon = "";
      greetings = [ "Сегодня {date}, {time}" ];
      subtitle = "";
      title = "Машина";
      ok = "Ничего не сломалось";
      problems = "Сломалось: {count}";
      loading = "Проверяю систему…";
    };
    news = {
      icon = "";
      greetings = [ "Новости" ];
      subtitle = "{date}, {time}";
      title = "За сутки";
      loading = "Загружаю новости…";
      empty = "За сутки ничего нового";
    };
  };

  voiddash = lib.getExe config.programs.voiddash.package;
  terminal = config.custom.apps.terminal.package;

  # `voiddash-window APP-ID ЗАГОЛОВОК ОКНО` — окно VoidDash в своём терминале.
  # По app-id композитор узнаёт окно (правила в hyprstack и ryoku). ghostty —
  # напрямую: пока в окне идёт программа, на SUPER+Q он переспрашивал бы
  # «закрыть?», а флаг выключает это только для этого окна. Остальные
  # терминалы — через xdg-terminal-exec, он знает, как им передать app-id.
  launcher = pkgs.writeShellApplication {
    name = "voiddash-window";
    text =
      if lib.getName terminal == "ghostty" then
        ''
          exec ${lib.getExe terminal} --class="$1" --title="$2" --confirm-close-surface=false \
            -e ${voiddash} --hold "$3"
        ''
      else
        ''
          exec ${lib.getExe pkgs.xdg-terminal-exec} --app-id="$1" --title="$2" -- ${voiddash} --hold "$3"
        '';
  };
in
{
  imports = [ inputs.voiddash.nixosModules.default ];

  options.custom.voiddash = {
    look = lib.mkOption {
      type = lib.types.attrs;
      readOnly = true;
      internal = true;
      description = "Вид окон VoidDash: строгий, поверх него — тема оболочки.";
    };
    launcher = lib.mkOption {
      type = lib.types.package;
      readOnly = true;
      internal = true;
      description = "`voiddash-window APP-ID ЗАГОЛОВОК ОКНО` — окно VoidDash в терминале.";
    };
  };

  config = {
    custom.voiddash = {
      look = lib.recursiveUpdate strict themeLook;
      inherit launcher;
    };

    programs.voiddash = {
      enable = true;
      settings.theme = config.custom.voiddash.look.theme;
    };

    environment.systemPackages = [ launcher ];
  };
}
