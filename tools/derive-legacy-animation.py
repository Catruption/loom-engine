#!/usr/bin/env python3
"""Derive compact legacy animation tracks from exact Roblox animation assets.

This is a provenance-preserving view, not new art. Inputs are the exact
KeyframeSequence assets cached by tools/fetch-legacy-assets.py from their Roblox
asset IDs. The output is Rust data consumed by prim-legacy-humanoid; it keeps
the source asset IDs beside every table so a derived clip can never be confused
with a hand-tuned or adjacent-ID substitute.

The decoder here intentionally understands only KeyframeSequence XML and the
small subset of RBXM needed for Keyframe/Pose properties. An unknown layout is a
hard error; nothing is guessed.
"""

from __future__ import annotations

import argparse
import math
import struct
import xml.etree.ElementTree as ET
from pathlib import Path

WALK_ASSET_ID = "180426354"
JUMP_ASSET_ID = "125750702"
FALL_ASSET_ID = "180436148"

# Rotation IDs from the Roblox binary model specification.
SPECIAL_ROTATIONS = {
    0x02: (1, 0, 0, 0, 1, 0, 0, 0, 1),
    0x03: (1, 0, 0, 0, 0, -1, 0, 1, 0),
    0x05: (1, 0, 0, 0, -1, 0, 0, 0, -1),
    0x06: (1, 0, -0.0, 0, 0, 1, 0, -1, 0),
    0x07: (0, 1, 0, 1, 0, 0, 0, 0, -1),
    0x09: (0, 0, 1, 1, 0, 0, 0, 1, 0),
    0x0A: (0, -1, 0, 1, 0, -0.0, 0, 0, 1),
    0x0C: (0, 0, -1, 1, 0, 0, 0, -1, 0),
    0x0D: (0, 1, 0, 0, 0, 1, 1, 0, 0),
    0x0E: (0, 0, -1, 0, 1, 0, 1, 0, 0),
    0x10: (0, -1, 0, 0, 0, -1, 1, 0, 0),
    0x11: (0, 0, 1, 0, -1, 0, 1, 0, -0.0),
    0x14: (-1, 0, 0, 0, 1, 0, 0, 0, -1),
    0x15: (-1, 0, 0, 0, 0, 1, 0, 1, -0.0),
    0x17: (-1, 0, 0, 0, -1, 0, 0, 0, 1),
    0x18: (-1, 0, -0.0, 0, 0, -1, 0, -1, -0.0),
    0x19: (0, 1, -0.0, -1, 0, 0, 0, 0, 1),
    0x1B: (0, 0, -1, -1, 0, 0, 0, 1, 0),
    0x1C: (0, -1, -0.0, -1, -0.0, -0.0, 0, 0, -1),
    0x1E: (0, 0, 1, -1, 0, 0, 0, -1, 0),
    0x1F: (0, 1, 0, 0, 0, -1, -1, 0, 0),
    0x20: (0, 0, 1, 0, 1, -0.0, -1, 0, 0),
    0x22: (0, -1, 0, 0, 0, 1, -1, 0, 0),
    0x23: (0, 0, -1, 0, -1, -0.0, -1, -0.0, -0.0),
}

LIMBS = ("Left Arm", "Right Arm", "Left Leg", "Right Leg")


def lz4_block(src: bytes, expected: int) -> bytes:
    out = bytearray()
    pos = 0
    while pos < len(src):
        token = src[pos]
        pos += 1
        literal_len = token >> 4
        if literal_len == 15:
            while True:
                value = src[pos]
                pos += 1
                literal_len += value
                if value != 255:
                    break
        out += src[pos : pos + literal_len]
        pos += literal_len
        if pos >= len(src):
            break
        offset = src[pos] | (src[pos + 1] << 8)
        pos += 2
        match_len = (token & 0x0F) + 4
        if token & 0x0F == 15:
            while True:
                value = src[pos]
                pos += 1
                match_len += value
                if value != 255:
                    break
        start = len(out) - offset
        if start < 0:
            raise ValueError("invalid LZ4 back-reference")
        for index in range(match_len):
            out.append(out[start + index])
    if len(out) != expected:
        raise ValueError(f"LZ4 block length {len(out)} != {expected}")
    return bytes(out)


def untransform(value: int) -> int:
    return (value >> 1) ^ -(value & 1)


def deinterleave(data: bytes, count: int, width: int = 4) -> list[bytes]:
    if len(data) != count * width:
        raise ValueError(f"interleaved array length {len(data)} != {count * width}")
    return [bytes(data[column * count + index] for column in range(width)) for index in range(count)]


def roblox_float(raw: bytes) -> float:
    value = int.from_bytes(raw, "big")
    value = (value >> 1) | ((value & 1) << 31)
    return struct.unpack(">f", value.to_bytes(4, "big"))[0]


def rotation_angles(matrix: tuple[float, ...]) -> tuple[float, float]:
    """Return local X and local Z Euler angles from a source CFrame matrix.

    `matrix` is row-major R00..R22. The R6 hinge is the joint frame's local Z,
    so its angle comes from R10/R00. The smaller local X component comes from
    R21/R22. Using R01 here would silently sample the local Y shear instead.
    """
    x_angle = math.atan2(matrix[7], matrix[8])
    z_angle = math.atan2(matrix[3], matrix[0])
    return x_angle, z_angle


def angles_to_limb_values(name: str, x_angle: float, z_angle: float) -> dict[str, float]:
    # Source shoulder/hip C0 is normalIdToMatrix3(+-X). In torso-local coords,
    # local Z maps to +X on the right side and -X on the left; local X maps to
    # -Z on the right and +Z on the left. character3.rbxm then yaws every part
    # 180 degrees, and Prim's camera uses the same global yaw-180 frame change,
    # so the source torso-local axes above are the axes the authored world-X
    # drives actually use. There is deliberately no separate input flip.
    right = name.startswith("Right")
    side = "right" if right else "left"
    joint = "shoulder" if "Arm" in name else "hip"
    return {
        f"{side}_{joint}_x": z_angle if right else -z_angle,
        f"{side}_{joint}_z": -x_angle if right else x_angle,
    }


def parse_xml(path: Path) -> dict[str, list[tuple[int, dict[str, float]]]]:
    root = ET.parse(path).getroot()
    sequence = root.find('Item[@class="KeyframeSequence"]')
    if sequence is None:
        raise ValueError("no KeyframeSequence in XML animation")
    result: dict[str, list[tuple[int, dict[str, float]]]] = {name: [] for name in LIMBS}

    def walk(element: ET.Element, time: int) -> None:
        for pose in element.findall('Item[@class="Pose"]'):
            properties = pose.find("Properties")
            name = properties.find('string[@name="Name"]').text
            cframe = properties.find('CoordinateFrame[@name="CFrame"]')
            if name in LIMBS and cframe is not None:
                matrix = tuple(
                    float(cframe.find(f"R{row}{column}").text)
                    for row in range(3)
                    for column in range(3)
                )
                x_angle, z_angle = rotation_angles(matrix)
                result[name].append((time, angles_to_limb_values(name, x_angle, z_angle)))
            walk(pose, time)

    for keyframe in sequence.findall('Item[@class="Keyframe"]'):
        time_text = keyframe.find('./Properties/float[@name="Time"]').text
        time = round(float(time_text) * 1_000_000)
        walk(keyframe, time)
    return result


def parse_binary(path: Path) -> dict[str, list[tuple[int, dict[str, float]]]]:
    data = path.read_bytes()
    if not data.startswith(b"<roblox!\x89\xff\r\n\x1a\n"):
        raise ValueError("not a Roblox binary model")
    if struct.unpack_from("<H", data, 14)[0] != 0:
        raise ValueError("unsupported binary model version")
    instance_count = struct.unpack_from("<i", data, 20)[0]
    position = 32
    chunks: dict[bytes, list[bytes]] = {}
    while position + 16 <= len(data):
        name = data[position : position + 4]
        compressed, uncompressed, _ = struct.unpack_from("<III", data, position + 4)
        body = data[position + 16 : position + 16 + compressed]
        if compressed == 0:
            payload = data[position + 16 : position + 16 + uncompressed]
        elif body[:4] == b"\x28\xb5\x2f\xfd":
            raise ValueError("ZSTD-compressed RBXM is not supported")
        else:
            payload = lz4_block(body, uncompressed)
        chunks.setdefault(name, []).append(payload)
        position += 16 + compressed

    classes: dict[int, tuple[str, int, list[int]]] = {}
    for inst in chunks.get(b"INST", []):
        class_id = struct.unpack_from("<I", inst, 0)[0]
        name_len = struct.unpack_from("<I", inst, 4)[0]
        class_name = inst[8 : 8 + name_len].decode()
        cursor = 8 + name_len
        object_format = inst[cursor]
        cursor += 1
        count = struct.unpack_from("<I", inst, cursor)[0]
        cursor += 4
        referent_bytes = deinterleave(inst[cursor : cursor + count * 4], count)
        referents: list[int] = []
        running = 0
        for raw in referent_bytes:
            running += untransform(struct.unpack(">i", raw)[0])
            referents.append(running)
        cursor += count * 4
        if object_format == 1:
            if inst[cursor : cursor + count] != b"\x01" * count:
                raise ValueError("unexpected service markers")
        elif inst[cursor:]:
            raise ValueError("unexpected trailing INST data")
        classes[class_id] = (class_name, count, referents)

    class_by_name = {name: (class_id, count, refs) for class_id, (name, count, refs) in classes.items()}
    keyframe_id, keyframe_count, keyframe_refs = class_by_name["Keyframe"]
    pose_id, pose_count, pose_refs = class_by_name["Pose"]

    properties: dict[tuple[int, str], bytes] = {}
    for prop in chunks.get(b"PROP", []):
        class_id = struct.unpack_from("<I", prop, 0)[0]
        name_len = struct.unpack_from("<I", prop, 4)[0]
        name = prop[8 : 8 + name_len].decode()
        properties[(class_id, name)] = prop[9 + name_len :]

    time_prop = properties[(keyframe_id, "Time")]
    times = [roblox_float(raw) for raw in deinterleave(time_prop, keyframe_count)]

    name_prop = properties[(pose_id, "Name")]
    pose_names: list[str] = []
    cursor = 0
    for _ in range(pose_count):
        length = struct.unpack_from("<I", name_prop, cursor)[0]
        cursor += 4
        pose_names.append(name_prop[cursor : cursor + length].decode())
        cursor += length
    if cursor != len(name_prop):
        raise ValueError("trailing Pose name data")

    cframe_prop = properties[(pose_id, "CFrame")]
    cframe_ids: list[int] = []
    matrix_offsets: list[int | None] = []
    cursor = 0
    for _ in range(pose_count):
        rotation_id = cframe_prop[cursor]
        cursor += 1
        if rotation_id == 0:
            matrix_offsets.append(cursor)
            cursor += 36
        else:
            matrix_offsets.append(None)
        if rotation_id != 0 and rotation_id not in SPECIAL_ROTATIONS:
            raise ValueError(f"unknown binary rotation id 0x{rotation_id:02x}")
        cframe_ids.append(rotation_id)
    matrices: list[tuple[float, ...]] = []
    for rotation_id, offset in zip(cframe_ids, matrix_offsets):
        if rotation_id == 0:
            assert offset is not None
            matrices.append(struct.unpack_from("<9f", cframe_prop, offset))
        else:
            matrices.append(SPECIAL_ROTATIONS[rotation_id])
    # Position data follows the rotation section as a 3-component interleaved
    # Vector3 array. It is not used by Pose animation.
    cursor += pose_count * 12
    if cursor != len(cframe_prop):
        raise ValueError("trailing Pose CFrame data")

    # PRNT pairs child and parent referents. The source stores them as
    # interleaved referent arrays, each cumulative and integer-transformed.
    prnt = chunks[b"PRNT"][0]
    if prnt[0] != 0:
        raise ValueError("unsupported PRNT version")
    described = struct.unpack_from("<I", prnt, 1)[0]
    if described != instance_count:
        raise ValueError("PRNT instance count mismatch")
    cursor = 5
    child_bytes = deinterleave(prnt[cursor : cursor + described * 4], described)
    cursor += described * 4
    parent_bytes = deinterleave(prnt[cursor : cursor + described * 4], described)
    cursor += described * 4
    if cursor != len(prnt):
        raise ValueError("trailing PRNT data")

    def read_refs(parts: list[bytes]) -> list[int]:
        values: list[int] = []
        running = 0
        for raw in parts:
            running += untransform(struct.unpack(">i", raw)[0])
            values.append(running)
        return values

    children = read_refs(child_bytes)
    parents = read_refs(parent_bytes)
    parent_by_child = dict(zip(children, parents))
    keyframe_by_pose: dict[int, int] = {}
    for pose_ref in pose_refs:
        ancestor = pose_ref
        for _ in range(len(children) + 1):
            if ancestor in keyframe_refs:
                keyframe_by_pose[pose_ref] = keyframe_refs.index(ancestor)
                break
            ancestor = parent_by_child.get(ancestor, -1)
            if ancestor < 0:
                break

    if len(keyframe_by_pose) != pose_count:
        raise ValueError("not every Pose has a Keyframe ancestor")

    result: dict[str, list[tuple[int, dict[str, float]]]] = {name: [] for name in LIMBS}
    for pose_index, name in enumerate(pose_names):
        if name not in LIMBS:
            continue
        keyframe_index = keyframe_by_pose[pose_refs[pose_index]]
        time = round(times[keyframe_index] * 1_000_000)
        x_angle, z_angle = rotation_angles(matrices[pose_index])
        result[name].append((time, angles_to_limb_values(name, x_angle, z_angle)))
    return result


def rust_value(value: float) -> str:
    return f"{value:.7}_f32"


def emit(out_path: Path, walk: dict, jump: dict, fall: dict) -> None:
    fields = (
        "left_shoulder_x",
        "right_shoulder_x",
        "left_hip_x",
        "right_hip_x",
        "left_shoulder_z",
        "right_shoulder_z",
        "left_hip_z",
        "right_hip_z",
    )
    lines = [
        "// Generated by tools/derive-legacy-animation.py. Do not edit by hand.",
        "// Exact sources: walk KeyframeSequence 180426354, jump KeyframeSequence 125750702,",
        "// fall KeyframeSequence 180436148. Values are source Pose CFrame angles remapped",
        "// onto the authored R6 joint axes.",
        "",
        "pub const WALK_ANIMATION_ASSET_ID: u64 = 180426354;",
        "pub const JUMP_ANIMATION_ASSET_ID: u64 = 125750702;",
        "pub const FALL_ANIMATION_ASSET_ID: u64 = 180436148;",
        "",
        "pub struct LegacyPoseFrame {",
        "    pub time_micros: u64,",
    ]
    lines += [f"    pub {field}: f32," for field in fields]
    lines += ["}", ""]
    clips = {"walk": walk, "jump": jump, "fall": fall}
    for clip_name in ("walk", "jump", "fall"):
        poses = clips[clip_name]
        all_times = sorted({time for name in LIMBS for time, _ in poses[name]})
        lines += [f"pub static {clip_name.upper()}_POSES: &[LegacyPoseFrame] = &["]
        for time in all_times:
            values: dict[str, float] = {}
            for name in LIMBS:
                pose_map = dict(poses[name])
                values.update(pose_map[time])
            lines.append(f"    LegacyPoseFrame {{ time_micros: {time}, " + ", ".join(
                f"{field}: {rust_value(values[field])}" for field in fields
            ) + " },")
        lines += ["];", ""]
    out_path.write_text("\n".join(lines))


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cache", type=Path, help="legacy-assets cache directory")
    parser.add_argument("out", type=Path, help="generated Rust source path")
    args = parser.parse_args()

    walk = parse_binary(args.cache / f"{WALK_ASSET_ID}.rbxm")
    jump = parse_xml(args.cache / f"{JUMP_ASSET_ID}.rbxmx")
    fall = parse_binary(args.cache / f"{FALL_ASSET_ID}.rbxm")
    for limb in LIMBS:
        if not walk[limb] or not jump[limb] or not fall[limb]:
            raise ValueError(f"missing poses for {limb}")
    args.out.parent.mkdir(parents=True, exist_ok=True)
    emit(args.out, walk, jump, fall)
    print(
        f"wrote {args.out}: walk {len(walk['Left Arm'])} keys, "
        f"jump {len(jump['Left Arm'])} keys, fall {len(fall['Left Arm'])} keys"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
