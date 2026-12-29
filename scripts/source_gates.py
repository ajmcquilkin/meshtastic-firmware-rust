#!/usr/bin/env python3
"""Hard source gates for core/ and shells/. Invoked by scripts/verify.sh."""

from __future__ import annotations

import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
THIRD_PARTY_ALLOWLIST = frozenset({
    "aes",
    "cipher",
    "ctr",
    "heapless",
    "micropb",
    "zeroize",
})
TODO_RE = re.compile(r"\b(TODO|FIXME|HACK|XXX)\b")
ASYNC_RE = re.compile(r"\basync\s+(fn|move\b|\{)")
CRATE_EXPECT_RE = re.compile(r"#!\[expect\(")
PACKAGE_NAME_RE = re.compile(r"^name\s*=\s*\"([^\"]+)\"", re.M)
GENERATED_MICROPB_IMPL_RE = re.compile(
    r"^\s*impl ::micropb::Message(?:Encode|Decode)\b",
    re.M,
)


def fail(msg: str) -> None:
    print(f"source_gates: {msg}", file=sys.stderr)


def package_name(manifest: Path) -> str:
    text = manifest.read_text(encoding="utf-8")
    match = PACKAGE_NAME_RE.search(text)
    if match is None:
        raise SystemExit(f"source_gates: no package name in {manifest}")
    return match.group(1)


def list_thumb_packages() -> list[str]:
    manifests = sorted(ROOT.glob("core/*/Cargo.toml"))
    if not manifests:
        raise SystemExit("source_gates: no core/*/Cargo.toml")
    shared = ROOT / "shells" / "shared" / "Cargo.toml"
    if not shared.is_file():
        raise SystemExit("source_gates: missing shells/shared/Cargo.toml")
    return [package_name(path) for path in [*manifests, shared]]


def rust_files(*roots: Path) -> list[Path]:
    files: list[Path] = []
    for root in roots:
        if root.is_dir():
            files.extend(sorted(root.rglob("*.rs")))
    return files


def scan_rust(src: str) -> tuple[str, list[tuple[int, str]]]:
    """Return (code_with_comments_stripped, list of (line, comment_text))."""
    n = len(src)
    i = 0
    line = 1
    code: list[str] = []
    comments: list[tuple[int, str]] = []

    def peek(offset: int = 0) -> str:
        j = i + offset
        return src[j] if j < n else ""

    def starts_raw() -> int | None:
        j = i
        if peek() == "b":
            j += 1
        if j < n and src[j] == "r":
            j += 1
            hashes = 0
            while j < n and src[j] == "#":
                hashes += 1
                j += 1
            if j < n and src[j] == '"':
                return hashes
        return None

    def is_lifetime() -> bool:
        if peek() != "'":
            return False
        j = i + 1
        if j >= n:
            return False
        if src[j] == "'":
            return False
        if src[j] == "\\":
            return False
        if src[j].isalpha() or src[j] == "_":
            k = j + 1
            while k < n and (src[k].isalnum() or src[k] == "_"):
                k += 1
            if k < n and src[k] == "'" and k == j + 1:
                return False
            return True
        return False

    while i < n:
        ch = src[i]
        raw_hashes = starts_raw()
        if raw_hashes is not None:
            if peek() == "b":
                i += 1
            i += 1
            i += raw_hashes
            i += 1
            closer = '"' + ("#" * raw_hashes)
            end = src.find(closer, i)
            if end < 0:
                code.append(" " * (n - i))
                break
            span = src[i:end]
            code.append(re.sub(r"[^\n]", " ", span))
            line += span.count("\n")
            i = end + len(closer)
            continue
        if ch in "b" and peek(1) == '"':
            i += 1
            ch = src[i]
        if ch == '"':
            i += 1
            while i < n:
                if src[i] == "\n":
                    code.append("\n")
                    line += 1
                    i += 1
                    continue
                if src[i] == "\\":
                    i += 2
                    continue
                if src[i] == '"':
                    i += 1
                    break
                i += 1
            continue
        if ch == "'" and not is_lifetime():
            i += 1
            while i < n:
                if src[i] == "\\":
                    i += 2
                    continue
                if src[i] == "'":
                    i += 1
                    break
                if src[i] == "\n":
                    break
                i += 1
            continue
        if ch == "/" and peek(1) == "/":
            start_line = line
            end = src.find("\n", i)
            if end < 0:
                comments.append((start_line, src[i:]))
                break
            comments.append((start_line, src[i:end]))
            code.append("\n")
            line += 1
            i = end + 1
            continue
        if ch == "/" and peek(1) == "*":
            start_line = line
            i += 2
            depth = 1
            body = ["/*"]
            while i < n and depth:
                if src[i] == "/" and peek(1) == "*":
                    body.append("/*")
                    depth += 1
                    i += 2
                    continue
                if src[i] == "*" and peek(1) == "/":
                    body.append("*/")
                    depth -= 1
                    i += 2
                    continue
                if src[i] == "\n":
                    body.append("\n")
                    code.append("\n")
                    line += 1
                else:
                    body.append(src[i])
                i += 1
            comments.append((start_line, "".join(body)))
            continue
        if ch == "\n":
            code.append("\n")
            line += 1
        else:
            code.append(ch)
        i += 1
    return "".join(code), comments


def check_async(files: list[Path]) -> int:
    errors = 0
    for path in files:
        rel = path.relative_to(ROOT)
        text = path.read_text(encoding="utf-8")
        code, _ = scan_rust(text)
        for match in ASYNC_RE.finditer(code):
            line = code.count("\n", 0, match.start()) + 1
            fail(f"{rel}:{line}: async is forbidden in core/")
            errors += 1
    return errors


def check_crate_expect(files: list[Path]) -> int:
    errors = 0
    for path in files:
        rel = path.relative_to(ROOT)
        for lineno, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            if CRATE_EXPECT_RE.search(line):
                fail(f"{rel}:{lineno}: crate-level #![expect( is forbidden")
                errors += 1
    return errors


def check_todo_comments(files: list[Path]) -> int:
    errors = 0
    for path in files:
        rel = path.relative_to(ROOT)
        text = path.read_text(encoding="utf-8")
        _, comments = scan_rust(text)
        for start_line, comment in comments:
            for offset, line in enumerate(comment.splitlines()):
                match = TODO_RE.search(line)
                if match:
                    fail(
                        f"{rel}:{start_line + offset}: "
                        f"{match.group(1)} comments are forbidden"
                    )
                    errors += 1
    return errors


def is_normal_dep(dep: dict) -> bool:
    return dep.get("kind") in (None, "normal")


def check_dag() -> int:
    meta = json.loads(
        subprocess.check_output(
            [
                "cargo",
                "metadata",
                "--format-version",
                "1",
                "--no-deps",
                "--locked",
                "--manifest-path",
                str(ROOT / "Cargo.toml"),
            ],
            cwd=ROOT,
            text=True,
        )
    )
    root = Path(meta["workspace_root"]).resolve()
    workspace_ids = set(meta["workspace_members"])
    by_name: dict[str, dict] = {}
    core_pkgs: list[dict] = []
    for pkg in meta["packages"]:
        if pkg["id"] not in workspace_ids:
            continue
        by_name[pkg["name"]] = pkg
        rel = Path(pkg["manifest_path"]).resolve().relative_to(root)
        if rel.parts[:1] == ("core",):
            core_pkgs.append(pkg)

    if not core_pkgs:
        fail("no workspace packages under core/")
        return 1

    errors = 0
    for pkg in core_pkgs:
        name = pkg["name"]
        manifest_dir = Path(pkg["manifest_path"]).resolve().parent
        workspace_deps: list[str] = []
        for dep in pkg["dependencies"]:
            if not is_normal_dep(dep):
                continue
            dep_name = dep["name"]
            raw_path = dep.get("path")
            if raw_path:
                resolved = Path(raw_path)
                if not resolved.is_absolute():
                    resolved = (manifest_dir / raw_path).resolve()
                try:
                    rel = resolved.relative_to(root)
                except ValueError:
                    fail(f"{name}: path dep {dep_name} escapes the workspace ({resolved})")
                    errors += 1
                    continue
                if rel.parts[:1] == ("shells",):
                    fail(f"{name}: core crate must not depend on shells/* ({dep_name})")
                    errors += 1
                    continue
                if rel.parts[:1] != ("core",):
                    fail(f"{name}: path dep {dep_name} is not under core/ ({rel})")
                    errors += 1
                    continue
                workspace_deps.append(dep_name)
                continue
            if dep_name in by_name:
                other = Path(by_name[dep_name]["manifest_path"]).resolve().relative_to(root)
                if other.parts[:1] == ("shells",):
                    fail(f"{name}: core crate must not depend on shells/* ({dep_name})")
                    errors += 1
                    continue
                if other.parts[:1] == ("core",):
                    workspace_deps.append(dep_name)
                    continue
                fail(f"{name}: workspace dep {dep_name} is outside core/ ({other})")
                errors += 1
                continue
            if dep_name not in THIRD_PARTY_ALLOWLIST:
                fail(
                    f"{name}: third-party dep {dep_name} is not in the no_std allowlist "
                    f"({sorted(THIRD_PARTY_ALLOWLIST)})"
                )
                errors += 1

        if name == "mesh-router":
            banned = {"mesh-data", "mesh-crypto"} & set(workspace_deps)
            if banned:
                fail(f"mesh-router must never depend on {sorted(banned)} (no plaintext)")
                errors += 1
        if name == "mesh-wire" and workspace_deps:
            fail(f"{name} must have no workspace deps, found {workspace_deps}")
            errors += 1
        if name == "mesh-data":
            extra = set(workspace_deps) - {"mesh-pb"}
            if extra:
                fail(f"mesh-data may depend only on mesh-pb, found {sorted(extra)}")
                errors += 1
        if name == "mesh-pb" and workspace_deps:
            fail(f"{name} must have no workspace deps, found {workspace_deps}")
            errors += 1
    return errors


def git_ls_files(*patterns: str) -> list[str]:
    cmd = ["git", "ls-files", "-z", "--"]
    cmd.extend(patterns)
    raw = subprocess.check_output(cmd, cwd=ROOT)
    if not raw:
        return []
    return [p.decode() for p in raw.split(b"\0") if p]


TRANSPORT_FILES = (
    ROOT / "shells" / "rak4631" / "src" / "net.rs",
    ROOT / "shells" / "rak4631" / "src" / "usb.rs",
)
TRANSPORT_FORBIDDEN = (
    (re.compile(r"\bset_tx_armed\b"), "set_tx_armed"),
    (re.compile(r"\bTX_ARMED\b"), "TX_ARMED"),
    (re.compile(r"\blora::tx_armed\b"), "lora::tx_armed"),
    (re.compile(r"\bclient::SEND\b"), "client::SEND"),
    (re.compile(r"\bTextOut\b"), "TextOut"),
    (re.compile(r"SCB::sys_reset"), "SCB::sys_reset"),
    (re.compile(r"\bhandle_lora_tx\b"), "handle_lora_tx"),
    (re.compile(r"\bparse_http\b"), "parse_http"),
    (re.compile(r"\bHttpKind\b"), "HttpKind"),
    (re.compile(r"HTTP/1\.0"), "HTTP/1.0"),
    (re.compile(r"accept\(80\)"), "accept(80)"),
)


def check_transport_agnostic_control() -> int:
    errors = 0
    for path in TRANSPORT_FILES:
        if not path.is_file():
            fail(f"missing transport module {path.relative_to(ROOT)}")
            errors += 1
            continue
        rel = path.relative_to(ROOT)
        text = path.read_text(encoding="utf-8")
        code, _ = scan_rust(text)
        for lineno, line in enumerate(code.splitlines(), 1):
            for regex, name in TRANSPORT_FORBIDDEN:
                if regex.search(line):
                    fail(
                        f"{rel}:{lineno}: {name} is device control; "
                        "transports must call mesh_shell_shared::control"
                    )
                    errors += 1
        if "mesh_shell_shared::control" not in text and "control::" not in text:
            fail(f"{rel}: transport must use mesh_shell_shared::control")
            errors += 1
    return errors


def check_proto_isolation() -> int:
    errors = 0
    for rel in git_ls_files("*.proto"):
        if not rel.startswith("third_party/meshtastic-protobufs/"):
            fail(f"{rel}: .proto files must live only in third_party/meshtastic-protobufs")
            errors += 1
    for rel in git_ls_files("*.rs"):
        if rel.startswith("third_party/"):
            continue
        path = ROOT / rel
        if not path.is_file():
            continue
        text = path.read_text(encoding="utf-8")
        if GENERATED_MICROPB_IMPL_RE.search(text):
            fail(f"{rel}: generated micropb output must not be committed")
            errors += 1
        if 'include!(concat!(env!("OUT_DIR")' in text and rel != "core/pb/src/lib.rs":
            fail(f"{rel}: micropb include! must live only in core/pb/src/lib.rs")
            errors += 1
    return errors


STOCK_PARITY = ROOT / "stock-parity.toml"
SCENARIO_REQUIRED = ("name", "stock_version", "stock_file", "stock_line", "kind")
DIVERGENCE_REQUIRED = (
    "name",
    "baseline",
    "baseline_file",
    "baseline_line",
    "develop_file",
    "develop_line",
    "rationale",
)


def toml_tables(text: str, header: str) -> list[dict[str, str]]:
    tables: list[dict[str, str]] = []
    current: dict[str, str] | None = None
    in_multiline = False
    ml_key = ""
    ml_val: list[str] = []
    for raw in text.splitlines():
        line = raw.strip()
        if in_multiline:
            if line.endswith('"""') or line == '"""':
                ml_val.append(line[: -3] if line.endswith('"""') else line)
                if current is not None:
                    current[ml_key] = "\n".join(ml_val).strip()
                in_multiline = False
                continue
            ml_val.append(line)
            continue
        if line == header:
            current = {}
            tables.append(current)
            continue
        if current is None or not line or line.startswith("#"):
            continue
        if "=" not in line:
            continue
        key, _, rest = line.partition("=")
        key = key.strip()
        rest = rest.strip()
        if rest.startswith('"""'):
            rest = rest[3:]
            if rest.endswith('"""') and len(rest) >= 3:
                current[key] = rest[:-3].strip()
            else:
                in_multiline = True
                ml_key = key
                ml_val = [rest] if rest else []
            continue
        current[key] = rest.strip().strip('"')
    return tables


def check_stock_parity() -> int:
    if not STOCK_PARITY.is_file():
        fail("missing stock-parity.toml")
        return 1
    text = STOCK_PARITY.read_text(encoding="utf-8")
    errors = 0
    if 'baseline = "2.7.26"' not in text:
        fail("stock-parity.toml must pin baseline = \"2.7.26\"")
        errors += 1
    scenarios = toml_tables(text, "[[scenarios]]")
    if not scenarios:
        fail("stock-parity.toml needs [[scenarios]]")
        errors += 1
    kinds = {s.get("kind") for s in scenarios}
    if "router-timing" not in kinds or "relay-rules" not in kinds:
        fail("stock-parity.toml needs router-timing and relay-rules scenarios")
        errors += 1
    for i, table in enumerate(scenarios):
        missing = [k for k in SCENARIO_REQUIRED if not table.get(k)]
        if missing:
            fail(f"stock-parity.toml scenario {i}: missing {missing}")
            errors += 1
    for i, table in enumerate(toml_tables(text, "[[divergences]]")):
        missing = [k for k in DIVERGENCE_REQUIRED if not table.get(k)]
        if missing:
            fail(f"stock-parity.toml divergence {i}: missing {missing}")
            errors += 1
        if table.get("baseline") != "2.7.26":
            fail(f"stock-parity.toml divergence {i}: baseline must be 2.7.26")
            errors += 1
    return errors


RAK_POLICY_ALLOWLIST: frozenset[str] = frozenset()
RAK_POLICY_PATTERNS = (
    (re.compile(r"\bcad_then_tx\b"), "cad_then_tx"),
    (re.compile(r"\bfor round in 0\.\."), "cad_retry_loop"),
    (re.compile(r"\bChannelBusy\b"), "ChannelBusy"),
    (re.compile(r"\btx_after\b"), "tx_after"),
    (re.compile(r"\bCLIENT_RELAY_OFFSET"), "CLIENT_RELAY_OFFSET"),
    (re.compile(r"\bcw_from_snr\b"), "cw_from_snr"),
    (re.compile(r"\bslot_time_ms\b"), "slot_time_ms"),
)


def check_rak_policy_allowlist() -> int:
    """Shrink-only: remaining protocol policy in shells/rak4631/src. Empty after CAD/TX moved to core."""
    src = ROOT / "shells" / "rak4631" / "src"
    if not src.is_dir():
        fail("missing shells/rak4631/src")
        return 1
    hits: set[str] = set()
    errors = 0
    for path in sorted(src.glob("*.rs")):
        rel = path.relative_to(ROOT).as_posix()
        code, _ = scan_rust(path.read_text(encoding="utf-8"))
        for lineno, line in enumerate(code.splitlines(), 1):
            for regex, name in RAK_POLICY_PATTERNS:
                if regex.search(line):
                    key = f"{rel}:{name}"
                    hits.add(key)
                    if key not in RAK_POLICY_ALLOWLIST:
                        fail(f"{rel}:{lineno}: {name} is mesh policy; move to core/ or allowlist")
                        errors += 1
    unused = sorted(RAK_POLICY_ALLOWLIST - hits)
    if unused:
        fail(f"rak policy allowlist must shrink; unused {unused}")
        errors += 1
    return errors


def main(argv: list[str]) -> int:
    if argv[1:] == ["--list-thumb-packages"]:
        for name in list_thumb_packages():
            print(name)
        return 0

    errors = 0
    errors += check_dag()
    errors += check_async(rust_files(ROOT / "core"))
    errors += check_crate_expect(rust_files(ROOT / "core", ROOT / "shells"))
    errors += check_todo_comments(rust_files(ROOT / "core", ROOT / "shells"))
    errors += check_proto_isolation()
    errors += check_transport_agnostic_control()
    errors += check_stock_parity()
    errors += check_rak_policy_allowlist()
    if errors:
        fail(f"{errors} violation(s)")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
