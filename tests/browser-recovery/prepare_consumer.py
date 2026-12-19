"""Stage the three locally packaged crates using their actual Cargo versions."""
import json
from pathlib import Path
import subprocess
import tarfile

base = Path(__file__).resolve().parent
metadata = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--format-version", "1", "--no-deps", "--locked"],
    cwd=base.parents[1],
))
packages = Path(metadata["target_directory"]) / "package"
lock = (base / "consumer/Cargo.lock.in").read_text()
for name in ("fluxwright", "fluxwright-core", "fluxwright-cdp"):
    version = next(p["version"] for p in metadata["packages"] if p["name"] == name)
    stem = f"{name}-{version}"
    dest = base / "packed" / name
    dest.mkdir(parents=True)
    with tarfile.open(packages / f"{stem}.crate") as archive:
        for member in archive:
            if not member.isfile():
                continue
            member.name = Path(member.name).relative_to(stem).as_posix()
            archive.extract(member, dest, filter="data")
    lock = lock.replace(f"@{name}@", version)
    print(f"Staged {stem}")
(base / "consumer/Cargo.lock").write_text(lock)
