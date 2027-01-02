#!/usr/bin/env bash
# Register this repository's publishing workflows as Trusted Publishers on
# crates.io for every published crate, so they can authenticate with a
# short-lived OIDC token instead of a stored API token. crates.io matches the
# workflow file a run started from, so each crate needs two: publish.yml for a
# run by hand, and nightly-pipeline.yml, which calls publish.yml each night.
#
# Run this again every time a crate is added to ci/crates.txt. An unauthorised
# crate does not fail quietly, because the publish workflow reaches it, is
# refused with 403, and stops, leaving the rest of the release unpublished.
#
# A brand new crate name also has to be published by hand once before this can
# authorise it, because Trusted Publishing tokens are not allowed to create
# crates. Publish it with `cargo publish -p <crate>` from an account that owns
# the others, then run this. A crate crates.io doesn't have yet is skipped, so
# this can be run after each new crate.
# See https://crates.io/docs/trusted-publishing.
#
# Run with a crates.io API token in CARGO_REGISTRY_TOKEN, the name Cargo
# reads, belonging to an owner of the crates:
#
#   CARGO_REGISTRY_TOKEN=cio_xxx bash ci/setup-trusted-publishing.sh
#
# A trusted publisher a crate already has is skipped, so running this more
# than once changes nothing.
# After this has run, the publish workflow needs no token of a person.
set -uo pipefail

: "${CARGO_REGISTRY_TOKEN:?Set CARGO_REGISTRY_TOKEN to a crates.io API token that owns the crates}"

OWNER="51Degrees"
REPO="51degrees-rust"
WORKFLOWS=("publish.yml" "nightly-pipeline.yml")
API="https://crates.io/api/v1/trusted_publishing/github_configs"
CRATES_API="https://crates.io/api/v1/crates"
UA="51degrees-trusted-publishing-setup (support@51degrees.com)"

# The crates to authorise, read from the single list this script and
# ci/publish-crates.sh share, so a crate can never be published without also
# being authorised. Blank lines and comments are skipped.
CRATES_FILE="$(dirname "$0")/crates.txt"
if [ ! -f "$CRATES_FILE" ]; then
  echo "Crate list not found at $CRATES_FILE" >&2
  exit 1
fi
# Read line by line rather than with mapfile, which the bash 3.2 that macOS
# has lacks.
CRATES=()
while IFS= read -r line; do
  CRATES+=("$line")
done < <(grep -vE '^[[:space:]]*(#|$)' "$CRATES_FILE")
if [ "${#CRATES[@]}" -eq 0 ]; then
  echo "Crate list $CRATES_FILE names no crates" >&2
  exit 1
fi

# Returns 0 when one of the crate's github configs names this owner, repository
# and the workflow given, 1 when none does, and 2 when the configs cannot be
# listed. Each config is put on its own line so the three are matched within one config. The
# owner and repository ignore case, as crates.io does when it matches them.
already_configured() {
  local configs
  configs=$(curl -fsS -H "User-Agent: $UA" -H "Authorization: $CARGO_REGISTRY_TOKEN" \
    "$API?crate=$1" 2>/dev/null) || return 2
  printf '%s' "$configs" | tr '{' '\n' \
    | grep -i "\"repository_owner\":\"$OWNER\"" \
    | grep -i "\"repository_name\":\"$REPO\"" \
    | grep "\"workflow_filename\":\"$2\"" >/dev/null
}

# Returns 0 when crates.io answers that it has no such crate. Any other
# answer, or none, is not that.
not_published() {
  [ "$(curl -sS -o /dev/null -w '%{http_code}' -H "User-Agent: $UA" "$CRATES_API/$1" 2>/dev/null)" = "404" ]
}

failures=0
missing=0
for crate in "${CRATES[@]}"; do
  if not_published "$crate"; then
    echo "- $crate: not on crates.io yet, skipping. Run this again once it is."
    missing=$((missing + 1))
    continue
  fi
  for workflow in "${WORKFLOWS[@]}"; do
    already_configured "$crate" "$workflow"
    case $? in
      0)
        echo "= $crate, $workflow: trusted publisher already configured, skipping"
        continue
        ;;
      2)
        echo "! $crate, $workflow: FAILED -> could not list its trusted publishers"
        failures=$((failures + 1))
        continue
        ;;
    esac
    body=$(printf '{"github_config":{"crate":"%s","repository_owner":"%s","repository_name":"%s","workflow_filename":"%s","environment":null}}' \
      "$crate" "$OWNER" "$REPO" "$workflow")
    resp=$(curl -sS -X POST -H "User-Agent: $UA" -H "Authorization: $CARGO_REGISTRY_TOKEN" \
      -H "Content-Type: application/json" -d "$body" "$API" 2>&1)
    if echo "$resp" | grep -q '"github_config"'; then
      echo "+ $crate, $workflow: trusted publisher registered"
    else
      echo "! $crate, $workflow: FAILED -> $resp"
      failures=$((failures + 1))
    fi
  done
done

echo
if [ "$failures" -gt 0 ]; then
  echo "Trusted publishing setup finished with $failures failure(s)."
  exit 1
fi
if [ "$missing" -gt 0 ]; then
  echo "Trusted publishing configured for all crates but the $missing not on crates.io yet."
  exit 0
fi
echo "Trusted publishing configured for all crates."
