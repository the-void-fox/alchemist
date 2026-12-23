# Разработка: git, Rust, редакторы, игровые движки, контейнеры.
{
  config,
  lib,
  pkgs,
  ...
}:

let
  cfg = config.custom.apps.dev;
  opts = import ./options.nix { inherit lib; };
  sal = import ../system/sal/lib.nix { inherit lib; };
  programs = {
    direnv.enable = opts.item "direnv и nix-direnv";
    podman.enable = opts.item "Podman и совместимость с Docker";
    rust.enable = opts.item "rustup";
    python.enable = opts.item "Python с tkinter";
    gh.enable = opts.item "GitHub CLI";
    claude-code.enable = opts.item "Claude Code";
    vscodium.enable = opts.item "VSCodium";
    lazygit.enable = opts.item "Lazygit";
    nixfmt.enable = opts.item "nixfmt";
    nodejs.enable = opts.item "Node.js";
    redot.enable = opts.item "готовый Redot";
    redot-mcp.enable = opts.optional "Redot из исходников с MCP (тяжёлая сборка)";
    dotnet.enable = opts.item ".NET SDK 8";
    assetripper.enable = opts.item "AssetRipper";
    pods.enable = opts.item "Pods (Flatpak)";
    learn6502.enable = opts.item "Learn6502 (Flatpak)";
  };
in
{
  imports = [
    # Podman не выносится: его сокет работает от root.
    (sal.system "программы · разработка" (
      opts.knobs "apps.dev" (removeAttrs programs [ "podman" ]) {
        redot.name = "Redot";
        redot-mcp = { name = "Redot с MCP"; help = "из исходников, тяжёлая сборка"; };
      }
    ))
  ];

  options.custom.apps.dev = lib.recursiveUpdate programs {
    enable = opts.category "разработку: Rust, редакторы, Redot, Podman";
  };

  config = lib.mkMerge [
    {
      # Git нужен самому rebuild, даже если категория разработки выключена.
      programs.git = {
        enable = true;
        package = pkgs.gitFull;
        config.credential.helper = "libsecret";
      };
    }

    (lib.mkIf cfg.enable {
      programs.direnv.enable = cfg.direnv.enable;

      virtualisation = lib.mkIf cfg.podman.enable {
        containers.enable = true;
        podman = {
          enable = true;
          dockerCompat = true;
          defaultNetwork.settings.dns_enabled = true;
        };
      };

      environment.systemPackages = opts.packages cfg {
        rust = pkgs.rustup;
        python = pkgs.python3.withPackages (ps: [ ps.tkinter ]);
      };

      hm = {
        programs.gh.enable = cfg.gh.enable;
        home.packages = opts.packages cfg {
          claude-code = pkgs.claude-code;
          vscodium = pkgs.vscodium-fhs;
          lazygit = pkgs.lazygit;
          nixfmt = pkgs.nixfmt;
          nodejs = pkgs.nodejs_26;
          redot = pkgs.redot;
          redot-mcp = pkgs.redot-mcp;
          dotnet = pkgs.dotnet-sdk_8;
          assetripper = pkgs.assetripper;
        };
      };

      services.flatpak.packages = lib.mkIf config.custom.apps.flatpak.enable (
        lib.optionals cfg.pods.enable [ "com.github.marhkb.Pods" ]
        ++ lib.optionals cfg.learn6502.enable [ "eu.jumplink.Learn6502" ]
      );
    })
  ];
}
