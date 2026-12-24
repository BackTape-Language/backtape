#!/bin/sh
# Waits for CircleCI's Mac tests (.circleci/config.yml) on one commit, and fails unless they passed.
#
#   dist/circleci-result.sh COMMIT
#
# The project is public there, so this needs no login. It gives up after 50 minutes.
set -eu
sha=${1:?which commit?}
api=https://circleci.com/api/v2
project=circleci/UKZEMjA8B4je2oqGjyfq2o/RwgkKxgYETu45oEUpwNXSf

tries=0
while [ "$tries" -lt 100 ]; do
    # The newest run on this commit decides. A failed request counts as no answer yet.
    id=$(curl -fsS "$api/project/$project/pipeline" |
        jq -r --arg sha "$sha" '[.items[] | select(.trigger_parameters.git.checkout_sha == $sha)][0].id // empty') || id=
    status=
    if [ -n "$id" ]; then
        status=$(curl -fsS "$api/pipeline/$id/workflow" |
            jq -r '[.items[] | select(.name == "mac")][0].status // empty') || status=
    fi
    case $status in
        success) echo "CircleCI passed on $sha" && exit 0 ;;
        failed | error | canceled | unauthorized | not_run) echo "CircleCI: $status on $sha" >&2 && exit 1 ;;
    esac
    tries=$((tries + 1))
    sleep "${WAIT:-30}"
done
echo "CircleCI has no result for $sha" >&2
exit 1
