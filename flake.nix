{
  description = "Alchemist — Wayland-композитор, в котором раскладку окон дают плагины";

  inputs.nixpkgs.url = "github:nixos/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAll = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in
    {
      # Свой набор плагинов: alchemist.override { plugins = [ "scrolling" ]; }
      packages = forAll (pkgs: rec {
        alchemist = pkgs.callPackage ./nix/package.nix { };
        default = alchemist;
      });

      # Rust берётся из системы. Здесь — библиотеки, с которыми композитор
      # линкуется, и те, что он открывает на ходу (EGL, libwayland).
      devShells = forAll (pkgs: {
        default = pkgs.mkShell {
          nativeBuildInputs = [ pkgs.pkg-config ];
          buildInputs = with pkgs; [
            libgbm
            libinput
            libxkbcommon
            seatd
            udev
          ];
          LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath [
            pkgs.libGL
            pkgs.libxkbcommon
            pkgs.wayland
          ];
        };
      });

      overlays.default = final: _: { alchemist = final.callPackage ./nix/package.nix { }; };

      formatter = forAll (pkgs: pkgs.nixfmt-tree);
    };
}
