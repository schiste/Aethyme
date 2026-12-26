"""Flag unreferenced module constants in the internal evaluation runner."""

import ast
from pathlib import Path


def unused_constants(sources):
    declarations = []
    references = set()
    for path, source in sources.items():
        tree = ast.parse(source, filename=str(path))
        if path.is_relative_to("src/aethyme_eval/runner"):
            for stmt in tree.body:
                if isinstance(stmt, ast.Assign):
                    targets = stmt.targets
                elif isinstance(stmt, ast.AnnAssign) and stmt.value is not None:
                    targets = [stmt.target]
                else:
                    continue
                for target in targets:
                    if isinstance(target, ast.Name) and target.id.isupper():
                        declarations.append((path, target.lineno, target.id))

        # Prefer false negatives to deleting an import, re-export or dynamic lookup.
        for node in ast.walk(tree):
            if isinstance(node, ast.Name) and isinstance(node.ctx, ast.Load):
                references.add(node.id)
            elif isinstance(node, ast.Attribute) and isinstance(node.ctx, ast.Load):
                references.add(node.attr)
            elif isinstance(node, ast.ImportFrom):
                references.update(alias.name for alias in node.names)
            elif isinstance(node, ast.Constant) and isinstance(node.value, str):
                references.add(node.value)
    return sorted(f"{path.as_posix()}:{line}: {name}" for path, line, name in declarations
                  if name not in references)


def test_constant_detection():
    sources = {
        Path("src/aethyme_eval/runner/model.py"): "OLD: int = 0\nKEEP = 1\nEXPORTED = 2\nDYNAMIC = 3\n",
        Path("tests/runner/fixture.py"): "FIXTURE = 1",
        Path("client.py"): "from .runner.model import EXPORTED as alias\n"
                           "print(model.KEEP, getattr(model, 'DYNAMIC'))",
    }
    assert unused_constants(sources) == ["src/aethyme_eval/runner/model.py:1: OLD"]


def test_runner_constants_have_references():
    root = Path(__file__).resolve().parents[1]
    sources = {path.relative_to(root): path.read_bytes()
               for folder in ("src", "tests") for path in (root / folder).rglob("*.py")}
    unused = unused_constants(sources)
    assert not unused, "Unused runner constants:\n" + "\n".join(unused)
