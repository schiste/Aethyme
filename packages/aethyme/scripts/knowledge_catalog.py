"""Verify the exact public trial selection and its pinned domain shards locally."""
import hashlib
import json
from pathlib import Path
import re
import sys

CATALOG = Path(".aethyme/knowledge")
# The same values as PUBLISH_DOCUMENTS, PUBLISH_BYTES and DELIVERY_BYTES in
# knowledge_service/limits.rs.
DOCUMENTS = 512
SELECTION_BYTES = DELIVERY_BYTES = 512 * 1024


def require(ok, message):
    if not ok:
        raise ValueError(message)


def read(path, limit):
    require(not path.is_absolute() and ".." not in path.parts and path.is_file()
            and not any(p.is_symlink() for p in (path, *path.parents))
            and path.stat().st_size <= limit, f"Unsafe or missing input {path}")
    return path.read_bytes()


def records(domains):
    manifest = json.loads(read(CATALOG / "manifest.json", 1 << 20))
    require(manifest["schema_version"] == 2 and
            set(manifest["shards"]) == set(domains.values()), "Domain inventory mismatch")
    entries = {}
    for domain, digest in manifest["shards"].items():
        require(re.fullmatch("[0-9a-f]{64}", digest), "Invalid shard digest")
        raw = read(CATALOG / (digest + ".jsonl"), 32 << 20)
        require(hashlib.sha256(raw).hexdigest() == digest, "Changed knowledge shard")
        for line in raw.splitlines():
            entry = json.loads(line)
            node = entry["node"]
            key = node["id"]
            home = key if node["kind"] == "domain" else node["home"]
            require(home == domain and key not in entries, "Duplicate or misplaced record")
            entries[key] = entry
    return entries


def verify():
    selection = json.loads(read(CATALOG / "selection.json", SELECTION_BYTES))
    docs = selection["documents"]
    root = selection["domain"]
    children = selection.get("subdomains", [])
    domains = {root: selection["domain_id"]}
    domains.update({child["slug"]: child["id"] for child in children})
    ids = {doc["slug"]: doc["id"] for doc in docs}
    require(0 < len(ids) == len(docs) <= DOCUMENTS and len(domains) == len(children) + 1 <= 17,
            "Missing or duplicate selection")
    entries = records(domains)
    require(set(entries) == set(domains.values()) | set(ids.values()) and
            len(entries) == len(domains) + len(ids), "Selection does not match records")
    for child in [dict(slug=root), *children]:
        governance = entries[domains[child["slug"]]]["governance"]
        parent = None if child["slug"] == root else domains[child.get("parent", root)]
        require(governance.get("parent") == parent and governance["policy"] ==
                {"visibility": "public", "denied": []}, "Unexpected public domain policy")
    files = {}
    moved, changed = [], []
    for doc in docs:
        entry = entries[doc["id"]]
        node, resource = entry["node"], entry["resource"]
        source, edition = node["source"], resource["editions"][0]
        path, first, last = doc["path"], doc["first"], doc["last"]
        require(re.fullmatch(r"[a-zA-Z0-9_/-]+\.md", path) and 1 <= first <= last < first + 80,
                "Invalid excerpt range or path")
        require(node["kind"] == doc.get("kind", "document")
                and node["home"] == domains[doc.get("home", root)]
                and (source["path"], source["start_line"], source["end_line"]) == (path, first, last)
                and (edition["title"], edition["language"]) == (doc["title"], doc["language"])
                and resource["lifecycle"]["visibility"] == "public"
                and (resource["lifecycle"]["editorial"], resource["lifecycle"]["authority"])
                in {("draft", "advisory"), ("approved", "normative")}
                and sorted((link["from"], link["relation"], link["to"]) for link in entry["links"])
                == sorted((doc["id"], relation, ids[name])
                          for relation in ("references", "implements") for name in doc.get(relation, [])),
                f"Unexpected metadata for {doc['slug']}")
        if path not in files:
            text = read(Path(path), 262144).decode().replace("\r\n", "\n")
            files[path] = text.removesuffix("\n").split("\n")
        if "\n".join(files[path][first - 1:last]) == edition["body"]:
            continue
        # Readers follow a passage that moved and withhold one that changed.
        body = edition["body"].split("\n")
        found = any(files[path][i:i + len(body)] == body for i in range(len(files[path])))
        (moved if found else changed).append(f"{path} lines {first}-{last} ({doc['slug']})")
    if (CATALOG / "delivery.json").exists():
        # Readers ignore an unknown record. Here it is a mistake to report.
        rules = json.loads(read(CATALOG / "delivery.json", DELIVERY_BYTES))
        governs = rules.get("governs", {})
        require(rules["schema_version"] == 1
                and set(rules) <= {"schema_version", "people_only", "governs"}
                and set(governs) <= set(ids.values())
                and all(set(scope) <= {"paths", "gates"} for scope in governs.values()),
                "Unknown delivery rule or record")
        declared = [*rules.get("people_only", []),
                    *(path for scope in governs.values() for path in scope.get("paths", []))]
        for path in declared:
            here = Path(path)
            require(not here.is_absolute() and ".." not in here.parts and
                    (here.is_dir() if path.endswith("/") else here.is_file()),
                    f"Delivery rule names a missing path {path}")
        gates = set(re.findall(r'(?m)^name = "([^"]+)"', read(Path(".aethyme/gates.toml"), 1 << 20).decode()))
        require(all(set(scope.get("gates", [])) <= gates for scope in governs.values()),
                "Delivery rule names a missing gate")
    for place in changed:
        print(f"::warning::Changed passage, withheld until the catalogue is refreshed: {place}")
    print(f"Catalogue is consistent. Records {len(ids)}, domains {len(domains)}, "
          f"moved {len(moved)}, changed {len(changed)}.")


if __name__ == "__main__":
    try:
        verify()
    except (OSError, ValueError, TypeError, IndexError, KeyError) as error:
        sys.exit(f"Catalogue check failed. {error}")
