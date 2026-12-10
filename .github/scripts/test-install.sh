#!/usr/bin/env sh
set -eu

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)"
BNKSCREENSHOT_INSTALL_LIB=1
export BNKSCREENSHOT_INSTALL_LIB
. "$ROOT/install.sh"

# A fresh folder per run under the build folder, which cargo clean empties.
BUILD_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
mkdir -p "$BUILD_DIR"
TEST_DIR="$(mktemp -d "$BUILD_DIR/install-test-XXXXXX")"

fail() {
    echo "install test: $1" >&2
    exit 1
}

# The installer's TMPDIR, which it must leave as it found it.
tmp="$TEST_DIR/tmp"
mkdir -p "$tmp"
expect_tmp_empty() {
    [ -z "$(ls -A "$tmp")" ] || fail "$1 left $(ls -A "$tmp") in TMPDIR"
}

expect_checksum_failure() {
    if (verify_checksum "$TEST_DIR/archive" "unused") > /dev/null 2>&1; then
        fail "$1"
    fi
}

printf 'archive payload\n' > "$TEST_DIR/archive"
checksum="$(sha256sum "$TEST_DIR/archive" | cut -d' ' -f1)"

fetch() {
    printf '%s  archive\n' "$checksum" > "$2"
}
verify_checksum "$TEST_DIR/archive" "unused" > /dev/null

fetch() {
    return 1
}
expect_checksum_failure "a missing checksum was accepted"

fetch() {
    printf 'not-a-digest\n' > "$2"
}
expect_checksum_failure "a malformed checksum was accepted"

fetch() {
    printf '%064d  archive\n' 0 > "$2"
}
expect_checksum_failure "a checksum mismatch was accepted"

fetch() {
    return 0
}
if (PATH=/nonexistent verify_checksum "$TEST_DIR/archive" "unused") > /dev/null 2>&1; then
    fail "verification without a digest tool was accepted"
fi

# A release archive as the release workflow builds it, served by a curl that
# reads local files.
stage="$TEST_DIR/stage"
mkdir -p "$stage" "$TEST_DIR/fake-bin"
printf '#!/usr/bin/env sh\nexit 0\n' > "$stage/bnkscreenshot"
chmod +x "$stage/bnkscreenshot"
archive="$TEST_DIR/bnkscreenshot-v9.9.9-x86_64-unknown-linux-gnu.tar.gz"
tar czf "$archive" -C "$stage" bnkscreenshot
printf '%s  %s\n' "$(sha256sum "$archive" | cut -d' ' -f1)" "$(basename "$archive")" \
    > "$archive.sha256"

cat > "$TEST_DIR/fake-bin/curl" <<'EOF'
#!/usr/bin/env sh
set -eu
url=""
output=""
while [ "$#" -gt 0 ]; do
    case "$1" in
        -o)
            shift
            output="$1" ;;
        -*) ;;
        *) url="$1" ;;
    esac
    shift
done
case "$url" in
    *.sha256) cp "$BNKSCREENSHOT_TEST_SUM" "$output" ;;
    *) cp "$BNKSCREENSHOT_TEST_ARCHIVE" "$output" ;;
esac
EOF
chmod +x "$TEST_DIR/fake-bin/curl"

home="$TEST_DIR/Home space"
BNKSCREENSHOT_TEST_ARCHIVE="$archive" \
BNKSCREENSHOT_TEST_SUM="$archive.sha256" \
BNKSCREENSHOT_INSTALL_LIB=0 \
BNKSCREENSHOT_VERSION=v9.9.9 \
HOME="$home" \
PATH="$TEST_DIR/fake-bin:/usr/bin:/bin" \
TMPDIR="$tmp" \
    sh "$ROOT/install.sh" > "$TEST_DIR/install.log"

[ -x "$home/.local/bin/bnkscreenshot" ] || fail "the binary was not installed"
cmp -s "$stage/bnkscreenshot" "$home/.local/bin/bnkscreenshot" \
    || fail "the installed binary is not the one in the archive"
expect_tmp_empty "an install"

# A tampered archive is refused and installs nothing.
printf '%064d  %s\n' 0 "$(basename "$archive")" > "$TEST_DIR/wrong.sha256"
home="$TEST_DIR/Tampered home"
if BNKSCREENSHOT_TEST_ARCHIVE="$archive" \
    BNKSCREENSHOT_TEST_SUM="$TEST_DIR/wrong.sha256" \
    BNKSCREENSHOT_INSTALL_LIB=0 \
    BNKSCREENSHOT_VERSION=v9.9.9 \
    HOME="$home" \
    PATH="$TEST_DIR/fake-bin:/usr/bin:/bin" \
    TMPDIR="$tmp" \
    sh "$ROOT/install.sh" > "$TEST_DIR/tampered.log" 2>&1; then
    fail "an archive with the wrong checksum was installed"
fi
[ ! -e "$home/.local/bin/bnkscreenshot" ] || fail "a refused archive left a binary behind"
expect_tmp_empty "a refused install"

echo "install tests passed"
