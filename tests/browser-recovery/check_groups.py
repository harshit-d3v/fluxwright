"""Inspect every live member of the Firefox groups, regardless of executable name."""
import os
from pathlib import Path
import subprocess
import time

groups = set(Path(os.environ["FIREFOX_GROUPS"]).read_text().split())
if not groups:
    raise SystemExit("No Firefox groups recorded")
deadline = time.monotonic() + 5
while True:
    rows = subprocess.check_output(["ps", "-axo", "pid=,pgid=,stat=,comm="], text=True)
    members = [r for r in rows.splitlines() if r.split()[1] in groups
               and not r.split()[2].startswith("Z")]
    if not members:
        print(f"Verified {len(groups)} Firefox groups, no live members")
        break
    if time.monotonic() >= deadline:
        raise SystemExit("Surviving Firefox group members\n" + "\n".join(members))
    time.sleep(.1)
