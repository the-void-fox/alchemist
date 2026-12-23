# `rebuild` — пересборка системы. Коммит только по явному запросу.
{
  config,
  lib,
  pkgs,
  ...
}:

let
  sal = import ../sal/lib.nix { inherit lib; };
  cfg = config.custom.rebuild;
  # sudo -A зовёт одну программу, без аргументов.
  askpass = pkgs.writeShellScript "rebuild-askpass" ''
    exec ${lib.getExe pkgs.mercurius} askpass "$@"
  '';
  rebuild = pkgs.writeShellApplication {
    name = "rebuild";
    runtimeInputs = with pkgs; [ coreutils curl diffutils git gnugrep jq util-linux ];
    runtimeEnv = {
      FLAKE = config.custom.repo;
      ASKPASS = if cfg.window then "${askpass}" else "";
      HOST = cfg.host;
      LOCAL_INPUTS = cfg.localInputs;
      COMMIT_PATHS = cfg.commitPaths;
      AUTO_COMMIT = if cfg.autoCommit then "true" else "false";
    };
    text = builtins.readFile ./ui.sh + builtins.readFile ./window.sh + builtins.readFile ./rebuild.sh;
  };
in
{
  imports = [
    (sal.system "сборка" [
      {
        option = "rebuild.autoCommit";
        name = "Коммит после rebuild";
        help = "Только файлы, перечисленные в конфиге";
        kind = "toggle";
      }
    ])
  ];

  options.custom.rebuild = {
    localInputs = lib.mkOption {
      type = lib.types.attrsOf lib.types.str;
      default = { };
      example = { hyprstack = "/path/to/hyprstack-shell"; };
      description = "Локальные копии входов флейка для `rebuild --local <вход>`.";
    };
    autoCommit = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = "Коммитить только явно перечисленные подготовленные файлы после switch/boot.";
    };
    commitPaths = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [ ];
      description = "Файлы, которые разрешено коммитить при --commit или autoCommit; только уже подготовленные.";
    };
    window = lib.mkOption {
      type = lib.types.bool;
      default = config.custom.mercurius.enable;
      defaultText = lib.literalExpression "config.custom.mercurius.enable";
      description = "Кнопка «Пересобрать» в настройках (mercurius settings); пароль спрашивает mercurius askpass.";
    };
    host = lib.mkOption {
      type = lib.types.str;
      default = "nixos";
      description = "Имя выхода nixosConfigurations; не обязано совпадать с networking.hostName.";
    };
  };

  config = {
    # Настройки берут команду отсюда: файл root, а не что нашлось в PATH.
    environment.etc."sal/rebuild" = lib.mkIf cfg.window { text = lib.getExe rebuild; };
    environment.systemPackages = [ rebuild ];

    environment.shellAliases = {
      update = "rebuild --update";
      garbage = "sudo nix-collect-garbage -d && nix-collect-garbage -d";
    };
  };
}
