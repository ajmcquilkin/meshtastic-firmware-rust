#!/usr/bin/env python3
"""Generate AGENTS.md crate-DAG and rule-table blocks from the check registry.

Write:  python3 scripts/sync_docs.py
Check:  python3 scripts/sync_docs.py --check
"""

from __future__ import annotations

import argparse
import re
import sys
from dataclasses import dataclass
from pathlib import Path

_SCRIPTS = Path(__file__).resolve().parent
if str(_SCRIPTS) not in sys.path:
    sys.path.insert(0, str(_SCRIPTS))

import source_gates  # noqa: E402

ROOT = source_gates.ROOT
FIX_CMD = "python3 scripts/sync_docs.py"
DAG_NAME = "crate-dag"
TABLE_NAME = "rule-table"
CHECK_LINE_RE = re.compile(r"^\s*#\s*check:\s+([a-z][a-z0-9-]*)\s*:\s+(.+?)\s*$")
CHECK_DEF_RE = re.compile(r"^def (check_\w+)\(", re.M)
TABLE_ROW_RE = re.compile(
    r"^\|\s*`([a-z][a-z0-9-]*)`\s*\|\s*(.*?)\s*\|\s*(.*?)\s*\|$"
)
REVIEW_ANCHOR_RE = re.compile(r"review-only \((REVIEW\.md#[a-z0-9-]+)\)")
HEADING_RE = re.compile(r"^(#{1,6})\s+(.*)$")
DAG_PREFERRED = ("wire", "pb", "data", "crypto", "router", "modules", "node")


@dataclass(frozen=True)
class Registered:
    id: str
    rule: str
    enforced_by: str


REVIEW_ONLY: tuple[Registered, ...] = (
    Registered(
        "review-comments",
        "No narration comments; comments only for C++/silicon/timing we cannot change",
        "review-only (REVIEW.md#comments)",
    ),
    Registered(
        "review-core-purity",
        "Core stays sans-IO and bounded; events in, effects out",
        "review-only (REVIEW.md#core-purity)",
    ),
    Registered(
        "review-golden-vectors",
        "Golden vectors for wire/crypto/codec",
        "review-only (REVIEW.md#golden-vectors)",
    ),
    Registered(
        "review-contract-tests",
        "Shared vs shell-specific contract tests",
        "review-only (REVIEW.md#shell-contract-tests)",
    ),
    Registered(
        "review-table-driven",
        "Table-driven tests with whole-object `assert_eq!`",
        "review-only (REVIEW.md#tests)",
    ),
    Registered(
        "review-never-driver",
        "Never name `shells/shared` `driver`",
        "review-only (REVIEW.md#never-name-driver)",
    ),
    Registered(
        "review-current-surfaces",
        "Agent-facing docs describe only current surfaces",
        "review-only (REVIEW.md#current-surfaces)",
    ),
    Registered(
        "review-primitive-reuse",
        "Reuse shared `core/modules` primitives (`Broadcast`/`BroadcastPolicy`, `NodeTable`, `PortModule`, `TimeSource`, `PositionSource`, `Neighbors`) rather than hand-rolling per-module timers, tables, or clocks",
        "review-only (REVIEW.md#primitive-reuse)",
    ),
    Registered(
        "review-thin-core",
        "Push protocol logic into `#![no_std]` `core/`; shells stay thin",
        "review-only (REVIEW.md#thin-core)",
    ),
    Registered(
        "review-fix-forward",
        "Fix forward on `main`. No backward-compat shims for this project's own earlier firmware",
        "review-only (REVIEW.md#fix-forward)",
    ),
    Registered(
        "review-one-thing",
        "One thing per PR",
        "review-only (REVIEW.md#one-thing-per-pr)",
    ),
    Registered(
        "review-main-known-good",
        "`main` is known-good (CI + live hardware for device PRs); untested work stays on a branch or draft PR",
        "review-only (REVIEW.md#main-is-completely-working)",
    ),
)


def fail(msg: str) -> None:
    print(f"sync_docs: {msg}", file=sys.stderr)


def begin_marker(name: str) -> str:
    return f"<!-- BEGIN GENERATED: {name} -->"


def end_marker(name: str) -> str:
    return f"<!-- END GENERATED: {name} -->"


def heading_slug(heading: str) -> str:
    text = re.sub(r"^#+\s*", "", heading.strip())
    text = text.replace("`", "")
    text = text.lower()
    text = re.sub(r"[^\w\s-]", "", text, flags=re.UNICODE)
    text = re.sub(r"\s+", "-", text.strip())
    return re.sub(r"-{2,}", "-", text)


def review_slugs(text: str) -> set[str]:
    seen: dict[str, int] = {}
    slugs: set[str] = set()
    for line in text.splitlines():
        match = HEADING_RE.match(line)
        if match is None:
            continue
        slug = heading_slug(match.group(2))
        if not slug:
            continue
        n = seen.get(slug, 0)
        seen[slug] = n + 1
        slugs.add(slug if n == 0 else f"{slug}-{n}")
    return slugs


def parse_check_lines(text: str) -> list[tuple[str, str]]:
    found: list[tuple[str, str]] = []
    for line in text.splitlines():
        match = CHECK_LINE_RE.match(line)
        if match is not None:
            found.append((match.group(1), match.group(2)))
    return found


def parse_check_defs(text: str) -> set[str]:
    return set(CHECK_DEF_RE.findall(text))


def parse_table_rows(block: str) -> list[tuple[str, str, str]]:
    rows: list[tuple[str, str, str]] = []
    for line in block.splitlines():
        match = TABLE_ROW_RE.match(line)
        if match is not None:
            rows.append((match.group(1), match.group(2), match.group(3)))
    return rows


def extract_block(text: str, name: str) -> str | None:
    begin = begin_marker(name)
    end = end_marker(name)
    start = text.find(begin)
    stop = text.find(end)
    if start < 0 or stop < 0 or stop < start:
        return None
    inner_start = start + len(begin)
    return text[inner_start:stop]


def replace_block(text: str, name: str, body: str) -> str:
    begin = begin_marker(name)
    end = end_marker(name)
    start = text.find(begin)
    stop = text.find(end)
    if start < 0 or stop < 0 or stop < start:
        raise ValueError(f"missing {begin} / {end} in AGENTS.md")
    inner_start = start + len(begin)
    return text[:inner_start] + "\n" + body.rstrip() + "\n" + text[stop:]


def short_crate(name: str) -> str:
    return name.removeprefix("mesh-")


def format_dag(graph: dict[str, list[str]]) -> str:
    shorts: dict[str, list[str]] = {
        short_crate(pkg): [short_crate(dep) for dep in deps] for pkg, deps in graph.items()
    }
    order = [name for name in DAG_PREFERRED if name in shorts]
    order.extend(sorted(name for name in shorts if name not in DAG_PREFERRED))
    parts: list[str] = []
    for name in order:
        inner = ",".join(shorts[name])
        parts.append(f"`{name}->[{inner}]`")
    return ", ".join(parts) + "."


def render_table(rows: list[Registered]) -> str:
    lines = [
        "| Id | Rule | Enforced by |",
        "|---|---|---|",
    ]
    for row in rows:
        lines.append(f"| `{row.id}` | {row.rule} | {row.enforced_by} |")
    return "\n".join(lines)


def add_registered(
    by_id: dict[str, Registered],
    item: Registered,
    origin: str,
    errors: list[str],
) -> None:
    existing = by_id.get(item.id)
    if existing is None:
        by_id[item.id] = item
        return
    if existing.rule != item.rule:
        errors.append(
            f"{item.id}: rule mismatch ({origin}): {item.rule!r} vs {existing.rule!r}"
        )
        return
    if existing.enforced_by == item.enforced_by:
        return
    merged = f"{existing.enforced_by}; {item.enforced_by}"
    by_id[item.id] = Registered(item.id, item.rule, merged)


def collect_registered(root: Path) -> tuple[list[Registered], list[str]]:
    errors: list[str] = []
    by_id: dict[str, Registered] = {}
    order: list[str] = []

    def remember(item: Registered, origin: str) -> None:
        if item.id not in by_id:
            order.append(item.id)
        add_registered(by_id, item, origin, errors)

    for gate in source_gates.GATES:
        remember(
            Registered(
                gate.id,
                gate.rule,
                f"`scripts/source_gates.py` `{gate.check}`",
            ),
            "source_gates.GATES",
        )

    verify = (root / "scripts" / "verify.sh").read_text(encoding="utf-8")
    for check_id, rule in parse_check_lines(verify):
        remember(
            Registered(check_id, rule, "`scripts/verify.sh`"),
            "scripts/verify.sh",
        )

    ci = (root / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
    for check_id, rule in parse_check_lines(ci):
        remember(
            Registered(check_id, rule, "`.github/workflows/ci.yml`"),
            ".github/workflows/ci.yml",
        )

    for item in REVIEW_ONLY:
        remember(item, "REVIEW_ONLY")

    return [by_id[check_id] for check_id in order], errors


def check_source_gate_defs(root: Path) -> list[str]:
    text = (root / "scripts" / "source_gates.py").read_text(encoding="utf-8")
    defined = parse_check_defs(text)
    registered = {gate.check for gate in source_gates.GATES}
    errors: list[str] = []
    missing = sorted(defined - registered)
    extra = sorted(registered - defined)
    if missing:
        errors.append(
            "source_gates.py check_* functions not in GATES: " + ", ".join(missing)
        )
    if extra:
        errors.append(
            "GATES names check_* functions that do not exist: " + ", ".join(extra)
        )
    gate_ids = [gate.id for gate in source_gates.GATES]
    if len(gate_ids) != len(set(gate_ids)):
        errors.append("duplicate source_gates.GATES id")
    return errors


def bidirectional_errors(
    registered: list[Registered], table_ids: list[str]
) -> list[str]:
    want = [item.id for item in registered]
    have = table_ids
    errors: list[str] = []
    missing_rows = [check_id for check_id in want if check_id not in have]
    extra_rows = [check_id for check_id in have if check_id not in want]
    if missing_rows:
        errors.append(
            "registered checks with no table row: " + ", ".join(missing_rows)
        )
    if extra_rows:
        errors.append(
            "table rows naming a missing check id: " + ", ".join(extra_rows)
        )
    return errors


def anchor_errors(rows: list[Registered], slugs: set[str]) -> list[str]:
    errors: list[str] = []
    for row in rows:
        for match in REVIEW_ANCHOR_RE.finditer(row.enforced_by):
            ref = match.group(1)
            slug = ref.split("#", 1)[1]
            if slug not in slugs:
                errors.append(f"{row.id}: {ref} does not match a REVIEW.md heading")
    return errors


def generated_bodies(root: Path) -> tuple[str, str, list[Registered], list[str]]:
    errors: list[str] = []
    errors.extend(check_source_gate_defs(root))
    registered, collect_errors = collect_registered(root)
    errors.extend(collect_errors)
    graph = source_gates.core_crate_graph()
    dag = format_dag(graph)
    table = render_table(registered)
    return dag, table, registered, errors


def check_agents(
    agents: str, dag: str, table: str, registered: list[Registered]
) -> list[str]:
    errors: list[str] = []
    dag_block = extract_block(agents, DAG_NAME)
    table_block = extract_block(agents, TABLE_NAME)
    if dag_block is None:
        errors.append(f"missing generated {DAG_NAME} markers")
    elif dag_block.strip() != dag.strip():
        errors.append(f"generated {DAG_NAME} is stale")
    if table_block is None:
        errors.append(f"missing generated {TABLE_NAME} markers")
    else:
        if table_block.strip() != table.strip():
            errors.append(f"generated {TABLE_NAME} is stale")
        table_ids = [row[0] for row in parse_table_rows(table_block)]
        errors.extend(bidirectional_errors(registered, table_ids))
    return errors


def print_fix(errors: list[str]) -> None:
    for msg in errors:
        fail(msg)
    fail(f"run: {FIX_CMD}")


def write_agents(root: Path, dag: str, table: str) -> None:
    path = root / "AGENTS.md"
    text = path.read_text(encoding="utf-8")
    text = replace_block(text, DAG_NAME, dag)
    text = replace_block(text, TABLE_NAME, table)
    path.write_text(text, encoding="utf-8")


def selftest() -> int:
    failed = 0

    def eq(got: object, want: object, label: str) -> None:
        nonlocal failed
        if got != want:
            fail(f"selftest: {label}: got {got!r} want {want!r}")
            failed = 1

    eq(
        heading_slug("## `main` is completely working"),
        "main-is-completely-working",
        "slug-main",
    )
    eq(heading_slug("## Shell contract tests"), "shell-contract-tests", "slug-shell")
    eq(heading_slug("## One thing per PR"), "one-thing-per-pr", "slug-one")
    eq(
        review_slugs("# A\n## B\n## B\n"),
        {"a", "b", "b-1"},
        "slug-dupes",
    )

    src = "pre\n<!-- BEGIN GENERATED: crate-dag -->\nold.\n<!-- END GENERATED: crate-dag -->\npost\n"
    eq(
        replace_block(src, DAG_NAME, "`wire->[]`."),
        "pre\n<!-- BEGIN GENERATED: crate-dag -->\n`wire->[]`.\n<!-- END GENERATED: crate-dag -->\npost\n",
        "replace-block",
    )
    eq(extract_block(src, DAG_NAME).strip(), "old.", "extract-block")

    eq(
        format_dag(
            {
                "mesh-node": ["mesh-crypto", "mesh-data", "mesh-modules", "mesh-router", "mesh-wire"],
                "mesh-modules": ["mesh-data", "mesh-router", "mesh-wire"],
                "mesh-crypto": ["mesh-wire"],
                "mesh-data": ["mesh-pb"],
                "mesh-pb": [],
                "mesh-router": ["mesh-wire"],
                "mesh-wire": [],
            }
        ),
        "`wire->[]`, `pb->[]`, `data->[pb]`, `crypto->[wire]`, `router->[wire]`, `modules->[data,router,wire]`, `node->[crypto,data,modules,router,wire]`.",
        "format-dag",
    )

    eq(
        parse_check_lines("# check: fmt: Formatted\ncargo fmt\n# check: bad\n"),
        [("fmt", "Formatted")],
        "parse-check-lines",
    )
    eq(
        parse_check_defs("def check_dag() -> int:\n    return 0\ndef helper():\n    pass\n"),
        {"check_dag"},
        "parse-check-defs",
    )

    table = render_table(
        [
            Registered("core-async", "Zero async", "`scripts/source_gates.py` `check_async`"),
            Registered(
                "review-comments",
                "No narration comments",
                "review-only (REVIEW.md#comments)",
            ),
        ]
    )
    rows = parse_table_rows(table)
    eq(
        rows,
        [
            ("core-async", "Zero async", "`scripts/source_gates.py` `check_async`"),
            ("review-comments", "No narration comments", "review-only (REVIEW.md#comments)"),
        ],
        "parse-table",
    )

    registered = [
        Registered("a", "A", "`scripts/verify.sh`"),
        Registered("b", "B", "review-only (REVIEW.md#comments)"),
    ]
    eq(
        bidirectional_errors(registered, ["a", "b"]),
        [],
        "bidi-ok",
    )
    eq(
        bidirectional_errors(registered, ["a"]),
        ["registered checks with no table row: b"],
        "bidi-missing-row",
    )
    eq(
        bidirectional_errors(registered, ["a", "b", "ghost"]),
        ["table rows naming a missing check id: ghost"],
        "bidi-ghost-row",
    )
    eq(
        anchor_errors(registered, {"comments"}),
        [],
        "anchor-ok",
    )
    eq(
        anchor_errors(registered, {"other"}),
        ["b: REVIEW.md#comments does not match a REVIEW.md heading"],
        "anchor-missing",
    )

    stale = (
        begin_marker(DAG_NAME)
        + "\nstale-dag.\n"
        + end_marker(DAG_NAME)
        + "\n"
        + begin_marker(TABLE_NAME)
        + "\n"
        + table
        + "\n"
        + end_marker(TABLE_NAME)
        + "\n"
    )
    stale_errs = check_agents(
        stale,
        "`wire->[]`.",
        table,
        [
            Registered("core-async", "Zero async", "`scripts/source_gates.py` `check_async`"),
            Registered(
                "review-comments",
                "No narration comments",
                "review-only (REVIEW.md#comments)",
            ),
        ],
    )
    if "generated crate-dag is stale" not in stale_errs:
        fail(f"selftest: stale-dag: got {stale_errs!r}")
        failed = 1

    return failed


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--check",
        action="store_true",
        help="fail unless AGENTS.md matches the registry (prints the write command)",
    )
    parser.add_argument(
        "--selftest",
        action="store_true",
        help="run generator unit tests and exit",
    )
    args = parser.parse_args(argv[1:])

    if args.selftest:
        return selftest()

    selftest_rc = selftest()
    if selftest_rc != 0:
        return selftest_rc

    dag, table, registered, collect_errors = generated_bodies(ROOT)
    review = (ROOT / "REVIEW.md").read_text(encoding="utf-8")
    slugs = review_slugs(review)
    agents_path = ROOT / "AGENTS.md"
    agents = agents_path.read_text(encoding="utf-8")

    if args.check:
        errors = [
            *collect_errors,
            *anchor_errors(registered, slugs),
            *check_agents(agents, dag, table, registered),
        ]
        if errors:
            print_fix(errors)
            return 1
        return 0

    try:
        write_agents(ROOT, dag, table)
    except ValueError as exc:
        fail(str(exc))
        fail(f"run: {FIX_CMD}")
        return 1
    rewritten = agents_path.read_text(encoding="utf-8")
    errors = [
        *collect_errors,
        *anchor_errors(registered, slugs),
        *check_agents(rewritten, dag, table, registered),
    ]
    if errors:
        print_fix(errors)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
