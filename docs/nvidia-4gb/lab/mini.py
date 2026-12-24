"""Private pipeline list holding only the records that use the given shader hashes. usage: mini.py <src pipelines dir> <dst pipelines dir> <hash>..."""
import shutil, struct, sys
src, dst, want = sys.argv[1], sys.argv[2], {int(h, 16) for h in sys.argv[3:]}
data = open(f"{src}/created-pipelines.bin", "rb").read()
at, out, hit = 8, [data[:8]], {}
while at + 4 <= len(data):
    n = struct.unpack_from("<I", data, at)[0]
    body = data[at + 4:at + 4 + n]
    if len(body) < n:
        break
    hashes = [struct.unpack_from("<Q", body, 2 + 9 * i)[0] for i in range(body[0])]
    if want & set(hashes):
        out.append(data[at:at + 4 + n])
        for h in hashes:
            hit[h] = hit.get(h, 0) + 1
    at += 4 + n
open(f"{dst}/created-pipelines.bin", "wb").write(b"".join(out))
shutil.copyfile(f"{src}/created-shaders.bin", f"{dst}/created-shaders.bin")
print(len(out) - 1, "records;", {f"{h:016x}": hit.get(h, 0) for h in want})
