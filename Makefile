.PHONY: check fmt clippy test build clean hooks tcc-reset

check: fmt clippy test

hooks:
	git config core.hooksPath scripts/hooks

fmt:
	cargo fmt --all -- --check

clippy:
	cargo clippy --all-targets -- -D warnings

test:
	cargo test --all-targets

build:
	cargo build --release

clean:
	cargo clean

tcc-reset:
	tccutil reset SpeechRecognition io.github.raythrp.findside
