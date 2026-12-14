# Mercurius — свои виджеты (crates/mercurius). Тема та же, что theme.toml в
# исходниках: custom.mercurius.settings собирается в
# /etc/xdg/mercurius/theme.toml, а выбранное в интерфейсе приходит из Соли
# (sal/mercurius.nix) с приоритетом ниже строк configuration.nix.
{
  config,
  lib,
  options,
  pkgs,
  ...
}:

let
  cfg = config.custom.mercurius;
  sal = import ../../system/sal/lib.nix { inherit lib; };
  toml = pkgs.formats.toml { };
in
{
  imports = [ (sal.module "mercurius") ];

  options.custom.mercurius = {
    enable = lib.mkEnableOption "Mercurius: виджеты и их общую тему";
    settings = lib.mkOption {
      inherit (toml) type;
      default = { };
      example = {
        colors.accent = "#7aa2f7";
        font.size = 14;
        motion.default.enabled = false;
      };
      description = ''
        Тема, ключи как в crates/mercurius/theme.toml. Что задано здесь,
        закреплено: интерфейс показывает это, но не меняет. Свои умолчания
        модуль задаёт через lib.mkDefault — их интерфейс менять может.
      '';
    };
  };

  config = lib.mkIf cfg.enable {
    environment.systemPackages = [ pkgs.mercurius ];
    environment.etc."xdg/mercurius/theme.toml".source =
      toml.generate "mercurius-theme.toml" cfg.settings;
    environment.etc."sal/mercurius.locks.json".text = builtins.toJSON (
      sal.locks options.custom.mercurius.settings
    );
  };
}
