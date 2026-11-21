#!/usr/bin/env python3
"""Fetch exact Roblox legacy texture assets referenced by a readable place file.

The place may contain hundreds of Content URIs. This helper intentionally
collects only numeric Roblox asset IDs from those URIs, asks Roblox's asset
delivery service for that exact ID, and records the response provenance. It
never substitutes an adjacent ID, a similarly named image, or generated pixels.
Failed IDs stay in the manifest as explicit failures.

In addition to IDs authored in the place, this fetches source-backed legacy
assets whose IDs are proven by the 2016 client code (currently the exact R6
head mesh and default face texture). Those are explicit entries, never guessed
from a similar filename.

Output layout (default: <map directory>/legacy-assets):

    <id>.png
    <id>.jpg
    <id>.mesh
    manifest.json

The play-classic and inspect-classic tools discover that directory next to the
map, so no source-tree binaries are required.
"""

from __future__ import annotations

import argparse
import datetime as dt
import hashlib
import json
import re
import struct
import sys
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any

ENDPOINT_TEMPLATE = "https://assetdelivery.roblox.com/v1/asset/?id={id}"
USER_AGENT = "prim-legacy-asset-fetch/1.0"

ID_PATTERN = re.compile(
    r"rbxassetid://(\d+)|(?:www\.)?roblox\.com/asset/\?[^\s<>\"']*?\bid=(\d+)",
    re.IGNORECASE,
)

# IDs not authored in the place but proven by source. Keep the source reference
# in the manifest so a cache entry can never be mistaken for a nearby asset.
SOURCE_BACKED_ASSETS = {
    "12221462": {
        "kind": "fileMesh",
        "sourceRef": "rbxasset://fonts/head.mesh",
        "evidence": "App/util/LegacyContentTable.cpp:384; Rendering/GfxRender/GeometryGenerator.cpp:251-269",
        "note": "Default R6 HEAD_MESH used by the classic character template",
    },
    "12222850": {
        "kind": "texture",
        "sourceRef": "rbxasset://textures/face.png",
        "evidence": "App/util/LegacyContentTable.cpp:275; content/fonts/character3.rbxm:116-125",
        "note": "Default R6 Front-face decal texture; head.mesh bakes its UVs",
    },
    "125750702": {
        "kind": "keyframeSequence",
        "sourceRef": "http://www.roblox.com/asset/?id=125750702",
        "evidence": "content/fonts/humanoidAnimateLocalKeyframe2.rbxm:45-46; onJumping() plays jump with 0.1s transition",
        "note": "Exact R6 jump animation referenced by the source Animate script",
    },
    "180436148": {
        "kind": "keyframeSequence",
        "sourceRef": "http://www.roblox.com/asset/?id=180436148",
        "evidence": "content/fonts/humanoidAnimateLocalKeyframe2.rbxm:48-49; onFreeFall() plays fall with 0.3s transition",
        "note": "Exact R6 fall animation referenced by source Animate after jumpAnimTime expires",
    },
    "180426354": {
        "kind": "keyframeSequence",
        "sourceRef": "http://www.roblox.com/asset/?id=180426354",
        "evidence": "content/fonts/humanoidAnimateLocalKeyframe2.rbxm:39-40,341; playAnimation('walk', 0.1) plays the exact walk id",
        "note": "Exact R6 walk animation referenced by the source Animate script",
    },
    "12224170": {
        "kind": "texture",
        "sourceRef": "rbxasset://textures/SpawnLocation.png",
        "evidence": "App/util/LegacyContentTable.cpp:245",
        "note": "Exact SpawnLocation top decal texture authored by the place file",
    },
    # Source material diffuse maps. Current CDN access requires authentication;
    # recording them here keeps the failure explicit instead of substituting a
    # lookalike texture for a missing material map.
    "153465459": {
        "kind": "texture",
        "sourceRef": "rbxasset://textures/ice/diffuse.dds|rbxasset://textures/aluminum/diffuse.dds",
        "evidence": "App/util/LegacyContentTable.cpp:497,525",
        "note": "Exact 2016 Ice/Aluminum diffuse map (the two paths share this ID in source)",
    },
    "153465505": {
        "kind": "texture",
        "sourceRef": "rbxasset://textures/diamondplate/diffuse.dds",
        "evidence": "App/util/LegacyContentTable.cpp:509",
        "note": "Exact 2016 Diamondplate diffuse map",
    },
    "153465576": {
        "kind": "texture",
        "sourceRef": "rbxasset://textures/grass/diffuse.dds",
        "evidence": "App/util/LegacyContentTable.cpp:521",
        "note": "Exact 2016 Grass diffuse map",
    },
    "153465628": {
        "kind": "texture",
        "sourceRef": "rbxasset://textures/plastic/diffuse.dds",
        "evidence": "App/util/LegacyContentTable.cpp:537",
        "note": "Exact 2016 Plastic diffuse map",
    },
    "153465732": {
        "kind": "texture",
        "sourceRef": "rbxasset://textures/slate/diffuse.dds",
        "evidence": "App/util/LegacyContentTable.cpp:554",
        "note": "Exact 2016 Slate diffuse map",
    },
    "153465837": {
        "kind": "texture",
        "sourceRef": "rbxasset://textures/wood/diffuse.dds",
        "evidence": "App/util/LegacyContentTable.cpp:562",
        "note": "Exact 2016 Wood diffuse map",
    },
}

MESH_V2_HEADER = b"version 2.00\n"

PNG_MAGIC = b"\x89PNG\r\n\x1a\n"
JPEG_MAGIC = b"\xff\xd8\xff"
JPEG_SOF_MARKERS = {
    0xC0, 0xC1, 0xC2, 0xC3, 0xC5, 0xC6, 0xC7,
    0xC9, 0xCA, 0xCB, 0xCD, 0xCE, 0xCF,
}


def discover_ids(map_path: Path) -> list[str]:
    text = map_path.read_bytes().decode("utf-8", errors="ignore")
    ids = set()
    for match in ID_PATTERN.finditer(text):
        asset_id = match.group(1) or match.group(2)
        if asset_id and int(asset_id) > 0:
            ids.add(str(int(asset_id)))
    ids.update(SOURCE_BACKED_ASSETS)
    return sorted(ids, key=int)


def png_dimensions(data: bytes) -> tuple[int | None, int | None]:
    if len(data) < 24 or not data.startswith(PNG_MAGIC):
        return None, None
    width, height = struct.unpack(">II", data[16:24])
    return width, height


def jpeg_dimensions(data: bytes) -> tuple[int | None, int | None]:
    offset = 2
    while offset + 9 < len(data):
        if data[offset] != 0xFF:
            offset += 1
            continue
        marker = data[offset + 1]
        offset += 2
        if marker in (0xD8, 0xD9) or 0xD0 <= marker <= 0xD7:
            continue
        if offset + 2 > len(data):
            break
        length = int.from_bytes(data[offset : offset + 2], "big")
        if marker in JPEG_SOF_MARKERS and offset + 7 <= len(data):
            height = int.from_bytes(data[offset + 3 : offset + 5], "big")
            width = int.from_bytes(data[offset + 5 : offset + 7], "big")
            return width, height
        if length < 2:
            break
        offset += length
    return None, None


def image_shape(data: bytes) -> tuple[str | None, int | None, int | None]:
    if data.startswith(PNG_MAGIC):
        width, height = png_dimensions(data)
        return "png", width, height
    if data.startswith(JPEG_MAGIC):
        width, height = jpeg_dimensions(data)
        return "jpg", width, height
    return None, None, None


def mesh_shape(data: bytes) -> tuple[int | None, int | None] | None:
    if not data.startswith(MESH_V2_HEADER) or len(data) < 25:
        return None
    vertex_count = int.from_bytes(data[17:21], "little")
    face_count = int.from_bytes(data[21:25], "little")
    if vertex_count <= 0 or face_count <= 0:
        return None
    return vertex_count, face_count


def animation_shape(data: bytes) -> str | None:
    """Recognize exact Roblox animation containers without decoding them here."""
    if data.startswith(b"<roblox!"):
        return "rbxm"
    if b'assettype="animation"' in data[:512] and b"<roblox" in data[:64]:
        return "rbxmx"
    return None


def fetch(asset_id: str, timeout: float) -> tuple[int | None, str, bytes, str | None]:
    url = ENDPOINT_TEMPLATE.format(id=asset_id)
    request = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    try:
        with urllib.request.urlopen(request, timeout=timeout) as response:
            return response.getcode(), response.headers.get("Content-Type", ""), response.read(), None
    except urllib.error.HTTPError as error:
        body = error.read(512)
        return error.code, error.headers.get("Content-Type", ""), b"", body.decode("utf-8", errors="replace")
    except (urllib.error.URLError, TimeoutError, OSError) as error:
        return None, "", b"", str(error)


def write_atomic(path: Path, data: bytes) -> None:
    temporary = path.with_name(path.name + ".tmp")
    temporary.write_bytes(data)
    temporary.replace(path)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("map", type=Path, help="readable .rbxl/.rbxlx place file")
    parser.add_argument(
        "--out",
        type=Path,
        help="asset cache directory (default: <map directory>/legacy-assets)",
    )
    parser.add_argument(
        "--ids",
        nargs="*",
        help="fetch these exact IDs instead of discovering them from the place",
    )
    parser.add_argument("--timeout", type=float, default=30.0, help="HTTP timeout in seconds")
    args = parser.parse_args()

    if not args.map.is_file():
        parser.error(f"place file does not exist: {args.map}")

    out = args.out or args.map.parent / "legacy-assets"
    out.mkdir(parents=True, exist_ok=True)
    ids = list(dict.fromkeys(args.ids)) if args.ids else discover_ids(args.map)
    if not ids:
        parser.error("no numeric Roblox asset IDs found in the place")

    fetched_at = dt.datetime.now(dt.timezone.utc).isoformat(timespec="seconds")
    entries: list[dict[str, Any]] = []
    succeeded = 0
    failed = []

    for asset_id in ids:
        http_status, content_type, data, error = fetch(asset_id, args.timeout)
        extension, width, height = image_shape(data)
        vertices = faces = None
        if extension is None:
            mesh_info = mesh_shape(data)
            if mesh_info is not None:
                extension = "mesh"
                vertices, faces = mesh_info
        if extension is None:
            extension = animation_shape(data)
        relative_file = f"{asset_id}.{extension}" if extension else None
        if relative_file:
            write_atomic(out / relative_file, data)

        if relative_file:
            status = "fetched"
            succeeded += 1
        elif http_status == 401:
            status = "authentication_required"
            failed.append(asset_id)
        else:
            status = "unavailable"
            failed.append(asset_id)

        source = SOURCE_BACKED_ASSETS.get(asset_id, {})
        entry = {
            "id": asset_id,
            "sourceUrl": ENDPOINT_TEMPLATE.format(id=asset_id),
            "status": status,
            "kind": source.get("kind", "texture"),
            "sourceRef": source.get("sourceRef"),
            "evidence": source.get("evidence"),
            "note": source.get("note"),
            "httpStatus": http_status,
            "contentType": content_type,
            "file": relative_file,
            "bytes": len(data) or None,
            "sha256": hashlib.sha256(data).hexdigest() if data else None,
            "width": width,
            "height": height,
            "vertices": vertices,
            "faces": faces,
            "retrievedAt": fetched_at,
            "error": error,
        }
        entries.append(entry)
        detail = relative_file or error or f"HTTP {http_status}"
        print(f"{asset_id}: {status} ({detail})")

    manifest = {
        "schemaVersion": 1,
        "map": str(args.map.resolve()),
        "endpointTemplate": ENDPOINT_TEMPLATE,
        "generatedAt": fetched_at,
        "assets": entries,
    }
    manifest_path = out / "manifest.json"
    write_atomic(manifest_path, (json.dumps(manifest, indent=2) + "\n").encode("utf-8"))

    print(f"manifest: {manifest_path}")
    print(f"fetched {succeeded}/{len(ids)} exact assets")
    if failed:
        print("unavailable: " + " ".join(failed))
    return 0


if __name__ == "__main__":
    sys.exit(main())
