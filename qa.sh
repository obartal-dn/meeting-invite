#!/usr/bin/env bash
# QA: ./qa.sh [levels or presets] [--update-baseline]
# Runs the QA levels in CONTRIBUTING.md "QA" and prints a markdown report to paste into the PR
# (also saved to target/qa/<UTC time>.md). Exits 1 if any level fails.
#   levels:  build unit cli clippy live tui
#   presets: quick (default) = build unit cli clippy; full = quick + live + tui
# live and tui read your real calendar (meetings-manager login first): read-only calls and dry runs only.
# tui drives the TUI in a private headless herdr session (brew install herdr); it is skipped without herdr.
set -uo pipefail
cd "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

levels=() update=0
for a in "$@"; do
  case "$a" in
    quick) levels+=(build unit cli clippy) ;;
    full) levels+=(build unit cli clippy live tui) ;;
    build|unit|cli|clippy|live|tui) levels+=("$a") ;;
    --update-baseline) update=1 ;;
    -h|--help) sed -n '2,8p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown level '$a' (build unit cli clippy live tui quick full)" >&2; exit 2 ;;
  esac
done
[[ ${#levels[@]} -eq 0 ]] && levels=(build unit cli clippy)

stamp="$(date -u +%Y-%m-%dT%H-%M-%SZ)"
mkdir -p target/qa
report="target/qa/$stamp.md"
log="$(mktemp -d)"
failed=0
rows=() details=()

# run <level> <command...>: output to $log/<level>.txt, status and time to the table
run() {
  local level="$1"; shift
  local t0=$SECONDS
  "$@" >"$log/$level.txt" 2>&1
  local rc=$?
  local secs=$((SECONDS - t0))
  echo "$rc" >"$log/$level.rc"
  echo "$secs" >"$log/$level.secs"
  return $rc
}

# the "test result:" lines summed into "N passed, M failed, K ignored"
counts() {
  grep -E '^test result:' "$1" | awk '{for(i=1;i<=NF;i++){if($(i+1)~/^passed/)p+=$i; if($(i+1)~/^failed/)f+=$i; if($(i+1)~/^ignored/)g+=$i}} END{printf "%d passed, %d failed, %d ignored", p, f, g}'
}

clippy_now() {
  cargo clippy --release --message-format=short 2>&1 | grep -E '^src/.*: warning' | sed -E 's/^([^:]+):[0-9]+:[0-9]+: warning: /\1 | /' | sort
}

for level in "${levels[@]}"; do
  note=""
  case "$level" in
    build)
      run build cargo build --release
      if [[ $(cat "$log/build.rc") -eq 0 ]] && grep -q '^warning' "$log/build.txt"; then echo 1 >"$log/build.rc"; note="compiler warnings (the build must have none)"; fi
      [[ $(cat "$log/build.rc") -eq 0 ]] && note="no warnings" ;;
    unit)
      run unit cargo test --release --no-fail-fast --bins
      note="$(counts "$log/unit.txt")" ;;
    cli)
      args=() names=""
      for f in tests/*.rs; do n="$(basename "$f" .rs)"; [[ "$n" == live ]] || { args+=(--test "$n"); names="$names $n"; }; done
      run cli cargo test --release --no-fail-fast "${args[@]}"
      note="$(counts "$log/cli.txt") (tests/:$names)" ;;
    clippy)
      t0=$SECONDS
      clippy_now >"$log/clippy.now"
      grep -v '^#' tests/clippy-baseline.txt | sort >"$log/clippy.base"
      new="$(comm -13 "$log/clippy.base" "$log/clippy.now")"
      gone="$(comm -23 "$log/clippy.base" "$log/clippy.now")"
      { [[ -n "$new" ]] && printf 'New warnings (not in tests/clippy-baseline.txt):\n%s\n' "$new"
        [[ -n "$gone" ]] && printf 'Fixed (delete these lines from tests/clippy-baseline.txt):\n%s\n' "$gone"; } >"$log/clippy.txt"
      echo $((SECONDS - t0)) >"$log/clippy.secs"
      if [[ $update -eq 1 ]]; then
        { grep '^#' tests/clippy-baseline.txt; cat "$log/clippy.now"; } >"$log/baseline" && mv "$log/baseline" tests/clippy-baseline.txt
        echo 0 >"$log/clippy.rc"; note="baseline rewritten: $(wc -l <"$log/clippy.now" | tr -d ' ') warnings"
      elif [[ -n "$new" ]]; then echo 1 >"$log/clippy.rc"; note="$(grep -c . <<<"$new") new warning(s)"
      else echo 0 >"$log/clippy.rc"; note="no new warnings ($(wc -l <"$log/clippy.now" | tr -d ' ') known)"; [[ -n "$gone" ]] && note="$note; $(grep -c . <<<"$gone") fixed, delete from the baseline"
      fi ;;
    live)
      run live cargo test --release --test live -- --ignored --test-threads=1 --nocapture
      note="$(counts "$log/live.txt")"
      skips="$(grep -c '^skip:' "$log/live.txt")"; [[ "$skips" -gt 0 ]] && note="$note, $skips skipped for missing data" ;;
    tui)
      if ! command -v herdr >/dev/null 2>&1; then
        echo 3 >"$log/tui.rc"; echo 0 >"$log/tui.secs"; : >"$log/tui.txt"; note="herdr is not installed (brew install herdr): not run"
      else
        run tui cargo test --release --test tui -- --ignored --test-threads=1
        note="$(counts "$log/tui.txt"), herdr $(herdr --version | cut -d' ' -f2)"
      fi ;;
  esac
  rc=$(cat "$log/$level.rc")
  # 3 = skipped: shown in the report, not a failure
  status=$([[ $rc -eq 0 ]] && echo pass || { [[ $rc -eq 3 ]] && echo skip || echo FAIL; })
  [[ $rc -ne 0 && $rc -ne 3 ]] && failed=1
  rows+=("| \`$level\` | $status | $(cat "$log/$level.secs") s | $note |")
  if [[ $rc -ne 0 && $rc -ne 3 ]]; then
    details+=("### \`$level\` failed" "" '```' "$(grep -A1 -E 'panicked|^error|^warning|^New|^Fixed' "$log/$level.txt" | grep -v -E '^--$|RUST_BACKTRACE|^error: test failed' | head -40)" '```' "")
  elif [[ "$level" == live ]] && grep -q '^skip:' "$log/live.txt"; then
    details+=("### \`live\` skips" "" '```' "$(grep '^skip:' "$log/live.txt")" '```' "")
  fi
done

{
  echo "## QA report"
  echo
  echo "$(git rev-parse --abbrev-ref HEAD) @ $(git rev-parse --short HEAD)$([[ -n "$(git status --porcelain)" ]] && echo ' + uncommitted changes'), $(date -u '+%Y-%m-%d %H:%M UTC'), $(cargo --version | cut -d' ' -f1-2)"
  echo
  echo "| Level | Result | Time | Detail |"
  echo "|---|---|---|---|"
  printf '%s\n' "${rows[@]}"
  echo
  [[ ${#details[@]} -gt 0 ]] && printf '%s\n' "${details[@]}"
} | tee "$report"
echo "(saved to $report; full logs in $log)" >&2
exit $failed
