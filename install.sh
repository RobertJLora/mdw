#!/bin/sh
# Build mdw and copy the one executable into PREFIX/bin (default ~/.local/bin).
set -eu
usage="Usage: ./install.sh [--prefix DIR] [--uninstall]"
prefix=${PREFIX:-"$HOME/.local"}
mode=install
while [ "$#" -gt 0 ]; do
  case "$1" in
    --prefix) [ "$#" -gt 1 ] || { echo "$usage" >&2; exit 2; }; prefix=$2; shift 2 ;;
    --prefix=*) prefix=${1#--prefix=}; shift ;;
    --uninstall) mode=uninstall; shift ;;
    -h|--help) echo "$usage"; exit 0 ;;
    *) echo "Unknown option $1. $usage" >&2; exit 2 ;;
  esac
done
case "$prefix" in /*) ;; *) echo "Use an absolute prefix" >&2; exit 2 ;; esac
src=$(cd "$(dirname "$0")" && pwd)
target="$prefix/bin/mdw"

# Never replace or remove some other program that happens to be called mdw.
if [ -e "$target" ] || [ -L "$target" ]; then
  if [ -L "$target" ] || [ ! -f "$target" ] || ! grep -q "mdw    Live Markdown reader\|^# mdw: a live" "$target"; then
    echo "Left $target alone because it doesn't look like this mdw" >&2
    exit 1
  fi
fi

if [ "$mode" = uninstall ]; then
  [ -e "$target" ] || { echo "Nothing to remove at $target"; exit 0; }
  rm -f "$target"
  echo "Removed $target"
  exit 0
fi

mkdir -p "$prefix/bin"
stage=$(mktemp -d "$prefix/bin/.mdw.XXXXXX")
trap 'rm -rf "$stage"' EXIT
(cd "$src" && cargo install --path . --locked --no-track --root "$stage")
mv -f "$stage/bin/mdw" "$target"
echo "Installed $target"
case ":$PATH:" in
  *":$prefix/bin:"*) ;;
  *) echo "Add $prefix/bin to your PATH to run mdw from anywhere" ;;
esac
