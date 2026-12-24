import re


def audit(files):
    modules = {}
    for path, data in files.items():
        match = re.fullmatch(r"aethyme-enhance/src/(\w+)((?:/\w+)*)\.rs", path)
        # A file split out of a module belongs to it; test files are not layers.
        if match and "/tests" not in match[2]:
            source = data.split(b"#[cfg(test)]\nmod tests", 1)[0].decode()
            uses = set(re.findall(r"\bcrate::(\w+)::", source)) - {match[1]}
            modules.setdefault(match[1], set()).update(uses)
    import graphlib
    try:
        tuple(graphlib.TopologicalSorter(modules).static_order())
    except graphlib.CycleError as cycle:
        yield "aethyme-enhance/src: circular imports " + " -> ".join(cycle.args[1])


def self_test():
    if not list(audit({"aethyme-enhance/src/a.rs": b"use crate::b::B;",
                       "aethyme-enhance/src/b.rs": b"use crate::a::A;"})):
        raise SystemExit("Circular enhance imports were accepted")
    if not list(audit({"aethyme-enhance/src/a/child.rs": b"use crate::b::B;",
                       "aethyme-enhance/src/b.rs": b"use crate::a::A;"})):
        raise SystemExit("Circular imports through a child module were accepted")
    if list(audit({"aethyme-enhance/src/a/child.rs": b"pub(in crate::a::child) fn f() {}"})):
        raise SystemExit("A module naming itself was read as a cycle")
