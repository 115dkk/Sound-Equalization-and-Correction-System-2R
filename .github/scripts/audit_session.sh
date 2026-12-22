#!/usr/bin/env bash
# One Claude Code session of monthly-audit.yml: runs the prompt on stdin and
# requires the session to write its deliverable.
#
#   audit_session.sh <deliverable> <session log> < prompt
#
# monthly-audit.yml's "Verify workload identity federation" step names the
# environment it needs: ANTHROPIC_* and AUDIT_MODEL, and the ACTIONS_ID_TOKEN_*
# pair GitHub gives a job with id-token: write.
set -euo pipefail

deliverable="$1"
report="$2"
prompt="$(cat)"

# The deliverable may already be in the checkout: TECH_DEBT_AUDIT.md is the
# previous audit, which the skill reads as its baseline and overwrites. A
# session that never writes a new report must not pass on the old file.
baseline_blob=$(git hash-object "$deliverable" 2>/dev/null || echo none)
audited_sha=$(git rev-parse HEAD)

# Any of these outranks federation in the CLI and would bill something other
# than the federated service account.
unset ANTHROPIC_API_KEY ANTHROPIC_AUTH_TOKEN CLAUDE_CODE_OAUTH_TOKEN

# The CLI exchanges the GitHub OIDC token in this file itself and re-reads the
# file whenever it refreshes its Anthropic token, at most ten minutes later. A
# GitHub token lives about five minutes and is accepted once, so a background
# loop writes a fresh one every three minutes for as long as the session runs.
# The loop's output goes to a file rather than this step's log pipe, which a
# leftover sleep would otherwise hold open.
token_dir=$(mktemp -d "$RUNNER_TEMP/anthropic-wif.XXXXXX")
export ANTHROPIC_IDENTITY_TOKEN_FILE="$token_dir/identity-token"

write_identity_token() {
  curl -fsS --retry 3 \
    -H "Authorization: Bearer $ACTIONS_ID_TOKEN_REQUEST_TOKEN" \
    "$ACTIONS_ID_TOKEN_REQUEST_URL&audience=https://api.anthropic.com" \
    | tr -d '\r\n' \
    | sed -n 's/.*"value"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' \
    > "$token_dir/identity-token.next" || return 1
  [ -s "$token_dir/identity-token.next" ] || return 1
  mv -f "$token_dir/identity-token.next" "$token_dir/identity-token"
}

write_identity_token
(
  while sleep 180; do
    write_identity_token ||
      echo "::warning::Could not refresh the GitHub OIDC token; the next attempt is in three minutes."
  done
) > "$token_dir/refresh.log" 2>&1 &
refresh_pid=$!
stop_identity_refresh() {
  kill "$refresh_pid" 2>/dev/null || true
  cat "$token_dir/refresh.log" 2>/dev/null || true
}
trap stop_identity_refresh EXIT

# availableModels names only the audit model, so the session can never drift
# to another one: anything that would switch models ends with an explicit
# error instead. The refresh loop above keeps the OIDC request variables; the
# session itself does not get them. 250 turns, because the codebase keeps
# growing (maintainer, 2026-10-31).
# CLAUDE_CODE_ENABLE_TASKS and CLAUDE_CODE_ENABLE_TODO_TOOLS turn on
# TaskCreate, TaskUpdate and TaskList, which -p sessions leave off, so the
# audit can plan its dimensions and work through them in order.
# --append-system-prompt carries the code-ownership sentence from Anthropic's
# Fable 5.2 prompting guide ("Say who owns the code"): without it the 5.2
# models add to the existing structure and report nearby problems instead of
# judging the design as its owner would. The same guide notes that the
# sentence also makes the model change code nobody asked for, so the prompt
# tells the session that only its report leaves the job and that every change
# it would make goes into a finding instead.
set +e
env -u ACTIONS_ID_TOKEN_REQUEST_TOKEN -u ACTIONS_ID_TOKEN_REQUEST_URL \
CLAUDE_CODE_ENABLE_TASKS=1 CLAUDE_CODE_ENABLE_TODO_TOOLS=1 claude \
  --model "$AUDIT_MODEL" \
  --append-system-prompt "This codebase is yours: what it's for and how it's built are your call, and you'll keep building on it." \
  --effort xhigh \
  --settings "{\"availableModels\": [\"$AUDIT_MODEL\"]}" \
  --permission-mode auto \
  --max-turns 250 \
  -p "$prompt" > "$report" 2>&1
claude_exit=$?
set -e
cat "$report"

# The prompt asks the session not to commit; say so when it did, because its
# report may then describe code main does not have. The commit-baseline job
# tags the audited commit either way.
if [ "$(git rev-parse HEAD)" != "$audited_sha" ]; then
  echo "::warning::The audit session committed on top of the audited commit ${audited_sha}. Check findings marked resolved against that commit."
  git log --oneline "$audited_sha..HEAD" || true
fi

if [ "$claude_exit" -ne 0 ]; then
  echo "::error::The session for ${deliverable} ended with exit code ${claude_exit}: $(tail -n 1 "$report")"
  exit "$claude_exit"
fi

# -p prints only the session's final message, so the deliverable is a file,
# and a missing or unchanged one is a hard failure rather than a quiet gap.
if [ ! -s "$deliverable" ]; then
  echo "::error::The audit session did not produce ${deliverable}."
  exit 1
fi
if [ "$(git hash-object "$deliverable")" = "$baseline_blob" ]; then
  echo "::error::The audit session left ${deliverable} unchanged."
  exit 1
fi
