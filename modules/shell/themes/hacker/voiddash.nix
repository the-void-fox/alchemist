# Окна VoidDash в теме «Hacker»: зелёный терминал, прямые рамки, метки
# [ OK ] и [FAIL], как в today этой темы. Что за поля — в
# modules/desktop/voiddash.nix (строгий вид, поверх которого ложится этот).
{
  theme = {
    border = "plain";
    colors = {
      text = "46";
      dim = "240";
      accent = "46";
      title = "46";
      value = "208";
      ok = "46";
      warn = "214";
      error = "196";
      hint = "214";
      border = "46";
      focus = "208";
      selected_fg = "black";
      selected_bg = "46";
    };
    symbols = {
      ok = "[ OK ]";
      error = "[FAIL]";
      note = "[INFO]";
      hint = ">";
      new = "*";
      selected = ">";
    };
  };

  today = {
    icon = ">_";
    greetings = [ "SYSTEM STATUS" ];
    subtitle = "[ {date} · {time} ]";
    title = "SYS";
    ok = "Все подсистемы в норме";
    problems = "ALERT: {count}";
    loading = "scanning…";
  };

  news = {
    icon = ">_";
    greetings = [ "NEWSFEED" ];
    subtitle = "[ {date} · {time} ]";
    title = "LAST 24H";
    loading = "fetching feeds…";
    empty = "no new packets";
  };
}
