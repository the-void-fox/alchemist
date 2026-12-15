# Оверлей: свои пакеты и пакеты из входов флейка — как обычные pkgs.<имя>.
#
# Он для НОВЫХ пакетов и для подмены листьев графа. Подменишь пакет из его
# середины (была попытка с adwaita-icon-theme) — из кэша выпадет всё, что от
# него зависит, и соберётся из исходников. Такие правки делаются на месте.
inputs: final: _prev:

let
  system = final.stdenv.hostPlatform.system;
  fromInput = name: inputs.${name}.packages.${system}.default;
in
{
  # Свой композитор; невыбранные плагины не попадают на диск:
  # alchemist.override { plugins = [ "scrolling" ]; }
  alchemist = final.callPackage ./alchemist.nix { };
  hydra-launcher = final.callPackage ./hydra.nix { };
  mercurius = final.callPackage ./mercurius.nix { };
  redot = final.callPackage ./redot.nix { };
  sal = final.callPackage ./sal.nix { };
  space-fonts = final.callPackage ./space-fonts.nix { };
  # Со своего замороженного nixpkgs, иначе час сборки на каждый update
  # (см. вход nixpkgs-redot-mcp во flake.nix).
  redot-mcp = inputs.nixpkgs-redot-mcp.legacyPackages.${system}.callPackage ./redot-mcp.nix { };

  claude-code = fromInput "claude-code"; # в nixpkgs отстаёт на несколько версий
  helium = fromInput "helium";
  radmin-vpn = fromInput "radmin-vpn";
  rust-rim = fromInput "rust-rim";
  void-connect = fromInput "void-connect";
}
