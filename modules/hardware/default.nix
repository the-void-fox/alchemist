{ lib, ... }:

{
  imports = [
    ./audio.nix
    ./buttons.nix
    ./gpu.nix
    ./peripherals.nix
    ./portable.nix
    ./storage.nix
    ./voidpanel.nix
  ];

  options.custom.hardware = {
    luksName = lib.mkOption {
      type = lib.types.nullOr (lib.types.strMatching "[A-Za-z0-9_.-]+");
      default = null;
      description = "Имя LUKS-отображения в /dev/mapper и boot.initrd.luks.devices; null — обычный незашифрованный корень.";
    };
    cpuVendor = lib.mkOption {
      type = lib.types.enum [ "intel" "amd" "other" "auto" ];
      default = "auto";
      description = "Процессор для KVM и IOMMU; auto выбирает по /proc/cpuinfo во время загрузки, не сборки.";
    };
    pc60.enable = lib.mkEnableOption "правила TRIM и штатного выключения для USB-SSD Silicon Power PC60";
  };

  config = {
    hardware.enableAllFirmware = true;

    # Игровой десктоп без батареи: держим частоты, а не экономим.
    powerManagement.cpuFreqGovernor = "performance";

    # Иначе прерывания от диска и сети оседают на нулевом ядре — ровно тогда,
    # когда всё и так занято.
    services.irqbalance.enable = true;
  };
}
