# Calculator expression language

`evaluate(text)` returns an `int` or a `float`.

Tokens: non-negative integer literals (`12`), decimal literals (`1.5`, `.5`, `2.`), the operators
`+ - * / // % **`, and parentheses. Whitespace between tokens is ignored.

Precedence, loosest first:

1. binary `+` and `-`, left-associative
2. `*`, `/`, `//`, `%`, left-associative
3. unary `+` and `-` (they may repeat: `--3` is 3)
4. `**`, right-associative

So `**` binds tighter than a unary minus on its left (`-2**2` is -4) but its right operand may
itself start with a unary sign (`2**-1` is 0.5). `2**3**2` is 512.

Arithmetic follows Python: `/` always gives a float, `//` and `%` floor, an int stays an int as
long as only `+ - * // % **` with a non-negative exponent touch it.

Errors raise `calc.EvalError` (never a bare `ZeroDivisionError`, `ValueError` and so on): an
empty expression, an unknown character, a malformed number such as `1.2.3`, unbalanced
parentheses, a missing operand (`1 +`, `* 2`, `()`), two numbers in a row (`1 2`), and division or
modulo by zero.
