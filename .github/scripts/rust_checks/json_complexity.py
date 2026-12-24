import re


def tree(files, module):
    """The module's file and every file split out of it."""
    return [(p, data) for p, data in sorted(files.items())
            if p == module + ".rs" or p.startswith(module + "/")]


def audit(files):
    for path, data in tree(files, "aethyme-enhance/src/pyjson"):
        if b"object.set(" in data.partition(b"fn parse_object(")[2].partition(b"\n}")[0]:
            yield f"{path}: avoid repeated linear insertion during object parsing"


def self_test():
    if not list(audit({"aethyme-enhance/src/pyjson.rs": b"fn parse_object() { object.set(key, value); }"})):
        raise SystemExit("Quadratic object insertion was accepted")
    if not list(audit({"aethyme-enhance/src/pyjson/parse/containers.rs": b"fn parse_object() { object.set(key, value); }"})):
        raise SystemExit("Quadratic object insertion in a child module was accepted")
