# Публичный пример. Личные значения задавай в configuration.nix (игнорируется Git).
# Для установки: cp configuration.example.nix configuration.nix
{ lib, ... }:

{
  imports = [
    ./modules
    ./hardware-configuration.example.nix
  ];

  networking.hostName = "nixos";
  custom.user = "nixos";
  custom.desktop.sessions = [ "alchemist" ];
  # Тема терминала — в настройках («Система») или `bash-theme set`; строка
  # здесь закрепит её: custom.shell.theme = "minimal";

  # На новой машине сначала выключи Secure Boot, пока нет своих ключей.
  custom.secureBoot.enable = false;
  custom.hardware.luksName = "cryptroot";
  custom.apps.flatpak.enable = false;
  custom.apps.appimage.enable = false;

  # Необязательные категории выключены. Включай только нужное в своём
  # configuration.nix, например:
  # custom.apps.ai.enable = true;
  # custom.apps.ai.ollama.enable = false;
  # custom.apps.dev.enable = true;
  # custom.apps.games.enable = true;
  # custom.apps.media.enable = true;
  # custom.apps.social.enable = true;
  # custom.apps.files.enable = true;
  # custom.apps.tools.enable = true;

  # Публичные значения по умолчанию: UTC и en_US.UTF-8. Локаль, часовой пояс,
  # мониторы, автозапуск, пути проектов и правила USB задавай только локально.
  system.stateVersion = "25.05";
}
