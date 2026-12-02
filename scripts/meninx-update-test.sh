#!/bin/sh
# Scenario test of scripts/meninx-update.sh (docs/self-update.md) without cargo or a real app:
# a scratch repository whose "build" copies a fake app, a `sleep` standing in for the running app.
# Run on Linux / macOS: `sh scripts/meninx-update-test.sh` (scratch files in $TMPDIR or /tmp,
# removed at the end). Prints one line per scenario and exits non-zero on the first failure.
# MU_SH picks the shell that runs the update script (default /bin/sh, as the app does), e.g.
# MU_SH="bash --posix" for macOS' /bin/sh.
#
# Scenarios: update + restart (done), the new app dies (rolledBack, old files back), the build
# fails (failed, old files back), the app closes before the restart (done closed-before-restart),
# a run with an `origin` whose branch is ahead (builds origin's commit).

set -u
here=$(cd "$(dirname "$0")" && pwd)
script="$here/meninx-update.sh"
base=$(mktemp -d "${TMPDIR:-/tmp}/meninx-update-test.XXXXXX")
trap 'rm -rf "$base"' EXIT
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t

fail() {
    echo "FAIL: $1"
    echo "--- update.log"
    cat "$base/data/update.log" 2>/dev/null
    echo "--- status.json"
    cat "$base/data/status.json" 2>/dev/null
    echo
    exit 1
}

# The fake app (`meninx`): confirms a run like `confirm_started` (swapping -> done), then idles.
# A build of a commit with a `bad` file gives an app that exits at once instead.
fake_app='#!/bin/sh
s=$(cat "$MU_STATUS"); case $s in *"\"phase\":\"swapping\""*)
  printf "%s" "$s" | sed "s/\"phase\":\"swapping\"/\"phase\":\"done\"/" >"$MU_STATUS.tmp" && mv "$MU_STATUS.tmp" "$MU_STATUS";; esac
exec sleep 30'

setup() {
    rm -rf "$base/repo" "$base/origin" "$base/t" "$base/t-src" "$base/t-build" "$base/data"
    mkdir -p "$base/repo" "$base/t/release" "$base/data"
    (
        cd "$base/repo" || exit 1
        git init -q -b main .
        printf '[workspace]\n' >Cargo.toml
        printf '%s\n' "$fake_app" >app.sh
        printf 'v1\n' >version
        git add . && git commit -qm v1
    )
    printf 'old-app\n' >"$base/t/release/meninx"
    printf 'old-server\n' >"$base/t/release/meninx-server"
    mkdir -p "$base/t/release/remote"
    printf 'old-remote\n' >"$base/t/release/remote/marker"
    export MU_STATUS="$base/data/status.json"
    : >"$base/data/update.log"
}

# The build: copies the checkout's fake app and version into <cargo dir>/release (cargo makes it).
build_ok='set -e; r="$CARGO_TARGET_DIR/release"; mkdir -p "$r"; cp app.sh "$r/meninx"; chmod +x "$r/meninx"; cp version "$r/meninx-server"; mkdir -p "$r/remote"; cp version "$r/remote/marker"'

# start <run> <app pid> [build command] [extra args...]: the script in the background.
start() {
    run=$1 pid=$2 build=${3:-$build_ok}
    if [ $# -ge 3 ]; then shift 3; else shift $#; fi
    ${MU_SH:-/bin/sh} "$script" -RepoRoot "$base/repo" -AppDir "$base/t/release" -TargetDir "$base/t" \
        -StatusFile "$base/data/status.json" -LogFile "$base/data/update.log" \
        -ApplyFile "$base/data/apply-request" -AppPid "$pid" -RunId "$run" \
        -BuildCommand "$build" -QuitTimeoutSec 5 -HealthTimeoutSec 5 "$@" &
    script_pid=$!
}

# wait_phase <phase> [seconds]
wait_phase() {
    i=0
    while [ $i -lt $((${2:-30} * 10)) ]; do
        case $(cat "$base/data/status.json" 2>/dev/null) in *"\"phase\":\"$1\""*) return 0 ;; esac
        sleep 0.1
        i=$((i + 1))
    done
    fail "phase $1 not reached"
}

has() { grep -q "$2" "$1" 2>/dev/null || fail "$1 does not contain $2"; }

# 1. Update and restart: the new app confirms, the old files stay as *.old.
setup
sleep 60 & app=$!
start r1 "$app"
wait_phase ready
has "$base/t/release/meninx-server" v1
[ -f "$base/t/release/meninx.r1.old" ] || fail "no meninx.r1.old"
has "$base/data/built-commit" "$(git -C "$base/repo" rev-parse --short HEAD)"
printf 'r1' >"$base/data/apply-request"
wait_phase swapping
kill "$app"
wait "$script_pid" || fail "script exit code $? after a good restart"
has "$base/data/status.json" '"phase":"done"'
has "$base/data/update.log" 'the new app is up'
pkill -f "$base/t/release" 2>/dev/null
echo "ok 1 update and restart"

# 2. The new app exits at once: rolled back, the old files are back, the new ones *.failed.
setup
(cd "$base/repo" && : >bad && git add bad && git commit -qm bad)
build_bad="$build_ok"'; [ -f bad ] && printf "#!/bin/sh\nexit 3\n" >"$r/meninx"'
sleep 60 & app=$!
start r2 "$app" "$build_bad"
wait_phase ready
printf 'r2' >"$base/data/apply-request"
wait_phase swapping
kill "$app"
wait "$script_pid" && fail "script exit code 0 after a rollback"
has "$base/data/status.json" '"phase":"rolledBack"'
has "$base/t/release/meninx" old-app
has "$base/t/release/remote/marker" old-remote
[ -f "$base/t/release/meninx.r2.failed" ] || fail "no meninx.r2.failed"
echo "ok 2 rollback"

# 3. The build fails: failed, the old files are back, the message carries the log tail.
setup
sleep 60 & app=$!
start r3 "$app" 'echo "compile error: \"quoted\"	tab"; exit 1'
wait "$script_pid" && fail "script exit code 0 after a failed build"
has "$base/data/status.json" '"phase":"failed"'
has "$base/data/status.json" 'compile error: \\"quoted\\"\\ttab'
if command -v python3 >/dev/null; then
    python3 -c 'import json,sys; json.load(open(sys.argv[1]))' "$base/data/status.json" || fail "status.json is not JSON"
fi
has "$base/t/release/meninx" old-app
has "$base/t/release/meninx-server" old-server
[ -e "$base/t/release/meninx.r3.old" ] && fail "meninx.r3.old left behind"
kill "$app"
echo "ok 3 failed build"

# 4. The app closes before the restart: done, closed-before-restart.
setup
sleep 60 & app=$!
start r4 "$app"
wait_phase ready
kill "$app"
wait "$script_pid" || fail "script exit code $? after the app closed"
has "$base/data/status.json" 'closed-before-restart'
echo "ok 4 closed before restart"

# 5. origin's branch is ahead of the local one: origin's commit is built.
setup
git clone -q --bare "$base/repo" "$base/origin"
git -C "$base/repo" remote add origin "$base/origin"
git -C "$base/repo" fetch -q origin
(
    cd "$base" && git clone -q origin o2 && cd o2 && printf 'v2\n' >version && git commit -qam v2 && git push -q origin main
) || fail "pushing v2"
rm -rf "$base/o2"
sleep 60 & app=$!
start r5 "$app"
wait_phase ready
has "$base/t/release/meninx-server" v2
kill "$app"
wait "$script_pid"
echo "ok 5 builds origin's branch"

# 6. Leftovers of earlier runs are removed by the next run.
setup
: >"$base/t/release/meninx.old1.old"
mkdir -p "$base/t/release/remote.x.failed"
sleep 60 & app=$!
start r6 "$app"
wait_phase ready
[ -e "$base/t/release/meninx.old1.old" ] && fail "leftover .old kept"
[ -e "$base/t/release/remote.x.failed" ] && fail "leftover .failed kept"
kill "$app"
wait "$script_pid"
echo "ok 6 leftovers removed"

# 7. The build compiles a package outside the build checkout (another checkout's build in a shared
# cargo dir): failed, the app folder untouched.
setup
sleep 60 & app=$!
start r7 "$app" "$build_ok"'; echo "   Compiling serde v1.0.0"; echo "   Compiling meninx-app v0.1.0 (/elsewhere/ide/crates/meninx-app)"'
wait "$script_pid" && fail "script exit code 0 after a build of another checkout"
has "$base/data/status.json" '"phase":"failed"'
has "$base/data/status.json" 'build used /elsewhere/ide/crates/meninx-app'
has "$base/t/release/meninx" old-app
has "$base/t/release/meninx-server" old-server
[ -e "$base/t/release/meninx.r7.old" ] && fail "meninx.r7.old left behind"
kill "$app"
# The same lines from the build checkout itself are fine.
setup
sleep 60 & app=$!
start r7b "$app" "$build_ok"'; echo "   Compiling meninx-app v0.1.0 ($(pwd -P)/crates/meninx-app)"'
wait_phase ready
kill "$app"
wait "$script_pid"
echo "ok 7 build of another checkout refused"

# 8. The build runs in its own cargo dir (`<target>-build`), never the app's `<target>` (a cargo
# dir other checkouts may share); the app folder gets copies of its files.
setup
sleep 60 & app=$!
start r8 "$app" "$build_ok"'; printf "%s" "$CARGO_TARGET_DIR" >"$CARGO_TARGET_DIR/../cargo-dir"'
wait_phase ready
has "$base/cargo-dir" "$base/t-build"
has "$base/t-build/release/meninx-server" v1
has "$base/t/release/meninx-server" v1
has "$base/t/release/remote/marker" v1
[ -e "$base/t/release/meninx.r8.old" ] || fail "no meninx.r8.old"
kill "$app"
wait "$script_pid"
echo "ok 8 own cargo dir"
echo "all passed"
