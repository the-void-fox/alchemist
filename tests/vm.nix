{ inputs, pkgs }:

pkgs.testers.runNixOSTest {
  name = "alchemist-boot";
  node.specialArgs = { inherit inputs; };
  requiredFeatures.kvm = false;
  qemu.forceAccel = false;

  nodes.machine = { lib, pkgs, ... }: {
    imports = [ ../modules/system/boot.nix ];
    custom.secureBoot.enable = false;
    boot.kernelPackages = lib.mkForce pkgs.linuxPackages;
    boot.consoleLogLevel = lib.mkForce 7;
    virtualisation.useBootLoader = true;
    virtualisation.useEFIBoot = true;
    system.stateVersion = "25.05";
  };

  testScript = ''
    machine.start()
    machine.wait_for_unit("multi-user.target")
    machine.succeed("test -e /run/current-system/kernel")
    machine.succeed("test -e /boot/EFI/BOOT/BOOTX64.EFI")
  '';
}
