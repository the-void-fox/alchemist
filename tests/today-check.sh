#!/usr/bin/env bash
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
# Функции без главного цикла: системные команды ниже подменяются.
source <(sed '/^case /,$d' "$root/modules/system/today/today.sh")
[[ $(duration 65) == '1 мин 5 с' ]]
[[ $(json_str $'a"b\\c\tline\nnext') == '"a\"b\\c\tline\nnext"' ]]
fact 'Тест' 'значение'
broke 'Ошибка' 'подробно' 'совет'
note 'заметка'
print_json | jq -e '.facts[0].name == "Тест" and .problems[0].what == "Ошибка" and .notes[0] == "заметка"' >/dev/null
p_what=(); p_detail=(); p_hint=()
klog=$'EXT4-fs error: test\nGPU reset: test'
check_kernel
[[ ${#p_what[@]} == 2 ]]
[[ ${p_what[0]} == 'Диск сыплет ошибками' && ${p_what[1]} == 'Видеокарта зависала' ]]
p_what=(); p_detail=(); p_hint=()
nmcli() { echo none; }
sleep() { :; }
check_network
[[ ${p_what[0]} == 'Нет сети' ]]
p_what=(); p_detail=(); p_hint=()
journalctl() { echo '{"MESSAGE_ID":"other","__REALTIME_TIMESTAMP":"1700000000000000"}'; }
check_shutdown
[[ ${p_what[0]} == 'Прошлый раз система выключилась аварийно' ]]
notes=()
PACKAGES_DATE=$(($(date +%s) - 20 * 86400 - 60))
check_updates
REMIND_DAYS=21 check_updates
[[ ${#notes[@]} == 0 ]]
REMIND_DAYS=14 check_updates
[[ ${notes[0]} == *'(20 д назад)'* ]]
echo 'today: все тесты пройдены'
