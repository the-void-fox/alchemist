{
  lib,
  rustPlatform,
  pkg-config,
  fontconfig,
  libGL,
  libgbm,
  libinput,
  libxkbcommon,
  seatd,
  udev,
  wayland,
  xwayland-satellite,
  # Плагины в сборке. Невыбранных нет ни в бинаре, ни в /nix/store.
  plugins ? [
    "floating"
    "scrolling"
    "tiling"
    "special"
    "pin"
    "memory"
    "idle"
    "overview"
    "switcher"
    "frames"
  ],
  # Необязательное в ядре. X11-программы — через xwayland-satellite. Ввод из
  # скриптов (alchemist msg pointer/key/type) — для автоматических проверок,
  # в обычной сборке его нет: меньше кода, которым можно нажимать за вас.
  withX11 ? true,
  withScriptInput ? false,
}:

rustPlatform.buildRustPackage {
  pname = "alchemist";
  version = (lib.importTOML ../Cargo.toml).workspace.package.version;

  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../Cargo.toml
      ../Cargo.lock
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
  buildFeatures =
    plugins ++ lib.optional withX11 "x11" ++ lib.optional withScriptInput "script-input";

  # Тесты — у всего рабочего пространства и всех плагинов, сколько бы их ни
  # вошло в бинарь. Mercurius — отдельный пакет со своими тестами.
  cargoTestFlags = [
    "--workspace"
    "--exclude"
    "mercurius"
  ];
  checkNoDefaultFeatures = false;
  checkFeatures = [ ];

  # X11-программы: satellite из той же сборки nixpkgs, а не из PATH —
  # работает и без него в системе. [xwayland] command в конфиге главнее.
  env = lib.optionalAttrs withX11 { ALCHEMIST_SATELLITE = lib.getExe xwayland-satellite; };

  nativeBuildInputs = [ pkg-config ];
  # libseat — сессия (права на видеокарту и ввод без root), libinput и udev —
  # мыши, клавиатуры и мониторы, libgbm — буферы кадров для мониторов,
  # fontconfig — шрифты для имён на рамках (frames; нужен и тестам).
  buildInputs = [
    fontconfig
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
