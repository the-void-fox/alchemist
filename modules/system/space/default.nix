# Список из активной конфигурации: никаких обращений к исходному flake при отчёте.
{
  config,
  lib,
  pkgs,
  ...
}:

let
  packageInfo = package: {
    name = lib.getName package;
    path = toString package;
  };
in
{
  environment.etc."space-report-packages.json".text = builtins.toJSON {
    system = map packageInfo config.environment.systemPackages;
    home = map packageInfo config.home-manager.users.${config.custom.user}.home.packages;
  };

  environment.systemPackages = [
    (pkgs.writeShellApplication {
      name = "space-report";
      runtimeInputs = [ pkgs.python3 ];
      text = ''
        exec python3 ${./space-report.py} "$@"
      '';
    })
  ];
}
