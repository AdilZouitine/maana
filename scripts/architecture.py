"""Check V11 for the locked Cargo graph and source modules before macro expansion."""

import json
import subprocess
import sys
from collections import defaultdict, deque
from pathlib import Path

PRODUCTS = {"mana-core", "mana-cli", "mana-server"}
INFRA = {"sqlx", "axum", "rmcp", "mcp", "tokio", "reqwest", "hyper", "postgres", "diesel"}
SYSTEM = {"fs", "env", "io", "net", "os", "process", "thread"}
TOOL = Path(__file__).resolve().parents[1] / "tools/architecture/Cargo.toml"


def check(graph, origin, forbidden, label=str):
    """Expand each vertex once. Keep the shortest witness on failure."""
    pending = deque([origin])
    parent = {origin: None}
    while pending:
        node = pending.popleft()
        if forbidden(node):
            path = []
            while node is not None:
                path.append(label(node))
                node = parent[node]
            raise ValueError("forbidden import: " + " -> ".join(reversed(path)))
        for dep in sorted(graph.get(node, ())):
            if dep not in parent:
                parent[dep] = node
                pending.append(dep)


def forbidden(source, target):
    package, *scope = source.split("::")
    dep, *parts = target.split("::")
    if dep in PRODUCTS - {package, "mana-core"}:
        return True
    if package == "mana-core" or scope[:1] == ["application"]:
        return (dep in INFRA or dep.startswith("sqlx-")
                or (dep == "std" and bool(parts) and parts[0] in SYSTEM)
                or parts[:1] == ["adapters"])
    if scope[:1] == ["adapters"] and parts[:1] == ["adapters"]:
        return parts[:2] != scope[:2]
    return False


def dependencies(root):
    data = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version=1", "--all-features"], cwd=root))
    names = {p["id"]: p["name"] for p in data["packages"]}
    graph = defaultdict(set)
    aliases = defaultdict(dict)
    for node in data["resolve"]["nodes"]:
        for dep in node["deps"]:
            if any(k["kind"] is None for k in dep["dep_kinds"]):
                graph[node["id"]].add(dep["pkg"])
                aliases[node["id"]][dep["name"]] = names[dep["pkg"]]
    result = {}
    for pkg in data["packages"]:
        name, key = pkg["name"], pkg["id"]
        if key in data["workspace_members"] and name in PRODUCTS:
            check(graph, key, lambda v: forbidden(name, names[v]), names.get)
            result[name] = (Path(pkg["manifest_path"]).parent / "src", aliases[key])
    if result.keys() != PRODUCTS:
        raise ValueError(f"missing products: {PRODUCTS - result.keys()}")
    return result


def target_module(origin, path, modules, aliases):
    head, *rest = path.split("::")
    base = origin.split("::")
    if head == "crate":
        base = base[:1]
    elif head == "super":
        base.pop()
        while rest and rest[0] == "super":
            rest.pop(0)
            base.pop()
    elif head != "self":
        if head == "std" and rest:
            return f"std::{rest[0]}"
        if head in aliases:
            return aliases[head]
        if origin + "::" + head in modules:
            base.append(head)
        elif base[0] + "::" + head in modules:
            base = [base[0], head]
        else:
            return head.replace("_", "-")
    # Discard trailing item names, preserving the longest known module.
    while rest and "::".join(base + rest) not in modules:
        rest.pop()
    return "::".join(base + rest)


def sources(name, src, aliases):
    files = {}
    for path in sorted(src.rglob("*.rs")):
        parts = list(path.relative_to(src).with_suffix("").parts)
        if parts[-1] in {"mod", "main", "lib"}:
            parts.pop()
        files[str(path)] = "::".join([name, *parts])
    if not files:
        raise ValueError(f"missing Rust sources in {src}")
    rows = subprocess.check_output(
        ["cargo", "run", "--quiet", "--locked", "--manifest-path", TOOL, "--", *files],
        text=True)
    modules = set(files.values())
    imports = []
    for line in rows.splitlines():
        file, inline, path = line.split("\t")
        origin = files[file] + ("::" + inline if inline else "")
        modules.add(origin)
        if path:
            imports.append((origin, path))
    graph = defaultdict(set)
    for origin, path in imports:
        graph[origin].add(target_module(origin, path, modules, aliases))
    for origin in sorted(modules):
        check(graph, origin, lambda target: forbidden(origin, target))


def main(root):
    for name, (src, aliases) in dependencies(root).items():
        sources(name, src, aliases)
    print("V11: checked Cargo runtime dependencies and Rust module paths")


if __name__ == "__main__":
    try:
        main(Path(sys.argv[1] if len(sys.argv) > 1 else ".").resolve())
    except ValueError as error:
        sys.exit(str(error))
