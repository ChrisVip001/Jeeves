import ast
import unittest
from pathlib import Path

from expr import evaluate


class HiddenExpr(unittest.TestCase):
    def test_precedence_edges(self):
        self.assertEqual(evaluate("1 + 2 < 4 == 1"), 1)
        self.assertEqual(evaluate("2 * 3 + 4 * 5"), 26)
        self.assertEqual(evaluate("2 * (3 + 4) * 5"), 70)
        self.assertEqual(evaluate("100 - 20 - 5 - 2"), 73)
        self.assertEqual(evaluate("7 % 3 * 2"), 2)
        self.assertEqual(evaluate("1 or 0 and 0"), 1)
        self.assertEqual(evaluate("0 and 1 or 1"), 1)
        self.assertEqual(evaluate("!0 + !1 + !5"), 1)
        self.assertEqual(evaluate("--5"), 5)
        self.assertEqual(evaluate("+-+3"), -3)
        self.assertEqual(evaluate("007 + 1"), 8)

    def test_short_circuit_and_ternary(self):
        self.assertEqual(evaluate("0 and (1 / 0)"), 0)
        self.assertEqual(evaluate("1 or (1 / 0)"), 1)
        self.assertEqual(evaluate("1 and 2"), 1)
        self.assertEqual(evaluate("0 or 0"), 0)
        self.assertEqual(evaluate("0 ? 1 : 0 ? 2 : 3"), 3)
        self.assertEqual(evaluate("1 ? 2 : (1 / 0)"), 2)
        self.assertEqual(evaluate("0 or 1 ? 5 : 6"), 5)
        self.assertEqual(evaluate("1 ? 0 ? 1 : 2 : 3"), 2)

    def test_statements_comments_semicolons(self):
        prog = "  # comment\n x = 5; # set x\n\n y = x * x ; ;\n y - 1 ;\n"
        self.assertEqual(evaluate(prog), 24)
        self.assertEqual(evaluate("a=1;b=2;a+b;"), 3)
        self.assertEqual(evaluate("x=1;x=2\nx"), 2)

    def test_errors(self):
        bad_programs = [
            "", "   ", "# only a comment", "; ;", "x", "x = 1; y + 2",
            "(1 + 2", "1 + 2)", "1 +", "* 2", "1 2", "1 @ 2", "x =",
            "x = = 2", "1 ? 2", "1 ? 2 :", "1 ? : 3", "1 / 0", "1 % 0",
            "0 ? (1 / 0) : (2 / 0)", "1 and 2 $", "()_", "if 1", "x = 1\nx = \n",
        ]
        for prog in bad_programs:
            with self.assertRaises(ValueError, msg=prog):
                evaluate(prog)

    def test_empty_and_weird_whitespace(self):
        self.assertEqual(evaluate("\t1 +\t2\n"), 3)
        with self.assertRaises(ValueError):
            evaluate(None)  # type: ignore[arg-type]

    def test_no_eval_or_ast(self):
        src = Path("expr.py").read_text(encoding="utf-8")
        tree = ast.parse(src)
        forbidden = {"eval", "exec", "compile", "__import__"}
        for node in ast.walk(tree):
            if isinstance(node, ast.Import):
                for a in node.names:
                    self.assertNotEqual(a.name, "ast")
            if isinstance(node, ast.ImportFrom):
                self.assertNotEqual(node.module, "ast")
            if isinstance(node, ast.Name) and node.id in forbidden and isinstance(node.ctx, ast.Load):
                self.fail(f"forbidden name used: {node.id}")
            if isinstance(node, ast.Attribute) and node.attr in {"eval", "exec", "__import__"}:
                self.fail(f"forbidden attribute used: {node.attr}")


if __name__ == "__main__":
    unittest.main()
