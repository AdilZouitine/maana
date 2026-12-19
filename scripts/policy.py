"""CI thresholds. Only reviewed, inert entry points can be unregistered."""
from pathlib import Path
from statistics import median

LIMITS = {"core": 100, "privacy": 100, "sync": 100, "parser": 98, "infra": 90}
EMPTY = {
    "crates/mana-core/src/lib.rs": "//! Domain and consumer-defined ports.",
    "crates/mana-cli/src/main.rs": "fn main() {}",
    "crates/mana-server/src/main.rs": "fn main() {}",
}


def registry(root, targets):
    sources = {str(p.relative_to(root)) for p in (root / "crates").rglob("*.rs")
               if "src" in p.relative_to(root).parts and
               p.read_text().strip() != EMPTY.get(str(p.relative_to(root)))}
    if sources != targets.keys():
        raise ValueError(f"unregistered or stale sources: {sources ^ targets.keys()}")
    domains = {}
    for path, target in targets.items():
        domain = target["domain"]
        if domain not in LIMITS or (path.startswith("crates/mana-core/") and domain != "core"):
            raise ValueError(f"invalid domain for {path}")
        for key in ("test", "contract", "fixture", "benchmark"):
            file = (root / target.get(key, "")).resolve()
            if not file.is_relative_to(root.resolve()) or not file.is_file() or not file.stat().st_size:
                raise ValueError(f"{path}: missing {key}")
        domains[path] = domain
    return domains


def lcov(data):
    hits = {}
    for row in data.splitlines():
        if row.startswith("SF:"):
            path = Path(row[3:])
            name = str(path.relative_to(Path.cwd()) if path.is_absolute() else path)
        elif row.startswith("DA:"):
            line, count, *_ = row[3:].split(",")
            key = name, int(line)
            hits[key] = hits.get(key, False) or int(count) > 0
    return hits


def threshold(rows, percent, name):
    if rows and sum(rows) * 100 < len(rows) * percent:
        raise ValueError(f"{name} below {percent}% ({sum(rows)}/{len(rows)})")


def coverage(hits, domains, new):
    global_hits = []
    for path, domain in domains.items():
        values = {key: value for key, value in hits.items() if key[0] == path}
        if not values:
            raise ValueError(f"no coverage for {path}")
        threshold([v for k, v in values.items() if k in new], 100, "new lines")
        threshold(list(values.values()), LIMITS[domain], path)
        global_hits.extend(values.values())
    threshold(global_hits, 95, "global coverage")


def mutations(rows, domains, diff):
    valid, critical = [], []
    for path, status in rows:
        if status == "Unviable":
            print("uncompilable", path)
            continue
        if status not in {"CaughtMutant", "MissedMutant"}:
            raise ValueError(f"rerun required: {status}")
        killed = status == "CaughtMutant"
        valid.append(killed)
        if LIMITS[domains[path]] == 100:
            if diff and not killed:
                raise ValueError(f"critical survivor in {path}")
            critical.append(killed)
    threshold(valid, 90, "mutation score")
    threshold(critical, 95, "critical mutation score")


def performance(kind, history, sample):
    warn, block = {"cpu": (102, 105), "rss": (105, 110), "wall": (105, 110)}[kind]
    if len(history) < 20:
        return "informative"
    baseline = median(history)
    if sample * 100 >= baseline * block:
        return "block"
    return "warn" if sample * 100 >= baseline * warn else "pass"
