# MetroTerm-GPUI developer tasks
# Usage: make <target>

.DEFAULT_GOAL := all
CARGO ?= cargo

.PHONY: all fmt-check fmt check clippy test run release deb clean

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

# Pass extra CLI arguments with: make run ARGS="--help"
run:
	$(CARGO) run --package metroterm-app --bin metroterm -- $(ARGS)

release:
	$(CARGO) build --release --package metroterm-app --bin metroterm

# Builds a Debian package into releases/ (requires dpkg-deb)
deb:
	./scripts/package-deb.sh

clean:
	$(CARGO) clean
