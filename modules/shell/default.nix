# Bash: темы, алиасы и `bash-theme`. Тема — каталог в ./themes:
#   theme.sh      промпт, приветствие и реакция на неизвестную команду
#   issue         баннер на текстовой консоли
#   sudo-lecture  что показывает sudo перед паролем
#   today.sh      вид сводки `today` при входе; необязателен, чего в нём нет —
#                 берётся строгое (modules/system/today/look.sh, там же список)
{
  config,
  lib,
  options,
  pkgs,
  ...
}:

let
  themes = lib.attrNames (lib.filterAttrs (_: type: type == "directory") (builtins.readDir ./themes));
  theme = ./themes/${config.custom.shell.theme};
  sal = import ../system/sal/lib.nix { inherit lib; };

  option = options.custom.shell.theme;
  # Строка в конфиге сильнее Соли: тогда спрашивать её незачем.
  pinned = !config.custom.sal.enable || option.highestPrio < sal.priority;
in
{
  imports = [
    (sal.system "терминал" [
      {
        option = "shell.theme";
        name = "Тема терминала";
        help = "Терминал — сразу, баннер и VoidDash — после rebuild";
        kind.choice = map (name: [
          name
          name
        ]) themes;
      }
    ])
  ];

  options.custom.shell.theme = lib.mkOption {
    type = lib.types.enum themes;
    default = "minimal";
    description = "Тема bash. Доступны: ${lib.concatStringsSep ", " themes}.";
  };

  # Кусок bash: кладёт каталог выбранной темы в __theme_dir. Тема берётся из
  # Соли при запуске, без rebuild; годится только та, что есть в системе.
  options.custom.shell.pickTheme = lib.mkOption {
    type = lib.types.str;
    readOnly = true;
    internal = true;
    default =
      if pinned then
        "__theme_dir=${theme}\n"
      else
        ''
          __theme_dir=${./themes}/${option.default}
          case $(${pkgs.sal}/bin/sal get system shell.theme 2>/dev/null) in
          ${lib.concatMapStrings (name: "  '\"${name}\"') __theme_dir=${./themes}/${name} ;;\n") themes}esac
        '';
  };

  config = {
    environment.systemPackages = [
      (pkgs.writeShellApplication {
        name = "bash-theme";
        runtimeInputs = with pkgs; [
          pkgs.sal
          coreutils
          gnugrep
          gnused
        ];
        runtimeEnv = {
          PANEL = "${config.custom.repo}/configuration.nix";
          AVAILABLE = themes;
          CURRENT = if pinned then config.custom.shell.theme else option.default;
        };
        text = builtins.readFile ../system/rebuild/ui.sh + builtins.readFile ./bash-theme.sh;
      })
    ];

    programs.bash = {
      completion.enable = true;
      promptInit = ''
        ${config.custom.shell.pickTheme}
        source "$__theme_dir/theme.sh"
        unset __theme_dir
      '';
    };

    # Общее для всех тем; подключается после темы.
    environment.interactiveShellInit = builtins.readFile ./interactive.sh;

    environment.etc = {
      issue.source = theme + "/issue";
      sudo-lecture.source = theme + "/sudo-lecture";
    };

    environment.variables = {
      HISTSIZE = "10000";
      HISTFILESIZE = "20000";
      HISTCONTROL = "ignoreboth:erasedups";
    };

    environment.shellAliases = {
      themes = "bash-theme list";
      rm = "rm -i";
      mv = "mv -i";

      ".." = "cd ..";
      "..." = "cd ../..";
      ".3" = "cd ../../..";
      c = "clear";

      gs = "git status";
      ga = "git add";
      gc = "git commit";
      gp = "git push";
      gl = "git log --oneline --graph --decorate -15";
      gd = "git diff";

      ports = "sudo ss -tulnp";
      meminfo = "free -h";
      cpuinfo = "lscpu | head -20";
      syslog = "journalctl -xe --no-pager | tail -50";
      services = "systemctl list-units --type=service --state=running";

      nix-installed = "nix-store -qR /run/current-system | wc -l";
      nix-size = "nix path-info -Sh /run/current-system";
      nix-gen = "sudo nix-env --list-generations --profile /nix/var/nix/profiles/system";
    # Основные утилиты остаются доступными без категории tools; их отдельные
    # переключатели управляют и пакетами, и этими алиасами.
    } // lib.optionalAttrs config.custom.apps.tools.eza.enable {
      ls = "eza --icons --group-directories-first";
      ll = "eza -la --icons --group-directories-first --git";
      lt = "eza --tree --level=2 --icons";
    } // lib.optionalAttrs config.custom.apps.tools.bat.enable { cat = "bat --style=auto"; }
      // lib.optionalAttrs config.custom.apps.tools.xcp.enable { cp = "xcp"; }
      // lib.optionalAttrs config.custom.apps.tools.duf.enable { df = "duf"; }
      // lib.optionalAttrs config.custom.apps.tools.procs.enable { ps = "procs"; }
      // lib.optionalAttrs config.custom.apps.tools.doggo.enable { dig = "doggo"; }
      // lib.optionalAttrs config.custom.apps.tools.cyme.enable { lsusb = "cyme"; }
      // lib.optionalAttrs config.custom.apps.tools.fd.enable { ff = "fd --type f"; };
  };
}
