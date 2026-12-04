PREFIX ?= $(HOME)/.local
BIN := target/release

.PHONY: build test install uninstall clean

# On macOS, build.rs compiles macos/overlay.swift and embeds it in yk-nudge.
build:
	cargo build --release --locked

test:
	cargo test --locked

install: build
	install -d $(PREFIX)/bin
	install -m 755 $(BIN)/yk-nudge $(PREFIX)/bin/yk-nudge
	ln -sf yk-nudge $(PREFIX)/bin/yk-nudge-sk-helper

uninstall:
	rm -f $(PREFIX)/bin/yk-nudge $(PREFIX)/bin/yk-nudge-sk-helper
	rm -rf $(HOME)/Library/Caches/yk-nudge

clean:
	cargo clean
