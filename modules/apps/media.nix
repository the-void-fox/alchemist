# Графика, видео и звук: редакторы, запись, просмотр.
{
  config,
  inputs,
  lib,
  pkgs,
  ...
}:

let
  cfg = config.custom.apps.media;
  opts = import ./options.nix { inherit lib; };
  sal = import ../system/sal/lib.nix { inherit lib; };
  programs = {
    artcraft.enable = opts.item "Artcraft";
    artcraft.photocraft.enable = opts.item "PhotoCraft";
    artcraft.gridcraft.enable = opts.item "GridCraft";
    artcraft.wordcraft.enable = opts.item "WordCraft";
    artcraft.deckcraft.enable = opts.item "DeckCraft";
    artcraft.soundcraft.enable = opts.item "SoundCraft";
    artcraft.figcraft.enable = opts.item "FigCraft";
    artcraft.filmcraft.enable = opts.item "FilmCraft";
    artcraft.pdfcraft.enable = opts.item "PDFCraft";
    codecs.enable = opts.item "кодеки GStreamer";
    krita.enable = opts.item "Krita";
    gimp.enable = opts.item "GIMP";
    glaxnimate.enable = opts.item "Glaxnimate";
    kdenlive.enable = opts.item "Kdenlive";
    obs.enable = opts.item "OBS Studio";
    showmethekey.enable = opts.item "showmethekey";
    audacity.enable = opts.item "Audacity";
    ffmpeg.enable = opts.item "FFmpeg";
    swayimg.enable = opts.item "swayimg";
    clapper.enable = opts.item "Clapper";
    kew.enable = opts.item "kew";
    libresprite.enable = opts.item "LibreSprite (Flatpak)";
    asciidraw.enable = opts.item "AsciiDraw (Flatpak)";
  };
  artcraftApps = [ "photocraft" "gridcraft" "wordcraft" "deckcraft" "soundcraft" "figcraft" "filmcraft" "pdfcraft" ];
in
{
  imports = [
    inputs.artcraft.nixosModules.default
    (sal.system "программы · графика и звук" (
      opts.knobs "apps.media" programs { }
    ))
  ];

  options.custom.apps.media = lib.recursiveUpdate programs {
    enable = opts.category "графику, видео и звук";
    artcraft.apps = lib.mkOption {
      type = lib.types.listOf (lib.types.enum artcraftApps);
      default = artcraftApps;
      description = "Приложения Artcraft; список можно сократить или оставить пустым.";
    };
  };

  config = lib.mkIf cfg.enable {
    programs.artcraft = lib.mkIf cfg.artcraft.enable {
      enable = true;
      apps = lib.filter (name: cfg.artcraft.${name}.enable) cfg.artcraft.apps;
    };

    environment.systemPackages = lib.optionals cfg.codecs.enable (with pkgs.gst_all_1; [
      gstreamer gst-plugins-base gst-plugins-good gst-plugins-ugly gst-libav
    ]);

    hm.home.packages = opts.packages cfg {
      krita = pkgs.krita;
      gimp = pkgs.gimp;
      glaxnimate = pkgs.glaxnimate;
      kdenlive = pkgs.kdePackages.kdenlive;
      obs = pkgs.obs-studio;
      showmethekey = pkgs.showmethekey;
      audacity = pkgs.audacity;
      ffmpeg = pkgs.ffmpeg;
      swayimg = pkgs.swayimg;
      clapper = pkgs.clapper;
      kew = pkgs.kew;
    };

    services.flatpak.packages = lib.mkIf config.custom.apps.flatpak.enable (
      lib.optionals cfg.libresprite.enable [ "com.github.libresprite.LibreSprite" ]
      ++ lib.optionals cfg.asciidraw.enable [ "io.github.nokse22.asciidraw" ]
    );
  };
}
