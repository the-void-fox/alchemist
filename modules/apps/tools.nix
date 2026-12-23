# Утилиты на каждый день: терминал, система, заметки, мелочи.
{
  config,
  lib,
  pkgs,
  ...
}:

let
  cfg = config.custom.apps.tools;
  opts = import ./options.nix { inherit lib; };
  sal = import ../system/sal/lib.nix { inherit lib; };
  programs = {
    micro.enable = opts.item "Micro (редактор по умолчанию)";
    bat.enable = opts.item "bat";
    cyme.enable = opts.item "cyme";
    doggo.enable = opts.item "doggo";
    duf.enable = opts.item "duf";
    eza.enable = opts.item "eza";
    fd.enable = opts.item "fd";
    procs.enable = opts.item "procs";
    xcp.enable = opts.item "xcp";
    fastfetch.enable = opts.item "fastfetch";
    glib.enable = opts.item "GLib (gdbus, gsettings, gio)";
    htop.enable = opts.item "htop";
    ripgrep.enable = opts.item "ripgrep";
    tree.enable = opts.item "tree";
    neovim.enable = opts.item "Neovim";
    zellij.enable = opts.item "Zellij";
    bottom.enable = opts.item "bottom";
    erdtree.enable = opts.item "erdtree";
    wl-clipboard.enable = opts.item "wl-clipboard";
    cbonsai.enable = opts.item "cbonsai";
    mission-center.enable = opts.item "Mission Center";
    obsidian.enable = opts.item "Obsidian";
    monero-gui.enable = opts.optional "Monero GUI";
    xmrig.enable = opts.optional "XMRig (майнер, не запускается автоматически)";
    tesseract.enable = opts.item "Tesseract";
    wtype.enable = opts.item "wtype";
    xdotool.enable = opts.item "xdotool";
    dialect.enable = opts.item "Dialect (Flatpak)";
  };
  terminal = lib.getExe config.custom.apps.terminal.package;
  micro = pkgs.micro.overrideAttrs (old: {
    postInstall = (old.postInstall or "") + ''
      substituteInPlace $out/share/applications/micro.desktop \
        --replace-fail "Exec=micro %F" "Exec=${terminal} -e micro %F" \
        --replace-fail "Terminal=true" "Terminal=false"
    '';
  });
  core = {
    micro = micro;
    bat = pkgs.bat;
    cyme = pkgs.cyme;
    doggo = pkgs.doggo;
    duf = pkgs.duf;
    eza = pkgs.eza;
    fd = pkgs.fd;
    procs = pkgs.procs;
    xcp = pkgs.xcp;
    fastfetch = pkgs.fastfetch;
    glib = pkgs.glib;
    htop = pkgs.htop;
    ripgrep = pkgs.ripgrep;
    tree = pkgs.tree;
  };
in
{
  imports = [
    # XMRig (майнер) не выносится.
    (sal.system "программы · утилиты" (
      opts.knobs "apps.tools" (removeAttrs programs [ "xmrig" ]) { }
    ))
  ];

  options.custom.apps.tools = lib.recursiveUpdate programs {
    enable = opts.category "дополнительные утилиты и приложения";
  };

  config = lib.mkMerge [
    {
      # Основа оболочки и алиасы: остаются доступны даже без категории tools,
      # но каждый пакет можно выключить отдельно.
      environment.systemPackages = lib.concatLists (lib.mapAttrsToList
        (name: package: lib.optional cfg.${name}.enable package) core);
      environment.variables.EDITOR = if cfg.micro.enable then "micro" else if cfg.enable && cfg.neovim.enable then "nvim" else "vi";
    }

    (lib.mkIf cfg.enable {
      environment.systemPackages = opts.packages cfg {
        tesseract = pkgs.tesseract;
        wtype = pkgs.wtype;
        xdotool = pkgs.xdotool;
        xmrig = pkgs.xmrig;
      };

      hm.home.packages = opts.packages cfg {
        neovim = pkgs.neovim;
        zellij = pkgs.zellij;
        bottom = pkgs.bottom;
        erdtree = pkgs.erdtree;
        wl-clipboard = pkgs.wl-clipboard;
        cbonsai = pkgs.cbonsai;
        mission-center = pkgs.mission-center;
        obsidian = pkgs.obsidian;
        monero-gui = pkgs.monero-gui;
      };

      services.flatpak.packages = lib.mkIf config.custom.apps.flatpak.enable (lib.optional cfg.dialect.enable "app.drey.Dialect");
    })
  ];
}
