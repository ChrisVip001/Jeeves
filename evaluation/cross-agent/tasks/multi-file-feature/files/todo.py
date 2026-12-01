import argparse
from store import load


def cmd_list(args):
    for item in load(args.file):
        mark = "x" if item["done"] else " "
        print(f"[{mark}] {item['id']}: {item['title']}")


def main(argv=None):
    parser = argparse.ArgumentParser(prog="todo")
    parser.add_argument("--file", default="todos.txt")
    sub = parser.add_subparsers(dest="command", required=True)
    p_list = sub.add_parser("list")
    p_list.set_defaults(func=cmd_list)
    args = parser.parse_args(argv)
    args.func(args)


if __name__ == "__main__":
    main()
