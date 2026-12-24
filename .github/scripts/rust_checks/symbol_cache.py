import re


def audit(files):
    path = "aethyme-engine/src/explore/symbol_index.rs"
    tree = path.removesuffix(".rs") + "/"
    if path in files:
        source = b"".join(data for name, data in files.items() if name == path or name.startswith(tree))
        if b"cached.content_hash ==" not in source or b"encode(&cache, MAX_CACHE_BYTES)" not in source or b".with_limit(limit)" not in source:
            yield f"{path}: cache hits require matching text and writes must check the encoded size"


def self_test():
    if not list(audit({"aethyme-engine/src/explore/symbol_index.rs": b"cached.size == stamp.size"})):
        raise SystemExit("Metadata-only symbol cache accepted")
