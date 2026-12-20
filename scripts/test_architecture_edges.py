"""Witnesses for the crate boundary gate, including edges that only appear under features or tests."""
import unittest

from check_architecture import edge_error, violations


class ArchitectureEdges(unittest.TestCase):
    def test_engine_is_independent(self):
        for kind in ("normal", "dev", "build"):
            for engine in ("jeeves-kernel", "jeeves-models", "jeeves-runtime"):
                for product in ("jeeves", "jeeves-cli", "jeeves-digital", "jeeves-physical"):
                    self.assertIsNotNone(edge_error(engine, product, kind))
            self.assertIsNotNone(edge_error("jeeves-kernel", "jeeves-runtime", kind))
            self.assertIsNotNone(edge_error("jeeves-runtime", "jeeves-models", kind))

    def test_product_owns_assembly_but_clients_stay_thin(self):
        self.assertIsNone(edge_error("jeeves", "jeeves-physical", "normal"))
        self.assertIsNone(edge_error("jeeves", "jeeves-models", "normal"))
        self.assertIsNone(edge_error("jeeves-cli", "jeeves", "normal"))
        self.assertIsNotNone(edge_error("jeeves-cli", "jeeves-physical", "normal"))
        self.assertIsNotNone(edge_error("jeeves-cli", "jeeves-models", "normal"))
        self.assertIsNotNone(edge_error("jeeves", "jeeves-cli", "normal"))
        self.assertIsNone(edge_error("jeeves-physical", "jeeves-runtime", "normal"))
        self.assertIsNotNone(edge_error("jeeves-physical", "jeeves-models", "normal"))

    def test_required_bindings_and_kernel_deps(self):
        self.assertTrue(violations("jeeves", {"jeeves-runtime"}, False, ""))
        self.assertTrue(violations("jeeves-runtime", set(), False, ""))
        self.assertTrue(violations("jeeves-kernel", {"reqwest"}, False, ""))
        self.assertFalse(violations("jeeves-kernel", {"serde_json"}, False, ""))
        self.assertTrue(violations("jeeves-runtime", {"jeeves-kernel"}, False, "jeeves_physical::x"))


if __name__ == "__main__":
    unittest.main()
