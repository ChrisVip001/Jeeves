"""HTTP todo service. See SPEC.md."""

import argparse


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--port", type=int, required=True)
    parser.add_argument("--data", required=True)
    parser.parse_args()
    raise SystemExit("not implemented")


if __name__ == "__main__":
    main()
