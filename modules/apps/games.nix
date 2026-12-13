# Игры: Steam, Wine и Proton, лаунчеры, моды, стриминг.
{
  config,
  lib,
  pkgs,
  ...
}:

let
  cfg = config.custom.apps.games;
  opts = import ./options.nix { inherit lib; };
  dotnet = pkgs.dotnetCorePackages.runtime_10_0;
  umu = pkgs.umu-launcher.override {
    extraPkgs = pkgs: with pkgs.pkgsi686Linux; [
      mesa
      libdrm
      libGL
      libglvnd
      vulkan-loader
    ];
  };
  rimsort = pkgs.symlinkJoin {
    name = "rimsort";
    paths = [ pkgs.rimsort ];
    nativeBuildInputs = [ pkgs.makeWrapper ];
    postBuild = ''
      wrapProgram $out/bin/rimsort \
        --prefix XDG_DATA_DIRS : "${pkgs.gsettings-desktop-schemas}/share/gsettings-schemas/${pkgs.gsettings-desktop-schemas.name}" \
        --prefix XDG_DATA_DIRS : "${pkgs.gtk3}/share/gsettings-schemas/${pkgs.gtk3.name}"
    '';
  };
in
{
  options.custom.apps.games = {
    enable = opts.category "игры: Steam, Wine, Proton, лаунчеры";
    steam.enable = opts.item "Steam";
    gamemode.enable = opts.item "GameMode";
    gamescope.enable = opts.item "Gamescope";
    mangohud.enable = opts.item "MangoHud";
    wine.enable = opts.item "Wine";
    winetricks.enable = opts.item "Winetricks";
    dotnet.enable = opts.item ".NET Runtime 10";
    umu.enable = opts.item "umu-launcher и 32-битную графику";
    prismlauncher.enable = opts.item "Prism Launcher";
    beyond-all-reason.enable = opts.item "Beyond All Reason";
    hydra.enable = opts.item "Hydra Launcher";
    protonup.enable = opts.item "ProtonUp-Qt";
    steamcmd.enable = opts.item "SteamCMD";
    scanmem.enable = opts.item "scanmem";
    radmin-vpn.enable = opts.item "Radmin VPN";
    rust-rim.enable = opts.item "Rust Rim";
    rimsort.enable = opts.item "RimSort";
    bottles.enable = opts.item "Bottles (Flatpak)";
    portproton.enable = opts.item "PortProton (Flatpak)";
    spider.enable = opts.item "пасьянс «Паук» (Flatpak)";
    sunshine.enable = opts.optional "Sunshine (стриминг, только внутри тайлнета)";
  };

  config = lib.mkIf cfg.enable {
    programs.steam.enable = cfg.steam.enable;
    programs.gamemode.enable = cfg.gamemode.enable;

    environment.systemPackages = opts.packages cfg {
      gamescope = pkgs.gamescope;
      mangohud = pkgs.mangohud;
      wine = pkgs.wineWow64Packages.stable;
      winetricks = pkgs.winetricks;
      dotnet = dotnet;
      umu = umu;
    };

    environment.sessionVariables.DOTNET_ROOT = lib.mkIf cfg.dotnet.enable "${dotnet}/share/dotnet";

    hm.home.packages = opts.packages cfg {
      prismlauncher = pkgs.prismlauncher;
      beyond-all-reason = pkgs.beyond-all-reason;
      hydra = pkgs.hydra-launcher;
      protonup = pkgs.protonup-qt;
      steamcmd = pkgs.steamcmd;
      scanmem = pkgs.scanmem;
      radmin-vpn = pkgs.radmin-vpn;
      rust-rim = pkgs.rust-rim;
      rimsort = rimsort;
    };

    services.flatpak.packages = lib.mkIf config.custom.apps.flatpak.enable (
      lib.optionals cfg.bottles.enable [ "com.usebottles.bottles" ]
      ++ lib.optionals cfg.portproton.enable [ "ru.linux_gaming.PortProton" ]
      ++ lib.optionals cfg.spider.enable [ "io.github.zaedus.spider" ]
    );

    services.sunshine = lib.mkIf cfg.sunshine.enable {
      enable = true;
      autoStart = false;
      capSysAdmin = true;
    };
    networking.firewall.interfaces.tailscale0 = lib.mkIf config.services.sunshine.enable {
      allowedTCPPorts = [ 47984 47989 47990 48010 ];
      allowedUDPPorts = [ 47998 47999 48000 48002 48010 ];
    };
  };
}
