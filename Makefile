# MetroTerm-GPUI developer tasks
# Usage: make <target>

.DEFAULT_GOAL := all
CARGO ?= cargo

.PHONY: all fmt-check fmt check clippy test deny ci run release deb clean

# Default: typecheck and run tests
all: check test

fmt-check:
	$(CARGO) fmt --all -- --check

fmt:
	$(CARGO) fmt --all

check:
	$(CARGO) check --workspace --all-targets

clippy:
	$(CARGO) clippy --workspace --all-targets -- -D warnings

test:
	$(CARGO) test --workspace

# 依赖审计：advisories / licenses / bans / sources（需先 cargo install cargo-deny）
deny:
	$(CARGO) deny check

# 完整本地门禁，对齐 CI
ci: fmt-check clippy test deny

# Pass extra CLI arguments with: make run ARGS="--help"
run:
	$(CARGO) run --package term-app --bin metroterm -- $(ARGS)

release:
	$(CARGO) build --release --package term-app --bin metroterm

# Builds a Debian package into releases/ (requires dpkg-deb)
deb:
	./scripts/package-deb.sh

clean:
	$(CARGO) clean
