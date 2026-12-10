.PHONY: fmt fmt-check clippy test test-alloc test-install test-abi check fix test-ui \
	frame-update build-release build-linux install clean

APP_NAME := bnkscreenshot
BUILD_PATH := target/release
# The release tarball install.sh downloads.
TARGET := x86_64-unknown-linux-gnu
VERSION := $(shell grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
TARBALL := $(APP_NAME)-v$(VERSION)-$(TARGET).tar.gz
# The oldest glibc a released binary runs on: Debian 12's, which the release
# workflow builds in.
GLIBC_FLOOR := 2.36

fmt:
	cargo fmt

fmt-check:
	cargo fmt --check

# Twice: the test build has cfg(test) on, so code only tests touch counts as
# used there. The shipping build is the one that finds code nothing calls.
clippy:
	cargo clippy --all --benches --tests --examples --all-features -- -D warnings
	cargo clippy -- -D warnings

test:
	cargo test

# The allocation tests, under the counting allocator. Every one of them is
# named alloc_*.
test-alloc:
	cargo test --features perf-alloc alloc_

# install.sh against a local archive, and the ABI floor check against
# binaries this machine already has.
test-install:
	sh .github/scripts/test-install.sh

test-abi:
	sh .github/scripts/test-abi.sh

check: fmt-check clippy test test-alloc test-install test-abi

fix:
	cargo fmt
	cargo clippy --fix --allow-dirty --allow-staged --all-targets --all-features

# The real binary in a headless labwc (tests/ui.rs). Needs labwc, grim and
# wl-clipboard.
test-ui:
	cargo test --test ui -- --ignored --test-threads=$$(nproc --ignore=2 2>/dev/null || echo 2)

# Accept this machine's rendering of the reference frame after a deliberate
# change to the look.
frame-update:
	BNKSCREENSHOT_FRAME_UPDATE=1 cargo test the_frame_matches_its_reference -- --nocapture

build-release:
	cargo build --release

# The release tarball and its checksum in dist/.
build-linux:
	cargo build --release --target $(TARGET)
	sh .github/scripts/check-abi.sh $(GLIBC_FLOOR) target/$(TARGET)/release/$(APP_NAME)
	mkdir -p dist
	tar czf dist/$(TARBALL) -C target/$(TARGET)/release $(APP_NAME)
	cd dist && sha256sum $(TARBALL) > $(TARBALL).sha256
	@echo "Built dist/$(TARBALL), with a .sha256"

install: build-release
	install -Dm755 $(BUILD_PATH)/$(APP_NAME) $(HOME)/.local/bin/$(APP_NAME)

clean:
	cargo clean
