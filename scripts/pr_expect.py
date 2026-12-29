#!/usr/bin/env python3
"""Fail unless newly added production #[expect( lints are named in the PR body."""

from __future__ import annotations

import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
EXPECT_RE = re.compile(r"#\[expect\s*\((.*?)\)\]", re.S)
LINT_RE = re.compile(r"\b(?:clippy::)?[A-Za-z_][A-Za-z0-9_]*\b")
BASE_REF = os.environ.get("EXPECT_BASE_REF", "origin/main")


def fail(msg: str) -> None:
    print(f"pr_expect: {msg}", file=sys.stderr)


def git(*args: str) -> str:
    return subprocess.check_output(["git", *args], cwd=ROOT, text=True)


def is_prod_src(path: str) -> bool:
    if not path.endswith(".rs"):
        return False
    if "/tests/" in f"/{path}":
        return False
    return "/src/" in f"/{path}"


def lint_names(inner: str) -> list[str]:
    names: list[str] = []
    lint_list = re.split(r"\breason\s*=", inner, maxsplit=1)[0]
    for match in LINT_RE.finditer(lint_list):
        token = match.group(0)
        if token == "reason":
            continue
        names.append(token)
    return names


def expects_in(text: str) -> list[str]:
    names: list[str] = []
    for match in EXPECT_RE.finditer(text):
        names.extend(lint_names(match.group(1)))
    return names


def show(rev: str, path: str) -> str:
    proc = subprocess.run(
        ["git", "show", f"{rev}:{path}"],
        cwd=ROOT,
        text=True,
        capture_output=True,
        check=False,
    )
    if proc.returncode != 0:
        return ""
    return proc.stdout


def mentioned(lint: str, body: str) -> bool:
    if lint in body:
        return True
    short = lint.rsplit("::", 1)[-1]
    return short in body


def main() -> int:
    body = os.environ.get("PR_BODY", "")
    try:
        git("rev-parse", "--verify", BASE_REF)
    except subprocess.CalledProcessError:
        fail(f"missing {BASE_REF}; checkout with fetch-depth: 0")
        return 1

    merge_base = git("merge-base", BASE_REF, "HEAD").strip()
    files = git(
        "diff",
        "--name-only",
        "--diff-filter=ACMR",
        f"{merge_base}...HEAD",
        "--",
        "core",
        "shells",
    ).splitlines()

    added: list[tuple[str, str]] = []
    for path in files:
        if not is_prod_src(path):
            continue
        old = expects_in(show(merge_base, path))
        new = expects_in(show("HEAD", path))
        old_counts: dict[str, int] = {}
        for name in old:
            old_counts[name] = old_counts.get(name, 0) + 1
        new_counts: dict[str, int] = {}
        for name in new:
            new_counts[name] = new_counts.get(name, 0) + 1
        for name, count in new_counts.items():
            extra = count - old_counts.get(name, 0)
            for _ in range(extra):
                added.append((path, name))

    if not added:
        return 0

    missing = [(path, lint) for path, lint in added if not mentioned(lint, body)]
    if not missing:
        return 0

    fail("newly added #[expect( lints must be named in the PR body:")
    for path, lint in missing:
        fail(f"  {path}: {lint}")
    return 1


if __name__ == "__main__":
    sys.exit(main())
