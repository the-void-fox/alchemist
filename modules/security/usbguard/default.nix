# USBGuard и уведомление с кнопками на каждое заблокированное устройство.
{
  config,
  lib,
  pkgs,
  ...
}:

let
  cfg = config.custom.security.usbguard;
  notify = pkgs.writers.writePython3Bin "usbguard-notify" {
    libraries = with pkgs.python3Packages; [ dbus-python pygobject3 ];
    flakeIgnore = [ "E501" ];
  } (builtins.readFile ./notify.py);
  dynamicRules = if builtins.pathExists ./allowed.rules then builtins.readFile ./allowed.rules else "";
in
{
  options.custom.security.usbguard = {
    enable = lib.mkEnableOption "USBGuard" // {
      default = true;
      description = "Новые USB-устройства блокируются до явного разрешения.";
    };
    rules = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [ ];
      description = "Личные постоянные правила USBGuard; задавай в игнорируемом configuration.nix.";
    };
    allowBroadRules = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = "Разрешить постоянное правило только по vendor:product, если serial/hash отсутствует.";
    };
  };

  config = lib.mkIf cfg.enable {
    services.usbguard = {
      enable = true;
      presentDevicePolicy = "allow";
      implicitPolicyTarget = "block";
      rules = lib.concatStringsSep "\n" (cfg.rules ++ lib.optional (dynamicRules != "") dynamicRules);
      dbus.enable = true;
      IPCAllowedUsers = [ "root" config.custom.user ];
    };

    systemd.user.services.usbguard-notify = {
      description = "Уведомления USBGuard с кнопкой «Разрешить»";
      wantedBy = [ "graphical-session.target" ];
      partOf = [ "graphical-session.target" ];
      after = [ "graphical-session.target" ];
      path = [ config.services.usbguard.package ];
      environment = {
        USBGUARD_RULES_FILE = "${config.custom.repo}/modules/security/usbguard/allowed.rules";
        USBGUARD_ALLOW_BROAD_RULES = if cfg.allowBroadRules then "1" else "0";
      };
      serviceConfig = {
        ExecStart = "${notify}/bin/usbguard-notify";
        Restart = "on-failure";
        RestartSec = 3;
      };
    };
  };
}
