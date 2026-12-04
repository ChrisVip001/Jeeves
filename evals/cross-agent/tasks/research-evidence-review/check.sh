set -eu
here=$(cd "$(dirname "$0")" && pwd)
exec python3 "$here/../../check_research.py" "$here"
