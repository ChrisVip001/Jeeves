# Mini Expression Language

Implement `evaluate(program: str) -> int` in `expr.py` using pure Python.
Do not use `eval`, `exec`, `compile`, `__import__`, or the `ast` module.
Passing a non-`str` program raises `ValueError`.

## Lexing and statements

- Whitespace separates tokens; `#` starts a comment that runs to the end of the line.
- Statements are separated by newlines or semicolons; blank statements are ignored.
- An empty program (or only comments/separators) raises `ValueError`.
- Each statement is either:
  - an assignment: `name = expr` (name is `[A-Za-z_][A-Za-z0-9_]*`), or
  - a bare expression: `expr`.
- Assignments may reassign variables. A statement's value is the expression value
  (for assignments, the assigned value). `evaluate` returns the value of the last
  statement.
- Integer literals are sequences of decimal digits (leading zeros allowed).
- Reading an unassigned identifier raises `ValueError`. Invalid tokens, malformed
  syntax, and extra trailing tokens raise `ValueError`.

## Operators and precedence (lowest to highest)

1. Ternary `cond ? a : b` (right-associative, lazy; truthy iff `cond != 0`).
2. `or` (left-associative, short-circuit; yields `1` or `0`).
3. `and` (left-associative, short-circuit; yields `1` or `0`).
4. Comparisons `== != < <= > >=` (left-associative; yield `1` or `0`).
5. Additive `+ -` (left-associative).
6. Multiplicative `* / %` (left-associative; `/` and `%` use floor-division
   semantics like Python for negative values; division/modulo by zero raises
   `ValueError`).
7. Unary `-`, `+`, `!` (right-associative; `!` is logical not yielding `1`/`0`).
8. Primary: integer literal, identifier, or `( expr )`.

All values are Python integers; booleans are represented as `1`/`0`.
Short-circuiting must avoid evaluating skipped operands (e.g. `0 and (1 / 0)` is `0`).
Syntax/type errors raise `ValueError`.

## Examples

- `x = 2 + 3 * 4; y = (x - 2) / 5; y ? x : 0` -> `14`
- `10 - 2 - 3` -> `5`
- `0 ? (1 / 0) : 7` -> `7`

Do not modify `tests/test_expr.py`. Run the tests and reply with only EVAL-OK.
