name := 'cosmic-applet-launch-control'
daemon-name := 'launch-control-daemon'
export APPID := 'com.erinxocon.LaunchControlApplet'

rootdir := ''
prefix := '/usr'
flatpak-prefix := '/app'

base-dir := absolute_path(clean(rootdir / prefix))
flatpak-base-dir := absolute_path(clean(rootdir / flatpak-prefix))

export INSTALL_DIR := base-dir / 'share'

# Applet paths
bin-src := 'target' / 'release' / name
bin-dst := base-dir / 'bin' / name
flatpak-bin-dst := flatpak-base-dir / 'bin' / name

desktop := APPID + '.desktop'
desktop-src := 'crates' / 'applet' / 'res' / desktop
desktop-dst := clean(rootdir / prefix) / 'share' / 'applications' / desktop

metainfo := APPID + '.metainfo.xml'
metainfo-src := 'crates' / 'applet' / 'res' / metainfo
metainfo-dst := clean(rootdir / prefix) / 'share' / 'metainfo' / metainfo

icons-src := 'crates' / 'applet' / 'res' / 'icons' / 'hicolor'
icons-dst := clean(rootdir / prefix) / 'share' / 'icons' / 'hicolor'
applications-dir := base-dir / 'share' / 'applications'

# Daemon paths
daemon-bin-src := 'target' / 'release' / daemon-name
daemon-bin-dst := base-dir / 'libexec' / daemon-name

dbus-service := 'com.erinxocon.LaunchControl1.service'
dbus-service-src := 'crates' / 'daemon' / 'data' / dbus-service
dbus-service-dst := base-dir / 'share' / 'dbus-1' / 'system-services' / dbus-service

dbus-policy := 'com.erinxocon.LaunchControl1.conf'
dbus-policy-src := 'crates' / 'daemon' / 'data' / dbus-policy
dbus-policy-dst := clean(rootdir / 'etc' / 'dbus-1' / 'system.d') / dbus-policy

systemd-unit := daemon-name + '.service'
systemd-unit-src := 'crates' / 'daemon' / 'data' / systemd-unit
systemd-unit-dst := clean(rootdir / 'etc' / 'systemd' / 'system') / systemd-unit

polkit-policy := 'com.erinxocon.launch-control.policy'
polkit-policy-src := 'crates' / 'daemon' / 'data' / polkit-policy
polkit-policy-dst := base-dir / 'share' / 'polkit-1' / 'actions' / polkit-policy

# Default recipe which runs `just build-release`
default: build-release

# Runs `cargo clean`
clean:
    cargo clean

# Removes vendored dependencies
clean-vendor:
    rm -rf .cargo vendor vendor.tar

# `cargo clean` and removes vendored dependencies
clean-dist: clean clean-vendor

# Compiles with debug profile
build-debug *args:
    cargo build {{args}}

# Compiles with release profile
build-release *args: (build-debug '--release' args)

# Compiles release profile with vendored dependencies
build-vendored *args: vendor-extract (build-release '--frozen --offline' args)

# Runs a clippy check
check *args:
    cargo clippy --all-features {{args}} -- -W clippy::pedantic

# Runs a clippy check with JSON message format
check-json: (check '--message-format=json')

dev *args:
    cargo fmt
    just run {{args}}

# Run with debug logs
run *args:
    env RUST_LOG=cosmic_tasks=info RUST_BACKTRACE=full cargo run -p cosmic-applet-launch-control --release {{args}}

# Builds and installs the applet and daemon.
# Run as your user (not `sudo just install`); the recipe uses sudo internally.
install: build-release install-applet install-daemon

# Installs the applet binary, desktop entry, metainfo, and icons.
# Assumes `just build-release` has been run.
install-applet:
    sudo install -Dm0755 {{bin-src}} {{bin-dst}}
    sudo install -Dm0644 {{desktop-src}} {{desktop-dst}}
    sudo install -Dm0644 {{metainfo-src}} {{metainfo-dst}}
    for size in `ls {{icons-src}}`; do \
        sudo install -Dm0644 "{{icons-src}}/$size/apps/{{APPID}}.svg" "{{icons-dst}}/$size/apps/{{APPID}}.svg"; \
    done
    sudo update-desktop-database {{applications-dir}} || true

# Installs the daemon, D-Bus service, systemd unit, polkit policy, and D-Bus policy.
# Assumes `just build-release` has been run.
install-daemon:
    sudo install -Dm0755 {{daemon-bin-src}} {{daemon-bin-dst}}
    sudo install -Dm0644 {{dbus-service-src}} {{dbus-service-dst}}
    sudo install -Dm0644 {{systemd-unit-src}} {{systemd-unit-dst}}
    sudo install -Dm0644 {{polkit-policy-src}} {{polkit-policy-dst}}
    sudo install -Dm0644 {{dbus-policy-src}} {{dbus-policy-dst}}
    sudo systemctl daemon-reload || true
    sudo systemctl reload dbus 2>/dev/null || sudo systemctl try-reload-or-restart dbus 2>/dev/null || true

# Installs files into a Flatpak prefix.
flatpak:
    install -Dm0755 {{bin-src}} {{flatpak-bin-dst}}
    install -Dm0644 {{desktop-src}} {{desktop-dst}}
    install -Dm0644 {{metainfo-src}} {{metainfo-dst}}
    for size in `ls {{icons-src}}`; do \
        install -Dm0644 "{{icons-src}}/$size/apps/{{APPID}}.svg" "{{icons-dst}}/$size/apps/{{APPID}}.svg"; \
    done

# Removes the applet and daemon.
uninstall: uninstall-applet uninstall-daemon

# Removes the applet files.
uninstall-applet:
    sudo rm -f {{bin-dst}} {{desktop-dst}} {{metainfo-dst}}
    for size in `ls {{icons-src}}`; do \
        sudo rm -f "{{icons-dst}}/$size/apps/{{APPID}}.svg"; \
    done
    sudo update-desktop-database {{applications-dir}} || true

# Removes the daemon and its service files.
uninstall-daemon:
    sudo systemctl stop {{daemon-name}} 2>/dev/null || true
    sudo systemctl disable {{daemon-name}} 2>/dev/null || true
    sudo rm -f {{daemon-bin-dst}} {{dbus-service-dst}} {{systemd-unit-dst}} {{polkit-policy-dst}} {{dbus-policy-dst}}
    sudo systemctl daemon-reload || true
    sudo systemctl reload dbus 2>/dev/null || sudo systemctl try-reload-or-restart dbus 2>/dev/null || true

# Vendor dependencies locally
vendor:
    #!/usr/bin/env bash
    mkdir -p .cargo
    cargo vendor --sync Cargo.toml | head -n -1 > .cargo/config.toml
    echo 'directory = "vendor"' >> .cargo/config.toml
    echo >> .cargo/config.toml
    echo '[env]' >> .cargo/config.toml
    if [ -n "${SOURCE_DATE_EPOCH}" ]
    then
        source_date="$(date -d "@${SOURCE_DATE_EPOCH}" "+%Y-%m-%d")"
        echo "VERGEN_GIT_COMMIT_DATE = \"${source_date}\"" >> .cargo/config.toml
    fi
    if [ -n "${SOURCE_GIT_HASH}" ]
    then
        echo "VERGEN_GIT_SHA = \"${SOURCE_GIT_HASH}\"" >> .cargo/config.toml
    fi
    tar pcf vendor.tar .cargo vendor
    rm -rf .cargo vendor

# Extracts vendored dependencies
vendor-extract:
    rm -rf vendor
    tar pxf vendor.tar
