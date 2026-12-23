# Значения Соли для проверки во flake.nix (checks → sal-nix): опции custom.
{
  shell.theme = "nixi";
  # Перекрыто строкой конфига: она сильнее Соли.
  today.autostart = "off";
  # Модуль этого не описывал: не читается.
  security.usbguard.enable = false;
}
