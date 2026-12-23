_:
    @just --list

# Format
fmt:
    @RUST_LOG=error taplo fmt
    @cargo fmt

# Lint
lint:
    @cargo clippy --all-targets --all-features -- -D warnings

# Test
test:
    @cargo nextest run --workspace --bins --all-targets --cargo-quiet --cargo-quiet

# Format + Lint + Test
ci: fmt lint test

# Build release binary + minimal NSIS installer
installer:
    @makensis "installer/envi.nsi"
