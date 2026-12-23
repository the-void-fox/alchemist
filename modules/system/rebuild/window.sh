# rebuild из приложения настроек, без терминала. ASKPASS приходит из
# ./default.nix.
#
#   rebuild --window [switch|boot …]   начать отдельно от вызвавшего и
#                                      печатать журнал; уже идёт — только журнал
#   rebuild --follow                   журнал идущей сборки; не идёт — код 3
#   rebuild --stop                     прервать, пока ничего не применяется
#
# Сборка живёт сама: окно закрыли — она идёт дальше, открыли — журнал с
# начала. Кроме вывода в журнале строки для окна: «::phase build|password|apply»
# и последняя, «::exit КОД».

window_dir=${XDG_RUNTIME_DIR:-/run/user/$UID}/rebuild

# Замок держит и сама сборка, и всё, что она запустила.
window_busy() {
  [[ -e $window_dir/lock ]] && ! flock -n "$window_dir/lock" true
}

window_follow() {
  if window_busy; then
    exec tail -n +1 -s 0.3 --pid="$(<"$window_dir/pid")" -f "$window_dir/log"
  fi
  exec cat "$window_dir/log"
}

window_start() {
  [[ -n ${ASKPASS:-} ]] || fail "Пароль спросить нечем: включи custom.rebuild.window."
  (umask 077; mkdir -p "$window_dir")
  exec 9>"$window_dir/lock"
  if flock -n 9; then
    rm -f "$window_dir/log"
    (umask 077; : >"$window_dir/log")
    # Через промежуточную оболочку: tail ниже ждёт конца сборки, а своего
    # завершённого потомка он считал бы живым.
    (
      REBUILD_WINDOW=run setsid "$BASH" "${REBUILD_SELF:-$0}" "$@" </dev/null >/dev/null 2>&1 &
      echo $! >"$window_dir/pid"
    )
  fi
  exec 9>&-
  window_follow
}

# Сама сборка — в своём терминале (script): sudo помнит пароль, только пока
# терминал один и тот же. TERM=dumb — nix пишет строками, без полосы.
window_run() {
  local command status=0 stopped=false child
  printf -v command '%q ' "$BASH" "${REBUILD_SELF:-$0}" "$@"
  REBUILD_WINDOW=inside SHELL=$BASH TERM=dumb SUDO_ASKPASS=$ASKPASS NIX_SUDOOPTS=-A \
    script -qefc "$command" /dev/null </dev/null >>"$window_dir/log" 2>&1 &
  child=$!
  # Прерывать — всю группу внутри: script своего потомка скоро добивает, и
  # rebuild не успел бы убрать снимок.
  trap 'stopped=true; kill -TERM -- "-$(<"$window_dir/group")" 2>/dev/null || true' TERM
  # Сигнал прерывает и wait: дождаться самого конца.
  while kill -0 "$child" 2>/dev/null; do
    status=0
    wait "$child" || status=$?
  done
  # Что бы ни ответил прерванный script.
  if $stopped; then status=143; fi
  printf '\n::exit %s\n' "$status" >>"$window_dir/log"
  exit "$status"
}

window_stop() {
  window_busy || fail "Сборка не идёт."
  [[ $(grep -a '^::phase ' "$window_dir/log" | tail -n 1 | tr -d '\r') == '::phase build' ]] \
    || fail "Уже применяется: прерывать нельзя."
  kill -TERM "$(<"$window_dir/pid")"
  exit 0
}

# Внутри окна: на каком шаге сборка.
window_phase() {
  local group
  [[ ${REBUILD_WINDOW:-} == inside ]] || return 0
  if [[ $1 == build ]]; then
    read -r _ _ _ _ group _ </proc/self/stat
    echo "$group" >"$window_dir/group"
  fi
  printf '::phase %s\n' "$1"
}

if [[ ${REBUILD_WINDOW:-} == run ]]; then window_run "$@"; fi
case ${1:-} in
  --window) shift; window_start "$@" ;;
  --follow)
    window_busy || exit 3
    window_follow ;;
  --stop) window_stop ;;
esac
