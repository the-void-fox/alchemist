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
  sal = import ../system/sal/lib.nix { inherit lib; };
  toggle = option: name: help: {
    inherit option name help;
    kind = "toggle";
  };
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
    # Категорий files и social здесь нет: они открывают порты. dev — Podman с
    # сокетом root, flatpak — службу root: всё это только строкой конфига.
    (sal.system "программы" [
      (toggle "apps.ai.enable" "Нейросети" "Локальные модели и клиенты")
      (toggle "apps.games.enable" "Игры" "Steam, Wine, Proton, лаунчеры")
      (toggle "apps.media.enable" "Графика и звук" "Редакторы, запись, просмотр")
      (toggle "apps.tools.enable" "Утилиты" "Дополнительные программы на каждый день")
      (toggle "apps.appimage.enable" "AppImage" "Запуск через appimage-run")
      (toggle "apps.flatpak.flatseal.enable" "Flatseal" "Права Flatpak-приложений")
    ])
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
