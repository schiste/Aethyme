"""Emit JSONL review candidates from the staged Rust source tree.

Run at the repository root with Python 3.11+ and ast-grep-py==0.40.5.
No source, environment values or file contents are included. Results need
human review. This offline inventory is intentionally separate from CI.
"""

import hashlib
import json
from pathlib import Path
import re
import runpy

from ast_grep_py import SgRoot

patterns = {
    "job": r"\b(?:transition|set_status|set_state|mark_(?:done|failed|started|completed))\b",
    "resources": r"\.spawn\(|thread::spawn\(|\.read_dir\(|\bread_dir\(|\b(?:TcpListener|UnixListener|Child|Interval)\b",
    "async": r"\.await\b",
    "reads": r"\b(?:query_row|query_map|query|prepare_cached|prepare|read_to_string|read_dir|metadata|open)\(",
    "dead": r"#\[allow\((?:unused|dead_code)",
    "boundary": r"\b(?:from_str|from_slice|from_reader|deserialize|from_value|parse_json|var_os|args_os)\b",
    "cast": r"\bas (?:u8|u16|u32|usize|i32|i16|i8)\b",
    "payload": r"(?i:\bSELECT\s+(?:\w+\.)?\*|\b(?:SELECT|RETURNING)\s+[^;]{0,80}\b(?:payload|body|json)\b)",
    "fallback": r"\b(?:read_to_string|from_slice|from_str|query_row|query_map|canonicalize|metadata|read_dir|status|output)\([^;]{1,140}?\)\s*\.(?:ok|unwrap_or_default)\(",
    "race": r"\.(?:exists|is_file|is_dir)\(",
    "write": r"\b(?:write|rename|set_len|create|remove_file|insert|execute|save)\(",
    "retry": r"(?i:backoff|retries|exponential)",
    "cpu": r"(?:Regex(?:Builder)?::new|\.contains\(|\.find\(|\.position\(|\.filter\()",
    "env": r"\benv::(?:var|var_os)\(",
    "redundant": r"\.is_(?:ok|some|err|none|null|empty|object|array)\(",
    "cache": r"\b(?:OnceLock|LazyLock|thread_local!|static\s+[A-Z_]+\s*:)|(?i:cache|memoize)",
}
compiled = {k: re.compile(v) for k, v in patterns.items()}

rxs = {
    "dbloop": r"\.(?:query_row|query_map|query|prepare|prepare_cached|get_session|load_session)\(",
    "io_loop": r"\b(?:read_to_string|read_dir|metadata|spawn|run_git|git_capture|output)\(",
    "regexloop": r"Regex(?:Builder)?::new\(",
    "nested": r"\.(?:find|filter|position)\(",
    "child": r"\.spawn\(",
    "castjson": r"\.as_(?:u64|i64|f64)\(\)[^;\n]{0,80}\bas (?:u32|u16|i32|usize|u8)",
    "newwrite": r"(?:exists|is_file)\(\)[\s\S]*?fs::write\(",
    "unwrap": r"\b(\w+)\.is_(?:ok|some)\(\)[^{}]{0,40}\{[^{}]{0,100}\1\.(?:unwrap|expect)\(",
    "configbool": r"env::var(?:_os)?\([^)]{1,100}\)\s*\.(?:is_some|is_ok)\(",
    "select": r"(?i:\bSELECT\s+(?:\w+\.)?\*)",
    "err": r"Err\(_\)\s*=>\s*\{\s*\}",
    "swallow": r"\b(?:from_str|from_slice|from_reader)\([^;]{1,140}\)\s*\.unwrap_or_default\(",
}
rxs = {k: re.compile(v) for k, v in rxs.items()}


def ident(n):
    v = n.field("name")
    return v.text() if v else "?"


def prod(n):
    while n:
        if n.kind() in (
            "mod_item",
            "function_item",
            "impl_item",
            "struct_item",
            "static_item",
        ):
            if n.kind() == "mod_item" and ident(n) in ("tests", "test"):
                return False
            p = n.prev()
            while p and p.kind() in ("attribute_item", "line_comment", "block_comment"):
                if re.match(r"#\[(cfg\(test\)|test\])", p.text()):
                    return False
                p = p.prev()
        n = n.parent()
    return True


def scan(rel, source):
    def emit(**fields):
        print(json.dumps({"path": rel, **fields}))

    ast = SgRoot(source, "rust").root()
    test = bool(
        re.search(
            r"/(?:[^/]*_)?(?:tests?|test_support|testdata|testsupport)(?:/|\.rs$)", rel
        )
    )
    errors = sorted(
        {node.range().start.line + 1 for node in ast.find_all(kind="ERROR")}
    )
    # The pinned grammar treats a borrowed identifier named raw as a raw
    # pointer expression, and rejects unsafe on extern blocks. Recover only
    # for the inventory. Keep original diagnostics and source coordinates.
    remaining = errors
    if errors:
        normalized = re.sub(r"&raw\b(?!\s+(?:const|mut)\b)", "&tmp", source)
        normalized = re.sub(r'\bunsafe(?= +extern +"\w+" *\{)', "      ", normalized)
        ast = SgRoot(normalized, "rust").root()
        remaining = sorted(
            {node.range().start.line + 1 for node in ast.find_all(kind="ERROR")}
        )
    emit(
        kind="file",
        test=test,
        lines=len(source.splitlines()),
        parse_error_lines=errors,
        unresolved_lines=remaining,
        text_candidates=[
            key for key, rx in {**compiled, **rxs}.items() if rx.search(source)
        ]
        if errors
        else [],
    )
    if test:
        return
    for n in ast.find_all(kind="struct_item"):
        if not prod(n):
            continue
        fields = re.findall(r"(\w+)\s*:\s*bool\b", n.text())
        times = re.findall(r"(\w+(?:_at|_at_ms|_time|_ts|_ms))\s*:\s*Option<", n.text())
        if len(fields) > 1 or len(times) > 1:
            emit(
                kind="struct",
                name=ident(n),
                line=n.range().start.line + 1,
                fields=fields,
                times=times,
            )
    for n in ast.find_all(kind="static_item"):
        if prod(n) and re.search(
            r"(?:Map|Set|Vec|Cache|Deque|Pool|Lock|Cell)", n.text()
        ):
            emit(kind="static", name=ident(n), line=n.range().start.line + 1)
    for n in ast.find_all(kind="function_item"):
        if not prod(n):
            continue
        body = n.field("body")
        if not body:
            continue
        code = body.text()
        hits = {
            k: len(rx.findall(code)) for k, rx in compiled.items() if rx.search(code)
        }
        if re.search(r"\b(?:for|while|loop)\b|\.iter\(", code):
            hits["loops"] = 1
        tokens = re.findall(r"\w+|[^\s\w]", code)
        h = (
            hashlib.sha256(" ".join(tokens).encode()).hexdigest()[:16]
            if len(tokens) >= 60
            else None
        )

        sites = {}
        loops = None
        for key, rx in rxs.items():
            first = rx.search(code)
            if not first:
                continue
            if "loop" in key or key == "nested":
                if loops is None:
                    loops = body.find_all(
                        any=[
                            dict(kind=a)
                            for a in (
                                "loop_expression",
                                "for_expression",
                                "while_expression",
                                "closure_expression",
                            )
                        ]
                    )
                matches = sorted(
                    {
                        loop.range().start.line + 1
                        for loop in loops
                        if rx.search(loop.text())
                    }
                )
                if matches:
                    sites[key] = matches
            else:
                sites[key] = [
                    body.range().start.line + 1 + code.count("\n", 0, m.start())
                    for m in rx.finditer(code)
                ]
        emit(
            kind="fn",
            name=ident(n),
            line=n.range().start.line + 1,
            hits=hits,
            sites=sites,
            body_hash=h,
        )


def main():
    checks = Path(__file__).with_name("check-rust-reachability.py")
    for path, data in runpy.run_path(str(checks))["staged_files"]():
        if path.endswith(".rs") and "/src/" in path:
            scan(path, data.decode())


if __name__ == "__main__":
    main()
