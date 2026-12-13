# Программы — по назначению, а не по источнику: nixpkgs, flatpak и входы
# флейка лежат вместе, в файле той задачи, для которой нужны.
{
  config,
  inputs,
  lib,
  ...
}:

let
  cfg = config.custom.apps;
  opts = import ./options.nix { inherit lib; };
in
{
  imports = [
    inputs.nix-flatpak.nixosModules.nix-flatpak
    ./ai.nix
    ./dev.nix
    ./files.nix
    ./games.nix
    ./media.nix
    ./social.nix
    ./tools.nix
    ./votv
  ];

  options.custom.apps = {
    flatpak.enable = opts.item "Flatpak";
    flatpak.flatseal.enable = opts.item "Flatseal (права Flatpak-приложений)";
    appimage.enable = opts.item "AppImage через appimage-run";
  };

  config = {
    services.flatpak = {
      enable = cfg.flatpak.enable;
      packages = lib.optional (cfg.flatpak.enable && cfg.flatpak.flatseal.enable) "com.github.tchx84.Flatseal";
    };

    programs.appimage = {
      enable = cfg.appimage.enable;
      binfmt = false;
    };
  };
}
