{ config, lib, ... }:

{
  options.custom.locale.formats = lib.mkOption {
    type = lib.types.str;
    default = "en_US.UTF-8";
    description = "Локаль форматов дат, чисел, валюты и бумаги; личное значение задаётся в configuration.nix.";
  };

  config = {
    # Нейтральные публичные значения. Часовой пояс и язык машины задаются локально.
    time.timeZone = lib.mkDefault "UTC";
    i18n = {
      defaultLocale = lib.mkDefault "en_US.UTF-8";
      extraLocaleSettings = lib.genAttrs [
        "LC_ADDRESS"
        "LC_IDENTIFICATION"
        "LC_MEASUREMENT"
        "LC_MONETARY"
        "LC_NAME"
        "LC_NUMERIC"
        "LC_PAPER"
        "LC_TELEPHONE"
        "LC_TIME"
      ] (_: config.custom.locale.formats);
    };
  };
}
