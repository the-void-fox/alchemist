{
  lib,
  rustPlatform,
  pkg-config,
  fontconfig,
  libxkbcommon,
  pam,
}:

rustPlatform.buildRustPackage {
  pname = "mercurius";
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
    "mercurius"
  ];
  cargoTestFlags = [
    "--package"
    "mercurius"
  ];

  nativeBuildInputs = [ pkg-config ];
  # fontconfig — найти шрифты системы, libxkbcommon — раскладки клавиатуры,
  # pam — пароль экрана блокировки (mercurius lock; своя обвязка libpam).
  # Wayland — на чистом Rust, без libwayland.
  buildInputs = [
    fontconfig
    libxkbcommon
    pam
  ];

  meta = {
    description = "Виджеты для Wayland: панели, OSD, настройки — один вид у всех";
    license = lib.licenses.gpl3Plus;
    mainProgram = "mercurius";
    platforms = lib.platforms.linux;
  };
}
