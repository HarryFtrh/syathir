#!/usr/bin/env bash
# Publish all 9 Syathir v3 workspace crates to crates.io in verified topological order
# (respecting both [dependencies] and [dev-dependencies] without cycles).
#
# Usage:
#   bash scripts/publish.sh --dry-run
#   bash scripts/publish.sh
#   bash scripts/publish.sh --from syathir-http --delay 15

set -euo pipefail

DRY_RUN=false
START_FROM=""
DELAY_SECS=10

while [[ $# -gt 0 ]]; do
  case "$1" in
    --dry-run)
      DRY_RUN=true
      shift
      ;;
    --from)
      if [[ $# -lt 2 || -z "${2:-}" ]]; then
        echo "Error: --from requires a crate name argument" >&2
        echo "Usage: $0 [--dry-run] [--from <crate-name>] [--delay <seconds>]" >&2
        exit 1
      fi
      START_FROM="$2"
      shift 2
      ;;
    --delay)
      if [[ $# -lt 2 || -z "${2:-}" ]]; then
        echo "Error: --delay requires a numeric seconds argument" >&2
        echo "Usage: $0 [--dry-run] [--from <crate-name>] [--delay <seconds>]" >&2
        exit 1
      fi
      DELAY_SECS="$2"
      shift 2
      ;;
    *)
      echo "Unknown option: $1" >&2
      echo "Usage: $0 [--dry-run] [--from <crate-name>] [--delay <seconds>]" >&2
      exit 1
      ;;
  esac
done

# Exact topological DAG order across all 9 v3 workspace crates
CRATES=(
  "syathir-core"
  "syathir-redis"
  "syathir-macros"
  "syathir-orm"
  "syathir-http"
  "syathir-auth"
  "syathir-services"
  "syathir"
  "syathir-cli"
)

STARTED=false
if [[ -z "$START_FROM" ]]; then
  STARTED=true
fi

TOTAL="${#CRATES[@]}"
INDEX=0

cleanup_cli_docs() {
  rm -rf crates/syathir-cli/docs
}
trap cleanup_cli_docs EXIT

for CRATE in "${CRATES[@]}"; do
  INDEX=$((INDEX + 1))

  if [[ "$STARTED" == "false" ]]; then
    if [[ "$CRATE" == "$START_FROM" ]]; then
      STARTED=true
    else
      echo "[$INDEX/$TOTAL] Skipping $CRATE (waiting for --from $START_FROM)"
      continue
    fi
  fi

  if [[ "$CRATE" == "syathir-cli" ]]; then
    mkdir -p crates/syathir-cli/docs
    cp docs/*.md crates/syathir-cli/docs/
  fi

  if [[ "$DRY_RUN" == "true" ]]; then
    echo "[$INDEX/$TOTAL] Verifying manifest & package list for $CRATE (dry-run)..."
    cargo package --list -p "$CRATE" --allow-dirty > /dev/null
  else
    echo "[$INDEX/$TOTAL] Publishing $CRATE to crates.io..."
    if [[ "$CRATE" == "syathir-cli" ]]; then
      cargo publish -p "$CRATE" --allow-dirty
    else
      cargo publish -p "$CRATE"
    fi
    if [[ "$INDEX" -lt "$TOTAL" && "$DELAY_SECS" -gt 0 ]]; then
      echo "Waiting ${DELAY_SECS}s for crates.io index propagation..."
      sleep "$DELAY_SECS"
    fi
  fi

  if [[ "$CRATE" == "syathir-cli" ]]; then
    cleanup_cli_docs
  fi
done

if [[ "$STARTED" == "false" ]]; then
  echo "Error: --from crate '$START_FROM' did not match any crate in CRATES." >&2
  exit 1
fi

echo "Done! Processed $TOTAL Syathir workspace crates."
