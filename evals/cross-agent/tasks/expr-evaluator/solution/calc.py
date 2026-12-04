import re


class EvalError(Exception):
    """Raised for any invalid expression or arithmetic error."""


TOKEN = re.compile(r"\s*(?:(\d+\.\d*|\.\d+|\d+)|(\*\*|//|[-+*/%()]))")


def tokenize(text):
    out, pos = [], 0
    text = text.rstrip()
    while pos < len(text):
        m = TOKEN.match(text, pos)
        if not m:
            raise EvalError(f"unexpected character at {pos}")
        number, op = m.groups()
        if number is not None:
            if out and out[-1][0] == "num":
                raise EvalError("two numbers in a row")
            out.append(("num", float(number) if "." in number else int(number)))
            nxt = m.end()
            if nxt < len(text) and (text[nxt] == "." or text[nxt].isdigit()):
                raise EvalError("malformed number")
        else:
            out.append(("op", op))
        pos = m.end()
    return out


class Parser:
    def __init__(self, tokens):
        self.tokens, self.i = tokens, 0

    def peek(self):
        return self.tokens[self.i][1] if self.i < len(self.tokens) and self.tokens[self.i][0] == "op" else None

    def take(self):
        if self.i >= len(self.tokens):
            raise EvalError("missing operand")
        tok = self.tokens[self.i]
        self.i += 1
        return tok

    def expr(self):
        value = self.term()
        while self.peek() in ("+", "-"):
            op = self.take()[1]
            right = self.term()
            value = value + right if op == "+" else value - right
        return value

    def term(self):
        value = self.unary()
        while self.peek() in ("*", "/", "//", "%"):
            op = self.take()[1]
            right = self.unary()
            try:
                if op == "*":
                    value = value * right
                elif op == "/":
                    value = value / right
                elif op == "//":
                    value = value // right
                else:
                    value = value % right
            except ZeroDivisionError as error:
                raise EvalError("division by zero") from error
        return value

    def unary(self):
        if self.peek() in ("+", "-"):
            op = self.take()[1]
            value = self.unary()
            return value if op == "+" else -value
        return self.power()

    def power(self):
        base = self.atom()
        if self.peek() == "**":
            self.take()
            exponent = self.unary()
            try:
                return base ** exponent
            except (ZeroDivisionError, OverflowError) as error:
                raise EvalError(str(error)) from error
        return base

    def atom(self):
        kind, value = self.take()
        if kind == "num":
            return value
        if value == "(":
            inner = self.expr()
            if self.peek() != ")":
                raise EvalError("unbalanced parentheses")
            self.take()
            return inner
        raise EvalError(f"unexpected {value!r}")


def evaluate(text):
    tokens = tokenize(text)
    if not tokens:
        raise EvalError("empty expression")
    parser = Parser(tokens)
    value = parser.expr()
    if parser.i != len(tokens):
        raise EvalError("unexpected trailing input")
    if isinstance(value, complex):
        raise EvalError("complex result")
    return value
