# Значения Соли для проверки во flake.nix (checks → sal-nix): опции custom.
{
  shell.theme = "nixi";
  # Перекрыто строкой конфига: она сильнее Соли.
  today.autostart = "off";
  # null опции в интерфейсе — "".
  today.monitor = "DP-1";
  news.monitor = "";
  news.feeds = [
    "LOR"
    "OpenNET"
  ];
  updates.keep = 30;
  # Категория программ и программа в ней.
  apps.tools.enable = true;
  apps.tools.htop.enable = false;
  # Открывает порты, поэтому не описана: не читается.
  apps.files.syncthing.enable = false;
  # Модуль этого не описывал: не читается.
  security.usbguard.enable = false;
}
