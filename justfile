check: fmt-check lint test

fmt:
    cargo fmt

fmt-check:
    cargo fmt --check

lint:
    cargo clippy --all-targets --quiet -- -D warnings

test:
    cargo test --quiet

# The Debian package, into target/debian. Needs `cargo install cargo-deb`.
deb:
    cargo deb

# From the voice to the action, on the recordings of tests/e2e.
e2e:
    cargo test --quiet --test e2e

# Adds recordings of your voice to them: 5 minutes.
record:
    tests/e2e/record.sh

# What each step takes, in time, CPU, RAM and IO, on the same recordings.
profile:
    cargo test --release --quiet --test e2e -- --ignored --nocapture profile
