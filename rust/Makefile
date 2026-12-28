.PHONY: check lint test build release run paper markets

check: lint test

lint:
	cargo clippy --all-targets -- -D warnings

test:
	cargo test

build:
	cargo build

release:
	cargo build --release

run:
	cargo run --release --bin tiny-engine

paper:
	cargo run --release --bin tiny-engine -- --dry-run

markets:
	cargo run --release --bin markets -- $(ARGS)
