{
  lib,
  rustPlatform,
  pkg-config,
  libGL,
  libgbm,
  libinput,
  libxkbcommon,
  seatd,
  udev,
  wayland,
  # Плагины в сборке. Невыбранных нет ни в бинаре, ни в /nix/store.
  plugins ? [
    "floating"
    "scrolling"
    "tiling"
  ],
}:

rustPlatform.buildRustPackage {
  pname = "alchemist";
  version = (lib.importTOML ../Cargo.toml).workspace.package.version;

  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../Cargo.toml
      ../Cargo.lock
      ../config
      ../crates
      ../plugins
    ];
  };
  cargoLock.lockFile = ../Cargo.lock;

  cargoBuildFlags = [
    "--package"
    "alchemist"
  ];
  buildNoDefaultFeatures = true;
  buildFeatures = plugins;

  # Тесты — у всего рабочего пространства и всех плагинов, сколько бы их ни
  # вошло в бинарь.
  cargoTestFlags = [ "--workspace" ];
  checkNoDefaultFeatures = false;
  checkFeatures = [ ];

  nativeBuildInputs = [ pkg-config ];
  # libseat — сессия (права на видеокарту и ввод без root), libinput и udev —
  # мыши, клавиатуры и мониторы, libgbm — буферы кадров для мониторов.
  buildInputs = [
    libgbm
    libinput
    libxkbcommon
    seatd
    udev
  ];

  # EGL и libwayland-* композитор открывает через dlopen: без rpath их не найти.
  postFixup = ''
    patchelf --add-rpath ${
      lib.makeLibraryPath [
        libGL
        libxkbcommon
        wayland
      ]
    } $out/bin/alchemist
  '';

  meta = {
    description = "Wayland-композитор, в котором раскладку окон дают плагины";
    license = lib.licenses.gpl3Plus;
    mainProgram = "alchemist";
    platforms = lib.platforms.linux;
  };
}
