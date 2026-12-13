# Вид `today` по умолчанию — строгий, без украшений. Тема bash задаёт свой
# в today.sh (modules/shell/themes/<тема>/today.sh). Он подключается раньше,
# а здесь определяется только то, чего тема не задала, — как с
# __theme_not_found в modules/shell/interactive.sh.
#
#   __today_header                      шапка
#   __today_fact     ИМЯ ЗНАЧЕНИЕ        строка о машине
#   __today_problems ЧИСЛО               перед списком поломок
#   __today_problem  ЧТО ПОДРОБНО СОВЕТ  одна поломка; ПОДРОБНО и СОВЕТ бывают пустыми
#   __today_all_ok                       если поломок нет
#   __today_note     ТЕКСТ               не поломка, но стоит знать
#   __today_footer                       в конце
#
# Для шапки готовы today_date («четверг, 26 ноября») и today_time («15:42»).
# Ширину полей — через %-Nls, а не %-Ns: у printf в bash %s считает байты,
# и кириллица съезжает.

t_dim=$'\e[38;5;248m' t_hi=$'\e[38;5;117m' t_ok=$'\e[38;5;156m'
t_warn=$'\e[38;5;229m' t_err=$'\e[38;5;203m' t_off=$'\e[0m'

if ! declare -F __today_header >/dev/null; then
  __today_header() {
    printf '\n  %sСегодня %s, %s%s\n\n' "$t_hi" "$today_date" "$today_time" "$t_off"
  }
fi

if ! declare -F __today_fact >/dev/null; then
  __today_fact() {
    printf '  %s%-10ls%s %s\n' "$t_dim" "$1" "$t_off" "$2"
  }
fi

if ! declare -F __today_problems >/dev/null; then
  __today_problems() {
    printf '\n  %sСломалось: %s%s\n' "$t_warn" "$1" "$t_off"
  }
fi

if ! declare -F __today_problem >/dev/null; then
  __today_problem() {
    printf '\n  %s✗ %s%s\n' "$t_err" "$1" "$t_off"
    [[ -z $2 ]] || printf '    %s\n' "$2"
    [[ -z $3 ]] || printf '    %s→ %s%s\n' "$t_dim" "$3" "$t_off"
  }
fi

if ! declare -F __today_all_ok >/dev/null; then
  __today_all_ok() {
    printf '\n  %s✓ Ничего не сломалось%s\n' "$t_ok" "$t_off"
  }
fi

if ! declare -F __today_note >/dev/null; then
  __today_note() {
    printf '  %s• %s%s\n' "$t_dim" "$1" "$t_off"
  }
fi

if ! declare -F __today_footer >/dev/null; then
  __today_footer() {
    printf '\n  %sПодробно: diag%s\n\n' "$t_dim" "$t_off"
  }
fi
