#!/usr/bin/env bash
# Tests check.sh on copies of the project, each broken in one way.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
work="$(mktemp --directory)"
trap 'rm --recursive --force "$work"' EXIT
failures=0

# A fresh project that check.sh should accept, with only the probe model, a crate
# without dependencies and an almost empty script, so that these tests stay fast.
new_project() {
  local dir="$work/$1"
  mkdir --parents "$dir/formal" "$dir/tools" "$dir/src" "$dir/tests/python"
  cp "$root/check.sh" "$root/pyproject.toml" "$dir/"
  cp --recursive "$root/openspec" "$dir/"
  cp --recursive "$root/formal/probe" "$dir/formal/"
  cp "$root/tools/tla2tools.jar" "$dir/tools/"
  printf '[package]\nname = "fixture"\nversion = "0.0.0"\nedition = "2024"\n' \
    >"$dir/Cargo.toml"
  printf 'version = 4\n\n[[package]]\nname = "fixture"\nversion = "0.0.0"\n' \
    >"$dir/Cargo.lock"
  printf '//! A crate that passes every check.\n' >"$dir/src/lib.rs"
  printf '"""A script that passes every check."""\n' >"$dir/chut.py"
  printf '"""Tests that pass."""\n\n\ndef test_passes() -> None:\n    """Passes."""\n' \
    >"$dir/tests/python/test_fixture.py"
  printf '%s\n' "$dir"
}

# expect NAME STATUS TEXT DIR: check.sh exits with STATUS and prints TEXT.
expect() {
  local name="$1" want="$2" text="$3" dir="$4" status=0 output
  output="$("$dir/check.sh" 2>&1)" || status=$?
  if [[ "$status" -eq "$want" && "$output" == *"$text"* ]]; then
    printf 'ok    %s\n' "$name"
  else
    printf 'FAIL  %s: exit %s, wanted %s and "%s"\n%s\n' \
      "$name" "$status" "$want" "$text" "$output"
    failures=$((failures + 1))
  fi
}

dir="$(new_project accepted)"
expect "a correct project passes" 0 "All checks passed" "$dir"

dir="$(new_project no-jar)"
rm "$dir/tools/tla2tools.jar"
expect "a missing jar fails and shows the download command" 1 "curl" "$dir"

dir="$(new_project bad-jar)"
printf 'x' >>"$dir/tools/tla2tools.jar"
expect "a changed jar fails" 1 "wrong SHA-256" "$dir"

dir="$(new_project bad-spec)"
mkdir --parents "$dir/openspec/changes/empty"
printf '# Proposal\n' >"$dir/openspec/changes/empty/proposal.md"
expect "an invalid OpenSpec change fails" 1 "FAIL  openspec" "$dir"

dir="$(new_project unformatted)"
printf 'pub fn  f() {}\n' >>"$dir/src/lib.rs"
expect "unformatted code fails" 1 "FAIL  cargo fmt" "$dir"

dir="$(new_project lint)"
printf 'pub fn f(x: bool) -> bool {\n    x == true\n}\n' >>"$dir/src/lib.rs"
expect "a clippy warning fails" 1 "FAIL  cargo clippy" "$dir"

dir="$(new_project failing-test)"
printf '#[test]\nfn fails() {\n    assert_eq!(1, 2);\n}\n' >>"$dir/src/lib.rs"
expect "a failing Rust test fails" 1 "FAIL  cargo test" "$dir"

dir="$(new_project unformatted-script)"
printf 'x  =  1\n' >>"$dir/chut.py"
expect "unformatted Python fails" 1 "FAIL  ruff format" "$dir"

dir="$(new_project script-lint)"
printf '\nimport os\n' >>"$dir/chut.py"
expect "an unused import fails" 1 "FAIL  ruff check" "$dir"

dir="$(new_project script-types)"
printf '\nx: int = "text"\n' >>"$dir/chut.py"
expect "a wrong type in the script fails" 1 "FAIL  mypy" "$dir"

dir="$(new_project test-types)"
printf '    x: int = "text"\n    assert x\n' >>"$dir/tests/python/test_fixture.py"
expect "a wrong type in a test fails" 1 "FAIL  mypy" "$dir"

dir="$(new_project failing-python-test)"
printf '    assert 1 == 2\n' >>"$dir/tests/python/test_fixture.py"
expect "a failing Python test fails" 1 "FAIL  pytest" "$dir"

dir="$(new_project no-python-tests)"
rm "$dir/tests/python/test_fixture.py"
printf '"""Not a test."""\n' >"$dir/tests/python/other.py"
expect "finding no Python test fails" 1 "FAIL  pytest" "$dir"

# Only what check.sh needs before it looks for pytest.
dir="$(new_project no-pytest)"
mkdir "$dir/bin"
for tool in bash dirname mktemp rm cargo java openspec ruff mypy; do
  ln --symbolic "$(command -v "$tool")" "$dir/bin/$tool"
done
PATH="$dir/bin" expect "a missing tool fails and is named" 1 \
  "pytest is not installed" "$dir"

dir="$(new_project violated)"
sed --in-place 's/violates Small/pass/' "$dir/formal/probe/invariant.cfg"
expect "a violation in a configuration that should pass fails" 1 \
  "FAIL  formal/probe/invariant.cfg" "$dir"

dir="$(new_project vacuous)"
sed --in-place 's/ pass$/ violates TypeOK/' "$dir/formal/probe/pass.cfg"
expect "a pass in a configuration that should be violated fails" 1 \
  "FAIL  formal/probe/pass.cfg" "$dir"

dir="$(new_project wrong-property)"
sed --in-place 's/violates Small/violates TypeOK/' "$dir/formal/probe/invariant.cfg"
expect "a violation of another property fails" 1 \
  "FAIL  formal/probe/invariant.cfg" "$dir"

dir="$(new_project prefix)"
sed --in-place 's/violates Small/violates Sma/' "$dir/formal/probe/invariant.cfg"
expect "part of a property's name is not enough" 1 \
  "FAIL  formal/probe/invariant.cfg" "$dir"

dir="$(new_project parse-error)"
sed --in-place 's/^Small == .*/Small == = 2/' "$dir/formal/probe/Probe.tla"
expect "a module that does not parse is not a counterexample" 1 \
  "FAIL  formal/probe/invariant.cfg" "$dir"

dir="$(new_project no-header)"
sed --in-place '1d' "$dir/formal/probe/pass.cfg"
expect "a configuration without an expectation fails" 1 \
  "FAIL  formal/probe/pass.cfg" "$dir"

dir="$(new_project no-configs)"
rm "$dir"/formal/probe/*.cfg
expect "finding no configuration fails" 1 "no TLC configuration" "$dir"

if [[ "$failures" -gt 0 ]]; then
  printf '%s test(s) failed\n' "$failures"
  exit 1
fi
printf 'All tests passed\n'
