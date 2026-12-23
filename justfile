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

# Build minimal NSIS installer
installer:
    @cargo build --release --bin envi
    @makensis "installer/envi.nsi"

# Build single-file portable executable (embeds dict and models)
portable:
    @cargo build --release --bin envi --features portable
