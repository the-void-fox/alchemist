# Кнопка питания и крышка ноутбука. Решает logind; перед сном экран запирает
# mercurius sleep-lock, если он включён. Умолчания — как у самого logind.
{ config, lib, ... }:

let
  cfg = config.custom.hardware;
  sal = import ../system/sal/lib.nix { inherit lib; };

  action =
    default: description:
    lib.mkOption {
      type = lib.types.enum [
        "ignore"
        "suspend"
        "poweroff"
      ];
      inherit default description;
    };

  choice = [
    [
      "ничего"
      "ignore"
    ]
    [
      "сон"
      "suspend"
    ]
    [
      "выключить"
      "poweroff"
    ]
  ];
in
{
  imports = [
    (sal.system "оборудование" [
      {
        option = "hardware.powerKey";
        name = "Кнопка питания";
        help = "Короткое нажатие; если держать, компьютер выключится сам";
        kind = { inherit choice; };
      }
      {
        option = "hardware.lid";
        name = "Крышка ноутбука";
        help = "Когда закрыли; с внешним монитором — ничего";
        kind = { inherit choice; };
      }
    ])
  ];

  options.custom.hardware = {
    powerKey = action "poweroff" "Что делает короткое нажатие кнопки питания.";
    lid = action "suspend" ''
      Что делать, когда закрыли крышку ноутбука. С внешним монитором или в
      док-станции logind её не слушает (HandleLidSwitchDocked).
    '';
  };

  config.services.logind.settings.Login = {
    HandlePowerKey = lib.mkDefault cfg.powerKey;
    HandleLidSwitch = lib.mkDefault cfg.lid;
  };
}
