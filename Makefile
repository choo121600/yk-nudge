PREFIX ?= $(HOME)/.local
BIN := target/release

.PHONY: build test install uninstall clean

build:
	cargo build --release
ifeq ($(shell uname -s),Darwin)
	swiftc -O -o $(BIN)/yk-nudge-overlay macos/overlay.swift
endif

test:
	cargo test

install: build
	install -d $(PREFIX)/bin
	install -m 755 $(BIN)/yk-nudge $(PREFIX)/bin/yk-nudge
ifeq ($(shell uname -s),Darwin)
	install -m 755 $(BIN)/yk-nudge-overlay $(PREFIX)/bin/yk-nudge-overlay
endif
	ln -sf yk-nudge $(PREFIX)/bin/yk-nudge-sk-helper

uninstall:
	rm -f $(PREFIX)/bin/yk-nudge $(PREFIX)/bin/yk-nudge-overlay $(PREFIX)/bin/yk-nudge-sk-helper

clean:
	cargo clean
