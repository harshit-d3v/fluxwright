"""Every native method a wrapper class calls must exist on the native class it wraps.

Locator.evaluate_all and Locator.frame_locator called native methods that never existed, and
``type: ignore[attr-defined]`` hid them from the type checker. This reads async_api.py and checks
each ``self._impl.<name>`` against the native class the wrapper names in its annotations
(``_impl: _native.X`` or ``__init__(self, impl: _native.X)``), including the methods it inherits
from base classes in the same module.
"""

import ast
from pathlib import Path

import fluxwright
from fluxwright import _native

SOURCE = Path(fluxwright.__file__).with_name("async_api.py")


def _native_class(node: ast.ClassDef) -> str | None:
    """The ``_native.X`` a wrapper class holds in ``self._impl``, from its annotations."""
    for stmt in node.body:
        annotations = []
        if isinstance(stmt, ast.AnnAssign) and isinstance(stmt.target, ast.Name) and stmt.target.id == "_impl":
            annotations.append(stmt.annotation)
        elif isinstance(stmt, ast.FunctionDef) and stmt.name == "__init__":
            annotations += [a.annotation for a in stmt.args.args if a.arg == "impl" and a.annotation is not None]
        for ann in annotations:
            if isinstance(ann, ast.Attribute) and isinstance(ann.value, ast.Name) and ann.value.id == "_native":
                return ann.attr
    return None


def _impl_calls_by_method(node: ast.ClassDef) -> dict[str, set[str]]:
    """For each method defined in the class body, the ``self._impl.<name>`` names it uses."""
    methods = {}
    for stmt in node.body:
        if isinstance(stmt, (ast.FunctionDef, ast.AsyncFunctionDef)):
            methods[stmt.name] = {
                sub.attr
                for sub in ast.walk(stmt)
                if isinstance(sub, ast.Attribute)
                and isinstance(sub.value, ast.Attribute)
                and sub.value.attr == "_impl"
                and isinstance(sub.value.value, ast.Name)
                and sub.value.value.id == "self"
            }
    return methods


def test_wrappers_only_call_native_methods_that_exist() -> None:
    tree = ast.parse(SOURCE.read_text(encoding="utf-8"))
    classes = {n.name: n for n in tree.body if isinstance(n, ast.ClassDef)}
    missing = []
    checked = 0
    for name, node in classes.items():
        native = _native_class(node)
        if native is None:
            continue
        methods = _impl_calls_by_method(node)
        # Methods inherited from in-module bases run with this class's _impl, unless overridden.
        for base in node.bases:
            if isinstance(base, ast.Name) and base.id in classes:
                for method, calls in _impl_calls_by_method(classes[base.id]).items():
                    methods.setdefault(method, calls)
        cls = getattr(_native, native)
        for method, calls in sorted(methods.items()):
            for attr in sorted(calls):
                checked += 1
                if not hasattr(cls, attr):
                    missing.append(f"{name}.{method} calls _native.{native}.{attr}")
    assert checked > 0, "found no wrapper calls to check"
    assert not missing, "wrapper methods call native methods that do not exist:\n" + "\n".join(missing)
