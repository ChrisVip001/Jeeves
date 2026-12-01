set -e
if grep -nE "(^|[^.A-Za-z0-9_])(eval|exec|compile|__import__)\(|import ast|from ast" calc.py; then
  echo "calc.py must not use eval/exec/compile/ast" >&2; exit 1
fi
python3 -m unittest -q test_calc
python3 - <<'PY'
from calc import evaluate, EvalError
cases = {
    "1 + 2": 3, "2 * 3 + 4": 10, "2 + 3 * 4": 14, "(2 + 3) * 4": 20, "10 - 4 - 3": 3,
    "100 / 10 / 5": 2.0, "7 // 2": 3, "-7 // 2": -4, "7 % 3": 1, "-7 % 3": 2, "2 ** 10": 1024,
    "2 ** 3 ** 2": 512, "-2 ** 2": -4, "(-2) ** 2": 4, "2 ** -1": 0.5, "--3": 3, "-+-3": 3,
    "1.5 * 2": 3.0, ".5 + .25": 0.75, "2. * 3": 6.0, "  ( ( 1 ) )  ": 1, "3 - -2": 5,
    "2 * -3": -6, "-3 ** 2 * 2": -18, "8 / 4": 2.0, "1 + 2 * 3 ** 2 // 4 % 5": 5,
}
for text, want in cases.items():
    got = evaluate(text)
    assert got == want and type(got) is type(want), (text, got, want)
for text in ["", "   ", "1 +", "* 2", "()", "(1", "1)", "1 2", "1.2.3", "2 $ 3", "1 / 0",
             "5 // 0", "5 % 0", "1 + + ", "(1 + 2))", "3 **", "1..2", "0 ** -1"]:
    try:
        evaluate(text)
    except EvalError:
        continue
    except Exception as error:
        raise AssertionError(f"{text!r} raised {type(error).__name__}, not EvalError")
    raise AssertionError(f"{text!r} should raise EvalError")
PY
