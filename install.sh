#!/bin/sh
# Installs the matyan binary from a GitHub release, on Linux or macOS:
#
#   curl -fsSL https://raw.githubusercontent.com/GhevondW/Matyan/main/install.sh | sh
#
# It picks the archive for this OS and CPU, checks it against the release's SHA256SUMS,
# and copies the binary into a directory you own (no sudo). Settings, all optional:
#
#   MATYAN_VERSION      the version to install, such as 0.1.0 (default: the latest release)
#   MATYAN_INSTALL_DIR  where to put the binary (default: ~/.local/bin)
#   MATYAN_TARGET       the target triple, if detection picks the wrong one
#   MATYAN_BASE_URL     the releases URL (default: https://github.com/GhevondW/Matyan/releases);
#                       a file:// URL with the same layout works for testing
#
# On Windows, use install.ps1.

set -eu

say() { printf 'matyan-install: %s\n' "$*"; }
die() { printf 'matyan-install: error: %s\n' "$*" >&2; exit 1; }

# Downloads $1 to the file $2.
fetch() {
    if command -v curl >/dev/null 2>&1; then
        curl --proto '=https,file' -fsSL -o "$2" "$1" || die "could not download $1"
    elif command -v wget >/dev/null 2>&1; then
        case "$1" in file://*) die "wget cannot read $1; install curl" ;; esac
        wget -q -O "$2" "$1" || die "could not download $1"
    else
        die "curl or wget is required"
    fi
}

# Prints the SHA-256 of the file $1.
sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | cut -d ' ' -f 1
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | cut -d ' ' -f 1
    else
        die "sha256sum or shasum is required to verify the download"
    fi
}

# Prints the target triple of this machine.
detect_target() {
    os="$(uname -s)"
    arch="$(uname -m)"
    case "$arch" in
        x86_64 | amd64) arch=x86_64 ;;
        aarch64 | arm64) arch=aarch64 ;;
        *) die "no release binary for the CPU $arch; build it from source (see the README)" ;;
    esac
    case "$os" in
        Linux) echo "$arch-unknown-linux-musl" ;;
        Darwin)
            # A shell under Rosetta reports x86_64 on Apple silicon: install the native binary.
            if [ "$arch" = x86_64 ] && [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || echo 0)" = 1 ]; then
                arch=aarch64
            fi
            echo "$arch-apple-darwin"
            ;;
        MINGW* | MSYS* | CYGWIN* | Windows_NT) die "on Windows, use install.ps1 (see the README)" ;;
        *) die "no release binary for $os; build it from source (see the README)" ;;
    esac
}

main() {
    base="${MATYAN_BASE_URL:-https://github.com/GhevondW/Matyan/releases}"
    base="${base%/}"
    dir="${MATYAN_INSTALL_DIR:-${HOME:?HOME is not set}/.local/bin}"
    case "$dir" in ?*/) dir="${dir%/}" ;; esac
    target="${MATYAN_TARGET:-$(detect_target)}"
    version="${MATYAN_VERSION:-}"
    version="${version#v}"
    if [ -n "$version" ]; then
        url="$base/download/v$version"
    else
        url="$base/latest/download"
    fi

    tmp="$(mktemp -d 2>/dev/null || mktemp -d -t matyan)"
    trap 'rm -rf "$tmp"' EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM

    say "downloading SHA256SUMS from $url"
    fetch "$url/SHA256SUMS" "$tmp/SHA256SUMS"
    # A line is "<sha256>  <file>"; the file names carry the version, so the latest
    # release's SHA256SUMS also tells which version it is.
    line="$(grep -E "^[0-9a-f]{64}  matyan-[0-9A-Za-z.+-]+-$target\\.tar\\.gz\$" "$tmp/SHA256SUMS" | head -n 1 || true)"
    [ -n "$line" ] || die "no archive for $target in $url/SHA256SUMS"
    expected="${line%% *}"
    archive="${line##* }"
    name="${archive%.tar.gz}"
    if [ -n "$version" ] && [ "$name" != "matyan-$version-$target" ]; then
        die "SHA256SUMS lists $archive, expected matyan-$version-$target.tar.gz"
    fi

    say "downloading $archive"
    fetch "$url/$archive" "$tmp/$archive"
    actual="$(sha256_of "$tmp/$archive")"
    [ "$actual" = "$expected" ] || die "checksum mismatch for $archive: expected $expected, got $actual"
    say "checksum verified (sha256 $actual)"

    tar -xzf "$tmp/$archive" -C "$tmp" || die "could not unpack $archive"
    [ -f "$tmp/$name/matyan" ] || die "$archive has no $name/matyan"

    mkdir -p "$dir" || die "could not create $dir"
    # Copy, then rename over the old binary: a running matyan keeps working.
    cp "$tmp/$name/matyan" "$dir/.matyan.new.$$" || die "could not write to $dir"
    chmod 755 "$dir/.matyan.new.$$"
    mv -f "$dir/.matyan.new.$$" "$dir/matyan" || die "could not install $dir/matyan"
    installed="$("$dir/matyan" --version)" || die "installed $dir/matyan, but it does not run"
    say "installed $installed to $dir/matyan"

    case ":${PATH:-}:" in
        *":$dir:"*)
            found="$(command -v matyan 2>/dev/null || true)"
            if [ -n "$found" ] && [ "$found" != "$dir/matyan" ]; then
                say "note: $found comes first on your PATH"
            fi
            ;;
        *)
            say "$dir is not on your PATH; add it, for example in ~/.profile or your shell's rc file:"
            say "  export PATH=\"$dir:\$PATH\""
            ;;
    esac
}

main "$@"
