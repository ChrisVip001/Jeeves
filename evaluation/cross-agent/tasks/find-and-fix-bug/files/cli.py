import sys
from stats import mean, median


def main(argv):
    if len(argv) != 3 or argv[1] != "stats":
        print("usage: cli.py stats FILE")
        return 2
    values = [float(line) for line in open(argv[2]) if line.strip()]
    print(f"mean={mean(values):g} median={median(values):g}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
