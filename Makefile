.PHONY: check fmt clippy test build clean hooks tcc-reset bundle bundle-debug package-trusted-beta fixtures test-samples gui gui-test

check: fmt clippy test gui-test

hooks:
	git config core.hooksPath scripts/hooks

fmt:
	cargo fmt --all -- --check

clippy:
	cargo clippy --all-targets -- -D warnings

test:
	cargo test --all-targets

gui:
	swift build --package-path gui -c release

gui-test:
	swift test --package-path gui

build:
	cargo build --release

.PHONY: reset-app
reset-app:
	-killall FindsideApp
	cargo run --quiet -- reset --yes
	-defaults delete io.github.raythrp.findside
	@echo "reset app + local index; source files untouched"

bundle:
	scripts/bundle.sh

bundle-debug:
	PROFILE=debug scripts/bundle.sh

package-trusted-beta:
	scripts/package-trusted-beta.sh

fixtures:
	scripts/gen-fixtures.sh

test-samples:
	scripts/test-samples.sh

clean:
	cargo clean
	swift package --package-path gui clean
	rm -rf dist

tcc-reset:
	tccutil reset SpeechRecognition io.github.raythrp.findside
