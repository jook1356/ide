#!/bin/sh
# Meninx self-update on Linux / macOS (docs/self-update.md): the POSIX twin of meninx-update.ps1,
# step for step. Fetch, build the branch, wait for the user's restart, swap, start the new app, roll
# back when it does not come up. Started detached by the app (meninx-app/src/self_update.rs) from a
# copy in <data>/self-update/, so a pull that rewrites this file does not change a running run.
#
# POSIX sh (dash, bash, macOS /bin/sh) plus git and the usual tools (date, mv, rm, tail, sed, awk,
# ps, sleep with fractions: GNU and BSD both have them). status.json is UTF-8, written atomically
# (tmp + mv). Arguments use the .ps1's names: -RepoRoot <dir> -AppDir <dir> ... -SkipPull.
#
# Differences from Windows: a running binary can be renamed *and* deleted here, so leftovers of
# earlier runs are always removed; the new app is started by this script and becomes its child,
# so "has it exited" also checks for a zombie (`ps -o stat=`).

AppExe=meninx
ServerExe=meninx-server
BuildCommand='cargo app'  # also the Linux servers for SSH installs (crates/xtask)
SkipPull=
QuitTimeoutSec=60
HealthTimeoutSec=120
RepoRoot= AppDir= TargetDir= StatusFile= LogFile= ApplyFile= AppPid= RunId=

while [ $# -gt 0 ]; do
    case $1 in
        -RepoRoot) RepoRoot=$2; shift ;;
        -AppDir) AppDir=$2; shift ;;              # <target>/release
        -TargetDir) TargetDir=$2; shift ;;        # CARGO_TARGET_DIR
        -StatusFile) StatusFile=$2; shift ;;
        -LogFile) LogFile=$2; shift ;;
        -ApplyFile) ApplyFile=$2; shift ;;
        -AppPid) AppPid=$2; shift ;;
        -RunId) RunId=$2; shift ;;
        -AppExe) AppExe=$2; shift ;;
        -ServerExe) ServerExe=$2; shift ;;
        -BuildCommand) BuildCommand=$2; shift ;;
        -QuitTimeoutSec) QuitTimeoutSec=$2; shift ;;
        -HealthTimeoutSec) HealthTimeoutSec=$2; shift ;;
        -SkipPull) SkipPull=1 ;;
        *) echo "meninx-update.sh: unknown argument $1" >&2; exit 2 ;;
    esac
    shift
done
for v in RepoRoot AppDir TargetDir StatusFile LogFile ApplyFile AppPid RunId; do
    eval "[ -n \"\$$v\" ]" || { echo "meninx-update.sh: -$v is required" >&2; exit 2; }
done

from=''
to=''

# The script must not keep the app folder as its cwd (it inherits the app's).
cd "$(dirname "$StatusFile")" || exit 1

Log() {
    printf '[%s] %s\n' "$(date '+%Y-%m-%d %H:%M:%S')" "$1" >>"$LogFile"
}

# A JSON string body: backslash, quote, tab, CR and newline escaped, other control bytes dropped.
tab=$(printf '\t')
cr=$(printf '\r')
json_escape() {
    # BSD sed has no \t / \r escapes: the characters themselves go into the expressions.
    printf '%s' "$1" | sed -e 's/\\/\\\\/g' -e 's/"/\\"/g' -e "s/$tab/\\\\t/g" -e "s/$cr/\\\\r/g" |
        tr -d '\000-\010\013\014\016-\037' | awk 'NR > 1 { printf "\\n" } { printf "%s", $0 }'
}

Status() {
    phase=$1
    message=${2:-}
    tmp="$StatusFile.tmp"
    printf '{"runId":"%s","phase":"%s","at":%s,"from":"%s","to":"%s","message":"%s","scriptPid":%s}' \
        "$(json_escape "$RunId")" "$phase" "$(($(date +%s) * 1000))" "$(json_escape "$from")" \
        "$(json_escape "$to")" "$(json_escape "$message")" "$$" >"$tmp"
    mv -f "$tmp" "$StatusFile"
    Log "phase $phase $message"
}

LogTail() {
    tail -n 30 "$LogFile" 2>/dev/null
}

Fail() {
    Status failed "$1
$(LogTail)"
    exit 1
}

# Run a command in the current folder; its output goes to the log. Returns the exit code.
Run() {
    Log "> $*"
    out=$("$@" 2>&1)
    code=$?
    if [ -n "$out" ]; then
        printf '%s\n' "$out" | while IFS= read -r l; do Log "  $l"; done
    fi
    return $code
}

# The first local package folder in cargo's `Compiling <name> v<version> (<folder>)` lines of
# output $1 that is under neither $2 nor $3 (the build checkout, as given and resolved), or
# nothing. Registry and git packages carry no folder.
ForeignSource() {
    printf '%s\n' "$1" | sed -n 's/.*Compiling [^ ]* v[^ ]* (\(\/[^)]*\)).*/\1/p' |
        while IFS= read -r d; do
            case "$d/" in
                "$2"/* | "$3"/*) ;;
                *) printf '%s\n' "$d" ;;
            esac
        done | head -n 1
}

# Alive and not a zombie (the new app is this script's child until it exits). Without a `ps`
# that knows `-o stat= -p` (busybox), `kill -0` (a zombie then counts as alive until the timeout).
Alive() {
    if st=$(ps -o stat= -p "$1" 2>/dev/null); then
        case $st in *Z*|'') return 1 ;; esac
        return 0
    fi
    ps -o stat= -p $$ >/dev/null 2>&1 && return 1
    kill -0 "$1" 2>/dev/null
}

app="$AppDir/$AppExe"
server="$AppDir/$ServerExe"
# The Linux servers for SSH installs (`cargo app`, docs/remote-install.md): a folder, swapped and
# rolled back with the app so the two always come from the same build.
remote="$AppDir/remote"
# The swap pairs: <file> moves to <file>.<run>.old (and back on a failure).
swap_list="$app
$server
$remote"

# The linker's own outputs in cargo's build dir (`<target>/release/build/<package>/<hash>/out/`,
# rustc's file names: `-` -> `_`). On Windows cargo's hard link to them kept them in use (LNK1104,
# docs/self-update.md); a running file can be replaced here, but they are moved aside the same way
# so both scripts leave the same files behind. Cargo links them again.
LinkerOutputs() {
    srv=$(printf '%s' "$ServerExe" | tr '-' '_')
    for f in "$AppDir"/build/*/*/out/"$AppExe" "$AppDir"/build/*/*/out/"$srv"; do
        [ -f "$f" ] && printf '%s\n' "$f"
    done
}

# Remove leftovers of earlier runs (a daemon running from an old server copy keeps its inode).
for f in "$AppDir"/*.old "$AppDir"/*.failed "$AppDir"/build/*/*/out/*.old "$AppDir"/build/*/*/out/*.failed; do
    [ -e "$f" ] || continue
    rm -rf "$f" || Log "kept $(basename "$f")"
done

# The environment of a fresh login (the app may have been started from a desktop, or before tools
# were installed): PATH, CEF_PATH and WGPU_BACKEND from the user's login shell, plus ~/.cargo/bin.
# Only Bourne-style shells (fish prints a list variable differently).
login_env() {
    login_sh=${SHELL:-/bin/sh}
    case $login_sh in
        */sh|*/bash|*/zsh|*/dash|*/ksh) "$login_sh" -lc "printf '%s' \"\$$1\"" </dev/null 2>/dev/null ;;
    esac
}
p=$(login_env PATH)
[ -n "$p" ] && PATH=$p
case ":$PATH:" in *":$HOME/.cargo/bin:"*) ;; *) [ -d "$HOME/.cargo/bin" ] && PATH="$HOME/.cargo/bin:$PATH" ;; esac
export PATH
for k in CEF_PATH WGPU_BACKEND; do
    v=$(login_env "$k")
    [ -n "$v" ] && export "$k=$v"
done
export CARGO_TARGET_DIR="$TargetDir"

# Always the original repository: a binary built in a worktree (this script's own build checkout,
# or a Meninx session's) names that worktree; its common git dir is the original's.
common=$(git -C "$RepoRoot" rev-parse --path-format=absolute --git-common-dir 2>/dev/null)
if [ -n "$common" ]; then
    orig=$(dirname "$common")
    [ -f "$orig/Cargo.toml" ] && RepoRoot=$orig
fi
Log "repository $RepoRoot"
cd "$RepoRoot" || Fail "update error: no repository at $RepoRoot"

# The commit to build: the branch as merged, never the original checkout's files (other worktrees
# share its branch, so those files can lag behind it). origin/<branch> after a fetch, or the local
# branch when it is ahead of it (merged, not pushed yet).
branch=$(git symbolic-ref --quiet --short HEAD 2>/dev/null)
[ -n "$branch" ] || branch=main
commit=
if [ -z "$SkipPull" ]; then
    Status pulling
    Run git fetch --quiet origin || Log 'fetch failed: building the local branch'
    upstream=$(git rev-parse --verify --quiet "refs/remotes/origin/$branch" 2>/dev/null)
    if [ -n "$upstream" ]; then
        commit=$upstream
        if git merge-base --is-ancestor "refs/remotes/origin/$branch" "refs/heads/$branch" 2>/dev/null; then
            commit=$(git rev-parse "refs/heads/$branch")
        fi
    fi
fi
[ -n "$commit" ] || commit=$(git rev-parse "refs/heads/$branch" 2>/dev/null)
[ -n "$commit" ] || Fail "update error: no branch $branch"
to=$(git rev-parse --short "$commit")
builtFile="$(dirname "$StatusFile")/built-commit"
[ -f "$builtFile" ] && from=$(tr -d ' \r\n' <"$builtFile")
Log "building $branch at $to"

# The build checkout: a worktree of the original repository next to the target dir, set to
# exactly that commit.
src="$TargetDir-src"
if [ -e "$src/.git" ]; then
    cd "$src" || Fail "update error: cannot enter $src"
    Run git checkout --quiet --force --detach "$commit" || Fail 'update error: checkout of the build tree failed'
    Run git clean -fdq
else
    Run git worktree prune
    [ -e "$src" ] && rm -rf "$src"
    Run git worktree add --detach "$src" "$commit" || Fail 'update error: creating the build tree failed'
    cd "$src" || Fail "update error: cannot enter $src"
fi

Status building
# The running app and daemon keep their (renamed) files, the build writes new ones.
printf '%s\n' "$swap_list" | while IFS= read -r p; do
    [ -e "$p" ] && mv -f "$p" "$p.$RunId.old"
done
# Not moved back on a failure: a missing output only makes cargo link it again.
LinkerOutputs | while IFS= read -r f; do
    mv -f "$f" "$f.$RunId.old"
done
# `cargo app` runs xtask, which builds the workspace it names. Cargo judges xtask by the files it
# was first compiled from: compiled once in another checkout (the original one, by hand), it stays
# fresh and an old xtask built that checkout's files instead of this commit (seen 2026-12-02 on
# Windows). It has no dependencies: drop its cached build (both cargo layouts) so it is compiled here.
rm -rf "$TargetDir/debug/build/xtask" "$TargetDir/debug/xtask"
for f in "$TargetDir"/debug/.fingerprint/xtask-*; do
    [ -e "$f" ] && rm -rf "$f"
done
built=0
Run sh -c "$BuildCommand" && built=1
# Every local package compiled must come from the build checkout.
foreign=$(ForeignSource "$out" "$src" "$(pwd -P)")
if [ "$built" != 1 ] || [ -n "$foreign" ] || [ ! -f "$app" ] || [ ! -f "$server" ]; then
    printf '%s\n' "$swap_list" | while IFS= read -r p; do
        # What the failed build left (e.g. a first `remote` folder) goes; the old one comes back.
        [ -e "$p" ] && rm -rf "$p"
        [ -e "$p.$RunId.old" ] && mv -f "$p.$RunId.old" "$p"
    done
    [ -n "$foreign" ] && Fail "build used $foreign, not the build checkout $src (the running Meninx is unchanged)"
    Fail 'build failed (the running Meninx is unchanged)'
fi
printf '%s' "$to" >"$builtFile"

# Ready: wait for the user's restart (the app writes the apply file with this run id).
Status ready
while :; do
    if [ -f "$ApplyFile" ] && [ "$(tr -d ' \r\n' <"$ApplyFile")" = "$RunId" ]; then
        rm -f "$ApplyFile"
        break
    fi
    if ! Alive "$AppPid"; then
        # The app closed without restarting: the next start already runs the new build.
        Status done closed-before-restart
        exit 0
    fi
    sleep 0.5
done

# Swap: the app quits on seeing this phase; then the new one starts.
Status swapping
waited=0
while Alive "$AppPid" && [ "$waited" -lt $((QuitTimeoutSec * 10)) ]; do
    sleep 0.3
    waited=$((waited + 3))
done
Alive "$AppPid" && kill -9 "$AppPid" 2>/dev/null
cd "$AppDir" || Fail "update error: no app folder $AppDir"
"$app" </dev/null >/dev/null 2>&1 &
new=$!
Log "started the new app (pid $new)"

# The new app writes `done` with this run id once its window is up (compact serde JSON).
waited=0
while [ "$waited" -lt $((HealthTimeoutSec * 10)) ]; do
    s=$(cat "$StatusFile" 2>/dev/null)
    case $s in
        *"\"runId\":\"$RunId\""*) case $s in *'"phase":"done"'*) Log 'the new app is up'; exit 0 ;; esac ;;
    esac
    Alive "$new" || break
    sleep 0.5
    waited=$((waited + 5))
done

# Roll back: the old app and server files come back and the old app starts again.
Log 'the new app did not come up: rolling back'
Alive "$new" && kill -9 "$new" 2>/dev/null
sleep 0.5
printf '%s\n' "$swap_list" | while IFS= read -r p; do
    # The new build's files are set aside (also a `remote` folder the old build did not have).
    [ -e "$p" ] && mv -f "$p" "$p.$RunId.failed"
    [ -e "$p.$RunId.old" ] && mv -f "$p.$RunId.old" "$p"
done
"$app" </dev/null >/dev/null 2>&1 &
Status rolledBack "the new build did not come up
$(LogTail)"
exit 1
