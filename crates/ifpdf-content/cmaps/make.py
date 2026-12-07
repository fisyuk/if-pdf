"""Блоб предопределённых CMap (бриф S1-41, Р1): 141 файл `cmap-resources` четырёх ROS одним потоком brotli.

    python3 -I make.py <распакованный cmap-resources> <папка выхода>

Берутся `Adobe-{CNS1,GB1,Japan1,Korea1}-<N>/CMap/*`, кроме `Adobe-<ROS>-<N>` (отображения
дополнений, в PDF не встречаются); `Identity-H`/`-V` движок держит сам. Порядок — по ROS (CNS1, GB1, Japan1, Korea1), внутри — по имени: так сжатие лучше.
Пишет `cmaps.br` (CLI `brotli -q 11 -w 24`, версия — в `UPSTREAM`) и `index.txt`
(«имя смещение длина SHA-256» на файл, смещение — в распакованном блобе).
"""
import hashlib
import pathlib
import subprocess
import sys

root, out = (pathlib.Path(a) for a in sys.argv[1:3])
files = {}
for ros in ("CNS1", "GB1", "Japan1", "Korea1"):
    for d in sorted(root.glob("Adobe-%s-*" % ros)):
        for p in sorted((d / "CMap").iterdir()):
            if p.is_file() and not p.name.startswith("Adobe-"):
                if p.name in files:
                    raise SystemExit("имя дважды: " + p.name)
                files[p.name] = p.read_bytes()
blob = bytearray()
lines = []
for name in files:
    data = files[name]
    lines.append("%s %d %d %s\n" % (name, len(blob), len(data), hashlib.sha256(data).hexdigest()))
    blob += data
raw = out / "cmaps.raw"
raw.write_bytes(bytes(blob))
subprocess.run(["brotli", "-q", "11", "-w", "24", "-f", "-o", str(out / "cmaps.br"), str(raw)], check=True)
raw.unlink()
(out / "index.txt").write_text("".join(lines))
print(len(files), "файлов,", len(blob), "байт; сжато", (out / "cmaps.br").stat().st_size)
