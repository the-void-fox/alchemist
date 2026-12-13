# Система живёт на съёмном SSD и должна подниматься на ЛЮБОЙ машине: initrd
# обязан найти корень и принять пароль LUKS при любом чипсете.
{ config, lib, pkgs, ... }:

let
  vendor = config.custom.hardware.cpuVendor;
in
{
  boot.initrd.availableKernelModules = [
    # USB-контроллеры всех поколений
    "xhci_pci" "xhci_hcd" "ehci_pci" "ehci_hcd" "ohci_pci" "ohci_hcd" "uhci_hcd"
    # USB-накопители и клавиатура — для пароля LUKS
    "usb_storage" "uas" "usbhid" "hid_generic"
    # Встроенная клавиатура ноутбука (PS/2)
    "atkbd" "i8042" "libps2" "serio_raw"
    # SATA / AHCI / старый IDE
    "ahci" "ata_piix" "ata_generic" "pata_acpi" "sata_nv" "sata_sis" "sata_via" "sd_mod" "sr_mod"
    "nvme"
    # SD / eMMC: ноутбуки и картридеры
    "sdhci" "sdhci_pci" "sdhci_acpi" "mmc_block" "rtsx_pci" "rtsx_pci_sdmmc" "rtsx_usb" "rtsx_usb_sdmmc"
    # Виртуальные машины: QEMU, VMware, Hyper-V
    "virtio_pci" "virtio_blk" "virtio_scsi" "vmw_pvscsi" "hv_storvsc"
  ] ++ lib.optionals (vendor == "auto") [ "kvm-intel" "kvm-amd" ];

  # В auto включаем оба, но модули загружаются udev только при наличии
  # соответствующего CPU; лишнего kvm-intel на AMD в boot.kernelModules нет.
  boot.kernelModules = lib.optionals (vendor == "intel") [ "kvm-intel" ]
    ++ lib.optionals (vendor == "amd") [ "kvm-amd" ];
  systemd.services.kvm-autoload = lib.mkIf (vendor == "auto") {
    description = "Загрузить KVM для текущего процессора";
    wantedBy = [ "multi-user.target" ];
    after = [ "systemd-modules-load.service" ];
    serviceConfig = {
      Type = "oneshot";
      RemainAfterExit = true;
      ExecStart = "${pkgs.writeShellScript "kvm-autoload" ''
        cpu=$(< /proc/cpuinfo)
        case "$cpu" in
          *GenuineIntel*) ${pkgs.kmod}/bin/modprobe kvm_intel ;;
          *AuthenticAMD*|*HygonGenuine*) ${pkgs.kmod}/bin/modprobe kvm_amd ;;
        esac
      ''}";
    };
  };

  # Микрокод обоих вендоров: под диском может оказаться и Intel, и AMD.
  hardware.cpu.intel.updateMicrocode = lib.mkDefault true;
  hardware.cpu.amd.updateMicrocode = lib.mkDefault true;
}
