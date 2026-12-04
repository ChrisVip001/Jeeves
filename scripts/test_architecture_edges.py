"""Witnesses for the crate boundary gate, including edges that only appear under features or tests."""
import unittest

from check_architecture import edge_error


class ArchitectureEdges(unittest.TestCase):
    def test_forbidden_edges(self):
        for source, target, kind in [
            ("harness", "runtime", "normal"),
            ("tools", "memory", "dev"),
            ("protocol", "config", "build"),
            ("exec-hybrid", "exec-workflow", "normal"),
            ("personal-ops", "research-pack", "normal"),
            ("reconciliation-agent", "assistant", "dev"),
        ]:
            with self.subTest(source=source, target=target, kind=kind):
                self.assertIsNotNone(edge_error(source, target, kind))

    def test_allowed_edges(self):
        for source, target, kind in [("harness", "context", "normal"), ("loop", "memory", "dev")]:
            self.assertIsNone(edge_error(source, target, kind))


if __name__ == "__main__":
    unittest.main()
