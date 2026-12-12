import re


def audit(files):
    parser = "aethyme-enhance/src/pyjson.rs"
    if b"object.set(" in files.get(parser, b"").partition(b"fn parse_object(")[2].partition(b"\n}")[0]:
        yield f"{parser}: avoid repeated linear insertion during object parsing"


def self_test():
    if not list(audit({"aethyme-enhance/src/pyjson.rs": b"fn parse_object() { object.set(key, value); }"})):
        raise SystemExit("Quadratic object insertion was accepted")
