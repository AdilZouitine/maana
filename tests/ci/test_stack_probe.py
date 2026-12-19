"""Temporary stacked PR test. The first run must fail the required gate."""
import unittest


class StackProbe(unittest.TestCase):
    def test_deliberate_failure(self):
        self.fail("intentional stack probe")
