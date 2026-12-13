# Видео. Общий режим использует modesetting; AMD и NVIDIA включаются отдельно.
{
  config,
  lib,
  pkgs,
  ...
}:

let
  vendor = config.custom.hardware.gpuVendor;
  nvidia = config.custom.hardware.nvidia;
  amd = vendor == "amd";
in
{
  options.custom.hardware = {
    gpuVendor = lib.mkOption {
      type = lib.types.enum [ "auto" "amd" "intel" "other" ];
      default = "auto";
      description = "Графика: auto использует modesetting; amd включает драйвер и параметры Radeon.";
    };
    nvidia = {
      enable = lib.mkEnableOption "отдельный пункт загрузчика NVIDIA Optimus";
      intelBusId = lib.mkOption {
        type = lib.types.nullOr lib.types.str;
        default = null;
        description = "PCI ID встроенной Intel-графики, например PCI:0:2:0; только для NVIDIA Optimus.";
      };
      nvidiaBusId = lib.mkOption {
        type = lib.types.nullOr lib.types.str;
        default = null;
        description = "PCI ID NVIDIA; только для NVIDIA Optimus.";
      };
    };
  };

  config = {
    assertions = lib.optional nvidia.enable {
      assertion = nvidia.intelBusId != null && nvidia.nvidiaBusId != null;
      message = "custom.hardware.nvidia требует intelBusId и nvidiaBusId (см. lspci).";
    };

    services.xserver.videoDrivers = [ (if amd then "amdgpu" else "modesetting") ];

    hardware.graphics = {
      enable = true;
      enable32Bit = true;
    };

    hardware.amdgpu.opencl.enable = lib.mkIf amd true;
    environment.variables.RUSTICL_ENABLE = lib.mkIf amd "radeonsi";
    environment.sessionVariables.LIBVA_DRIVER_NAME = lib.mkIf amd "radeonsi";
    environment.systemPackages = [ pkgs.libva-utils ];

    boot.kernelParams = lib.optionals amd [
      "amdgpu.dc=1"
      "amdgpu.gpu_recovery=1"
      "amdgpu.dcdebugmask=0x10"
      "amdgpu.runpm=0"
    ];

    # Без nouveau обычная загрузка использует встроенную графику.
    boot.blacklistedKernelModules = lib.optional nvidia.enable "nouveau";

    # Проприетарный драйвер — только в отдельном пункте загрузчика.
    specialisation = lib.optionalAttrs nvidia.enable {
      nvidia.configuration = {
        system.nixos.tags = [ "nvidia" ];
        custom.hardening.signedModulesOnly = false;
        services.xserver.videoDrivers = lib.mkForce [ "nvidia" ];

        hardware.nvidia = {
          modesetting.enable = true;
          open = false;
          nvidiaSettings = true;
          powerManagement.enable = true;
          package = config.boot.kernelPackages.nvidiaPackages.stable;
          prime = {
            offload.enable = true;
            offload.enableOffloadCmd = true;
            intelBusId = if nvidia.intelBusId == null then "" else nvidia.intelBusId;
            nvidiaBusId = if nvidia.nvidiaBusId == null then "" else nvidia.nvidiaBusId;
          };
        };
      };
    };
  };
}
