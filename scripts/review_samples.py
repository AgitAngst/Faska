"""Локальные образцы для повторения замеров окна. Требуется новый каталог."""

import argparse
import base64
import json
from pathlib import Path
import struct


def slider(start, end, *, skin):
    """Пластина на рейке. Первый клип сдвигает пластину или её единственный сустав."""
    data = bytearray()
    views, accessors = [], []

    def add(kind, rows, fmt="f"):
        data.extend(bytes(-len(data) % 4))
        offset = len(data)
        for row in rows:
            data.extend(struct.pack("<" + fmt * len(row), *row))
        views.append(dict(buffer=0, byteOffset=offset, byteLength=len(data) - offset))
        a = dict(bufferView=len(views) - 1, componentType={"f": 5126, "H": 5123, "B": 5121}[fmt],
                 type=kind, count=len(rows))
        if kind in ("VEC3", "SCALAR"):
            a.update(min=list(map(min, zip(*rows))), max=list(map(max, zip(*rows))))
        accessors.append(a)
        return len(accessors) - 1

    attributes = {"POSITION": add("VEC3", [(-.3, -.3, 0), (.3, -.3, 0), (.3, .3, 0), (-.3, .3, 0)]),
                  "NORMAL": add("VEC3", [(0, 0, 1)] * 4)}
    indices = add("SCALAR", [(i,) for i in (0, 1, 2, 0, 2, 3)], "H")
    attributes["TEXCOORD_0"] = add("VEC2", [(0, 0), (1, 0), (1, 1), (0, 1)])
    attributes["TEXCOORD_1"] = add("VEC2", [(0, 0), (1.5, 0), (1.5, .5), (0, .5)])
    nodes = [{"mesh": 0}, {"mesh": 1, "translation": [0, -.8, 0], "scale": [7, .12, 1]}]
    scene = dict(asset={"version": "2.0"}, scene=0, scenes=[{"nodes": [0, 1]}], nodes=nodes,
                 meshes=[], materials=[], animations=[], bufferViews=views, accessors=accessors)
    for i, color in enumerate(([1, .09, .02, 1], [.03, .28, 1, 1])):
        pbr = dict(baseColorFactor=color, metallicFactor=0, roughnessFactor=1)
        scene["materials"].append(dict(pbrMetallicRoughness=pbr, doubleSided=True))
        primitive = dict(attributes=attributes.copy(), indices=indices, material=i)
        scene["meshes"].append(dict(name=("Slider", "Rail")[i], primitives=[primitive]))
    if skin:
        # Альтернативный набор координат для проверки перекрытия на B:
        # углы 0, 2, 3 второго треугольника лежат внутри первого или на его краю.
        attributes = scene["meshes"][0]["primitives"][0]["attributes"]
        attributes["TEXCOORD_1"] = add("VEC2", [(0, 0), (1, 0), (1, 1), (.85, .15)])
        nodes.append({"name": "Pivot"})
        scene["scenes"][0]["nodes"].append(2)
        nodes[0]["skin"] = 0
        identity = add("MAT4", [tuple(int(i % 5 == 0) for i in range(16))])
        scene["skins"] = [dict(joints=[2], inverseBindMatrices=identity)]
        scene["meshes"][0]["primitives"][0]["attributes"].update(
            JOINTS_0=add("VEC4", [(0, 0, 0, 0)] * 4, "B"),
            WEIGHTS_0=add("VEC4", [(1, 0, 0, 0)] * 4),
        )
    for name, a, b, values in [
        ("Slide", start, end, [(-1, 0, 0), (-.5, 0, 0), (1, 0, 0)]),
        ("Lift", 4, 8, [(0, 0, 0), (0, .25, 0), (0, 1, 0)]),
    ]:
        sampler = dict(input=add("SCALAR", [(a,), (a + (b - a) / 4,), (b,)]),
                       output=add("VEC3", values), interpolation="LINEAR")
        channel = dict(sampler=0, target={"node": 2 if skin else 0, "path": "translation"})
        scene["animations"].append(dict(name=name, samplers=[sampler], channels=[channel]))
        if skin:
            break
    scene["buffers"] = [{"byteLength": len(data)}]
    return scene, data


def write_glb(path, scene, data):
    header = json.dumps(scene, separators=(",", ":")).encode("ascii")
    header += b" " * (-len(header) % 4)
    with path.open("xb") as out:
        out.write(struct.pack("<4sIII4s", b"glTF", 2, 28 + len(header) + len(data), len(header), b"JSON"))
        out.write(header)
        out.write(struct.pack("<I4s", len(data), b"BIN\0"))
        out.write(data)


def heavy_grid():
    """Миллион треугольников в одном примитиве, по два на ячейку сетки."""
    width, height = 1000, 500
    vertices = (width + 1) * (height + 1)
    indices = 6 * width * height
    offset = 12 * vertices
    data = bytearray(offset + 4 * indices)
    for y in range(height + 1):
        for x in range(width + 1):
            i = y * (width + 1) + x
            struct.pack_into("<3f", data, 12 * i, x, y, 0)
            if x < width and y < height:
                j = i + width + 1
                struct.pack_into("<6I", data, offset + 24 * (y * width + x), i, i + 1, j + 1, i, j + 1, j)
    scene = {
        "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}], "nodes": [{"mesh": 0}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "indices": 1}]}],
        "accessors": [
            dict(bufferView=0, componentType=5126, type="VEC3", count=vertices, min=[0, 0, 0], max=[width, height, 0]),
            dict(bufferView=1, componentType=5125, type="SCALAR", count=indices),
        ],
        "bufferViews": [dict(buffer=0, byteLength=offset), dict(buffer=0, byteOffset=offset, byteLength=4 * indices)],
        "buffers": [{"byteLength": len(data)}],
    }
    return scene, data


def generate(root, *, heavy=False):
    root.mkdir()
    gallery = root / "Gallery"
    gallery.mkdir()
    for i in range(300):
        if heavy and i == 1:
            write_glb(gallery / "Sample 001.glb", *heavy_grid())
            continue
        with (gallery / f"Sample {i:03d}.obj").open("x", encoding="ascii") as out:
            out.write(f"v -1 -1 0\nv 1 -1 0\nv {i / 300:.5f} 1 0\nf 1 2 3\n")

    a, data = slider(1, 3, skin=False)
    write_glb(root / "A.glb", a, data)

    # Отдельный файл для поиска, перелистывания и повторного открытия панелей.
    (root / "Clips").mkdir()
    a["buffers"][0]["uri"] = "data:application/octet-stream;base64," + base64.b64encode(data).decode("ascii")
    for i in range(3, 13):
        a["animations"].append(dict(a["animations"][0], name=f"Узел & Shaft and carriage · Variation {i:02d}"))
    with (root / "Clips" / "Set.gltf").open("x", encoding="utf-8") as out:
        json.dump(a, out)

    b, data = slider(4, 8, skin=True)
    b["buffers"][0]["uri"] = "data:application/octet-stream;base64," + base64.b64encode(data).decode("ascii")
    for folder in ("Before", "After"):
        if folder == "After":
            plate = b["meshes"][0]["primitives"][0]["attributes"]
            plate["TEXCOORD_1"] = b["meshes"][1]["primitives"][0]["attributes"]["TEXCOORD_1"]
            b["nodes"].append({"mesh": 1, "translation": [0, 1, 0]})
            b["scenes"][0]["nodes"].append(len(b["nodes"]) - 1)
        (root / folder).mkdir()
        with (root / folder / "B.gltf").open("x", encoding="utf-8") as out:
            json.dump(b, out)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Generate 300 models, a comparison pair and a clip search sample.")
    parser.add_argument("directory", type=Path, help="A new directory under an existing folder")
    parser.add_argument("--heavy", action="store_true", help="Use a one-million-triangle GLB for the second model")
    args = parser.parse_args()
    try:
        generate(args.directory, heavy=args.heavy)
    except OSError as error:
        parser.error(str(error))
    print("Created Gallery, A.glb, Clips/Set.gltf, Before/B.gltf and After/B.gltf.")
