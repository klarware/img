default:
    @just --list

fmt:
    cargo fmt --all

build:
    cargo build --workspace --all-targets

build-win:
    cargo build -p klar-img --target x86_64-pc-windows-gnu

run *args:
    cargo run -p klar-img -- {{args}}

run-win *args: build-win
    ./target/x86_64-pc-windows-gnu/debug/klar-img.exe {{args}}

test:
    cargo test --workspace --all-targets -- -q

lint:
    cargo clippy --workspace --all-targets -- -D warnings

check:
    cargo fmt --all --check
    just lint
    just test
