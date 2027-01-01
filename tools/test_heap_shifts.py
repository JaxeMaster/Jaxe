"""Check that replacement shaders read raw heap views at the console's offset.

The host view of a buffer starts up to 12 bytes before the console's, so each
access through heap_srv_raw or heap_uav_raw adds the shift of its own slot.
Files that name their views heap_ByteAddressBuffer add it in separate
statements and are not checked.

    python -B tools/test_heap_shifts.py
"""

import re
import unittest
from pathlib import Path

SHADERS = Path(__file__).resolve().parents[1] / "shaders" / "replace"


def argument(text):
    """The text up to the parenthesis that closes it, and what follows."""
    depth = 1
    for i, char in enumerate(text):
        depth += (char == "(") - (char == ")")
        if depth == 0:
            return text[:i], text[i + 1:]
    raise ValueError("unbalanced parentheses")


def accesses(source):
    """Each raw access as (line, slot, whether it adds the slot's shift)."""
    source = "\n".join(line.split("//")[0] for line in source.splitlines())
    for made in re.finditer(r"heap_(?:srv|uav)_raw(?:_nu)?\(", source):
        slot, rest = argument(source[made.end():])
        if slot.startswith("uint "):
            continue  # the helper itself
        if slot.startswith("NonUniformResourceIndex("):
            slot = argument(slot.split("(", 1)[1])[0]
        if rest.startswith("."):
            uses = [(made.start(), rest)]
        else:  # ByteAddressBuffer h = heap_srv_raw(s_x); its shift is sh_x
            view = source[:made.start()].rstrip().removesuffix("=").split()[-1]
            uses = [(m.start(), source[m.end():]) for m in re.finditer(rf"\b{view}\.", source)]
        shifts = (f"shifted({slot}, ", f"shifted_by({slot.replace('s_', 'sh_', 1)}, ")
        for at, call in uses:
            yield source.count("\n", 0, at) + 1, slot, call.split("(", 1)[1].startswith(shifts)


class HeapShifts(unittest.TestCase):
    def test_a_read_without_its_own_shift_is_found(self):
        source = "heap_srv_raw(a).Load<uint>(shifted(a, 4)); heap_srv_raw(b).Load<uint>(shifted(a, 4));"
        self.assertEqual([ok for _, _, ok in accesses(source)], [True, False])

    def test_replacements_shift_every_raw_access(self):
        count, missing = 0, []
        for path in sorted(SHADERS.rglob("*.hlsl*")):
            for line, slot, ok in accesses(path.read_text(encoding="utf-8")):
                count += 1
                if not ok:
                    missing.append(f"{path.relative_to(SHADERS)}:{line} {slot}")
        self.assertGreater(count, 1000)
        self.assertEqual(missing, [])


if __name__ == "__main__":
    unittest.main()
