import tempfile
import unittest
from pathlib import Path

from pressure import cpu_scope


class CpuScopeTests(unittest.TestCase):
    def test_quota_and_throttling(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "cpu.max").write_text("400000 100000\n")
            (root / "cpu.stat").write_text("nr_throttled 3\nthrottled_usec 4711\n")
            self.assertEqual(cpu_scope(root), {
                "quota": "400000 100000",
                "counters": {"nr_throttled": 3, "throttled_usec": 4711},
            })

    def test_unavailable_or_malformed_is_nonfatal(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.assertIsNone(cpu_scope(root))
            (root / "cpu.max").write_text("max 100000")
            (root / "cpu.stat").write_text("usage_usec invalid")
            self.assertIsNone(cpu_scope(root))
