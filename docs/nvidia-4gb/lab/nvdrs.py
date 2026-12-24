"""NVIDIA driver settings (the ones NVIDIA Control Panel shows). nvdrs.py = read; nvdrs.py set <id> <value> = write to the global profile."""
import ctypes as C, sys
nv = C.WinDLL(r"C:\Windows\System32\nvapi64.dll"); nv.nvapi_QueryInterface.restype = C.c_void_p; nv.nvapi_QueryInterface.argtypes = [C.c_uint]
def fn(i, *a): return C.CFUNCTYPE(C.c_int, *a)(nv.nvapi_QueryInterface(i))
P = C.c_void_p
class Setting(C.Structure):
    _fields_ = [("version", C.c_uint), ("name", C.c_uint16 * 2048), ("id", C.c_uint), ("type", C.c_uint), ("location", C.c_uint),
                ("isCurPre", C.c_uint), ("isPreValid", C.c_uint), ("pre", C.c_uint), ("prePad", C.c_ubyte * 4096), ("cur", C.c_uint), ("curPad", C.c_ubyte * 4096)]
assert C.sizeof(Setting) == 12320
fn(0x0150E828)()
s, prof = P(), P()
assert fn(0x0694D52E, P)(C.byref(s)) == 0 and fn(0x375DBD6B, P)(s) == 0 and fn(0xDA8466A0, P, P)(s, C.byref(prof)) == 0
get = fn(0x73BF8338, P, P, C.c_uint, P)
IDS = {0x00AC8497: "shader cache max size, MB (0xffffffff unlimited)", 0x00198FFF: "shader cache on", 0x1057EB71: "power management (1 = prefer maximum performance)", 0x001ABC0F: "shader heap bytes"}
for i, what in IDS.items():
    x = Setting(version=12320 | 1 << 16)
    r = get(s, prof, i, C.byref(x))
    print(f"{i:#010x} {what}: " + (f"{x.cur:#x} ({x.cur})" + (" [driver default]" if x.isCurPre else " [set]") if r == 0 else f"not set (status {r})"))
if sys.argv[1:2] == ["set"]:
    x = Setting(version=12320 | 1 << 16, id=int(sys.argv[2], 0), type=0, cur=int(sys.argv[3], 0))
    print("set:", fn(0x577DD202, P, P, P)(s, prof, C.byref(x)), "save:", fn(0xFCBC7E14, P)(s))
fn(0xDAD9CFF8, P)(s)
