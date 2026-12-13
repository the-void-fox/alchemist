#!/usr/bin/env bash
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/bin" "$tmp/dest" "$tmp/fail" "$tmp/race" "$tmp/secure"
cat > "$tmp/bin/sudo" <<'EOF'
#!/usr/bin/env bash
exec "$@"
EOF
cat > "$tmp/bin/cryptsetup" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
if [[ $1 == status ]]; then printf '  device: /dev/mock\n'; exit 0; fi
[[ $1 == luksHeaderBackup ]]
part=$2; shift 2
while (($#)); do
  case $1 in --header-backup-file) out=$2; shift;; esac
  shift
done
[[ $part == /dev/mock ]]
[[ ! -e $out ]] || { echo 'destination already exists' >&2; exit 2; }
[[ ${CRYPT_FAIL:-0} != 1 ]] || exit 3
printf header > "$out"
printf '%s\n' "$out" >> "$CALLS"
EOF
cat > "$tmp/bin/chown" <<'EOF'
#!/usr/bin/env bash
exit 0
EOF
cat > "$tmp/bin/shred" <<'EOF'
#!/usr/bin/env bash
rm -f "$2"
EOF
# gpg получает входной файл последним; сохраняем его до разбора флагов.
cat > "$tmp/bin/gpg" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
input=""
for arg in "$@"; do if [[ -f $arg ]]; then input=$arg; fi; done
out=""
while (($#)); do
  case $1 in -o) out=$2; shift;; esac
  shift
done
[[ ${GPG_FAIL:-0} != 1 ]] || exit 4
if [[ -n ${RACE_OUT:-} ]]; then printf old > "$RACE_OUT"; fi
if [[ -n $input ]]; then cat "$input" > "$out"; else cat > "$out"; fi
EOF
cat > "$tmp/bin/date" <<'EOF'
#!/usr/bin/env bash
printf test
EOF
cat > "$tmp/bin/findmnt" <<'EOF'
#!/usr/bin/env bash
printf '/dev/mapper/root\n'
EOF
cat > "$tmp/bin/tar" <<'EOF'
#!/usr/bin/env bash
printf keys
EOF
# В Nix sandbox нет /usr/bin/env; подставляем путь к текущему Bash.
sed -i "1c#!$BASH" "$tmp/bin/"*
chmod +x "$tmp/bin/"*
export PATH="$tmp/bin:$PATH" CALLS="$tmp/calls"
: > "$CALLS"
bash -euo pipefail "$root/modules/security/tools/luks-header-backup.sh" "$tmp/dest" /dev/mock >/dev/null
[[ $(cat "$tmp/dest/luks-header-test.img.gpg") == header ]]
[[ $(stat -c %a "$tmp/dest/luks-header-test.img.gpg") == 600 ]]
[[ $(wc -l < "$CALLS") == 1 ]]
[[ -z $(find "$tmp/dest" -name '.luks-header.*' -print) ]]
# Автоопределение раздела через /dev/mapper.
mkdir "$tmp/auto"
bash -euo pipefail "$root/modules/security/tools/luks-header-backup.sh" "$tmp/auto" >/dev/null
[[ -s $tmp/auto/luks-header-test.img.gpg ]]
if CRYPT_FAIL=1 bash -euo pipefail "$root/modules/security/tools/luks-header-backup.sh" "$tmp/fail" /dev/mock >/dev/null 2>&1; then echo 'ошибка cryptsetup не остановила скрипт' >&2; exit 1; fi
[[ -z $(find "$tmp/fail" -type f -print) ]]
if GPG_FAIL=1 bash -euo pipefail "$root/modules/security/tools/luks-header-backup.sh" "$tmp/fail" /dev/mock >/dev/null 2>&1; then echo 'ошибка gpg не остановила скрипт' >&2; exit 1; fi
[[ -z $(find "$tmp/fail" -type f -print) ]]
if RACE_OUT="$tmp/race/luks-header-test.img.gpg" bash -euo pipefail "$root/modules/security/tools/luks-header-backup.sh" "$tmp/race" /dev/mock >/dev/null 2>&1; then echo 'существующий файл был перезаписан' >&2; exit 1; fi
[[ $(cat "$tmp/race/luks-header-test.img.gpg") == old ]]
# Secure Boot: пайплайн и атомарная публикация тоже работают.
bash -euo pipefail "$root/modules/security/tools/secureboot-backup.sh" "$tmp/secure" >/dev/null
[[ $(cat "$tmp/secure/secureboot-test.tar.gz.gpg") == keys ]]
[[ $(stat -c %a "$tmp/secure/secureboot-test.tar.gz.gpg") == 600 ]]
echo 'LUKS/Secure Boot backup: все тесты пройдены'
