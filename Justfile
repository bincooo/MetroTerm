# MetroTerm-GPUI Developer Taskfile
# Usage: `just <recipe>`

set shell := ["bash", "-euo", "pipefail", "-c"]

default: check test

# Format check across workspace
fmt-check:
    cargo fmt --all -- --check

# Format all Rust crates
fmt:
    cargo fmt --all

# Typecheck entire workspace
check:
    cargo check --workspace --all-targets

# Run clippy with strict warnings-as-errors
clippy:
    cargo clippy --workspace --all-targets -- -D warnings

# Run all unit and integration tests (including libghostty-vt & layout invariants)
test:
    cargo test --workspace

# Launch native GPUI desktop workbench
run *ARGS:
    cargo run --package metroterm-app --bin metroterm -- {{ARGS}}

# Build optimized release binary
release:
    cargo build --release --package metroterm-app --bin metroterm

# Build Debian binary package (.deb) into /home/user/build/
deb:
    ./scripts/build/package-deb.sh
