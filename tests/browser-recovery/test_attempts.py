"""Sequential acquisition bookkeeping for the Chromium fault harness."""
import json
from pathlib import Path
import tempfile
import unittest

from attempts import audit


class RetryAudit(unittest.TestCase):
    def check_trace(self, steps, launch_retries):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            events = [dict(event="job", job=1), dict(event="acquire", attempt=0)]
            events.extend(dict(event=name) for name in steps)
            events.append(dict(event="end", attempt=0, pid=0, elapsed_ms=1,
                               ok=False, retryable=True))
            trace = [json.dumps(dict(timestamp="0.1s", target="fluxwright_attempt", fields=f))
                     for f in events]
            (root / "trace.log").write_text("\n".join(trace))
            (root / "context.json").write_text('{"control_no_fault":true}')
            record = dict(jobs=1, job_retries=0, launch_retries=launch_retries,
                          browsers_killed=0, failure_rate=1)
            (root / "latest.json").write_text(json.dumps([record]))
            return audit(root)[0]

    def test_reused_slot_dies_before_first_launch(self):
        row = self.check_trace(["setup_retry", "start"], 0)
        self.assertEqual((row["setup_retries"], row["launches"]), (1, 1))

    def test_new_reservation_starts_fresh(self):
        row = self.check_trace(["start", "setup_retry", "start"], 0)
        self.assertEqual(row["setup_retries"], 1)
        row = self.check_trace(["start", "start", "setup_retry", "start", "start"], 2)
        self.assertEqual(row["launch_retries"], 2)

    def test_incorrect_counter_or_excess_retry_is_rejected(self):
        for steps, count in [(["start", "start"], 0), (["setup_retry"], 1),
                             (["setup_retry", "setup_retry"], 0), (["start"] * 3, 2)]:
            with self.subTest(steps=steps), self.assertRaises(AssertionError):
                self.check_trace(steps, count)
