# Связь: мессенджеры, звонки, удалённый доступ, телефон.
{
  config,
  lib,
  pkgs,
  ...
}:

let
  cfg = config.custom.apps.social;
  opts = import ./options.nix { inherit lib; };
  sal = import ../system/sal/lib.nix { inherit lib; };
  programs = {
    ayugram.enable = opts.item "AyuGram";
    void-connect.enable = opts.item "VoidConnect и его LAN-порты";
    vesktop.enable = opts.item "Vesktop (Discord, Flatpak)";
    rustdesk.enable = opts.item "RustDesk (Flatpak)";
  };
in
{
  imports = [
    # Не выносятся: VoidConnect открывает порты, RustDesk — удалённый доступ.
    (sal.system "программы · связь" (
      opts.knobs "apps.social" (removeAttrs programs [ "void-connect" "rustdesk" ]) { }
    ))
  ];

  options.custom.apps.social = lib.recursiveUpdate programs {
    enable = opts.category "мессенджеры и удалённый доступ";
  };

  config = lib.mkIf cfg.enable {
    hm.home.packages = opts.packages cfg {
      ayugram = pkgs.ayugram-desktop;
      void-connect = pkgs.void-connect;
    };

    services.flatpak.packages = lib.mkIf config.custom.apps.flatpak.enable (
      lib.optionals cfg.vesktop.enable [ "dev.vencord.Vesktop" ]
      ++ lib.optionals cfg.rustdesk.enable [ "com.rustdesk.RustDesk" ]
    );

    # Порты открываются только вместе с приложением. Фильтр по адресу нужен
    # переносной системе: имена интерфейсов на разных машинах меняются.
    networking.firewall.extraCommands = lib.mkIf cfg.void-connect.enable ''
      for net in 10.0.0.0/8 172.16.0.0/12 192.168.0.0/16; do
        iptables -A nixos-fw -s "$net" -p tcp --dport 7700:7704 -j nixos-fw-accept
        iptables -A nixos-fw -s "$net" -p udp --dport 7700:7704 -j nixos-fw-accept
      done
    '';
  };
}
