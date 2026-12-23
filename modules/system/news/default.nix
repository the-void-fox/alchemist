# Новости — окно VoidDash (modules/desktop/voiddash.nix): IT и Linux за сутки
# из русских лент. При входе оно открывается на мониторе custom.news.monitor.
# Вручную — `voiddash news`; Enter открывает новость в браузере.
{ config, lib, ... }:

let
  sal = import ../sal/lib.nix { inherit lib; };
  cfg = config.custom.news;
  look = config.custom.voiddash.look.news;

  # Свой app-id — по нему композитор ставит окно на нужный монитор. Правила —
  # в hyprstack/default.nix и niri/default.nix, там он назван по имени.
  appId = "alchemist.news";

  # Ленты. limit — не больше стольких новостей из ленты за раз: «Лучшее» Хабра
  # даёт 40 статей за сутки, а 3DNews пишет по 15 новостей в день только про
  # софт. OpenNET и LOR — без предела: у них 2–6 новостей в день, и это всё
  # важное про Linux и свободный софт.
  known = [
    {
      name = "OpenNET";
      url = "https://www.opennet.ru/opennews/opennews_all_utf.rss";
    }
    {
      name = "LOR";
      url = "https://www.linux.org.ru/section-rss.jsp?section=1";
    }
    {
      name = "Хабр";
      url = "https://habr.com/ru/rss/articles/top/daily/?fl=ru";
      limit = 10;
    }
    {
      name = "3DNews";
      url = "https://3dnews.ru/software-news/rss/";
      limit = 8;
    }
  ];
  names = map (feed: feed.name) known;
in
{
  imports = [
    (sal.system "новости" [
      {
        option = "news.feeds";
        name = "Ленты";
        help = "Откуда новости за сутки";
        kind.flags = map (name: [
          name
          name
        ]) names;
        min = 1;
      }
    ])
  ];

  options.custom.news.feeds = lib.mkOption {
    type = lib.types.nonEmptyListOf (lib.types.enum names);
    default = names;
    description = "Какие ленты читает окно новостей.";
  };

  options.custom.news.monitor = lib.mkOption {
    type = lib.types.nullOr (lib.types.strMatching "[A-Za-z0-9-]+");
    default = null;
    example = "HDMI-A-2";
    description = ''
      Монитор, на котором окно новостей открывается при входе (имя
      коннектора, как в custom.desktop.monitors). null — не открывать.
    '';
  };

  config = {
    programs.voiddash.settings.window.news.layout = [
      {
        type = "header";
        inherit (look) icon greetings subtitle;
      }
      {
        type = "rss";
        inherit (look) title loading empty;
        feeds = lib.filter (feed: lib.elem feed.name cfg.feeds) known;
        hours = 24;
        refresh = 1800; # раз в полчаса: окно висит весь день
        preview = 6; # строк под текст выбранной новости
      }
    ];

    # Как и today — от graphical-session.target и с PATH сеанса (см. там же).
    systemd.user.services.news = lib.mkIf (cfg.monitor != null) {
      description = "Окно новостей при входе";
      wantedBy = [ "graphical-session.target" ];
      partOf = [ "graphical-session.target" ];
      after = [ "graphical-session.target" ];
      enableDefaultPath = false;
      serviceConfig.ExecStart = "${lib.getExe config.custom.voiddash.launcher} ${appId} Новости news";
    };
  };
}
