#!/bin/sh
# Waits for CircleCI's Mac tests (.circleci/config.yml) on one commit, and fails unless they passed.
#
#   dist/circleci-result.sh COMMIT
#
# Start them first, on main with the parameter `commit`. The project is public there, so this needs no login.
# It gives up after 50 minutes.
set -eu
sha=${1:?which commit?}
api=https://circleci.com/api/v2
project=circleci/UKZEMjA8B4je2oqGjyfq2o/RwgkKxgYETu45oEUpwNXSf

# The newest run on this commit decides. Only main's settings count: another branch could change the tests.
# A failed request counts as no answer yet.
result() {
    for run in $(curl -fsS "$api/project/$project/pipeline" |
        jq -r '.items[] | select(.trigger_parameters.git.branch == "main") | .id'); do
        for workflow in $(curl -fsS "$api/pipeline/$run/workflow" | jq -r '.items[].id'); do
            status=$(curl -fsS "$api/workflow/$workflow/job" |
                jq -r --arg name "test-macos-arm64 $sha" '[.items[] | select(.name == $name)][0].status // empty')
            [ -z "$status" ] || { echo "$status" && return; }
        done
    done
}

tries=0
while [ "$tries" -lt 100 ]; do
    case $(result) in
        success) echo "CircleCI passed on $sha" && exit 0 ;;
        failed | infrastructure_fail | timedout | canceled | unauthorized | not_run | terminated-unknown)
            echo "CircleCI did not pass on $sha" >&2 && exit 1 ;;
    esac
    tries=$((tries + 1))
    sleep "${WAIT:-30}"
done
echo "CircleCI has no result for $sha" >&2
exit 1
