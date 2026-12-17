.PHONY: build test install upgrade rollback

PLATFORM := $(shell uname -s)-$(shell uname -m)

build:
	cargo build --release --locked --target-dir target
	install -Dm755 target/release/pele-render bin/pele-render-$(PLATFORM)
	install -Dm755 scripts/pele-render.sh bin/pele-render
	install -Dm755 scripts/pele-render.sh bin/pele

test:
	sh scripts/check-version.sh
	cargo fmt --check
	cargo clippy --release --locked --all-targets -- -D warnings
	cargo test --release --locked
	claude plugin test .
	claude plugin validate --strict .

install upgrade rollback: build
	sh scripts/install.sh $@
