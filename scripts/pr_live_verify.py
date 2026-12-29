#!/usr/bin/env python3
"""Fail ready (non-draft) device PRs that lack a real ## Live verification section.

Invoked from .github/workflows/ci.yml on pull_request only. Draft PRs and
non-PR events must skip this script. main is known-good: CI plus live hardware
for anything that touches shells/rak4631 or the OTA scripts.
"""

from __future__ import annotations

import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BASE_REF = os.environ.get("EXPECT_BASE_REF", "origin/main")
HEADING_RE = re.compile(r"^##\s+Live verification\s*$", re.I | re.M)
NEXT_H2_RE = re.compile(r"^##\s+", re.M)
PLACEHOLDER_RE = re.compile(
    r"\b("
    r"tbd|todo|placeholder|pending|n/?a|xxx|"
    r"coming soon|not(?:\s+\S+){0,6}\s+yet|fill in|to be (filled|run|done)|"
    r"after live|we'll run|will run|once we run|"
    r"awaiting hardware|need hardware"
    r")\b",
    re.I,
)
DEVICE_PREFIXES = (
    "shells/rak4631/",
    "scripts/ota",
    "scripts/sign-ota",
)


def fail(msg: str) -> None:
    print(f"pr_live_verify: {msg}", file=sys.stderr)


def git(*args: str) -> str:
    return subprocess.check_output(["git", *args], cwd=ROOT, text=True)


def is_device_path(path: str) -> bool:
    return any(path == p or path.startswith(p) for p in DEVICE_PREFIXES)


def device_paths_need_live(paths: list[str]) -> list[str]:
    device = [p for p in paths if is_device_path(p)]
    if device and all(Path(p).name == "Cargo.lock" for p in device):
        return []
    return device


def live_section(body: str) -> str | None:
    match = HEADING_RE.search(body)
    if match is None:
        return None
    rest = body[match.end() :]
    nxt = NEXT_H2_RE.search(rest)
    if nxt is not None:
        rest = rest[: nxt.start()]
    return rest.strip()


def main() -> int:
    if os.environ.get("PR_DRAFT", "").lower() in ("true", "1", "yes"):
        return 0
    if os.environ.get("GITHUB_EVENT_NAME", "pull_request") != "pull_request":
        return 0

    body = os.environ.get("PR_BODY", "")
    try:
        git("rev-parse", "--verify", BASE_REF)
    except subprocess.CalledProcessError:
        fail(f"missing {BASE_REF}; checkout with fetch-depth: 0")
        return 1

    merge_base = git("merge-base", BASE_REF, "HEAD").strip()
    files = git("diff", "--name-only", f"{merge_base}...HEAD").splitlines()
    device = device_paths_need_live(files)
    if not device:
        return 0

    section = live_section(body)
    if section is None:
        fail(
            "this PR touches device behavior ("
            + ", ".join(device[:8])
            + ") so a ready-for-review PR must include a ## Live verification "
            "section with real results from 192.168.2.5 (and T-LoRa when LoRa "
            "changed). Keep the PR draft until that run is recorded. main is "
            "known-good only."
        )
        return 1

    compact = re.sub(r"\s+", " ", section).strip()
    if len(compact) < 80:
        fail(
            "## Live verification is too short to be a real hardware result "
            f"({len(compact)} chars). Record the host, commands, and outcome."
        )
        return 1
    hit = PLACEHOLDER_RE.search(section)
    if hit:
        fail(
            "## Live verification still looks like a placeholder "
            f"({hit.group(0)!r}). Replace it with the live run transcript "
            "before marking the PR ready. Draft PRs skip this check."
        )
        return 1
    return 0


def _selftest() -> int:
    cases = (
        ("Not recorded yet. TCP PhoneAPI + USB serial on 192.168.2.5 after ajserver-001.", True),
        ("not yet run on hardware at 192.168.2.5 with TCP and USB serial.", True),
        (
            "192.168.2.5 meshtastic --host 192.168.2.5 --info -> MyInfo + LoRaConfig "
            "tx_enabled=false; USB CDC PhoneAPI 0x94 0xC3 want_config replied.",
            False,
        ),
    )
    failed = 0
    for text, want in cases:
        hit = PLACEHOLDER_RE.search(text) is not None
        if hit != want:
            fail(f"selftest: {text!r} hit={hit} want={want}")
            failed = 1
    if device_paths_need_live(["shells/rak4631/Cargo.lock"]) != []:
        fail("selftest: lockfile-only rak4631 diff should skip live verify")
        failed = 1
    if device_paths_need_live(["shells/rak4631/src/main.rs"]) != [
        "shells/rak4631/src/main.rs"
    ]:
        fail("selftest: rak4631 src still needs live verify")
        failed = 1
    if device_paths_need_live(
        ["shells/rak4631/Cargo.lock", "shells/rak4631/src/main.rs"]
    ) != ["shells/rak4631/Cargo.lock", "shells/rak4631/src/main.rs"]:
        fail("selftest: lockfile plus src still needs live verify")
        failed = 1
    return failed


if __name__ == "__main__":
    if sys.argv[1:] == ["--selftest"]:
        sys.exit(_selftest())
    sys.exit(main())
