# Диск и производительность. Личное имя LUKS задаётся в configuration.nix.
{ config, lib, pkgs, ... }:

let
  luks = config.custom.hardware.luksName;

  # PC60 (ASMedia 174c:55aa) умеет UNMAP, но не ставит LBPME; ядро не включает
  # TRIM. Правила запускаются только если custom.hardware.pc60.enable = true.
  trimRules = ''
    ACTION=="add|change", SUBSYSTEM=="block", ENV{DEVTYPE}=="disk", ATTRS{vendor}=="SP", ATTRS{model}=="PC60", RUN+="/bin/sh -c 'echo unmap > /sys%p/device/scsi_disk/%b/provisioning_mode && echo 2147450880 > /sys%p/queue/discard_max_bytes'"
  '';
  shutdownRules = ''
    ACTION=="add|change", SUBSYSTEM=="block", ENV{DEVTYPE}=="disk", ATTRS{vendor}=="SP", ATTRS{model}=="PC60", RUN+="/bin/sh -c 'echo 1 > /sys%p/device/scsi_disk/%b/manage_shutdown'"
  '';
in
{
  # TRIM сквозь LUKS и раз в неделю fstrim.timer.
  # allowDiscards раскрывает, какие блоки заняты, снаружи.
  boot.initrd.luks.devices = lib.optionalAttrs (luks != null) {
    ${luks} = {
      allowDiscards = true;
      bypassWorkqueues = true;
    };
  };
  services.fstrim.enable = true;

  # Корень — по имени в /dev/mapper, а не по UUID внутри шифра: initrd не
  # ждёт UUID, пока не введён пароль. Если LUKS нет, используется hardware-конфиг.
  fileSystems."/" = (lib.optionalAttrs (luks != null) {
    device = lib.mkForce "/dev/mapper/${luks}";
  }) // {
    options = [ "noatime" ] ++ lib.optionals (config.fileSystems."/".fsType == "ext4") [ "stripe=0" ];
  };

  services.udev.extraRules = ''
    ACTION=="add|change", KERNEL=="sd[a-z]", ATTR{queue/rotational}=="1", ATTR{queue/scheduler}="bfq"
    ACTION=="add|change", KERNEL=="sd[a-z]", ATTR{queue/rotational}=="0", ATTR{queue/scheduler}="mq-deadline"
    ACTION=="add|change", KERNEL=="sd[a-z]", ATTR{queue/read_ahead_kb}="256"
    ACTION=="add|change", KERNEL=="dm-[0-9]*", ATTR{queue/read_ahead_kb}="256"
  '' + lib.optionalString config.custom.hardware.pc60.enable (trimRules + shutdownRules);
  boot.initrd.services.udev.rules = lib.mkIf config.custom.hardware.pc60.enable trimRules;

  boot.kernelModules = [ "bfq" "ntfs3" "isofs" ];
  boot.kernel.sysctl = {
    "vm.dirty_bytes" = 268435456;
    "vm.dirty_background_bytes" = 134217728;
    "vm.dirty_writeback_centisecs" = 1500;
    "vm.swappiness" = 180;
    "vm.page-cluster" = 0;
    "vm.vfs_cache_pressure" = 50;
  };

  zramSwap = {
    enable = true;
    algorithm = "zstd";
    memoryPercent = 50;
  };
  boot.tmp = {
    useTmpfs = true;
    tmpfsSize = "50%";
  };
  environment.systemPackages = [ pkgs.smartmontools ];
}
