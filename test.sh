#!/usr/bin/env bash
set -xe

SELFDIR="$(realpath "$(dirname "$0")")"
cd "$SELFDIR"

STORAGE_DIR="${SELFDIR}/storage"
PATH="$(rustc +nightly --print target-libdir)/../bin:$PATH"

rm -rf prof-out
mkdir -p prof-out

(cd pixie-shared && RUSTFLAGS='-C instrument-coverage' LLVM_PROFILE_FILE="${SELFDIR}/prof-out/test-pixie-shared-%m-%p.profraw" cargo +nightly test --no-fail-fast --all-features)
(cd pixie-drivers && RUSTFLAGS='-C instrument-coverage' LLVM_PROFILE_FILE="${SELFDIR}/prof-out/test-pixie-drivers-%m-%p.profraw" cargo +nightly test --no-fail-fast)
RUSTFLAGS='-C instrument-coverage' LLVM_PROFILE_FILE="${SELFDIR}/prof-out/test-pixie-client-%m-%p.profraw" cargo +nightly test --manifest-path pixie-client/Cargo.toml --target x86_64-unknown-linux-gnu --no-fail-fast
(
  cd pixie-client
  cargo +nightly build -F coverage \
    -Z profile-rustflags \
    --config 'profile.dev.rustflags=["-Cinstrument-coverage", "-Zno-profiler-runtime"]' \
    --config 'profile.dev.package."*".rustflags=[]' \
    --config 'profile.dev.package.pixie-kernel.rustflags=["-Cinstrument-coverage", "-Zno-profiler-runtime"]' \
    --config 'profile.dev.package.pixie-drivers.rustflags=["-Cinstrument-coverage", "-Zno-profiler-runtime"]' \
    --config 'profile.dev.package.pixie-shared.rustflags=["-Cinstrument-coverage", "-Zno-profiler-runtime"]'
)
(cd pixie-web && trunk build)
(cd pixie-server && RUSTFLAGS='-C instrument-coverage' LLVM_PROFILE_FILE="${SELFDIR}/prof-out/build-pixie-server-%m-%p.profraw" cargo +nightly build)

mkdir -p "${STORAGE_DIR}/tftpboot" "${STORAGE_DIR}/images" "${STORAGE_DIR}/chunks" "${STORAGE_DIR}/admin"
cp "pixie-client/target/x86_64-sse41-unknown-uefi/debug/pixie-client.efi" "${STORAGE_DIR}/tftpboot/"
cp -r pixie-web/dist/* "${STORAGE_DIR}/admin/"
[ -f "${STORAGE_DIR}/config.yaml" ] || cp pixie-server/example.config.yaml "${STORAGE_DIR}/config.yaml"

trap '' SIGTERM

if unshare -Urn true 2>/dev/null; then
  UNSHARE=(unshare -Urn)
else
  UNSHARE=(sudo unshare -n)
fi
"${UNSHARE[@]}" bash <<EOF
    set -xe
    ip link set lo up
    ./run_test.sh "${STORAGE_DIR}" "${BENCH_JSON:-}"
EOF

mapfile -t TEST_OBJECTS < <(
  (
    RUSTFLAGS='-C instrument-coverage' \
      cargo +nightly test --manifest-path pixie-shared/Cargo.toml --no-fail-fast --all-features --no-run --message-format=json
    RUSTFLAGS='-C instrument-coverage' \
      cargo +nightly test --manifest-path pixie-drivers/Cargo.toml --no-fail-fast --no-run --message-format=json
    RUSTFLAGS='-C instrument-coverage' \
      cargo +nightly test --manifest-path pixie-client/Cargo.toml --target x86_64-unknown-linux-gnu --no-fail-fast --no-run --message-format=json
  ) |
    jq -r 'select(.profile.test == true) | .filenames[] | select(endswith(".dSYM") | not) | ("-object", .)'
)

DEMANGLER_ARGS=()
if command -v rustfilt &>/dev/null; then
  DEMANGLER_ARGS=(-Xdemangler=rustfilt)
fi

llvm-profdata merge -sparse prof-out/*.profraw -o prof-out/pixie.profdata
llvm-cov show \
  -instr-profile=prof-out/pixie.profdata \
  -object pixie-server/target/debug/pixie-server \
  -object pixie-client/target/x86_64-sse41-unknown-uefi/debug/pixie-client.efi \
  "${TEST_OBJECTS[@]}" \
  "${DEMANGLER_ARGS[@]}" \
  --ignore-filename-regex='/.cargo' \
  --ignore-filename-regex='/.rustup' \
  --format html \
  -o prof-out/html
