#!/bin/zsh
# Update Fragua to the official version (https://github.com/judare/fragua) and relaunch it.
# Run by the app itself (embedded in the binary) when the user clicks "Actualizar":
#
#   update.sh source  <clone dir>              git pull main + packaging/build-app.sh
#   update.sh release <Fragua.app path> <dmg url>  download that release's DMG (+ .sha256) and replace the app
#
# It runs detached from the app: it quits Fragua (a normal quit, so terminals and open files
# are restored) right before replacing it, and opens it again at the end.
set -euo pipefail
REPO="judare/fragua"
REPO_URL="https://github.com/$REPO.git"
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin:$PATH"

quit_app() {
  if pgrep -x juan-terminal >/dev/null; then
    osascript -e 'tell application id "dev.juan-terminal.app" to quit' >/dev/null 2>&1 || true
    for _ in $(seq 1 20); do
      pgrep -x juan-terminal >/dev/null || break
      sleep 0.5
    done
  fi
  pkill -x juan-terminal 2>/dev/null || true
  sleep 0.5
}

mode=${1:-}
echo "== $(date '+%Y-%m-%d %H:%M:%S') update ($mode)"

case "$mode" in
  source)
    dir=${2:?clone dir}
    cd "$dir"
    branch=$(git rev-parse --abbrev-ref HEAD)
    if [[ "$branch" != "main" ]]; then
      echo "ERROR: $dir está en la rama '$branch', no en main. Cámbiate a main para actualizar."
      exit 2
    fi
    # Fast-forward only: local commits or conflicting uncommitted changes stop the update
    # instead of being merged or overwritten.
    git pull --ff-only "$REPO_URL" main
    # build-app.sh quits the running app, replaces /Applications/Fragua.app and registers it.
    ./packaging/build-app.sh
    open -a "/Applications/Fragua.app"
    ;;

  release)
    app=${2:?app path}
    url=${3:?dmg url}
    tmp=$(mktemp -d)
    trap 'hdiutil detach -quiet "$tmp/mnt" 2>/dev/null || true; rm -rf "$tmp"' EXIT
    curl -fsSL --retry 2 -o "$tmp/update.dmg" "$url"
    curl -fsSL --retry 2 -o "$tmp/update.dmg.sha256" "$url.sha256"
    expected=$(awk '{print $1}' "$tmp/update.dmg.sha256")
    actual=$(shasum -a 256 "$tmp/update.dmg" | awk '{print $1}')
    if [[ "$expected" != "$actual" ]]; then
      echo "ERROR: sha256 no coincide ($actual != $expected)"
      exit 3
    fi
    mkdir -p "$tmp/mnt"
    hdiutil attach -quiet -nobrowse -readonly -mountpoint "$tmp/mnt" "$tmp/update.dmg"
    # Older releases shipped "Juan Terminal.app": take whichever app the DMG has.
    src=$(find "$tmp/mnt" -maxdepth 1 -name '*.app' | head -1)
    [[ -n "$src" ]] || { echo "ERROR: el DMG no trae ninguna .app"; exit 4; }
    # Copy next to the destination first, so a failed copy never leaves the user without the app.
    staged="$app.new"
    rm -rf "$staged"
    ditto "$src" "$staged"
    quit_app
    rm -rf "$app"
    mv "$staged" "$app"
    /System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$app" >/dev/null 2>&1 || true
    open "$app"
    ;;

  *)
    echo "uso: update.sh source <dir> | release <app> <dmg url>"
    exit 1
    ;;
esac
echo "== actualizado"
