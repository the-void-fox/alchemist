# Voices of the Void — бесплатная игра с itch.io, собрана только под Windows.
# Идёт через Proton (umu), версии и обновления — официальным YeetPatch.
{
  config,
  lib,
  pkgs,
  ...
}:

let
  cfg = config.custom.apps.votv;
  opts = import ../options.nix { inherit lib; };
  votv = pkgs.writeShellApplication {
    name = "votv";
    runtimeInputs = with pkgs; [
      coreutils curl findutils gawk gnugrep gnused gnutar gzip icoutils jq p7zip python3 xxhash
    ];
    runtimeEnv = {
      PROTON = "${pkgs.proton-ge-bin.steamcompattool}";
      DESYNC = lib.getExe' pkgs.desync "desync";
      YEETPATCH_URL = cfg.yeetpatchUrl;
      YEETPATCH_SHA256 = if cfg.yeetpatchHash == null then "" else cfg.yeetpatchHash;
    };
    text = builtins.readFile ./votv.sh;
  };
in
{
  options.custom.apps.votv = {
    enable = opts.category "Voices of the Void (нужны games и umu)";
    yeetpatchUrl = lib.mkOption {
      type = lib.types.str;
      default = "https://votv.dev/patcher_assets/download/YeetPatch-latest-linux.tar";
      description = "URL архива YeetPatch; лучше закрепить конкретную версию.";
    };
    yeetpatchHash = lib.mkOption {
      type = lib.types.nullOr (lib.types.strMatching "[0-9a-fA-F]{64}");
      default = null;
      description = "SHA-256 архива YeetPatch. Без него обновление и установка отказаны.";
    };
  };

  config = lib.mkIf cfg.enable {
    assertions = [
      {
        assertion = config.custom.apps.games.enable && config.custom.apps.games.umu.enable;
        message = "custom.apps.votv требует custom.apps.games.enable и custom.apps.games.umu.enable.";
      }
    ];

    hm.home.packages = [
      votv
      (pkgs.makeDesktopItem {
        name = "votv";
        desktopName = "Voices of the Void";
        comment = "Через Proton; обновления — проверенный YeetPatch";
        exec = "votv";
        icon = "votv";
        categories = [ "Game" ];
        actions.update = {
          name = "Обновить (YeetPatch)";
          exec = "${lib.getExe config.custom.apps.terminal.package} -e votv update --pause";
        };
      })
    ];
  };
}
