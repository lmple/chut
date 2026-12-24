#!/usr/bin/env bash
# Checks the Rust code and the WeeChat script, validates the OpenSpec files and
# runs TLC on every configuration in formal/. Never uses the network.
#
# The first line of a configuration names its module, relative to the
# configuration, and the result that counts as success:
#   \* check: Session.tla pass
#   \* check: ../Session.tla violates NoKeyReuse
set -euo pipefail

readonly jar_url="https://github.com/tlaplus/tlaplus/releases/download/v1.8.0/tla2tools.jar"
readonly jar_sha256="b6cd3c359d6b9f5ee8af6699fb8e0e87606cbbff644954fbe79fd8f4b68da6f7"
readonly jar="tools/tla2tools.jar"

cd "$(dirname "${BASH_SOURCE[0]}")"
jar_path="$PWD/$jar"
work="$(mktemp --directory)"
trap 'rm --recursive --force "$work"' EXIT
failures=0

die() {
  printf 'check.sh: %s\n' "$1" >&2
  exit 1
}

fail() {
  printf 'FAIL  %s: %s\n' "$1" "$2"
  failures=$((failures + 1))
}

require_tools() {
  local tool actual
  for tool in cargo java openspec ruff mypy pytest weechat-headless; do
    command -v "$tool" >/dev/null || die "$tool is not installed"
  done
  if [[ ! -f "$jar" ]]; then
    die "$jar is missing. To download it:
  mkdir --parents tools && curl --fail --location --output $jar $jar_url"
  fi
  actual="$(sha256sum "$jar" | cut --delimiter=' ' --fields=1)"
  [[ "$actual" == "$jar_sha256" ]] || die "$jar has the wrong SHA-256: $actual"
}

# check_command NAME COMMAND...: the command must succeed.
check_command() {
  local name="$1" log="$work/command.log" status=0
  shift
  "$@" >"$log" 2>&1 || status=$?
  if [[ "$status" -eq 0 ]]; then
    printf 'ok    %s\n' "$name"
  else
    fail "$name" "exited with $status"
    cat "$log"
  fi
}

# Exit codes of TLC v1.8.0: 0 is a pass, 12 a violated invariant, 13 a violated
# action or temporal property. Parse and evaluation errors have other codes, so a
# broken file is never taken for a counterexample.
matches() {
  local expected="$1" status="$2" log="$3"
  if [[ "$expected" == "pass" ]]; then
    [[ "$status" -eq 0 ]] &&
      grep --quiet --fixed-strings "No error has been found." "$log"
  else
    [[ "$status" -eq 12 || "$status" -eq 13 ]] &&
      grep --quiet --extended-regexp \
        "^Error: (Invariant|Action property|Temporal property) ${expected#violates } (is|was) violated" "$log"
  fi
}

check_config() {
  local config="$1" header module expected status=0 started states depth
  local log="$work/tlc.log" meta
  header="$(head --lines=1 "$config")"
  if [[ ! "$header" =~ ^\\\*\ check:\ ([^ ]+\.tla)\ (pass|violates\ [A-Za-z0-9_]+)$ ]]; then
    fail "$config" "the first line does not say what to expect"
    return
  fi
  module="$(dirname "$config")/${BASH_REMATCH[1]}"
  expected="${BASH_REMATCH[2]}"
  meta="$(mktemp --directory --tmpdir="$work")"

  started="$SECONDS"
  # Java ignores TMPDIR, and TLC unpacks its standard modules there.
  java -XX:+UseParallelGC "-Djava.io.tmpdir=$work" -cp "$jar_path" tlc2.TLC \
    -workers auto -noGenerateSpecTE -metadir "$meta" \
    -config "$PWD/$config" "$module" >"$log" 2>&1 || status=$?

  if ! matches "$expected" "$status" "$log"; then
    fail "$config" "expected '$expected', TLC exited with $status"
    cat "$log"
    return
  fi
  states="$(sed --quiet --regexp-extended \
    's/^[0-9,]+ states generated, ([0-9,]+) distinct.*/\1/p' "$log" | tail --lines=1)"
  depth="$(sed --quiet --regexp-extended \
    's/^The depth of the complete state graph search is ([0-9,]+)\./\1/p' "$log")"
  printf 'ok    %s: %s (%s distinct states, depth %s, %ss)\n' \
    "$config" "$expected" "$states" "$depth" "$((SECONDS - started))"
}

require_tools
check_command "cargo fmt" cargo fmt --check
check_command "cargo clippy" \
  cargo clippy --locked --offline --all-targets -- --deny warnings
check_command "cargo test" cargo test --locked --offline
check_command "ruff format" ruff format --check
check_command "ruff check" ruff check
check_command "mypy" mypy
check_command "pytest" pytest
check_command "openspec" openspec validate --all --strict --no-interactive
mapfile -t configs < <(find formal -name '*.cfg' | sort)
[[ "${#configs[@]}" -gt 0 ]] || die "no TLC configuration in formal/"
for config in "${configs[@]}"; do
  check_config "$config"
done

if [[ "$failures" -gt 0 ]]; then
  printf '%s check(s) failed\n' "$failures"
  exit 1
fi
printf 'All checks passed\n'
