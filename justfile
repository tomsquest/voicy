check: fmt-check lint test

fmt:
    cargo fmt

fmt-check:
    cargo fmt --check

lint:
    cargo clippy --all-targets --quiet -- -D warnings

test:
    cargo test --quiet
