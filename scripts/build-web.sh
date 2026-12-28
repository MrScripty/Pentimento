#!/usr/bin/env bash
# Build static files for an HTTPS origin or localhost.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
version="$(cargo pkgid --locked -p wasm-bindgen)"
version="${version##*@}"
if [[ "$(wasm-bindgen --version)" != "wasm-bindgen $version" ]]; then
    echo "Use cargo install --locked wasm-bindgen-cli --version =$version" >&2
    exit 1
fi
target_dir="${CARGO_TARGET_DIR:-target}"
cargo build --locked --release --target wasm32-unknown-unknown -p pentimento-wasm --features selection
wasm-bindgen "$target_dir/wasm32-unknown-unknown/release/pentimento_wasm.wasm" \
    --target web --out-dir dist/wasm-public/wasm
npm run build -- --mode browser --outDir ../dist/web
python3 -B scripts/release_notices.py --target wasm32-unknown-unknown \
    --ui dist/web/ui-packages.json --output dist/web/DEPENDENCY_NOTICES.json
python3 -B scripts/release_notices.py --verify dist/web/DEPENDENCY_NOTICES.json --platform browser
cp LICENSE NOTICE THIRD_PARTY_NOTICES.md dist/web/
