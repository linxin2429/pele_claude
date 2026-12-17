.PHONY: build test install

build:
	cargo build --release --locked --target-dir target
	install -Dm755 target/release/pele-render bin/pele-render

test:
	cargo fmt --check
	cargo clippy --release --locked --all-targets -- -D warnings
	cargo test --release --locked
	claude plugin test .
	claude plugin validate --strict .

install: build
	sh scripts/install.sh
