#!/usr/bin/env bash
# Publish all 29 Syathir workspace crates to crates.io in verified topological order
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
      START_FROM="${2:-}"
      shift 2
      ;;
    --delay)
      DELAY_SECS="${2:-10}"
      shift 2
      ;;
    *)
      echo "Unknown option: $1" >&2
      echo "Usage: $0 [--dry-run] [--from <crate-name>] [--delay <seconds>]" >&2
      exit 1
      ;;
  esac
done

# Exact topological DAG order across all 29 crates (dependencies + dev-dependencies)
CRATES=(
  "syathir-core"
  "syathir-contracts"
  "syathir-i18n"
  "syathir-inertia"
  "syathir-orm"
  "syathir-cache"
  "syathir-feature"
  "syathir-pipeline"
  "syathir-queue"
  "syathir-event"
  "syathir-mail"
  "syathir-notify"
  "syathir-schedule"
  "syathir-search"
  "syathir-cli"
  "syathir-seeder"
  "syathir-storage"
  "syathir-http"
  "syathir-auth"
  "syathir-limiter"
  "syathir-module"
  "syathir-resource"
  "syathir-macros"
  "syathir-sign"
  "syathir-telemetry"
  "syathir-test"
  "syathir-validation"
  "syathir-view"
  "syathir"
)

STARTED=false
if [[ -z "$START_FROM" ]]; then
  STARTED=true
fi

TOTAL="${#CRATES[@]}"
INDEX=0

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

  if [[ "$DRY_RUN" == "true" ]]; then
    echo "[$INDEX/$TOTAL] Verifying manifest & package list for $CRATE (dry-run)..."
    cargo package --list -p "$CRATE" --allow-dirty > /dev/null
  else
    echo "[$INDEX/$TOTAL] Publishing $CRATE to crates.io..."
    cargo publish -p "$CRATE"
    if [[ "$INDEX" -lt "$TOTAL" && "$DELAY_SECS" -gt 0 ]]; then
      echo "Waiting ${DELAY_SECS}s for crates.io index propagation..."
      sleep "$DELAY_SECS"
    fi
  fi
done

echo "Done! Processed $TOTAL Syathir workspace crates."
