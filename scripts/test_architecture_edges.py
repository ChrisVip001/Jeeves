"""Witnesses for the crate boundary gate, including edges that only appear under features or tests."""
import unittest

from check_architecture import edge_error, violations


class ArchitectureEdges(unittest.TestCase):
    def test_local_bindings(self):
        self.assertIsNone(edge_error("agent-cli", "agent-personal", "dev"))
        self.assertIsNone(edge_error("agent-local", "agent-digital", "normal"))
        for kind in ("normal", "dev", "build"):
            for dst in ("agent-kernel", "agent-context"):
                for dep in ("agent-digital", "agent-local", "agent-general", "agent-runtime"):
                    self.assertIsNotNone(edge_error(dst, dep, kind))
            self.assertIsNotNone(edge_error("agent-kernel", "agent-context", kind))
            self.assertIsNotNone(edge_error("agent-runtime", "agent-general", kind))

    def test_products_need_runtime_and_must_not_own_entry_points(self):
        for product in ("agent-general", "agent-personal", "agent-robot"):
            deps = {"agent-protocol", "agent-runtime", "agent-kernel"}
            self.assertFalse(violations(product, deps, False, ""))
            self.assertTrue(violations(product, deps - {"agent-runtime"}, False, ""))
            self.assertTrue(violations(product, deps, True, ""))
            for fragment in ("Agent::new(", "Simulator::open(", "impl Environment for Simulator"):
                self.assertTrue(violations(product, deps, False, fragment))
            for target in ("agent-models", "agent-digital", "agent-physical", "agent-personal", "agent-local"):
                self.assertIsNotNone(edge_error(product, target, "normal"))
        self.assertTrue(violations("agent-runtime", {"agent-protocol"}, False, ""))
        self.assertTrue(violations("agent-kernel", {"reqwest"}, False, ""))
        self.assertIsNotNone(edge_error("agent-cli", "agent-personal", "normal"))
        for dep in ("agent-device", "agent-physical"):
            self.assertIsNone(edge_error("agent-local", dep, "dev"))
            for kind in ("normal", "build"):
                self.assertIsNotNone(edge_error("agent-local", dep, kind))

if __name__ == "__main__":
    unittest.main()
