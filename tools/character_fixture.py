"""Small original glTF fixtures for the launcher. No external files or packages."""
import json
from pathlib import Path
import struct
import sys
import zipfile
import zlib


def png():
    def chunk(name, raw):
        return struct.pack(">I", len(raw)) + name + raw + struct.pack(">I", zlib.crc32(name + raw))

    return (b"\x89PNG\r\n\x1a\n"
            + chunk(b"IHDR", struct.pack(">IIBBBBB", 1, 1, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(b"\0\x19\xc6\xac"))
            + chunk(b"IEND", b""))


def write_model(folder, case):
    doc = {"asset": {"version": "2.0"}, "scenes": [{"nodes": [0]}],
           "nodes": [{"children": [1, 3], "translation": [2, 0, 0]},
                     {"name": "Root", "children": [2]},
                     {"name": "Forearm", "translation": [1, 0, 0]},
                     {"mesh": 0, "skin": 0}],
           "bufferViews": [], "accessors": []}
    buf = bytearray()

    def view(raw):
        doc["bufferViews"].append({"buffer": 0, "byteOffset": len(buf), "byteLength": len(raw)})
        buf.extend(raw)
        buf.extend(b"\0" * (-len(buf) % 4))
        return len(doc["bufferViews"]) - 1

    def attribute(fmt, values, component, shape, count, **kw):
        doc["accessors"].append({"bufferView": view(struct.pack("<" + fmt, *values)),
                                 "count": count, "type": shape, "componentType": component, **kw})
        return len(doc["accessors"]) - 1

    # Point 0 stays put, point 1 rotates about x=1, point 2 blends both bones.
    pos = attribute("9f", [0, 0, 0, 2, 0, 0, 1, 1, 0], 5126, "VEC3", 3)
    doc["accessors"][pos].update(min=[0, 0, 0], max=[2, 1, 0])
    joint = 7 if case == "badjoint" else 1
    attrs = {"POSITION": pos,
             "TEXCOORD_0": attribute("6f", [0, 0, 1, 0, .5, 1], 5126, "VEC2", 3),
             "JOINTS_0": attribute("12B", [0]*4 + [joint, 0, 0, 0, 0, 1, 0, 0], 5121, "VEC4", 3),
             "WEIGHTS_0": attribute("12B", [255, 0, 0, 0]*2 + [128, 127, 0, 0],
                                    5121, "VEC4", 3, normalized=True)}
    indices = attribute("3H", [0, 1, 3 if case == "badindex" else 2], 5123, "SCALAR", 3)
    identity = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]
    elbow = identity.copy()
    elbow[12] = -1
    matrix = attribute("32f", identity + elbow, 5126, "MAT4", 2)
    doc["skins"] = [{"joints": [1, 2], "inverseBindMatrices": matrix}]
    doc["images"] = [{"bufferView": view(png()), "mimeType": "image/png"}]
    doc["textures"] = [{"source": 0}]
    doc["materials"] = [{"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}}]
    doc["meshes"] = [{"primitives": [{"attributes": attrs, "indices": indices, "material": 0}]}]
    if case in ("arms-front", "arms-back"):
        # Both wrists start directly below their elbows. Turning the whole
        # skeleton around must preserve the direction of the paired bend.
        side = 1 if case == "arms-front" else -1
        doc["nodes"] = [{"children": [1, 3, 5]},
                        {"name": "LeftUpperArm", "translation": [side, 1, 0], "children": [2]},
                        {"name": "LeftForeArm", "translation": [0, -1, 0]},
                        {"name": "RightUpperArm", "translation": [-side, 1, 0], "children": [4]},
                        {"name": "RightForeArm", "translation": [0, -1, 0]},
                        {"mesh": 0, "skin": 0}]
        doc["skins"] = [{"joints": [1, 2, 3, 4]}]
        attrs["POSITION"] = attribute("9f", [0, -1, 0, 0, -1, 0, 0, 1, 0], 5126, "VEC3", 3,
                                      min=[0, -1, 0], max=[0, 1, 0])
        attrs["JOINTS_0"] = attribute("12B", [1, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0], 5121, "VEC4", 3)
        attrs["WEIGHTS_0"] = attribute("12B", [255, 0, 0, 0]*3, 5121, "VEC4", 3, normalized=True)
    if case == "rig":
        times = attribute("2f", [0, 2], 5126, "SCALAR", 2, min=[0], max=[2])
        turn = attribute("8f", [0, 0, 0, 1, 0, 0, 1, 0], 5126, "VEC4", 2)
        shift = attribute("6f", [2, 0, 0, 2, 1, 0], 5126, "VEC3", 2)
        doc["animations"] = [{
            "name": "Turn and lift",
            "channels": [{"sampler": 0, "target": {"node": 2, "path": "rotation"}},
                         {"sampler": 1, "target": {"node": 0, "path": "translation"}}],
            "samplers": [{"input": times, "output": turn, "interpolation": "LINEAR"},
                         {"input": times, "output": shift, "interpolation": "STEP"}],
        }]
    if case == "static":
        del doc["nodes"][3]["skin"], attrs["JOINTS_0"], attrs["WEIGHTS_0"]
    if case == "external":
        doc["images"] = [{"uri": "not-embedded.png"}]
    if case == "cycle":
        doc["nodes"][2]["children"] = [0]
    if case == "bounds":
        doc["accessors"][pos]["byteOffset"] = 4
    if case == "sparse":
        doc["accessors"][pos]["sparse"] = {}
    doc["buffers"] = [{"byteLength": len(buf)}]
    js = json.dumps(doc).encode()
    js += b" " * (-len(js) % 4)
    header = struct.pack("<4sIII4s", b"glTF", 2, len(buf) + len(js) + 28, len(js), b"JSON")
    binary = header + js + struct.pack("<I4s", len(buf), b"BIN\0") + buf
    (folder / (case + ".glb")).write_bytes(binary[:-1] if case == "short" else binary)


if __name__ == "__main__":
    directory = Path(sys.argv[1])
    for kind in ("rig", "arms-front", "arms-back", "static", "external", "cycle", "bounds",
                 "badjoint", "badindex", "sparse", "short"):
        write_model(directory, kind)
    for kind, models in (("single", ["rig"]), ("multiple", ["static", "rig"]), ("empty", [])):
        with zipfile.ZipFile(directory / (kind + ".zip"), "w", zipfile.ZIP_DEFLATED) as archive:
            archive.writestr("textures/dummy.txt", "unused")
            for model in models:
                archive.write(directory / (model + ".glb"), "source/" + model + ".glb")
