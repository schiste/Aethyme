import re


def audit(files):
    modules = {}
    for path, data in files.items():
        match = re.fullmatch(r"aethyme-enhance/src/(\w+)\.rs", path)
        if match:
            source = data.split(b"#[cfg(test)]\nmod tests", 1)[0]
            modules[match[1]] = set(re.findall(r"\bcrate::(\w+)::", source.decode()))
    import graphlib
    try:
        tuple(graphlib.TopologicalSorter(modules).static_order())
    except graphlib.CycleError as cycle:
        yield "aethyme-enhance/src: circular imports " + " -> ".join(cycle.args[1])


def self_test():
    if not list(audit({"aethyme-enhance/src/a.rs": b"use crate::b::B;",
                       "aethyme-enhance/src/b.rs": b"use crate::a::A;"})):
        raise SystemExit("Circular enhance imports were accepted")
