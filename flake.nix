{
  description = "Alchemist — a setup for mildly paranoid people";

  inputs = {
    nixpkgs.url = "github:nixos/nixpkgs/nixos-unstable";

    # Замороженный nixpkgs только для redot-mcp (pkgs/redot-mcp.nix).
    nixpkgs-redot-mcp.url = "github:nixos/nixpkgs/f9a75f41be3a74eab55d3a7679d34ad6cc0da977";

    # Замороженный nixpkgs только для mango 0.14 (sessions/mango).
    nixpkgs-mango.url = "github:nixos/nixpkgs/7525d999cd850b9a488817abc89c75dc733acf17";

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
    driftwm = {
      url = "github:malbiruk/driftwm";
      inputs.nixpkgs.follows = "nixpkgs";
    };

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
      intel = mkSystem { imports = [ ./configuration.example.nix ]; custom.hardware.cpuVendor = "intel"; };
      amd = mkSystem { imports = [ ./configuration.example.nix ]; custom.hardware.cpuVendor = "amd"; };
      secureBoot = mkSystem {
        imports = [ ./configuration.example.nix ];
        custom.secureBoot.enable = nixpkgs.lib.mkForce true;
      };
      apps = mkSystem {
        imports = [ ./configuration.example.nix ];
        custom.apps.ai.enable = true;
        custom.apps.ai.ollama.enable = false;
        custom.apps.ai.koboldcpp.enable = true;
        custom.apps.ai.simplexity.enable = false;
        custom.apps.flatpak.enable = nixpkgs.lib.mkForce true;
        custom.apps.tools.eza.enable = false;
      };
      # Lua для hyprstack Nix собирает из пульта, и опечатку в нём Hyprland
      # покажет только при входе. HDMI-A-1 нет среди мониторов — на нём
      # проверяется предупреждение.
      desktop = mkSystem {
        imports = [ ./configuration.example.nix ];
        custom.desktop.sessions = nixpkgs.lib.mkForce [ "hyprstack" ];
        custom.desktop.monitors.DP-1.mode = "1920x1080@60";
        custom.desktop.autostart = {
          DP-1."1" = "foot";
          HDMI-A-1."2" = { command = "foot"; class = "foot"; };
        };
        custom.news.monitor = "DP-1";
        # Так «где фокус» переносит из интерфейса sal freeze.
        custom.today.monitor = "";
      };
      ryoku = mkSystem {
        imports = [ ./configuration.example.nix ];
        custom.desktop.sessions = nixpkgs.lib.mkForce [ "ryoku" "alchemist" ];
        custom.desktop.monitors.DP-1.mode = "1920x1080@60";
        custom.news.monitor = "DP-1";
      };
      # Сеансы без своей оболочки — с rofi и mako.
      basics = mkSystem {
        imports = [ ./configuration.example.nix ];
        custom.desktop.sessions = nixpkgs.lib.mkForce [ "niri" "mango" "driftwm" ];
      };
      # Скрипты собираются так же, как в системе: writeShellApplication гоняет
      # полный shellcheck, а не только ошибки, как shellTests ниже.
      scriptsSystem = mkSystem {
        imports = [ ./configuration.example.nix ];
        custom.apps.games.enable = true;
        custom.apps.votv.enable = true;
      };
      # Соль: значения из tests/sal подмешиваются в тему Mercurius ниже строк
      # конфига, а закреплённые ключи помнят, где заданы.
      salSystem = mkSystem {
        imports = [ ./configuration.example.nix ];
        custom.sal.source = ./tests/sal;
        custom.mercurius.enable = true;
        custom.mercurius.settings.font.size = 14;
        custom.mercurius.bar.settings.position = "top";
        custom.desktop.sessions = [ "alchemist" ];
        custom.alchemist.settings.input.focus-follows-mouse = false;
        custom.today.autostart = "problems";
      };
      scriptNames = [ "bash-theme" "desktop-env" "diag" "luks-header-backup" "rebuild" "secureboot-backup" "space-report" "today" "votv" "vpn" ];
      scripts =
        let
          inherit (scriptsSystem.config) environment home-manager custom;
          candidates = environment.systemPackages ++ home-manager.users.${custom.user}.home.packages;
          found = builtins.filter (p: builtins.elem (p.name or "") scriptNames) candidates;
          foundNames = map (p: p.name) found;
          missing = builtins.filter (n: !(builtins.elem n foundNames)) scriptNames;
        in
        assert nixpkgs.lib.assertMsg (missing == [ ]) "checks.scripts: не найдены ${toString missing}";
        pkgs.linkFarmFromDrvs "alchemist-scripts" found;
      shellTests = pkgs.runCommand "alchemist-shell-tests" {
        nativeBuildInputs = [ pkgs.bash pkgs.coreutils pkgs.diffutils pkgs.findutils pkgs.gawk pkgs.git pkgs.gnugrep pkgs.gnused pkgs.gnutar pkgs.jq pkgs.python3 pkgs.shellcheck pkgs.util-linux ];
      } ''
        cp -R ${self}/modules ${self}/tests ${self}/pkgs .
        chmod -R u+w modules tests pkgs
        for script in modules/security/tools/luks-header-backup.sh modules/security/tools/secureboot-backup.sh modules/apps/votv/votv.sh modules/desktop/desktop-env.sh modules/shell/bash-theme.sh modules/system/rebuild/rebuild.sh modules/system/rebuild/window.sh modules/system/rebuild/ui.sh pkgs/hydra.update.sh; do
          bash -n "$script"
        done
        shellcheck -s bash --severity=error pkgs/hydra.update.sh modules/security/tools/luks-header-backup.sh modules/security/tools/secureboot-backup.sh modules/apps/votv/votv.sh modules/desktop/desktop-env.sh modules/shell/bash-theme.sh modules/system/rebuild/rebuild.sh modules/system/rebuild/window.sh modules/system/rebuild/ui.sh
        echo "Shell test effective UID: $EUID"
        for test in rebuild desktop-env luks-header-backup votv today; do
          echo "Running $test tests"
          if ! bash "tests/$test-check.sh"; then
            echo "Failed $test tests; rerunning with Bash tracing"
            bash -x "tests/$test-check.sh" || true
            exit 1
          fi
        done
        touch $out
      '';
      pythonTests = pkgs.runCommand "alchemist-python-tests" {
        nativeBuildInputs = [ pkgs.python3 ];
      } ''
        cp -R ${self}/modules ${self}/tests .
        chmod -R u+w modules tests
        python3 -m unittest discover -s tests -v
        touch $out
      '';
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

      checks.${system} = {
        # Сборка композитора вместе с тестами ядра и плагинов.
        alchemist = self.packages.${system}.alchemist;
        # Виджеты и их тесты: раскладка, мышь, анимации, доступность.
        mercurius = self.packages.${system}.mercurius;
        # Соль и её тесты: формат Nix, правка с сохранением комментариев,
        # закреплённые ключи, слежка за файлом.
        sal = self.packages.${system}.sal;
        example = pkgs.runCommand "alchemist-example-eval" { } ''
          echo ${builtins.unsafeDiscardStringContext example.config.system.build.toplevel.drvPath} > $out
        '';
        shell = shellTests;
        inherit scripts;
        python = pythonTests;
        desktop =
          let
            cfg = desktop.config;
            lua = pkgs.writeText "hyprstack-extra.lua" cfg.home-manager.users.${cfg.custom.user}.programs.hyprstack.extraConfig;
          in
          assert builtins.any (nixpkgs.lib.hasPrefix "custom.desktop.autostart: монитора HDMI-A-1 нет") cfg.warnings;
          assert !(builtins.any (nixpkgs.lib.hasPrefix "custom.news.monitor") cfg.warnings);
          assert cfg.custom.today.monitor == null;
          # Мониторы известны — в «Системе» их выбирают из списка.
          assert builtins.any (k: k.key == "news.monitor" && k.kind.choice == [ [ "не открывать" "" ] [ "DP-1" "DP-1" ] ])
            (builtins.fromJSON cfg.environment.etc."sal/system.json".text);
          pkgs.runCommand "alchemist-desktop-lua" { nativeBuildInputs = [ pkgs.lua5_4 ]; } ''
            luac -p ${lua}
            grep -q 'hl.on("hyprland.start"' ${lua}
            touch $out
          '';
        hardware = assert builtins.elem "kvm-intel" intel.config.boot.kernelModules;
          assert !(builtins.elem "kvm-amd" intel.config.boot.kernelModules);
          assert builtins.elem "intel_iommu=on" intel.config.boot.kernelParams;
          assert !(builtins.elem "amd_iommu=on" intel.config.boot.kernelParams);
          assert builtins.elem "kvm-amd" amd.config.boot.kernelModules;
          assert !(builtins.elem "kvm-intel" amd.config.boot.kernelModules);
          assert builtins.elem "amd_iommu=on" amd.config.boot.kernelParams;
          assert !(builtins.elem "intel_iommu=on" amd.config.boot.kernelParams);
          assert !(example.config.specialisation ? nvidia);
          pkgs.runCommand "alchemist-hardware-eval" { } "touch $out";
        # Ryoku не должен ни собирать систему сам, ни ходить в сеть при входе,
        # ни менять оболочку входа, ни доверять чужому кэшу.
        ryoku =
          let
            cfg = ryoku.config;
            inherit (nixpkgs) lib;
          in
          assert builtins.all (a: a.assertion) cfg.assertions;
          assert builtins.elem "ryoku-niri" cfg.services.displayManager.sessionData.sessionNames;
          assert !cfg.programs.hyprland.enable;
          # Окно входа — его же; без сессии ryoku остаётся ReGreet.
          assert cfg.services.displayManager.sddm.enable && !cfg.services.greetd.enable;
          assert cfg.services.displayManager.sddm.theme == "ryoku";
          assert basics.config.services.greetd.enable && !basics.config.services.displayManager.sddm.enable;
          # Несовместимые сессии вместе не собираются.
          assert builtins.any (a: !a.assertion) (ryoku.extendModules {
            modules = [ { custom.desktop.sessions = lib.mkOverride 40 [ "ryoku" "hyprstack" ]; } ];
          }).config.assertions;
          assert lib.getName cfg.users.defaultUserShell == "bash-interactive";
          assert !(builtins.any (lib.hasInfix "ryotunes") cfg.nix.settings.substituters);
          assert !cfg.systemd.user.services.ryoku-hyperion-apps.enable;
          assert !cfg.systemd.user.timers.ryoku-ai-usage.enable;
          assert !cfg.virtualisation.docker.enable;
          assert !(lib.hasPrefix "/etc" cfg.programs.ryoku.updateFlake);
          # Запреты — раньше разрешений Ryoku, и имена его скриптов те же.
          assert lib.hasInfix "ryoku-save-(timezone|apps)" (builtins.head (lib.splitString "ryoku-power" cfg.security.polkit.extraConfig));
          assert builtins.all (name: lib.hasInfix "\"${name}\"" (builtins.readFile "${inputs.ryoku}/nix/modules/ryoku.nix")) [ "ryoku-save-timezone" "ryoku-save-apps" ];
          pkgs.runCommand "alchemist-ryoku-eval" { nativeBuildInputs = [ pkgs.niri ]; } ''
            cp ${pkgs.writeText "user.kdl" cfg.home-manager.users.${cfg.custom.user}.xdg.configFile."niri/user.kdl".text} user.kdl
            cp ${pkgs.writeText "outputs.kdl" cfg.home-manager.users.${cfg.custom.user}.xdg.configFile."niri/monitors_user.kdl".text} outputs.kdl
            niri validate -c user.kdl
            niri validate -c outputs.kdl
            touch $out
          '';
        basics = assert basics.config.custom.desktop.basics.enable;
          assert basics.config.security.pam.services ? swaylock;
          # Сборка скрипта — это и полный shellcheck.
          nixpkgs.lib.findFirst (p: (p.name or "") == "desktop-basics") null basics.config.environment.systemPackages;
        secureboot = assert secureBoot.config.boot.lanzaboote.enable;
          assert !secureBoot.config.boot.loader.systemd-boot.enable;
          assert secureBoot.config.boot.lanzaboote.pkiBundle == "/etc/secureboot";
          pkgs.runCommand "alchemist-secureboot-eval" { } "touch $out";
        apps = assert !example.config.services.flatpak.enable;
          assert !example.config.programs.appimage.enable;
          assert !example.config.services.ollama.enable;
          assert !apps.config.services.ollama.enable;
          assert apps.config.services.flatpak.enable;
          assert apps.config.custom.apps.ai.koboldcpp.enable;
          assert !(builtins.elem "br.com.wiselabs.simplexity" apps.config.services.flatpak.packages);
          assert !(nixpkgs.lib.hasInfix "eza" (apps.config.environment.shellAliases.ls or ""));
          pkgs.runCommand "alchemist-apps-eval" { } "touch $out";
        sal-nix =
          let
            inherit (nixpkgs) lib;
            cfg = salSystem.config;
            sal = import ./modules/system/sal/lib.nix { inherit lib; };
            theme = cfg.custom.mercurius.settings;
            locks = builtins.fromJSON cfg.environment.etc."sal/mercurius.locks.json".text;
            inherit (cfg.custom.mercurius) bar wallpaper launcher;
            sections = builtins.fromJSON cfg.environment.etc."sal/mercurius.sections.json".text;
            bad = builtins.tryEval (builtins.deepSeq (sal.read ./tests/sal "bad") null);
            alchemist = cfg.custom.alchemist.settings;
            alchemistLocks = builtins.fromJSON cfg.environment.etc."sal/alchemist.locks.json".text;
            knobs = lib.listToAttrs (map (k: lib.nameValuePair k.key k) (builtins.fromJSON cfg.environment.etc."sal/system.json".text));
            systemLocks = builtins.fromJSON cfg.environment.etc."sal/system.locks.json".text;
            # Всё, что включается из настроек, — разом: файл Соли пишет любая
            # программа, и открыть порт или завести службу root он не должен.
            exposed = import ./tests/sal/exposed.nix { inherit lib example; };
          in
          assert exposed == { ports = [ ]; services = [ "ollama" ]; sockets = [ ]; wrappers = [ "gamemoded" ]; };
          assert theme.colors.accent == "#7aa2f7";
          assert theme.font.size == 14;
          assert !theme.motion.default.enabled;
          assert lib.hasPrefix "flake.nix:" locks.font.size;
          assert !(locks ? colors || locks ? motion);
          assert !(theme ? bar || theme ? wallpaper);
          assert bar.settings == { height = 32; position = "top"; };
          assert wallpaper.settings == { art.style = "orrery"; };
          assert launcher.settings == { };
          assert lib.hasPrefix "flake.nix:" locks.bar.position;
          assert !(locks.bar ? height || locks ? wallpaper || locks ? launcher);
          assert builtins.all (role: builtins.elem role sections) [ "bar" "launcher" "wallpaper" "notify" "osd" "lock" ];
          # Сеанс Alchemist запирает mercurius lock: без службы PAM он не запрёт.
          assert cfg.custom.mercurius.lock.enable;
          assert cfg.security.pam.services ? mercurius-lock;
          assert !bad.success;
          assert cfg.environment.sessionVariables.SAL_DIR == "/etc/nixos/sal";
          assert alchemist.animations.open.duration == 50;
          assert !alchemist.input.focus-follows-mouse;
          assert lib.hasPrefix "flake.nix:" alchemistLocks.input.focus-follows-mouse;
          assert !(alchemistLocks ? animations);
          assert cfg.environment.etc."xdg/alchemist/config.toml".enable;
          # Опции NixOS из интерфейса: Соль ниже строк конфига.
          assert cfg.custom.shell.theme == "nixi";
          assert cfg.custom.today.autostart == "problems";
          assert knobs."shell.theme".active == "nixi" && knobs."shell.theme".default == "minimal";
          assert knobs."shell.theme".config == null;
          assert knobs."today.autostart".config == "problems";
          assert cfg.custom.today.monitor == "DP-1" && cfg.custom.news.monitor == null;
          assert knobs."news.monitor".default == "" && knobs."news.monitor".active == "";
          assert knobs."today.monitor".active == "DP-1" && knobs."today.monitor".kind == "text";
          assert cfg.custom.news.feeds == [ "LOR" "OpenNET" ];
          assert cfg.nix.gc.options == "--delete-older-than 30d";
          assert knobs."updates.remind".active == 0;
          assert systemLocks == {
            apps.appimage.enable = "configuration.example.nix";
            desktop.sessions = "configuration.example.nix";
            today.autostart = "flake.nix";
          };
          assert cfg.custom.apps.tools.enable && !cfg.custom.apps.tools.htop.enable;
          assert knobs."apps.tools.enable".active && !knobs."apps.tools.enable".default;
          assert cfg.custom.apps.files.syncthing.enable;
          assert !(knobs ? "apps.files.syncthing.enable" || knobs ? "apps.social.enable");
          assert cfg.custom.security.usbguard.enable == example.config.custom.security.usbguard.enable;
          pkgs.runCommand "alchemist-sal-eval" { } "touch $out";
        vm = import ./tests/vm.nix { inherit inputs pkgs; };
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
