# Тема «Nixi»: сводку `today` рассказывает кошка ≽^•⩊•^≼ Что за функции —
# в modules/system/today/look.sh.

nx_pink=$'\e[38;5;212m' nx_blue=$'\e[38;5;117m' nx_green=$'\e[38;5;156m'
nx_yellow=$'\e[38;5;229m' nx_red=$'\e[38;5;203m' nx_grey=$'\e[38;5;248m'
nx_off=$'\e[0m'

# Строка внутри рамки.
__nx_line() { printf '%s│%s  %s\n' "$nx_pink" "$nx_off" "${1:-}"; }

__today_header() {
  local hello=(
    "Ня! Я проверила систему~"
    "Мур~ Вот что у нас сегодня:"
    "*обнюхала все провода* Докладываю, ня!"
  )
  echo
  printf '%s╭──────────────────────────────────────────────%s\n' "$nx_pink" "$nx_off"
  __nx_line "$(printf '%s≽^•⩊•^≼%s  %s%s%s' "$nx_pink" "$nx_off" "$nx_yellow" "${hello[RANDOM % ${#hello[@]}]}" "$nx_off")"
  __nx_line "$(printf '%s%s, %s%s' "$nx_grey" "$today_date" "$today_time" "$nx_off")"
  __nx_line
}

__today_fact() {
  __nx_line "$(printf '%s%-10ls%s %s%s%s' "$nx_grey" "$1" "$nx_off" "$nx_blue" "$2" "$nx_off")"
}

__today_problems() {
  local sad=(
    "Ня-а... кое-что сломалось (╥﹏╥)"
    "Ой-ой! Тут поломка, ня~ (｡•́︿•̀｡)"
    "*прижимает ушки* Не всё работает..."
  )
  __nx_line
  __nx_line "$(printf '%s%s%s' "$nx_yellow" "${sad[RANDOM % ${#sad[@]}]}" "$nx_off")"
}

__today_problem() {
  __nx_line
  __nx_line "$(printf '%s✗ %s!%s' "$nx_red" "$1" "$nx_off")"
  [[ -z $2 ]] || __nx_line "  $2"
  [[ -z $3 ]] || __nx_line "$(printf '  %s→ %s%s' "$nx_green" "$3" "$nx_off")"
}

__today_all_ok() {
  __nx_line
  __nx_line "$(printf '%s✓ Всё работает, ня~ Можно кодить! ≽^•⩊•^≼%s' "$nx_green" "$nx_off")"
}

__today_note() {
  __nx_line "$(printf '%s♡ %s%s' "$nx_pink" "$1" "$nx_off")"
}

__today_footer() {
  __nx_line
  printf '%s╰─%s %sПодробнее: diag%s\n\n' "$nx_pink" "$nx_off" "$nx_grey" "$nx_off"
}
