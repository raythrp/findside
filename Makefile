.PHONY: check fmt clippy test build clean hooks tcc-reset bundle bundle-debug fixtures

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

bundle:
	scripts/bundle.sh

bundle-debug:
	PROFILE=debug scripts/bundle.sh

fixtures:
	scripts/gen-fixtures.sh

clean:
	cargo clean
	rm -rf dist

tcc-reset:
	tccutil reset SpeechRecognition io.github.raythrp.findside
