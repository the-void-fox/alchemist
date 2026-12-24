{
  lib,
  rustPlatform,
  pkg-config,
  fontconfig,
  libxkbcommon,
  pam,
  # Что собрать: null — всё, список — только эти cargo-фичи (их перечень с
  # пояснениями — в crates/mercurius/Cargo.toml).
  features ? null,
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
  buildNoDefaultFeatures = features != null;
  buildFeatures = lib.optionals (features != null) features;
  # Тесты панели рассчитаны на полный набор модулей.
  doCheck = features == null;

  # Ярлык «Настройки»: лаунчер находит его среди программ. Службой
  # приложение не запускается — только по щелчку.
  postInstall = ''
    install -Dm444 /dev/stdin $out/share/applications/mercurius-settings.desktop <<EOF
    [Desktop Entry]
    Type=Application
    Name=Настройки
    Name[en]=Settings
    Comment=Вид и поведение оболочки: выбор пишется в Соль
    Exec=$out/bin/mercurius settings
    TryExec=$out/bin/mercurius
    Icon=preferences-system-symbolic
    Categories=Settings;DesktopSettings;
    Keywords=настройки;тема;вид;settings;
    StartupNotify=false
    EOF
  '';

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
