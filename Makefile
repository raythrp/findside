.PHONY: check fmt clippy test build clean tcc-reset

check: fmt clippy test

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
