# Пример для оценки флейка. Для реальной машины сгенерируй
# hardware-configuration.nix через nixos-generate-config; он игнорируется Git.
{ config, lib, modulesPath, ... }:

{
  imports = [ (modulesPath + "/installer/scan/not-detected.nix") ];

  nixpkgs.hostPlatform = lib.mkDefault "x86_64-linux";
  networking.useDHCP = lib.mkDefault true;

  fileSystems."/" = {
    device = if config.custom.hardware.luksName == null then "/dev/disk/by-label/nixos-root" else "/dev/mapper/${config.custom.hardware.luksName}";
    fsType = "ext4";
  };
  fileSystems."/boot" = {
    device = "/dev/disk/by-label/BOOT";
    fsType = "vfat";
  };

  boot.initrd.luks.devices = lib.optionalAttrs (config.custom.hardware.luksName != null) {
    ${config.custom.hardware.luksName}.device = "/dev/disk/by-label/nixos-luks";
  };
}
