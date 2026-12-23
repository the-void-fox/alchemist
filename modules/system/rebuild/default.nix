# `rebuild` — пересборка системы. Коммит только по явному запросу.
{
  config,
  lib,
  pkgs,
  ...
}:

let
  sal = import ../sal/lib.nix { inherit lib; };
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
    host = lib.mkOption {
      type = lib.types.str;
      default = "nixos";
      description = "Имя выхода nixosConfigurations; не обязано совпадать с networking.hostName.";
    };
  };

  config = {
    environment.systemPackages = [
      (pkgs.writeShellApplication {
        name = "rebuild";
        runtimeInputs = with pkgs; [ coreutils curl diffutils git gnugrep jq ];
        runtimeEnv = {
          FLAKE = config.custom.repo;
          HOST = config.custom.rebuild.host;
          LOCAL_INPUTS = config.custom.rebuild.localInputs;
          COMMIT_PATHS = config.custom.rebuild.commitPaths;
          AUTO_COMMIT = if config.custom.rebuild.autoCommit then "true" else "false";
        };
        text = builtins.readFile ./ui.sh + builtins.readFile ./rebuild.sh;
      })
    ];

    environment.shellAliases = {
      update = "rebuild --update";
      garbage = "sudo nix-collect-garbage -d && nix-collect-garbage -d";
    };
  };
}
