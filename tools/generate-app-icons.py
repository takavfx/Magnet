"""Regenerate packaging icons from assets/app-icon.svg on macOS."""

from pathlib import Path
import struct
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "assets"


def run(*args):
    subprocess.run(args, cwd=ROOT, check=True, stdout=subprocess.DEVNULL)


def main():
    run("cargo", "run", "--locked", "--manifest-path", "tools/icon-render/Cargo.toml")
    with tempfile.TemporaryDirectory() as temp:
        directory = Path(temp)
        sizes = {}

        def resized(size):
            if size not in sizes:
                output = directory / f"{size}.png"
                run("sips", "-z", str(size), str(size), str(ASSETS / "app-icon.png"),
                    "--out", str(output))
                sizes[size] = output
            return sizes[size]

        # ICNS stores PNG images in typed, big endian chunks.
        chunks = []
        for kind, size in ((b"icp4", 16), (b"icp5", 32), (b"icp6", 64),
                           (b"ic07", 128), (b"ic08", 256), (b"ic09", 512),
                           (b"ic10", 1024), (b"ic11", 32), (b"ic12", 64),
                           (b"ic13", 256), (b"ic14", 512)):
            data = resized(size).read_bytes()
            chunks.append(kind + struct.pack(">I", len(data) + 8) + data)
        body = b"".join(chunks)
        (ASSETS / "app-icon.icns").write_bytes(b"icns" + struct.pack(">I", len(body) + 8) + body)

        frames = [(size, resized(size).read_bytes()) for size in (16, 32, 48, 64, 128, 256)]
        offset = 6 + 16 * len(frames)
        entries = []
        for size, data in frames:
            entries.append(struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0,
                                       1, 32, len(data), offset))
            offset += len(data)
        (ASSETS / "app-icon.ico").write_bytes(
            struct.pack("<HHH", 0, 1, len(frames)) + b"".join(entries)
            + b"".join(data for _, data in frames)
        )


if __name__ == "__main__":
    main()
