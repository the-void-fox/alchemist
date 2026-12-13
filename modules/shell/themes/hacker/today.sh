# Тема «Hacker»: сводка `today` в зелёной рамке. Что за функции —
# в modules/system/today/look.sh.

hk_green=$'\e[38;5;46m' hk_orange=$'\e[38;5;208m' hk_red=$'\e[38;5;196m'
hk_amber=$'\e[38;5;214m' hk_grey=$'\e[38;5;240m' hk_off=$'\e[0m'

# Строка внутри рамки.
__hk_line() { printf '%s  │%s %s\n' "$hk_green" "$hk_off" "${1:-}"; }

__today_header() {
  echo
  printf '%s  ┌──[ SYSTEM STATUS ]──[ %s · %s ]%s\n' "$hk_green" "$today_date" "$today_time" "$hk_off"
  __hk_line
}

__today_fact() {
  __hk_line "$(printf '%s[SYS]%s %-10ls %s%s%s' "$hk_green" "$hk_off" "$1" "$hk_orange" "$2" "$hk_off")"
}

__today_problems() {
  __hk_line
  printf '%s  ├──[ %sALERT: %s%s ]%s\n' "$hk_green" "$hk_red" "$1" "$hk_green" "$hk_off"
}

__today_problem() {
  __hk_line
  __hk_line "$(printf '%s[FAIL]%s %s' "$hk_red" "$hk_off" "$1")"
  [[ -z $2 ]] || __hk_line "       $2"
  [[ -z $3 ]] || __hk_line "$(printf '       %s> %s%s' "$hk_amber" "$3" "$hk_off")"
}

__today_all_ok() {
  __hk_line
  __hk_line "$(printf '%s[ OK ]%s Все подсистемы в норме' "$hk_green" "$hk_off")"
}

__today_note() {
  __hk_line "$(printf '%s[INFO]%s %s' "$hk_amber" "$hk_off" "$1")"
}

__today_footer() {
  __hk_line
  printf '%s  └─▶%s %sdiag — полный дамп системы%s\n\n' "$hk_green" "$hk_off" "$hk_grey" "$hk_off"
}
