.PHONY: build install deploy clean

BINARY := openab
TARGET := target/release/$(BINARY)
INSTALL_DIR := $(HOME)/.local/bin

# Four macOS .app bundles wrapping the openab binary, one per agent.
# Each bundle has its own CFBundleIdentifier so macOS TCC scopes the
# Screen Recording grant to the bundle rather than launchd. Bundle
# paths and the matching launchd labels must stay in sync with
# /Users/weiming/Library/LaunchAgents/com.weiming.openab.*.plist.
APPS := Claude Codex Cursor Copilot
APPS_DIR := $(HOME)/Applications

build:
	cargo build --release
	@# macOS 26+ AMFI: adhoc-signed binaries from cargo hang at _dyld_start.
	@# Re-signing fixes this. Safe no-op on Linux.
	@if [ "$$(uname)" = "Darwin" ]; then \
		codesign --force --sign - $(TARGET) && \
		echo "✓ codesigned $(TARGET)"; \
	fi

install: build
	cp $(TARGET) $(INSTALL_DIR)/$(BINARY)
	@if [ "$$(uname)" = "Darwin" ]; then \
		codesign --force --sign - $(INSTALL_DIR)/$(BINARY) && \
		echo "✓ installed + codesigned → $(INSTALL_DIR)/$(BINARY)"; \
	fi

# Full private-deploy flow for the four .app bundles under ~/Applications.
# Replaces the ad-hoc sequence of "cp binary → codesign binary → kickstart"
# that silently broke the bundle seal and caused macOS TCC to revoke the
# Screen Recording grant every upgrade.
#
# Steps per bundle:
#  1. cp target/release/openab → .app/Contents/MacOS/openab
#  2. codesign --force --deep on the WHOLE .app (not just the inner binary),
#     so the bundle seal stays valid after the payload change. Without this
#     macOS treats the bundle as modified and drops TCC permissions.
#  3. codesign --verify --deep --strict as a fail-fast check.
#  4. launchctl kickstart -k to pick up the new binary.
#
# Preserves the bundle's existing CFBundleIdentifier → TCC grants on file
# for `OpenAB Claude` etc. remain in effect across upgrades.
deploy: build
	@if [ "$$(uname)" != "Darwin" ]; then \
		echo "deploy target is macOS-only"; exit 1; \
	fi
	@UID_NUM="$$(id -u)"; \
	for n in $(APPS); do \
		app="$(APPS_DIR)/OpenAB-$$n.app"; \
		dest="$$app/Contents/MacOS/$(BINARY)"; \
		if [ ! -d "$$app" ]; then \
			echo "✗ $$app not found — skipping"; continue; \
		fi; \
		cp -f $(TARGET) "$$dest" || exit 1; \
		codesign --force --deep --sign - "$$app" >/dev/null 2>&1 || { \
			echo "✗ $$n: codesign failed"; exit 1; \
		}; \
		codesign --verify --deep --strict "$$app" 2>/dev/null || { \
			echo "✗ $$n: signature verify failed"; exit 1; \
		}; \
		echo "✓ $$n: binary installed + bundle re-signed"; \
		lower=$$(echo $$n | tr '[:upper:]' '[:lower:]'); \
		launchctl kickstart -k "gui/$${UID_NUM}/com.weiming.openab.$${lower}" \
			&& echo "✓ $$n: launchd kickstarted" \
			|| echo "✗ $$n: kickstart failed (service loaded?)"; \
	done
	@echo ""
	@echo "deploy complete. Verify with:"
	@echo "  ps -ef | grep Applications/OpenAB- | grep -v grep"
	@echo "  tail -n5 deploy-multi/logs/*.launchd.log"

clean:
	cargo clean
