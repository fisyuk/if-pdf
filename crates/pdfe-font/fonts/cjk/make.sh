#!/bin/bash
# Сборка шрифта подстановки CJK `PDFECJKSans-Regular.ttf.br` (бриф S1-41, Р9; docs/tasks/S1-41/measurements.md §9).
# Средство подготовки, не часть сборки движка: fontTools 4.60.1 (MIT) — в venv вне репозитория,
# сжатие — CLI brotli (версия — в UPSTREAM).
#
#   make.sh <venv> <загрузки> <рабочая папка> [<папка выхода>]
#
# venv:      python3 -m venv <venv> && <venv>/bin/pip install fonttools==4.60.1 brotli
# загрузки:  noto-cjk/{NotoSansCJKjp-Regular.otf,LICENSE} (notofonts/noto-cjk f8d15753…),
#            mapping-resources-pdf/x/mapping-resources-pdf-2dd5e53f…/pdf2unicode,
#            cmap-resources/x/cmap-resources-f5cf3bca… (наибольший CID дополнений) — адреса и суммы в UPSTREAM.
# Выход (по умолчанию — папка этого скрипта): PDFECJKSans-Regular.ttf.br, LICENSE, SHA256SUMS.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
V=$1; D=$2; W=$3; OUT=${4:-$HERE}
PY="$V/bin/python -I"
OTF=$D/noto-cjk/NotoSansCJKjp-Regular.otf
LIC=$D/noto-cjk/LICENSE
check() { [ "$(shasum -a 256 "$1" | cut -d' ' -f1)" = "$2" ] || { echo "SHA-256 не тот: $1" >&2; exit 1; }; }
check "$OTF" 68a3fc98800b2a27b371f2fb79991daf3633bd89309d4ffaa6946fd587f375b5
check "$LIC" 6a73f9541c2de74158c0e7cf6b0a58ef774f5a780bf191f2d7ec9cc53efe2bf2
[ "$($PY -c 'import fontTools; print(fontTools.version)')" = 4.60.1 ] || { echo "нужен fontTools 4.60.1" >&2; exit 1; }
mkdir -p "$W/sets"
python3 -I "$HERE/charsets.py" "$W/sets"
python3 -I "$HERE/ucs2_extra.py" "$(echo "$D"/mapping-resources-pdf/x/mapping-resources-pdf-2dd5e53f*/pdf2unicode)" \
  "$(echo "$D"/cmap-resources/x/cmap-resources-f5cf3bca*)" "$W/sets" "$OTF" "$W/sets"
$PY "$HERE/subset.py" "$OTF" "$W/sets" "$W" set5:none:nohint
$PY "$HERE/otf2ttf.py" "$W/NotoSansCJKjp-Regular.set5.none.nohint.otf" "$W/set5.ttf"
$PY "$HERE/cidpad.py" "$W/set5.ttf" "$W/set5.pad.ttf" 30571
$PY "$HERE/rename.py" "$W/set5.pad.ttf" "$W/PDFECJKSans-Regular.ttf"
brotli -q 11 -f -o "$OUT/PDFECJKSans-Regular.ttf.br" "$W/PDFECJKSans-Regular.ttf"
cp "$LIC" "$OUT/LICENSE"
( cd "$OUT" && shasum -a 256 PDFECJKSans-Regular.ttf.br ) > "$W/SHA256SUMS"
( cd "$W" && shasum -a 256 PDFECJKSans-Regular.ttf ) >> "$W/SHA256SUMS"
cp "$W/SHA256SUMS" "$OUT/SHA256SUMS"
wc -c "$W/PDFECJKSans-Regular.ttf" "$OUT/PDFECJKSans-Regular.ttf.br"
