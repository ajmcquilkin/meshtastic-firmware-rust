#!/usr/bin/env python3
"""Hard source gates for core/ and shells/. Invoked by scripts/verify.sh."""

from __future__ import annotations

import json
import re
import subprocess
import sys
from collections.abc import Callable
from dataclasses import dataclass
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
EXTERN_ALLOC_RE = re.compile(r"\bextern\s+crate\s+alloc\b")
CRATE_EXPECT_RE = re.compile(r"#!\[expect\(")
SPDX_LINE = "// SPDX-License-Identifier: MIT OR Apache-2.0"
PACKAGE_NAME_RE = re.compile(r"^name\s*=\s*\"([^\"]+)\"", re.M)
GENERATED_MICROPB_IMPL_RE = re.compile(
    r"^\s*impl ::micropb::Message(?:Encode|Decode)\b",
    re.M,
)
HAS_SET_RE = re.compile(r"_has\s*\.\s*set_[A-Za-z_][A-Za-z0-9_]*\s*\(")
HAS_HELPER = Path("core") / "pb" / "src" / "has.rs"


def fail(msg: str) -> None:
    print(f"source_gates: {msg}", file=sys.stderr)


@dataclass(frozen=True)
class Gate:
    """One source_gates check, registered for the AGENTS.md rule table."""

    id: str
    rule: str
    run: Callable[[], int]
    check: str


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
    prefixes = tuple(
        root.resolve().relative_to(ROOT).as_posix().rstrip("/") + "/"
        for root in roots
        if root.is_dir()
    )
    files: list[Path] = []
    for rel in git_ls_files("*.rs"):
        if rel.startswith(prefixes):
            files.append(ROOT / rel)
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


def check_extern_alloc(files: list[Path]) -> int:
    errors = 0
    for path in files:
        rel = path.relative_to(ROOT)
        text = path.read_text(encoding="utf-8")
        code, _ = scan_rust(text)
        for match in EXTERN_ALLOC_RE.finditer(code):
            line = code.count("\n", 0, match.start()) + 1
            fail(f"{rel}:{line}: extern crate alloc is forbidden in core/")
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


def check_spdx(files: list[Path]) -> int:
    errors = 0
    for path in files:
        rel = path.relative_to(ROOT)
        text = path.read_text(encoding="utf-8")
        first = text.splitlines()[0] if text else ""
        if first != SPDX_LINE:
            fail(f"{rel}:1: first line must be {SPDX_LINE}")
            errors += 1
    return errors


def is_normal_dep(dep: dict) -> bool:
    return dep.get("kind") in (None, "normal")


def cargo_metadata() -> dict:
    return json.loads(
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


def core_crate_graph() -> dict[str, list[str]]:
    """Map each core/* package to its sorted workspace core path-dep names."""
    meta = cargo_metadata()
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
        raise SystemExit("source_gates: no workspace packages under core/")
    graph: dict[str, list[str]] = {}
    for pkg in core_pkgs:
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
                    continue
                if rel.parts[:1] == ("core",):
                    workspace_deps.append(dep_name)
                continue
            if dep_name in by_name:
                other = Path(by_name[dep_name]["manifest_path"]).resolve().relative_to(root)
                if other.parts[:1] == ("core",):
                    workspace_deps.append(dep_name)
        graph[pkg["name"]] = sorted(set(workspace_deps))
    return graph


# Intended core DAG, then shells/: wire/pb (leaves), crypto/data/router,
# modules, node. Exact workspace path-deps; extra or missing edges fail CI.
CORE_ALLOWED_WORKSPACE_DEPS: dict[str, frozenset[str]] = {
    "mesh-wire": frozenset(),
    "mesh-pb": frozenset(),
    "mesh-crypto": frozenset({"mesh-wire"}),
    "mesh-data": frozenset({"mesh-pb"}),
    "mesh-router": frozenset({"mesh-wire"}),
    "mesh-modules": frozenset({"mesh-data", "mesh-router", "mesh-wire"}),
    "mesh-node": frozenset(
        {"mesh-crypto", "mesh-data", "mesh-modules", "mesh-router", "mesh-wire"}
    ),
}


def check_dag() -> int:
    meta = cargo_metadata()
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
    found = {pkg["name"] for pkg in core_pkgs}
    extra_allow = sorted(set(CORE_ALLOWED_WORKSPACE_DEPS) - found)
    missing_allow = sorted(found - set(CORE_ALLOWED_WORKSPACE_DEPS))
    if extra_allow:
        fail(
            "CORE_ALLOWED_WORKSPACE_DEPS names crates not under core/: "
            + ", ".join(extra_allow)
        )
        errors += 1
    if missing_allow:
        fail(
            "core crate missing from CORE_ALLOWED_WORKSPACE_DEPS: "
            + ", ".join(missing_allow)
        )
        errors += 1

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

        allowed = CORE_ALLOWED_WORKSPACE_DEPS.get(name)
        if allowed is None:
            continue
        have = set(workspace_deps)
        extra = sorted(have - allowed)
        missing = sorted(allowed - have)
        if extra:
            fail(
                f"{name}: workspace dep {extra} is not in the allowed DAG "
                f"{sorted(allowed)}"
            )
            errors += 1
        if missing:
            fail(f"{name}: missing required workspace dep {missing}")
            errors += 1
    return errors


def git_ls_files(*patterns: str) -> list[str]:
    cmd = ["git", "ls-files", "-z", "--"]
    cmd.extend(patterns)
    raw = subprocess.check_output(cmd, cwd=ROOT)
    if not raw:
        return []
    return [p.decode() for p in raw.split(b"\0") if p]


AGENT_DOC_RELATIVE = (
    "AGENTS.md",
    "REVIEW.md",
    "README.md",
)
FENCE_RE = re.compile(r"^ {0,3}(`{3,}|~{3,})")
INLINE_TICK_RE = re.compile(r"`([^`]+)`")
PATH_SUFFIX_RE = re.compile(r"\.(rs|md|mdc|py|sh|toml|yml|yaml|lock|proto)$")
MESH_CRATE_RE = re.compile(r"^mesh-[a-z0-9-]+$")
EMBASSY_CRATE_RE = re.compile(r"^embassy-[a-z0-9-]+$")
MACRO_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*!$")
GENERIC_RE = re.compile(r"^([A-Za-z_][A-Za-z0-9_]*)<([^>]+)>$")
DOTTED_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*(\.[A-Za-z_][A-Za-z0-9_]*)+$")
SNAKE_RE = re.compile(r"^[a-z][a-z0-9]*(_[a-z0-9]+)+$")
SCREAMING_SNAKE_RE = re.compile(r"^[A-Z][A-Z0-9]*(_[A-Z0-9]+)+$")
PASCAL_RE = re.compile(r"^[A-Z][A-Za-z0-9]*[a-z][A-Za-z0-9]*$")
ALLCAPS_RE = re.compile(r"^[A-Z]{2,}$")
PLACEHOLDER_RE = re.compile(r"\{[^}]*\}")
FORBIDDEN_COMMENT_TOKENS = frozenset({"TODO", "FIXME", "HACK", "XXX"})
# Tokens that classify as path/crate/ident but are intentional external or
# generated names. Each value is the reviewable reason it is not in-tree.
REFERENCED_NAME_ALLOWLIST: dict[str, str] = {
    "CreateAgent": "Cursor Cloud API, not in this repo",
    "ManagePullRequest": "Cursor tool, not in this repo",
    "get_ci_status": "ManagePullRequest action, not in this repo",
    "model_options": "CreateAgent parameter, not in this repo",
    "subagent_type": "CreateAgent parameter, not in this repo",
    "poteto-mode/SKILL.md": "pstack plugin path, not in this repo",
    "target/interop-udp-capture.hex": "interop.sh capture output, not committed",
    "/tmp/mesh-verify-$RUN_ID/": "ephemeral local evidence directory",
}


def agent_doc_files() -> list[Path]:
    files = [ROOT / rel for rel in AGENT_DOC_RELATIVE]
    rules = ROOT / ".cursor" / "rules"
    if rules.is_dir():
        files.extend(sorted(rules.glob("*.mdc")))
    skills = ROOT / ".cursor" / "skills"
    if skills.is_dir():
        files.extend(sorted(skills.rglob("SKILL.md")))
    return [path for path in files if path.is_file()]


def strip_frontmatter(text: str) -> str:
    if not text.startswith("---"):
        return text
    end = text.find("\n---", 3)
    if end < 0:
        return text
    prefix = text[: end + 4]
    return ("\n" * prefix.count("\n")) + text[end + 4 :]


def extract_backticks(text: str) -> list[tuple[int, str]]:
    tokens: list[tuple[int, str]] = []
    in_fence: tuple[str, int] | None = None
    for lineno, line in enumerate(text.splitlines(), 1):
        fence = FENCE_RE.match(line)
        if fence is not None:
            mark = fence.group(1)[0]
            n = len(fence.group(1))
            if in_fence is None:
                in_fence = (mark, n)
            elif in_fence[0] == mark and n >= in_fence[1]:
                in_fence = None
            continue
        if in_fence is not None:
            continue
        for match in INLINE_TICK_RE.finditer(line):
            tokens.append((lineno, match.group(1)))
    return tokens


def glob_to_regex(pattern: str) -> re.Pattern[str]:
    i = 0
    out: list[str] = ["^"]
    n = len(pattern)
    while i < n:
        if pattern.startswith("**/", i):
            out.append("(?:.+/)?")
            i += 3
            continue
        if pattern.startswith("**", i):
            out.append(".*")
            i += 2
            continue
        ch = pattern[i]
        if ch == "*":
            out.append("[^/]*")
        elif ch == "?":
            out.append("[^/]")
        else:
            out.append(re.escape(ch))
        i += 1
    out.append("$")
    return re.compile("".join(out))


def tracked_files_and_dirs() -> tuple[set[str], set[str]]:
    files = set(git_ls_files())
    dirs: set[str] = set()
    for rel in files:
        parts = rel.split("/")
        for i in range(1, len(parts)):
            dirs.add("/".join(parts[:i]))
    return files, dirs


def looks_like_path(token: str) -> bool:
    if "->" in token or " " in token or ":" in token:
        return False
    if token.startswith(("http://", "https://", "#")):
        return False
    if re.fullmatch(r"/+", token):
        return False
    if re.fullmatch(r"/[A-Za-z][A-Za-z0-9_-]*", token):
        return False
    if re.fullmatch(r"\.[A-Za-z0-9]+", token):
        return False
    raw = token.removeprefix("./").split("#", 1)[0]
    if not raw:
        return False
    if "/" in raw or "?" in raw:
        return True
    if "*" in raw:
        return False
    return PATH_SUFFIX_RE.search(raw) is not None


def looks_like_crate(token: str) -> bool:
    return (
        token in THIRD_PARTY_ALLOWLIST
        or MESH_CRATE_RE.fullmatch(token) is not None
        or EMBASSY_CRATE_RE.fullmatch(token) is not None
    )


def looks_like_ident(token: str) -> bool:
    if " " in token or "=" in token or token.startswith(("-", "0x", "::")):
        return False
    if "clippy::" in token:
        return False
    stripped = PLACEHOLDER_RE.sub("", token)
    if MACRO_RE.fullmatch(stripped):
        return True
    if GENERIC_RE.fullmatch(stripped):
        return True
    if DOTTED_RE.fullmatch(stripped):
        return True
    if SNAKE_RE.fullmatch(stripped):
        return True
    if SCREAMING_SNAKE_RE.fullmatch(stripped):
        return True
    if PASCAL_RE.fullmatch(stripped):
        return True
    if ALLCAPS_RE.fullmatch(stripped) and stripped not in FORBIDDEN_COMMENT_TOKENS:
        return True
    return False


def classify_token(token: str, files: set[str], dirs: set[str]) -> str | None:
    raw = token.removeprefix("./").split("#", 1)[0].rstrip("/")
    if looks_like_path(token) or raw in files or raw in dirs:
        return "path"
    if looks_like_crate(token):
        return "crate"
    if looks_like_ident(token):
        return "ident"
    return None


def path_exists(token: str, files: set[str], dirs: set[str]) -> bool:
    raw = token.removeprefix("./").split("#", 1)[0]
    trailing_dir = raw.endswith("/")
    raw = raw.rstrip("/")
    if not raw:
        return False
    if "*" in raw or "?" in raw:
        rx = glob_to_regex(raw)
        return any(rx.match(f) for f in files) or any(rx.match(d) for d in dirs)
    if raw in files or raw in dirs:
        return True
    if trailing_dir:
        return any(f.startswith(raw + "/") for f in files)
    if "/" not in raw:
        suffix = "/" + raw
        return any(f == raw or f.endswith(suffix) for f in files)
    return False


def cargo_package_names() -> set[str]:
    names: set[str] = set()
    manifests = (ROOT / "Cargo.toml", ROOT / "shells" / "rak4631" / "Cargo.toml")
    for manifest in manifests:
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
                    str(manifest),
                ],
                cwd=ROOT,
                text=True,
            )
        )
        workspace_ids = set(meta["workspace_members"])
        for pkg in meta["packages"]:
            if pkg["id"] not in workspace_ids:
                continue
            names.add(pkg["name"])
            for dep in pkg["dependencies"]:
                names.add(dep["name"])
    return names


def ident_haystack() -> str:
    chunks: list[str] = []
    for root_name in ("core", "shells", "scripts"):
        root = ROOT / root_name
        if not root.is_dir():
            continue
        for path in root.rglob("*"):
            if not path.is_file() or "target" in path.parts:
                continue
            try:
                chunks.append(path.read_text(encoding="utf-8"))
            except UnicodeDecodeError:
                continue
    return "\n".join(chunks)


def ident_needles(token: str) -> list[str]:
    stripped = PLACEHOLDER_RE.sub("", token)
    needles = [stripped]
    if stripped.endswith("!"):
        needles.append(stripped[:-1])
    generic = GENERIC_RE.fullmatch(stripped)
    if generic is not None:
        needles.append(generic.group(1))
        needles.append(generic.group(2))
    if "." in stripped:
        needles.append(stripped.rsplit(".", 1)[-1])
    seen: set[str] = set()
    out: list[str] = []
    for needle in needles:
        if needle and needle not in seen:
            seen.add(needle)
            out.append(needle)
    return out


def ident_in_haystack(needle: str, haystack: str) -> bool:
    pattern = re.escape(needle)
    if needle[0].isalnum() or needle[0] == "_":
        pattern = r"\b" + pattern
    if needle[-1].isalnum() or needle[-1] == "_":
        pattern = pattern + r"\b"
    return re.search(pattern, haystack) is not None


def ident_exists(token: str, haystack: str) -> bool:
    return any(ident_in_haystack(needle, haystack) for needle in ident_needles(token))


def check_referenced_names() -> int:
    errors = selftest_referenced_names()
    files, dirs = tracked_files_and_dirs()
    packages = cargo_package_names()
    haystack = ident_haystack()
    seen_tokens: set[str] = set()
    for path in agent_doc_files():
        rel = path.relative_to(ROOT).as_posix()
        text = strip_frontmatter(path.read_text(encoding="utf-8"))
        for lineno, token in extract_backticks(text):
            seen_tokens.add(token)
            if token in REFERENCED_NAME_ALLOWLIST:
                continue
            kind = classify_token(token, files, dirs)
            if kind is None:
                continue
            if kind == "path":
                if not path_exists(token, files, dirs):
                    fail(f"{rel}:{lineno}: path `{token}` is not in git ls-files")
                    errors += 1
            elif kind == "crate":
                if token not in packages and token not in THIRD_PARTY_ALLOWLIST:
                    fail(
                        f"{rel}:{lineno}: crate `{token}` is not a cargo metadata package"
                    )
                    errors += 1
            elif not ident_exists(token, haystack):
                fail(
                    f"{rel}:{lineno}: identifier `{token}` not found in "
                    "core/, shells/, or scripts/"
                )
                errors += 1
    for token, reason in REFERENCED_NAME_ALLOWLIST.items():
        if not reason.strip():
            fail(f"referenced-name allowlist `{token}` needs a reason")
            errors += 1
        if classify_token(token, files, dirs) is None:
            fail(
                f"referenced-name allowlist `{token}` is not a path, crate, or identifier"
            )
            errors += 1
        if token not in seen_tokens:
            fail(f"referenced-name allowlist `{token}` is unused")
            errors += 1
    return errors


def selftest_referenced_names() -> int:
    errors = 0

    def eq(got: object, want: object, label: str) -> None:
        nonlocal errors
        if got != want:
            fail(f"selftest: {label}: got {got!r} want {want!r}")
            errors += 1

    fenced = "pre `keep`\n```rust\n`skip`\n```\npost `also`\n"
    eq(extract_backticks(fenced), [(1, "keep"), (5, "also")], "extract-fences")
    files = {
        "scripts/verify.sh",
        "core/node/Cargo.toml",
        "LICENSE-MIT",
        "shells/sim/src/radio.rs",
    }
    dirs = {"core", "core/node", "scripts", "shells", "shells/rak4631", "shells/sim", "shells/sim/src"}
    eq(classify_token("scripts/verify.sh", files, dirs), "path", "class-path")
    eq(classify_token("core/*", files, dirs), "path", "class-glob")
    eq(classify_token("LICENSE-MIT", files, dirs), "path", "class-tracked")
    eq(classify_token("mesh-wire", files, dirs), "crate", "class-crate")
    eq(classify_token("aes", files, dirs), "crate", "class-aes")
    eq(classify_token("embassy-boot-nrf", files, dirs), "crate", "class-embassy")
    eq(classify_token("Radio", files, dirs), "ident", "class-pascal")
    eq(classify_token("check_dag", files, dirs), "ident", "class-snake")
    eq(classify_token("AdminMessage.set_owner", files, dirs), "ident", "class-dotted")
    eq(classify_token("panic!", files, dirs), "ident", "class-macro")
    eq(classify_token("--locked", files, dirs), None, "ignore-flag")
    eq(classify_token("0xC4", files, dirs), None, "ignore-hex")
    eq(classify_token("async fn", files, dirs), None, "ignore-prose")
    eq(classify_token("watch-pr", files, dirs), None, "ignore-kebab-tool")
    eq(classify_token("core-dag", files, dirs), None, "ignore-check-id")
    eq(classify_token("wire->[]", files, dirs), None, "ignore-dag")
    eq(classify_token(".proto", files, dirs), None, "ignore-ext")
    eq(classify_token("/deslop", files, dirs), None, "ignore-slash-cmd")
    eq(classify_token("//", files, dirs), None, "ignore-line-comment")
    eq(classify_token("///", files, dirs), None, "ignore-doc-comment")
    eq(classify_token("meshtastic/meshtasticd:beta", files, dirs), None, "ignore-docker")
    eq(classify_token("_has.set_*", files, dirs), None, "ignore-method-glob")
    eq(path_exists("core/*", files, dirs), True, "glob-core")
    eq(path_exists("core/*/Cargo.toml", files, dirs), True, "glob-manifest")
    eq(path_exists("radio.rs", files, dirs), True, "basename")
    eq(path_exists("missing.rs", files, dirs), False, "missing-path")
    eq(ident_needles("meshrs.v1.Hello{version}"), ["meshrs.v1.Hello", "Hello"], "needles")
    eq(ident_exists("set_owner", "fn set_owner(&mut self)"), True, "ident-hit")
    eq(ident_exists("MissingType", "fn set_owner(&mut self)"), False, "ident-miss")
    eq(
        any(rx.search("listen on 4404") for rx, name in REMOVED_SURFACES if name == "4404"),
        True,
        "removed-doc-4404",
    )
    return errors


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
    (re.compile(r"\bto_command_bytes\b"), "to_command_bytes"),
    (re.compile(r"\bhandle_meshrs\b"), "handle_meshrs"),
    (re.compile(r"\bFrameDecoder\b"), "FrameDecoder"),
    (re.compile(r"\bStreamScan\b"), "StreamScan"),
    (re.compile(r"\bpersist::save\b"), "persist::save"),
    (re.compile(r"\bapply_ota\b"), "apply_ota"),
    (re.compile(r"\bMOTA_MAGIC\b"), "MOTA_MAGIC"),
    (re.compile(r"\bencode_stock_packet\b"), "encode_stock_packet"),
    (re.compile(r"\bencode_phone_outcome\b"), "encode_phone_outcome"),
)

REMOVED_SURFACE_ROOTS = (ROOT / "shells" / "rak4631",)
REMOVED_SURFACES = (
    (re.compile(r"\b4404\b"), "4404"),
    (re.compile(r"\bparse_http\b"), "parse_http"),
    (re.compile(r"\bHttpKind\b"), "HttpKind"),
    (re.compile(r"HTTP/1\.0"), "HTTP/1.0"),
    (re.compile(r"accept\(80\)"), "accept(80)"),
    (re.compile(r"rak4631-up"), "rak4631-up"),
    (re.compile(r"\bSendText\b"), "SendText"),
    (re.compile(r"\bqueue_text\b"), "queue_text"),
)

MESHTASTIC_PROTO_PREFIX = "third_party/meshtastic-protobufs/"
MESHR_PROTO_PREFIX = "proto/meshrs/"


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
        if "crate::stream" not in text and "stream::serve" not in text:
            fail(f"{rel}: transport must call crate::stream")
            errors += 1
    return errors


def check_removed_surfaces() -> int:
    errors = 0
    files: list[Path] = []
    for root in REMOVED_SURFACE_ROOTS:
        files.extend(rust_files(root))
    for path in files:
        rel = path.relative_to(ROOT)
        text = path.read_text(encoding="utf-8")
        code, _ = scan_rust(text)
        for lineno, line in enumerate(code.splitlines(), 1):
            for regex, name in REMOVED_SURFACES:
                if regex.search(line):
                    fail(f"{rel}:{lineno}: {name} is not a current surface")
                    errors += 1
    for path in agent_doc_files():
        rel = path.relative_to(ROOT)
        text = path.read_text(encoding="utf-8")
        for lineno, line in enumerate(text.splitlines(), 1):
            for regex, name in REMOVED_SURFACES:
                if regex.search(line):
                    fail(f"{rel}:{lineno}: {name} is not a current surface")
                    errors += 1
    return errors


def check_micropb_has() -> int:
    errors = 0
    helper = ROOT / HAS_HELPER
    if not helper.is_file():
        fail(f"missing {HAS_HELPER.as_posix()} (micropb _has helpers)")
        errors += 1
    for path in rust_files(ROOT / "core", ROOT / "shells"):
        rel = path.relative_to(ROOT)
        if rel == HAS_HELPER:
            continue
        text = path.read_text(encoding="utf-8")
        code, _ = scan_rust(text)
        for match in HAS_SET_RE.finditer(code):
            line = code.count("\n", 0, match.start()) + 1
            fail(
                f"{rel.as_posix()}:{line}: raw _has.set_* is forbidden; "
                f"use mesh_pb::has ({HAS_HELPER.as_posix()})"
            )
            errors += 1
    return errors


def check_proto_isolation() -> int:
    errors = 0
    for rel in git_ls_files("*.proto"):
        if rel.startswith(MESHTASTIC_PROTO_PREFIX):
            continue
        if rel.startswith(MESHR_PROTO_PREFIX):
            continue
        fail(
            f"{rel}: .proto files must live in {MESHTASTIC_PROTO_PREFIX} "
            f"(GPL Meshtastic) or {MESHR_PROTO_PREFIX} (MIT meshrs.v1)"
        )
        errors += 1
    meshr_root = ROOT / "proto" / "meshrs"
    if meshr_root.is_dir():
        for path in sorted(meshr_root.rglob("*.proto")):
            text = path.read_text(encoding="utf-8")
            rel = path.relative_to(ROOT).as_posix()
            if "SPDX-License-Identifier: MIT OR Apache-2.0" not in text:
                fail(f"{rel}: meshrs proto must be SPDX MIT OR Apache-2.0")
                errors += 1
            if "package meshrs.v1" not in text:
                fail(f"{rel}: meshrs proto must use package meshrs.v1")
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


GATES: tuple[Gate, ...] = (
    Gate(
        "core-dag",
        "`core/*` depends only on other `core/*` plus `aes` / `cipher` / `ctr` / `zeroize` / `heapless` / `micropb`; never `shells/*`. Allowed DAG is exact: `wire`/`pb` have no workspace deps; `crypto`/`router` -> `wire`; `data` -> `pb`; `modules` -> `data`/`router`/`wire`; `node` -> `crypto`/`data`/`modules`/`router`/`wire`; then `shells/`",
        check_dag,
        "check_dag",
    ),
    Gate(
        "core-async",
        "Zero `async fn` / `async` blocks in `core/`",
        lambda: check_async(rust_files(ROOT / "core")),
        "check_async",
    ),
    Gate(
        "core-alloc",
        "No `extern crate alloc` in `core/`",
        lambda: check_extern_alloc(rust_files(ROOT / "core")),
        "check_extern_alloc",
    ),
    Gate(
        "crate-expect",
        "No crate-level `#![expect(` in `core/` or `shells/`",
        lambda: check_crate_expect(rust_files(ROOT / "core", ROOT / "shells")),
        "check_crate_expect",
    ),
    Gate(
        "todo-comments",
        "No `TODO` / `FIXME` / `HACK` / `XXX` comments in `core/` or `shells/` `.rs`",
        lambda: check_todo_comments(rust_files(ROOT / "core", ROOT / "shells")),
        "check_todo_comments",
    ),
    Gate(
        "spdx-first-line",
        "Every `core/` / `shells/` `.rs` starts with `// SPDX-License-Identifier: MIT OR Apache-2.0`",
        lambda: check_spdx(rust_files(ROOT / "core", ROOT / "shells")),
        "check_spdx",
    ),
    Gate(
        "proto-isolation",
        "GPL Meshtastic `.proto` files exist only in `third_party/meshtastic-protobufs`; project-owned MIT `meshrs.v1` protos live only in `proto/meshrs/`; generated micropb is never committed",
        check_proto_isolation,
        "check_proto_isolation",
    ),
    Gate(
        "transport-control",
        "Device control/config/commands are transport-agnostic; USB CDC and TCP `:4403` are thin adapters. Do not put command/config logic in `net.rs` / `usb.rs`",
        check_transport_agnostic_control,
        "check_transport_agnostic_control",
    ),
    Gate(
        "removed-surfaces",
        "Removed-surface tokens must not return in `shells/rak4631` Rust or agent-facing docs (`AGENTS.md`, `REVIEW.md`, `README.md`, `.cursor/rules/*.mdc`, `.cursor/skills/**/SKILL.md`)",
        check_removed_surfaces,
        "check_removed_surfaces",
    ),
    Gate(
        "micropb-has",
        "Raw micropb `_has.set_*` is forbidden outside `core/pb/src/has.rs`",
        check_micropb_has,
        "check_micropb_has",
    ),
    Gate(
        "stock-parity",
        "Stock timing/relay parity is pinned to Meshtastic 2.7.26 in `stock-parity.toml`; develop/2.8 only as named divergences",
        check_stock_parity,
        "check_stock_parity",
    ),
    Gate(
        "rak-policy-allowlist",
        "Remaining protocol policy in `shells/rak4631` is a shrink-only allowlist",
        check_rak_policy_allowlist,
        "check_rak_policy_allowlist",
    ),
    Gate(
        "referenced-names",
        "Backticked paths, crates, and Rust identifiers in `AGENTS.md`, `REVIEW.md`, `README.md`, `.cursor/rules/*.mdc`, and `.cursor/skills/**/SKILL.md` must exist",
        check_referenced_names,
        "check_referenced_names",
    ),
)


def main(argv: list[str]) -> int:
    if argv[1:] == ["--list-thumb-packages"]:
        for name in list_thumb_packages():
            print(name)
        return 0
    if argv[1:] == ["--selftest"]:
        errors = selftest_referenced_names()
        if errors:
            fail(f"{errors} selftest violation(s)")
            return 1
        return 0

    errors = 0
    for gate in GATES:
        errors += gate.run()
    if errors:
        fail(f"{errors} violation(s)")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
