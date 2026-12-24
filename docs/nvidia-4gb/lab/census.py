"""usage: census.py <run log> [N]   the last list of host textures by shape: MB, count, size, format, flags"""
import re, sys
sys.stdout.reconfigure(encoding="utf-8")
t = [re.sub(r"\x1b\[[0-9;]*m", "", l) for l in open(sys.argv[1], encoding="utf8", errors="replace") if "KiB x" in l]
if not t: sys.exit("no list yet")
rows = re.findall(r"(\d+)KiB x(\d+) dim(\d) (\d+)x(\d+)x(\d+) mip(\d+) fmt(\d+) flags([0-9a-f]+) msaa(\d+)", t[-1])
print(t[-1][11:19], len(rows), "shapes,", round(sum(int(r[0]) for r in rows) / 1024), "MB")
for r in rows[: int(sys.argv[2]) if len(sys.argv) > 2 else 40]:
    print(f"{int(r[0])/1024:7.1f} MB  x{r[1]:>4}  {r[3]}x{r[4]}x{r[5]} mips {r[6]} fmt {r[7]} flags {r[8]}" + (f" msaa {r[9]}" if r[9] != "1" else ""))
