{
  appimageTools,
  fetchurl,
  lib,
  makeWrapper,
  coreutils,
  util-linux,
  util-linuxMinimal,
  ...
}:

let
  pname = "hydra";
  version = "5.0.0";

  # С v5.0 бинарники больше не публикуются на GitHub-релизах — их раздаёт
  # официальный фид https://hydra-api-us-east-1.losbroxas.org/neo/releases
  # (стабильный канал, откатов/"pulled" нет).
  src = fetchurl {
    url = "https://builds.hydralauncher.gg/neo/releases/${version}/Hydra-Neo-${version}-52d2041-x86_64.AppImage";
    sha256 = "sha256-vUk8u0pcmrDLxg9Qbroq4lYfaVyv6TZV5TCXuO5mm7M=";
  };

  # Тот же extract, что wrapType2 делает внутри себя: одинаковые входы
  # (pname/version/src) дают один и тот же store path, так что это не
  # дубль сборки, а просто ссылка — нужна для иконки desktop-файла.
  extracted = appimageTools.extract { inherit pname version src; };

in
appimageTools.wrapType2 {
  inherit pname version src;

  # ВАЖНО: FHS-rootfs (rootfs-builder) симлинкает ТОЛЬКО явно перечисленные
  # пакеты — closure не расширяется (include_closures=false), зависимости
  # самих пакетов автоматически не подтягиваются. Дефолты appimageTools
  # уже содержат gtk3, pango, cairo, gdk-pixbuf, atk, harfbuzz, fontconfig,
  # glib, pipewire, libvdpau, libxkbcommon (вместе с libxkbcommon-x11),
  # gsettings-desktop-schemas и прочий Steam-chroot набор — их здесь
  # дублировать не нужно. Ниже — только то, чего в дефолтах НЕТ.
  extraPkgs =
    pkgs: with pkgs; [
      # --- из собственного списка v5 (электронная версия, оставлено) ---
      libsecret
      libnotify
      vulkan-loader
      libGL
      glib
      libX11
      libXcursor
      libXrandr
      libXi
      alsa-lib
      udev
      pkgsi686Linux.libGL
      pkgsi686Linux.vulkan-loader
      pkgsi686Linux.mesa

      # --- новые рантайм-зависимости нативной v5 (Rust/GPUI + веб-вьювер) ---
      webkitgtk_4_1  # libwebkit2gtk-4.1 + libjavascriptcoregtk-4.1 (прямой NEEDED)
      libsoup_3      # прямой NEEDED libwebkit2gtk (в webkitgtk_4_1 propagated, но в FHS не прокидывается)
      icu            # webkit линкуется против системного ICU (в AppImage не входит)
      libepoxy      # цепочка gtk3 (libgtk-3 → libepoxy), в дефолтах appimageTools отсутствует
      libva          # цепочка bundled ffmpeg: libva.so.2/libva-drm.so.2 (libvdpau в дефолтах уже есть)
      pipewire       # libpipewire-0.3.so.0 — прямой NEEDED (в дефолтах тоже есть, не страшно)
      util-linuxMinimal # свежие libmount/libblkid для LD_PRELOAD, см. обёртку ниже
    ];

  # С v5.0 Hydra переписана на Rust (GPUI) и Electron больше нет, поэтому
  # старые флаги --disable-features=UseRealtimeAudio и --ozone-platform=x11
  # (обход бага driftwm) ей не нужны: это были ключи Chromium. Обёртка
  # ниже оставлена ради приоритета CPU/диска (chrt/nice/ionice) и фикса
  # libmount.
  #
  # Фикс libmount: внутри AppImage лежит старый libmount/libblkid
  # (util-linux ≤ 2.39, определения только до MOUNT_2_39/BLKID_2_39), а
  # nixpkgs-gio (libgio) линкуется против свежего util-linux и требует
  # MOUNT_2_40+. RUNPATH AppImage ($ORIGIN/../lib) идёт раньше системного
  # поиска, так что bundled-версия всегда перебивает — без этого фикса
  # gio падает с «version `MOUNT_2_40' not found». LD_PRELOAD загружается
  # раньше всего и перекрывает оба поиска.
  extraInstallCommands = ''
    mv $out/bin/${pname} $out/bin/.${pname}-unwrapped
    cat > $out/bin/${pname} <<EOF
    #!/bin/sh
    export LD_PRELOAD="${util-linuxMinimal}/lib/libblkid.so.1:${util-linuxMinimal}/lib/libmount.so.1"
    exec ${util-linux}/bin/chrt --other 0 \
         ${coreutils}/bin/nice -n 5 \
         ${util-linux}/bin/ionice -c 2 -n 7 \
         $out/bin/.${pname}-unwrapped \
         "\$@"
    EOF
    chmod +x $out/bin/${pname}

    # Desktop-файл. appimageTools сам его НЕ ставит, а без него
    # hydralauncher:// (кнопка Install на themes.hydralauncher.gg) не доходит
    # до приложения: xdg-open не находит обработчик схемы, и ссылка
    # теряется. Имя обязано быть ровно hydralauncher.desktop — на это имя
    # смотрит register_protocol в Hydra и сама выставляет его дефолтным
    # обработчиком через xdg-settings.
    mkdir -p $out/share/applications $out/share/icons/hicolor/256x256/apps
    cat > $out/share/applications/hydralauncher.desktop <<EOF
    [Desktop Entry]
    Type=Application
    Name=Hydra
    Comment=Game launcher
    Exec=$out/bin/${pname} %U
    Icon=hydra-neo
    StartupWMClass=hydra-neo
    Terminal=false
    Categories=Game;
    MimeType=x-scheme-handler/hydralauncher;
    EOF
    # Иконка из AppImage (та же, что в его встроенном hydra-neo.desktop).
    cp -L ${extracted}/usr/share/icons/hicolor/256x256/apps/hydra-neo.png \
       $out/share/icons/hicolor/256x256/apps/hydra-neo.png
  '';

  meta = with lib; {
    description = "Hydra Launcher";
    homepage = "https://hydralauncher.com";
    license = licenses.mit;
    platforms = [ "x86_64-linux" ];
  };
}
