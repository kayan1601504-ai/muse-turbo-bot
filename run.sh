#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
if [ -f .env ]; then set -a; . ./.env; set +a; fi

if [ -x ./muse-turbo-bot ]; then
  exec ./muse-turbo-bot "$@"
elif [ -x ./zaka-rust-bot ]; then
  exec ./zaka-rust-bot "$@"
else
  echo "bot binary not found" >&2
  exit 127
fi
