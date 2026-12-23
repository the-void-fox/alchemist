# today — что с системой сегодня: коротко о машине и что сломалось.
#   today          сводка
#   today --check  молча: код 0 — всё цело, 1 — что-то сломалось
#   today --json   то же для окна VoidDash (виджет report)
#
# Проверки только копят найденное (fact, broke, note), рисует потом тема:
# её today.sh или look.sh — оба подключены раньше этого файла (default.nix).

f_name=() f_value=() p_what=() p_detail=() p_hint=() notes=()
boot_secs=""

fact() {
  f_name+=("$1")
  f_value+=("$2")
}

# ЧТО сломалось, ПОДРОБНО — что именно, СОВЕТ — что делать. Последние два
# бывают пустыми.
broke() {
  p_what+=("$1")
  p_detail+=("${2:-}")
  p_hint+=("${3:-}")
}

note() { notes+=("$1"); }

# Даты — по-русски вручную: LC_TIME бывает любым, а сводка русская.
days=(понедельник вторник среда четверг пятница суббота воскресенье)
months=(января февраля марта апреля мая июня июля августа сентября октября ноября декабря)

# «26 ноября» из секунд с 1970 года.
day_month() {
  local d m
  read -r d m < <(date -d "@$1" '+%-d %-m')
  printf '%s %s' "$d" "${months[m - 1]}"
}

# «14 с», «3 мин 5 с», «2 ч 10 мин», «1 д 4 ч».
duration() {
  local s=$1 d h m
  d=$((s / 86400))
  h=$((s % 86400 / 3600))
  m=$((s % 3600 / 60))
  s=$((s % 60))
  if ((d)); then
    echo "$d д $h ч"
  elif ((h)); then
    echo "$h ч $m мин"
  elif ((m)); then
    echo "$m мин $s с"
  else
    echo "$s с"
  fi
}

power_hint="Обесточь компьютер секунд на 20 — перезагрузка такую карту не сбрасывает"

# ── Проверки ────────────────────────────────────────────────────────────────

# Железо на месте, а не работает: драйвер взялся за устройство, но сетевого
# интерфейса или видеовыхода от него нет. Например, iwlwifi может загрузиться,
# а wlo1 не появиться. Устройство вовсе без драйвера — не поломка,
# если ядро не писало, что драйвер пробовал и упал: так выглядят нарочно
# выключенные (nouveau на ноутбуке) и железо, которого драйверы не знают.
# Вынутое устройство на шине не видно, поэтому на чужом железе переносная
# система не жалуется на то, чего там нет.
check_hardware() {
  local dev class what need hint addr why name audio=0
  for dev in /sys/bus/pci/devices/*; do
    class=$(<"$dev/class")
    hint=""
    case $class in
      0x0280*) what="Умер Wi-Fi" need=net hint=$power_hint ;;
      0x0200*) what="Умер Ethernet" need=net ;;
      0x0300* | 0x0302*) what="Умерла видеокарта" need=drm ;;
      0x0403*)
        [[ -e $dev/driver ]] && audio=1
        continue
        ;;
      *) continue ;;
    esac
    [[ -e $dev/$need ]] && continue
    # Отдана виртуальной машине — у хозяина её и не должно быть видно.
    [[ $(readlink "$dev/driver") == */vfio-pci ]] && continue

    addr=${dev##*/}
    if [[ -e $dev/driver ]]; then
      why=$(grep -F "$addr" <<<"$klog" | grep -iE 'error|fail|couldn|timeout|timed out' | tail -1)
    else
      why=$(grep -F "$addr" <<<"$klog" | grep -E 'probe.* failed' | tail -1)
      [[ -n $why ]] || continue
    fi
    why=${why#*"$addr": }
    name=$(lspci -s "$addr" 2>/dev/null | sed -E 's/^[^ ]+ [^:]+: //; s/ \(rev [^)]*\)$//')
    broke "$what" "${name:-$addr}${why:+: $why}" "${hint:-Что писало ядро: journalctl -k -b | grep $addr}"
  done

  # Звук — целиком: поштучно выходят ложные тревоги, HDMI-звук видеокарты
  # на ноутбуке часто живёт без кодеков. Глобом, а не compgen: его нет в
  # неинтерактивном bash, на котором собраны скрипты.
  local cards=(/sys/class/sound/card*)
  if ((audio)) && [[ ! -e ${cards[0]} ]]; then
    broke "Умер звук" "звуковые устройства есть, а звуковой карты ни одной" \
      "Что писало ядро: journalctl -k -b | grep -i snd"
  fi

  # Bluetooth на USB: интерфейсов у адаптера несколько, hci — на нулевом.
  local iface usb
  for iface in /sys/bus/usb/devices/*:*.0; do
    [[ $(cat "$iface"/bInterface{Class,SubClass,Protocol} 2>/dev/null | tr -d '\n') == e00101 ]] || continue
    [[ -e $iface/driver && ! -e $iface/bluetooth ]] || continue
    usb=${iface%:*}
    name=$(cat "$usb/product" 2>/dev/null) || name="USB $(<"$usb/idVendor"):$(<"$usb/idProduct")"
    why=$(grep -E 'Bluetooth: hci[0-9]+: .*(fail|error)' <<<"$klog" | tail -1)
    broke "Умер Bluetooth" "$name${why:+: ${why#Bluetooth: }}" "$power_hint"
  done
}

# Интернет — по мнению NetworkManager. Сразу после входа сеть может ещё
# подниматься, поэтому несколько попыток. «unknown» — его проверка выключена.
check_network() {
  local state="" try
  for try in 1 2 3 4 5; do
    state=$(nmcli -t networking connectivity 2>/dev/null)
    [[ $state == none || $state == limited ]] || break
    ((try < 5)) && sleep 1
  done
  case $state in
    none) broke "Нет сети" "ни одно подключение не поднялось" "Что видит NetworkManager: nmcli device" ;;
    limited) broke "Нет интернета" "сеть есть, а дальше роутера не пускает" "Адрес и DNS по отдельности: ping -c3 1.1.1.1 и dig nixos.org" ;;
    portal) broke "Сеть просит войти" "страница входа, как в гостевом Wi-Fi" "Открой любой сайт в браузере" ;;
  esac
}

# Упавшие службы — системные и свои, из сеанса.
check_units() {
  local scope flag units
  for scope in system user; do
    mapfile -t units < <(systemctl "--$scope" --failed --no-legend --plain --no-pager 2>/dev/null | awk '{ print $1 }')
    ((${#units[@]})) || continue
    flag=""
    [[ $scope == user ]] && flag=" --user"
    if ((${#units[@]} == 1)); then
      broke "Упала служба ${units[0]}" \
        "$(systemctl "--$scope" show -P Description "${units[0]}" 2>/dev/null)" \
        "Почему: systemctl$flag status ${units[0]}"
    else
      broke "Упали службы: ${#units[@]}" "${units[*]}" "Почему: systemctl$flag --failed"
    fi
  done
}

# Прошлая загрузка закончилась штатно, если последнее в её журнале — остановка
# самого journald (MESSAGE_ID — SD_MESSAGE_JOURNAL_STOP). Иначе журнал
# оборвался на полуслове: зависание, пропало питание, выдернули диск.
check_shutdown() {
  local last stamp
  last=$(journalctl -b -1 -n 1 -o json --no-pager -q 2>/dev/null)
  [[ -n $last && $last != *'"MESSAGE_ID":"d93fb3c9c24d451a97cea615ce59c00b"'* ]] || return 0
  stamp=$(grep -oE '"__REALTIME_TIMESTAMP":"[0-9]+"' <<<"$last" | tr -dc 0-9)
  broke "Прошлый раз система выключилась аварийно" \
    "журнал оборвался${stamp:+ $(day_month $((stamp / 1000000))) в $(date -d "@$((stamp / 1000000))" +%H:%M)}" \
    "Что было перед этим: journalctl -b -1 -e"
}

# Принудительная проверка диска при загрузке. Из-за неё загрузка тянется
# минутами, и сама она — знак, что файловую систему не закрыли как следует.
check_fsck() {
  local line
  line=$(journalctl -b -t systemd-fsck -o cat --no-pager -q 2>/dev/null |
    grep -iE 'check forced|recovering journal|not (cleanly|properly) unmounted|with errors|was modified|dirty bit' |
    head -1)
  [[ -z $line ]] || broke "При загрузке чинилась файловая система" "$line" \
    "Если повторяется — здоровье диска: sudo smartctl -a /dev/<диск>"
}

# Диск и видеокарта, которые сбоят прямо сейчас, — по журналу ядра.
check_kernel() {
  local line
  line=$(grep -E 'EXT4-fs error|BTRFS (error|critical)|XFS .*(error|corrupt)|I/O error, dev|Buffer I/O error' <<<"$klog" | tail -1)
  [[ -z $line ]] || broke "Диск сыплет ошибками" "$line" \
    "Здоровье диска: sudo smartctl -a /dev/<диск>"
  line=$(grep -E 'ring [^ ]+ timeout|GPU reset|GPU recovery|GPU HANG' <<<"$klog" | tail -1)
  [[ -z $line ]] || broke "Видеокарта зависала" "$line" \
    "Обычно виновата игра или программа. Все случаи: journalctl -k -b | grep -iE 'reset|hang|timeout'"
}

# Место. /boot — отдельно: там ядра всех поколений, и когда он забит,
# rebuild падает на установке загрузчика.
check_space() {
  local mount use
  for mount in / /boot; do
    [[ $mount == / ]] || mountpoint -q "$mount" || continue
    use=$(df --output=pcent "$mount" 2>/dev/null | tail -1 | tr -dc 0-9)
    ((${use:-0} >= 90)) || continue
    if [[ $mount == / ]]; then
      broke "Диск почти полон: занято $use%" "" \
        "Старые поколения убирает garbage; что ещё занимает место: du -h -d1 ~ | sort -h"
    else
      broke "/boot почти полон: занято $use%" "там ядра всех поколений; когда места нет, rebuild падает" \
        "garbage, затем rebuild — он уберёт из /boot ядра удалённых поколений"
    fi
  done
}

# Переносная система: в порту USB 2 диск работает раз в сорок медленнее, а
# снаружи это выглядит как «просто всё тормозит». Корень лежит на LUKS, тот —
# на разделе, раздел — на диске; lsblk -s идёт по цепочке вниз до диска.
check_usb2() {
  local src disk path port
  src=$(findmnt -no SOURCE / 2>/dev/null)
  disk=$(lsblk -s -rno NAME,TYPE "$src" 2>/dev/null | awk '$2 == "disk" { print $1 }' | tail -1)
  path=$(readlink -f "/sys/block/$disk" 2>/dev/null)
  [[ -n $disk && $path == */usb* ]] || return 0
  # Ближайший к диску USB-порт: последний «2-1» или «2-1.4» в пути.
  port=$(tr / '\n' <<<"$path" | grep -E '^[0-9]+-[0-9.]+$' | tail -1)
  [[ $(cat "/sys/bus/usb/devices/$port/speed" 2>/dev/null) == 480 ]] || return 0
  broke "Системный диск на USB 2" "порт $port, 480 Мбит/с — в сорок раз медленнее USB 3" \
    "Переткни диск в порт USB 3 (обычно синий) и перезагрузись"
}

# Сколько грузилась система от старта systemd до рабочего стола. Время в
# initrd не в счёт: там ждут пароль LUKS, и оно зависит от того, как быстро
# его набирают.
check_boot() {
  local key value start=0 finish=0
  while IFS='=' read -r key value; do
    case $key in
      UserspaceTimestampMonotonic) start=$value ;;
      FinishTimestampMonotonic) finish=$value ;;
    esac
  done < <(systemctl show -p UserspaceTimestampMonotonic -p FinishTimestampMonotonic 2>/dev/null)
  ((finish > start)) || return 0 # загрузка ещё идёт
  boot_secs=$(((finish - start) / 1000000))
  if ((boot_secs > 60)); then
    broke "Долгая загрузка: $(duration "$boot_secs")" "считая после ввода пароля диска" \
      "Кто тормозил: systemd-analyze blame"
  fi
}

# rebuild поставил новое ядро, а работает ещё старое.
check_kernel_update() {
  if [[ $(readlink -f /run/booted-system/kernel) != "$(readlink -f /run/current-system/kernel)" ]]; then
    note "Ядро обновлено — новое заработает после перезагрузки"
  fi
}

# Пакеты системы старше заданного (custom.updates.remind). Возраст — по дате
# nixpkgs, с которой собрана система: в сеть за этим не ходим.
check_updates() {
  local limit=${REMIND_DAYS:-0} age
  ((limit > 0 && ${PACKAGES_DATE:-0} > 0)) || return 0
  age=$((($(date +%s) - PACKAGES_DATE) / 86400))
  if ((age >= limit)); then
    note "Пакеты от $(day_month "$PACKAGES_DATE") ($age д назад) — обновить: update"
  fi
}

# ── О машине ────────────────────────────────────────────────────────────────

gather_facts() {
  local board link gen built version up cpu gpu type name net parts=()

  # У самосборных плат имя продукта — заглушка, а настоящее — у самой платы.
  board=$(cat /sys/class/dmi/id/product_name 2>/dev/null)
  case $board in
    "" | "System Product Name" | "To be filled by O.E.M." | "Default string")
      board=$(cat /sys/class/dmi/id/board_name 2>/dev/null)
      ;;
  esac
  fact "Машина" "$(uname -n)${board:+ на $board}"

  # Номер поколения — из имени ссылки профиля, дата — время самой ссылки:
  # у путей в /nix/store время всегда 1970 год.
  link=$(readlink /nix/var/nix/profiles/system)
  gen=${link#system-}
  gen=${gen%-link}
  built=$(stat -c %Y "/nix/var/nix/profiles/$link" 2>/dev/null)
  version=$(sed -nE 's/^VERSION_ID="?([^"]*)"?$/\1/p' /etc/os-release)
  fact "Система" "NixOS $version · поколение $gen${built:+ от $(day_month "$built")}"
  fact "Ядро" "$(uname -r)"

  read -r up _ </proc/uptime
  fact "Загрузка" "${boot_secs:+за $(duration "$boot_secs") · }работает $(duration "${up%.*}")"

  cpu=$(grep -m1 'model name' /proc/cpuinfo | cut -d: -f2- |
    sed -E 's/\((R|TM)\)//g; s/ CPU//; s/ @.*//; s/ [0-9]+-Core Processor//; s/^ +//; s/ +/ /g')
  fact "Процессор" "$cpu"

  # Из «… Navi 22 [Radeon RX 6700 XT]» — то, что в последних скобках.
  gpu=$(lspci 2>/dev/null | grep -E 'VGA|3D controller' |
    sed -E 's/^[^ ]+ [^:]+: //; s/ \(rev [^)]*\)$//; s/.*\[([^]]+)\]$/\1/' |
    paste -sd '+' | sed 's/+/ + /g')
  fact "Видео" "${gpu:-?}"

  fact "Память" "$(awk '/^MemTotal:/ { t = $2 } /^MemAvailable:/ { a = $2 }
    END { printf "%.1f из %.0f ГБ", (t - a) / 2^20, t / 2^20 }' /proc/meminfo)"
  fact "Диск" "$(df -B1 --output=used,size,pcent / 2>/dev/null |
    awk 'NR == 2 { printf "%.0f из %.0f ГБ (%s)", $1 / 2^30, $2 / 2^30, $3 }')"

  while IFS=: read -r type name; do
    case $type in
      802-3-ethernet) parts+=("кабель") ;;
      802-11-wireless) parts+=("Wi-Fi «$name»") ;;
      loopback) ;;
      *) parts+=("$name") ;;
    esac
  done < <(nmcli -t -f TYPE,NAME connection show --active 2>/dev/null)
  net=$(printf '%s · ' "${parts[@]}")
  net=${net% · }
  fact "Сеть" "${net:-не подключена}"
}

usage() {
  cat <<'EOF'

  today — что с системой сегодня

    today          сводка: машина и что сломалось
    today --check  молча: код 0 — всё цело, 1 — что-то сломалось
    today --json   то же в JSON — для окна VoidDash

EOF
}

# Строка JSON. Экранируем сами — тащить ради этого jq незачем. Прочие
# управляющие символы (бывают в журнале ядра) — прочь: JSON их не терпит.
json_str() {
  local s
  s=$(tr -d '\001-\010\013\014\016-\037' <<<"$1")
  s=${s//\\/\\\\}
  s=${s//\"/\\\"}
  s=${s//$'\t'/\\t}
  s=${s//$'\r'/}
  s=${s//$'\n'/\\n}
  printf '"%s"' "$s"
}

# Формат — в README VoidDash: facts, problems, notes.
print_json() {
  local i sep=""
  printf '{"facts":['
  for i in "${!f_name[@]}"; do
    printf '%s{"name":%s,"value":%s}' "$sep" "$(json_str "${f_name[i]}")" "$(json_str "${f_value[i]}")"
    sep=","
  done
  printf '],"problems":['
  sep=""
  for i in "${!p_what[@]}"; do
    printf '%s{"what":%s,"detail":%s,"hint":%s}' "$sep" "$(json_str "${p_what[i]}")" \
      "$(json_str "${p_detail[i]}")" "$(json_str "${p_hint[i]}")"
    sep=","
  done
  printf '],"notes":['
  sep=""
  for i in "${!notes[@]}"; do
    printf '%s%s' "$sep" "$(json_str "${notes[i]}")"
    sep=","
  done
  printf ']}\n'
}

# ── Ход ─────────────────────────────────────────────────────────────────────

case ${1:-} in
  "" | --check | --json) ;;
  -h | --help)
    usage
    exit 0
    ;;
  *)
    usage
    exit 1
    ;;
esac

# Журнал ядра с этой загрузки — один раз на все проверки.
klog=$(journalctl -k -b -o cat --no-pager -q 2>/dev/null)

check_hardware
check_network
check_units
check_shutdown
check_fsck
check_kernel
check_space
check_usb2
check_boot
check_kernel_update
check_updates

if [[ ${1:-} == --check ]]; then
  exit $((${#p_what[@]} > 0))
fi

gather_facts
if [[ ${1:-} == --json ]]; then
  print_json
  exit 0
fi

read -r weekday day month today_time < <(date '+%u %-d %-m %H:%M')
today_date="${days[weekday - 1]}, $day ${months[month - 1]}"

__today_header
for i in "${!f_name[@]}"; do
  __today_fact "${f_name[i]}" "${f_value[i]}"
done
if ((${#p_what[@]})); then
  __today_problems "${#p_what[@]}"
  for i in "${!p_what[@]}"; do
    __today_problem "${p_what[i]}" "${p_detail[i]}" "${p_hint[i]}"
  done
else
  __today_all_ok
fi
for line in "${notes[@]}"; do
  __today_note "$line"
done
__today_footer
