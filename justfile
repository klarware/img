set windows-shell := ["powershell.exe", "-NoLogo", "-Command"]

default:
    @just --list

fmt:
    cargo fmt --all

build:
    cargo build --workspace --all-targets

build-win:
    cargo build -p klar-img --target x86_64-pc-windows-gnu

build-win-release:
    cargo build -p klar-img --release --target x86_64-pc-windows-gnu

install:
    cargo install --path crates/klar-img

run *args:
    cargo run -p klar-img -- {{args}}

run-win *args: build-win
    ./target/x86_64-pc-windows-gnu/debug/klar-img.exe {{args}}

run-win-release *args: build-win-release
    ./target/x86_64-pc-windows-gnu/release/klar-img.exe {{args}}

test:
    cargo test --workspace --all-targets -- -q

lint:
    cargo clippy --workspace --all-targets -- -D warnings

check:
    cargo fmt --all --check
    just lint
    just test
