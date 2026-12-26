{
  description = "Alchemist — a setup for mildly paranoid people";

  inputs = {
    nixpkgs.url = "github:nixos/nixpkgs/nixos-unstable";

    # Замороженный nixpkgs только для redot-mcp (pkgs/redot-mcp.nix).
    nixpkgs-redot-mcp.url = "github:nixos/nixpkgs/f9a75f41be3a74eab55d3a7679d34ad6cc0da977";

    home-manager = {
      url = "github:nix-community/home-manager";
      inputs.nixpkgs.follows = "nixpkgs";
    };

    lanzaboote.url = "github:nix-community/lanzaboote/v1.2.0";
    nix-flatpak.url = "github:gmodena/nix-flatpak";

    # Рабочие столы.
    hyprstack.url = "github:hase9awa/hyprstack-shell";
    # Ryoku на niri. Свой nixpkgs не подменять: плагины Qt собраны под него.
    ryoku.url = "github:Ryoku-dev/Ryoku-on-NixOS/main";

    # Программы вне nixpkgs.
    claude-code.url = "github:sadjow/claude-code-nix";
    helium = {
      url = "github:AlvaroParker/helium-nix";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    artcraft = {
      url = "github:Devitek/artcraft-nixos";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    radmin-vpn = {
      url = "github:baptisterajaut/radmin-vpn-linux";
      inputs.nixpkgs.follows = "nixpkgs";
    };

    # Внешние проекты; локальную копию на одну сборку подставляет rebuild --local.
    void-connect = {
      url = "github:the-void-fox/VoidConnect";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    rust-rim = {
      url = "github:the-void-fox/rust-rim";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    voidpanel = {
      url = "github:the-void-fox/VoidPanel";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    voiddash = {
      url = "github:the-void-fox/VoidDash";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    { self, nixpkgs, ... }@inputs:
    let
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
      mkSystem = module: nixpkgs.lib.nixosSystem {
        specialArgs = { inherit inputs; };
        modules = [ module ];
      };
      example = mkSystem ./configuration.example.nix;
      local = if builtins.pathExists ./configuration.nix then ./configuration.nix else ./configuration.example.nix;
    in
    {
      nixosConfigurations = {
        # Git-флейк не видит игнорируемые файлы. rebuild делает снимок с
        # личным пультом; обычный публичный flake использует пример.
        nixos = mkSystem local;
        example = example;
      };

      packages.${system} = {
        alchemist = pkgs.callPackage ./pkgs/alchemist.nix { };
        mercurius = pkgs.callPackage ./pkgs/mercurius.nix { };
        sal = pkgs.callPackage ./pkgs/sal.nix { };
      };

      checks.${system} = import ./tests/checks.nix {
        inherit self inputs pkgs mkSystem example;
      };

      formatter.${system} = pkgs.nixfmt-tree;

      devShells.${system} = {
        # Alchemist и Mercurius: библиотеки для сборки и те, что открываются
        # на ходу. fontconfig — поиск шрифтов для текста Mercurius, pam —
        # пароль экрана блокировки (mercurius lock).
        alchemist = pkgs.mkShell {
          nativeBuildInputs = [ pkgs.pkg-config ];
          buildInputs = with pkgs; [ fontconfig libgbm libinput libxkbcommon pam seatd udev ];
          LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath [ pkgs.libGL pkgs.libxkbcommon pkgs.wayland ];
        };

        rust = pkgs.mkShell rec {
          packages = [ pkgs.pkg-config ];
          buildInputs = with pkgs; [ wayland libxkbcommon freetype fontconfig vulkan-loader libGL ];
          LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath buildInputs;
        };
      };
    };
}
