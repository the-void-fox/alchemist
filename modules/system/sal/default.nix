# Соль: выбор, сделанный в интерфейсах программ, живёт рядом с конфигом.
# Программы пишут его в sal/<программа>.nix (папка в .gitignore), rebuild
# берёт папку в снимок, а модули программ подмешивают значения в свои
# settings ниже строк configuration.nix. Устройство — crates/sal/DESIGN.md.
{
  config,
  inputs,
  lib,
  pkgs,
  ...
}:

let
  cfg = config.custom.sal;
  sal = import ./lib.nix { inherit lib; };
  inSnapshot = "${inputs.self}/sal";
  files = lib.filterAttrs (
    file: type: type == "regular" && lib.hasSuffix ".nix" file && !lib.hasPrefix "." file
  ) (builtins.readDir cfg.source);
in
{
  options.custom.sal = {
    enable = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = ''
        Программы запоминают выбор из своего интерфейса в
        `custom.repo`/sal, а rebuild переносит его в систему. Выключено —
        значения не читаются, и программам некуда их писать.
      '';
    };
    source = lib.mkOption {
      type = lib.types.nullOr lib.types.path;
      default = if builtins.pathExists inSnapshot then inSnapshot else null;
      defaultText = lib.literalMD "папка `sal` в снимке rebuild, если она есть";
      description = "Откуда значения берутся при сборке.";
    };
    values = lib.mkOption {
      type = lib.types.lazyAttrsOf lib.types.raw;
      readOnly = true;
      description = ''
        Значения по программам, проверенные: одни данные. Файл читается,
        только когда его просит модуль программы, поэтому ошибка в чужом
        файле сборку не ломает.
      '';
    };
  };

  config = {
    custom.sal.values = lib.optionalAttrs (cfg.enable && cfg.source != null) (
      lib.mapAttrs' (
        file: _:
        let
          name = lib.removeSuffix ".nix" file;
        in
        lib.nameValuePair name (sal.read cfg.source name)
      ) files
    );

    environment = lib.mkIf cfg.enable {
      systemPackages = [ pkgs.sal ];
      sessionVariables.SAL_DIR = "${config.custom.repo}/sal";
    };
  };
}
