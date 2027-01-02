#!/usr/bin/env bash
# Add another person to Kyber, kept apart from you. Safe to re-run.
#
#   ./scripts/kyber-add-user.sh rachel          set rachel up (they type their own password)
#   ./scripts/kyber-add-user.sh rachel verify   only check that you're still kept apart
#
# Run it as yourself on the machine with Synapse, after step 2 and with the model server up.
# All the logic is in gateway/kyber_user.py.
set -euo pipefail
name="${1:?usage: kyber-add-user.sh NAME [verify]}"
exec python3 "$(dirname "$0")/../gateway/kyber_user.py" "${2:-add}" "$name"
