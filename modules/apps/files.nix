# Файлы: Nautilus с расширениями, ranger, архивы, синхронизация, торренты.
# Сам Nautilus — файловый менеджер по умолчанию (desktop/apps.nix).
{ config, lib, pkgs, ... }:

let
  cfg = config.custom.apps.files;
  opts = import ./options.nix { inherit lib; };
  sal = import ../system/sal/lib.nix { inherit lib; };
  programs = {
    nautilus-terminal.enable = opts.item "«Открыть в терминале» для Nautilus";
    sushi.enable = opts.item "просмотр по пробелу (Sushi)";
    gvfs.enable = opts.item "GVfs: корзина, сеть, телефоны";
    turtle.enable = opts.item "Turtle (Git в Nautilus)";
    file-roller.enable = opts.item "File Roller";
    code-nautilus.enable = opts.item "«Открыть в редакторе» для Nautilus";
    ranger.enable = opts.item "ranger";
    syncthing.enable = opts.item "Syncthing";
    fragments.enable = opts.item "Fragments (торренты, Flatpak)";
  };
  codeNautilus = pkgs.code-nautilus.overrideAttrs (old: {
    postPatch = (old.postPatch or "") + ''
      substituteInPlace code-nautilus.py \
        --replace-fail "'code'" "'codium'"
    '';
  });
in
{
  imports = [
    # Не выносятся: Syncthing открывает порты, GVfs поднимает udisks2 от root.
    (sal.system "программы · файлы" (
      opts.knobs "apps.files" (removeAttrs programs [ "gvfs" "syncthing" ]) {
        sushi = { name = "Sushi"; help = "просмотр по пробелу"; };
      }
    ))
  ];

  options.custom.apps.files = lib.recursiveUpdate programs {
    enable = opts.category "расширения файлового менеджера и синхронизацию";
  };

  config = lib.mkIf cfg.enable {
    programs.nautilus-open-any-terminal = lib.mkIf cfg.nautilus-terminal.enable {
      enable = true;
      terminal = config.custom.apps.terminal.command;
    };

    services.gnome.sushi.enable = cfg.sushi.enable;
    services.gvfs.enable = cfg.gvfs.enable;

    environment.systemPackages = opts.packages cfg {
      turtle = pkgs.turtle;
      file-roller = pkgs.file-roller;
    } ++ lib.optionals (cfg.code-nautilus.enable && config.custom.apps.dev.enable && config.custom.apps.dev.vscodium.enable) [ codeNautilus ];

    hm.programs.ranger = lib.mkIf cfg.ranger.enable {
      enable = true;
      settings = {
        preview_images = true;
        preview_images_method = "kitty";
      };
      extraConfig = ''
        default_linemode devicons
      '';
    };

    services.syncthing = lib.mkIf cfg.syncthing.enable {
      enable = true;
      openDefaultPorts = true;
      guiAddress = "127.0.0.1:8384";
    };

    services.flatpak.packages = lib.mkIf config.custom.apps.flatpak.enable (lib.optional cfg.fragments.enable "de.haeckerfelix.Fragments");
  };
}
