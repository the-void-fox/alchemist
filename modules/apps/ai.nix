# Нейросети: локальные модели и клиенты.
{
  config,
  lib,
  pkgs,
  ...
}:

let
  cfg = config.custom.apps.ai;
  opts = import ./options.nix { inherit lib; };
  sal = import ../system/sal/lib.nix { inherit lib; };
  programs = {
    ollama.enable = opts.item "службу Ollama";
    ollama.package = lib.mkOption {
      type = lib.types.package;
      default = pkgs.ollama;
      description = "Пакет Ollama; для AMD можно выбрать pkgs.ollama-rocm в личном конфиге.";
    };
    ollama.rocmOverrideGfx = lib.mkOption {
      type = lib.types.nullOr lib.types.str;
      default = null;
      description = "ROCm gfx override, например 10.3.0, только если нужен вашему GPU.";
    };
    koboldcpp.enable = opts.item "KoboldCpp";
    lmstudio.enable = opts.item "LM Studio";
    simplexity.enable = opts.item "клиент Perplexity (Flatpak)";
  };
in
{
  imports = [
    (sal.system "программы · нейросети" (
      opts.knobs "apps.ai" programs {
        ollama = { name = "Ollama"; help = "служба для локальных моделей"; };
      }
    ))
  ];

  options.custom.apps.ai = lib.recursiveUpdate programs {
    enable = opts.category "нейросети: локальные модели и клиенты";
  };

  config = lib.mkIf cfg.enable {
    services.ollama = lib.mkIf cfg.ollama.enable {
      enable = true;
      package = cfg.ollama.package;
      rocmOverrideGfx = lib.mkIf (cfg.ollama.rocmOverrideGfx != null) cfg.ollama.rocmOverrideGfx;
    };

    hm.home.packages = opts.packages cfg {
      koboldcpp = pkgs.koboldcpp;
      lmstudio = pkgs.lmstudio;
    };

    services.flatpak.packages = lib.mkIf config.custom.apps.flatpak.enable (lib.optional cfg.simplexity.enable "br.com.wiselabs.simplexity");
  };
}
