label := "io.github.e7nd7r.herdr-parrot"
domain := "gui/" + `id -u`
cargo_root := env("CARGO_INSTALL_ROOT", env("CARGO_HOME", home_directory() / ".cargo"))
binary := cargo_root / "bin/herdr-parrot"
template := justfile_directory() / "deploy" / label + ".plist"
plist := home_directory() / "Library/LaunchAgents" / label + ".plist"
log := home_directory() / "Library/Logs/herdr-parrot/herdr-parrot.log"
max_log_bytes := "10000000"

# List the recipes
default:
    @just --list

# Format the code; `just fmt --check` only reports
fmt *args:
    cargo fmt --all -- {{ args }}

# Run clippy; any warning is an error
lint:
    cargo clippy --locked --workspace --all-targets --all-features -- -D warnings

# Run the tests
test:
    cargo test --locked --workspace

# Everything that must pass before a push; changes no file
check: (fmt "--check") lint test

# Build and install the herdr-parrot command
install:
    cargo install --locked --path .

# Install the LaunchAgent, or update it, and start it
[macos]
service-install: _require-binary service-stop && service-start
    #!/usr/bin/env bash
    set -euo pipefail
    mkdir -p {{ quote(parent_directory(plist)) }} {{ quote(parent_directory(log)) }}
    # launchd loads only names ending in .plist, so a half-written file is
    # never picked up at login.
    new={{ quote(plist + ".new") }}
    trap 'rm -f "$new"' EXIT
    install -m 644 {{ quote(template) }} "$new"
    # plutil escapes the paths for XML; sed would not. The path goes in Program
    # because plutil inserts into arrays even when told to replace.
    plutil -replace Program -string {{ quote(binary) }} "$new"
    plutil -replace EnvironmentVariables.HOME -string {{ quote(home_directory()) }} "$new"
    plutil -replace StandardOutPath -string {{ quote(log) }} "$new"
    plutil -replace StandardErrorPath -string {{ quote(log) }} "$new"
    mv "$new" {{ quote(plist) }}
    # launchd remembers a disabled service even after it is removed, and
    # refuses to load it.
    launchctl enable {{ quote(domain / label) }}

# Start the LaunchAgent, setting an oversized log aside; does nothing if it is running
[macos]
service-start:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ ! -f {{ quote(plist) }} ]]; then
        echo "The LaunchAgent is not installed: run \`just service-install\`." >&2
        exit 1
    fi
    if launchctl print {{ quote(domain / label) }} >/dev/null 2>&1; then
        launchctl kickstart {{ quote(domain / label) }}
    else
        # Only while the service is unloaded: a running one would keep writing
        # to the renamed file.
        log={{ quote(log) }}
        if [[ -f "$log" ]] && (( $(wc -c <"$log") > {{ max_log_bytes }} )); then
            mv -f "$log" "$log.old"
        fi
        launchctl bootstrap {{ quote(domain) }} {{ quote(plist) }}
    fi

# Stop the LaunchAgent until the next login or `just service-start`
[macos]
service-stop:
    #!/usr/bin/env bash
    set -euo pipefail
    loaded() { launchctl print {{ quote(domain / label) }} >/dev/null 2>&1; }
    loaded || exit 0
    # The wait is longer than the plist's ExitTimeOut.
    # bootout can return, even with an error, before the job is gone, and
    # loading it again fails until then. Only its absence proves success.
    launchctl bootout {{ quote(domain / label) }} || true
    for _ in {1..100}; do
        loaded || exit 0
        sleep 0.2
    done
    echo "The LaunchAgent is still loaded after 20 seconds." >&2
    exit 1

# Restart the LaunchAgent, reading its plist again
[macos]
service-restart: service-stop service-start

# Follow the LaunchAgent's log
[macos]
service-logs:
    tail -n 100 -F {{ quote(log) }}

# Stop the LaunchAgent and remove it; keeps the log and the configuration
[macos]
service-uninstall: service-stop
    rm -f {{ quote(plist) }}

[macos]
_require-binary:
    #!/usr/bin/env bash
    if [[ ! -x {{ quote(binary) }} ]]; then
        echo {{ quote(binary + " does not exist: run `just install`.") }} >&2
        exit 1
    fi
