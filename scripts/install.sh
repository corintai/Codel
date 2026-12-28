#!/usr/bin/env bash
# Install a verified standalone Codel binary. Compatible with macOS Bash 3.2.
set -euo pipefail

die() { printf 'codel: %s\n' "$*" >&2; exit 1; }

download() {
  curl -q --proto '=https' --proto-redir '=https' -fsSL --retry 3 --connect-timeout 15 --max-time 180 -o "$2" "$1"
}

main() {
  local releases=https://github.com/corintai/Codel/releases
  local dir="" prefix=""
  local version="" suffix="" edition=Standard printed system arch sums record hash archive actual
  while (( $# )); do
    case "$1" in
      --full) suffix=-full; edition=Full; shift ;;
      --prefix)
        [[ $# -ge 2 && $2 = /* ]] || die 'Expected --prefix /absolute/path'
        prefix=$2
        shift 2 ;;
      --version)
        [[ $# -ge 2 && $2 =~ ^v?[0-9]+\.[0-9]+\.[0-9]+$ ]] || die 'Expected --version X.Y.Z'
        version=${2#v}
        shift 2 ;;
      -h|--help)
        echo 'Usage: bash install.sh [--version X.Y.Z] [--full] [--prefix /absolute/path]'
        echo 'Install PREFIX/bin/codel under ~/.corint by default.'
        echo 'Precedence: --prefix, CODEL_INSTALL_DIR (exact bin directory), CORINT_INSTALL_PREFIX.'
        return ;;
      *) die "Unknown argument: $1" ;;
    esac
  done

  if [[ -n $prefix ]]; then
    dir=${prefix%/}/bin
  elif [[ -n ${CODEL_INSTALL_DIR:-} ]]; then
    dir=$CODEL_INSTALL_DIR
    if [[ -n ${CORINT_INSTALL_PREFIX:-} ]]; then
      echo 'codel: CODEL_INSTALL_DIR overrides CORINT_INSTALL_PREFIX. Use --prefix to select a shared root.' >&2
    fi
  elif [[ -n ${CORINT_INSTALL_PREFIX:-} ]]; then
    dir=${CORINT_INSTALL_PREFIX%/}/bin
  else
    [[ ${HOME:-} = /* ]] || die 'Set HOME or pass --prefix /absolute/path.'
    dir=${HOME%/}/.corint/bin
  fi
  [[ $dir = /* && $dir != / && $dir != */../* && $dir != */.. ]] || die 'Expected an absolute executable directory below the filesystem root.'
  case "$(uname -s)" in
    Darwin) system=darwin ;;
    Linux)
      system=linux
      getconf GNU_LIBC_VERSION >/dev/null 2>&1 || die 'Linux requires glibc.'
      ;;
    *) die 'Supported systems are macOS and Linux (glibc).' ;;
  esac
  case "$(uname -m)" in
    x86_64|amd64) arch=x64 ;;
    arm64|aarch64) arch=arm64 ;;
    *) die 'Supported CPUs are x86_64 and ARM64.' ;;
  esac
  mkdir -p "$dir"
  dir=$(cd "$dir" && pwd -P)
  [[ $dir != / ]] || die 'Cannot use / as the executable directory.'
  [[ ! -d $dir/codel && ! -L $dir/codel ]] || die "Invalid destination: $dir/codel"
  [[ ! -d $dir/.codel-standalone.sha256 ]] || die 'Invalid installation record.'
  # Place the temporary binary on the destination filesystem for an atomic rename.
  work=$(mktemp -d "$dir/.codel.XXXXXXXX")
  trap 'rm -rf "$work"' EXIT
  sums=latest/download
  if [[ -n $version ]]; then sums="download/v$version"; fi
  download "$releases/$sums/SHA256SUMS" "$work/sums"
  record=$(awk -v platform="$system-$arch$suffix" '
    NF == 2 && $2 ~ ("^codel-cli-[0-9]+[.][0-9]+[.][0-9]+-" platform "[.]tar[.]gz$") {
      print $1, $2
      count++
    }
    END { if (count != 1) exit 1 }
  ' "$work/sums") || die 'Missing or ambiguous CLI checksum.'
  read -r hash archive <<< "$record"
  [[ $hash =~ ^[0-9a-f]{64}$ ]] || die 'Invalid SHA-256 checksum.'
  if [[ -z $version ]]; then
    version=${archive#codel-cli-}
    version=${version%%-*}
  fi
  [[ $archive = "codel-cli-$version-$system-$arch$suffix.tar.gz" ]] || die 'Unexpected release version.'
  if [[ -n $suffix && -n ${CODEL_EXPECT_FULL_SHA256:-} ]]; then
    [[ $hash = "$CODEL_EXPECT_FULL_SHA256" ]] || die 'Full archive differs from the build pinned in Standard.'
  fi
  download "$releases/download/v$version/$archive" "$work/archive"
  if command -v sha256sum >/dev/null; then
    actual=$(sha256sum < "$work/archive")
  else
    actual=$(shasum -a 256 < "$work/archive")
  fi
  [[ ${actual%% *} = "$hash" ]] || die 'SHA-256 mismatch. Installation stopped.'
  tar -xzOf "$work/archive" "${archive%.tar.gz}/codel" > "$work/codel"
  chmod 755 "$work/codel"
  # Older releases omit the edition. When present it must match the selected archive.
  # Clear the staging directory so the CLI knows this installer supports editions.
  printed=$(CODEL_INSTALL_DIR= "$work/codel" --version) || die 'CLI version check failed.'
  [[ $printed = "codel-cli $version" || $printed = "codel-cli $version ($edition)" ]] ||
    die 'CLI version or edition check failed.'
  # Bind ownership to this binary even when other tools use Cargo in this prefix.
  if command -v sha256sum >/dev/null; then
    actual=$(sha256sum < "$work/codel")
  else
    actual=$(shasum -a 256 < "$work/codel")
  fi
  printf '%s\n' "${actual%% *}" > "$work/owner"
  mv -f "$work/owner" "$dir/.codel-standalone.sha256"
  mv -f "$work/codel" "$dir/codel"
  printf 'Installed Codel %s at %s/codel\n' "$version" "$dir"
  if [[ $(command -v codel || true) != "$dir/codel" ]]; then
    echo 'To use this installation, add this line to your shell profile and run it now:'
    printf "export PATH=%q:\$PATH\n" "$dir"
  fi
}

# Read the entire installer before doing any work when piped to bash.
main "$@"
