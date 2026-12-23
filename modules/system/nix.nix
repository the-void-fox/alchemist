{
  config,
  inputs,
  lib,
  pkgs,
  ...
}:

let
  sal = import ./sal/lib.nix { inherit lib; };
  cfg = config.custom.updates;
in
{
  imports = [
    (sal.system "обновления" [
      {
        option = "updates.remind";
        name = "Напоминать об обновлении";
        help = "Пакетам столько дней — строка в today; 0 — никогда";
        kind.number = {
          min = 0;
          max = 60;
          step = 1;
          unit = "д";
        };
      }
      {
        option = "updates.keep";
        name = "Хранить прошлые системы";
        help = "К ним можно вернуться в меню загрузки";
        kind.number = {
          min = 7;
          max = 90;
          step = 1;
          unit = "д";
        };
      }
    ])
  ];

  options.custom.updates = {
    remind = lib.mkOption {
      type = lib.types.ints.between 0 365;
      default = 0;
      description = ''
        Через сколько дней `today` напомнит, что пакеты пора обновить: по дате
        nixpkgs, с которой собрана система, без сети. 0 — не напоминать.
      '';
    };
    keep = lib.mkOption {
      type = lib.types.ints.between 7 365;
      default = 14;
      description = "Сколько дней хранить прошлые поколения: старше — удаляет еженедельная уборка.";
    };
  };

  config = {
    nixpkgs = {
      config.allowUnfree = true;
      overlays = [ (import ../../pkgs inputs) ];
    };

    nix = {
      # Только флейки. Без старого канала `nix-shell -p` и <nixpkgs> берут
      # nixpkgs самой системы.
      channel.enable = false;

      settings = {
        experimental-features = [
          "nix-command"
          "flakes"
        ];
        allowed-users = [
          "root"
          config.custom.user
        ];
        trusted-users = [ "root" ];
        require-sigs = true;
        sandbox = true;

        # cache.nixos.org и его ключ NixOS добавляет сам (mkAfter). Пока он стоял
        # здесь ещё раз, без завершающего «/», Nix считал это двумя разными
        # кэшами и на каждый промах ходил в cache.nixos.org дважды.
        substituters = [
          # Готовые сборки свежей экосистемы Wayland (niri, noctalia и прочее),
          # которых нет в основном кэше. Без него — полчаса компиляции.
          "https://nix-community.cachix.org"
        ];
        trusted-public-keys = [
          "nix-community.cachix.org-1:mB9FSh9qf2dCimDSUo8Zy7bkq5CX+/rkCWyvRCYg3Fs="
        ];

        download-buffer-size = 104857600; # 100 МиБ
        http-connections = 12;

        # Подвисшую загрузку из кэша обрывать через минуту, а не через пять,
        # и пробовать заново до 10 раз, а не до 5.
        stalled-download-timeout = 60;
        download-attempts = 10;

        # Медленный диск может не успевать за сетью: при заполнении буфера curl
        # ставит поток на паузу, и HTTP/2 может разорвать соединение. По HTTP/1.1
        # такая пауза — обычное притормаживание TCP, соединение живёт.
        http2 = false;

        # Не удалять при сборке мусора то, из чего собраны живые пакеты.
        # Главное здесь — архивы несвободных программ и шрифтов: в кэше NixOS
        # их нет, и после обновления nixpkgs они могут скачиваться заново.
        # Цена — дополнительное место на диске, пока жива ссылающаяся система.
        keep-outputs = true;

        # Умеренные значения по умолчанию; одному тяжёлому пакету все ядра
        # отдаёт `rebuild --heavy`. Для своей машины можно переопределить.
        cores = lib.mkDefault 3;
        max-jobs = lib.mkDefault 2;

        # Личный пульт игнорируется, а rebuild не меняет индекс автоматически.
        warn-dirty = false;
      };

      gc = {
        automatic = true;
        dates = "weekly";
        options = "--delete-older-than ${toString cfg.keep}d";
      };
      optimise.automatic = true;
    };

    # Сборки — в /var/tmp на диске: /tmp — tmpfs на половину памяти
    # (hardware/storage.nix), и тяжёлая сборка упиралась там в ENOSPC.
    systemd.services.nix-daemon.environment = {
      TMPDIR = "/var/tmp";

      # Флаги для curl внутри fetchurl, то есть для всего, что качается не из
      # кэша, а с GitHub и сайтов производителей. Свои у него только `--retry 3`
      # и никакого ограничения скорости: зависшее соединение висело бесконечно.
      # Теперь, если скорость меньше 10 КиБ/с целую минуту, curl обрывает
      # загрузку и продолжает с того же места (`--continue-at -` у fetchurl
      # уже есть), всего до 10 попыток. На хэши производных не влияет:
      # переменная «нечистая», пересборки не будет.
      NIX_CURL_FLAGS = "--retry 10 --retry-delay 5 --speed-limit 10240 --speed-time 60";
    };

    # Чужие бинарники (скачанные программы, старые игры) ищут библиотеки по
    # стандартным путям, которых в NixOS нет; nix-ld их подкладывает.
    # Не запускается — `ldd ./программа` покажет, чего не хватает.
    programs.nix-ld = {
      enable = true;
      libraries = with pkgs; [
        stdenv.cc.cc.lib
        zlib
        openssl
        curl
        glib
        glibc
        libGL
        libxkbcommon
        wayland
        alsa-lib
        libX11
        libXcursor
        libXi
        libXrandr
        libxcb
        gtk3
        cairo
        pango
        gdk-pixbuf
        freetype
        fontconfig
        dbus
        nss
        nspr
        expat
      ];
    };
  };
}
