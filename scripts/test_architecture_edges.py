"""Witnesses for the crate boundary gate, including edges that only appear under features or tests."""
import unittest

from check_architecture import ROOT, edge_error, product_edge


class ArchitectureEdges(unittest.TestCase):
    def test_forbidden_edges(self):
        for source, target, kind in [
            ("harness", "runtime", "normal"),
            ("tools", "memory", "dev"),
            ("protocol", "config", "build"),
            ("exec-hybrid", "exec-workflow", "normal"),
            ("personal-ops", "deep-research", "normal"),
            ("reconciliation-agent", "assistant", "dev"),
        ]:
            with self.subTest(source=source, target=target, kind=kind):
                self.assertIsNotNone(edge_error(source, target, kind))

    def test_product_code_imports(self):
        web = ROOT / "products/web/src/main.ts"
        self.assertIsNotNone(product_edge(web, ROOT / "products/browser-worker/src/index.ts"))
        self.assertIsNone(product_edge(web, ROOT / "core/protocol/typescript/index.ts"))
        self.assertIsNone(product_edge(ROOT / "products/agent-server/gateway/main.go",
                                       ROOT / "products/agent-server/cloudkit/store.go"))

    def test_allowed_edges(self):
        for source, target, kind in [("harness", "context", "normal"), ("loop", "memory", "dev")]:
            self.assertIsNone(edge_error(source, target, kind))


if __name__ == "__main__":
    unittest.main()
