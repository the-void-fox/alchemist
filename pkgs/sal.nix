{
  lib,
  rustPlatform,
}:

rustPlatform.buildRustPackage {
  pname = "sal";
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
    "sal"
  ];
  cargoTestFlags = [
    "--package"
    "sal"
  ];

  meta = {
    description = "Соль: выбор из интерфейса и память программ на Nix, совместимо с декларативным конфигом";
    license = lib.licenses.gpl3Plus;
    mainProgram = "sal";
    platforms = lib.platforms.linux;
  };
}
