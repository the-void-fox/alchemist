# Стрим-панель в теме «Hacker»: зелёный моноширинный терминал, оранжевые полосы.
# Во сне мигает курсор.
{
  theme = {
    background = "#000000";
    foreground = "#00ff00";
    accent = "#ff8700";
    font = "Adwaita Mono";
  };

  page.sleep.span = [
    {
      keys = [
        6
        7
        8
      ];
      text = [
        "$ sleep █"
        "$ sleep ▁"
      ];
      delays = 0.6;
    }
  ];
}
