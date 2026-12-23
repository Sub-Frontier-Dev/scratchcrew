#!/bin/sh
# Prints the state of crewhand that this state of scratchcrew is built and tested with: the commit
# or the tag of the dependency crewhand-protocol in app/Cargo.toml. The program crewhand of the
# workers is built at the same state. Needs cargo and jq, and no network.
set -eu
cd "$(dirname "$0")/../app"
cargo metadata --no-deps --offline --format-version 1 |
    jq -er '.packages[].dependencies[] | select(.name == "crewhand-protocol") | .source | capture("[?&](rev|tag)=(?<ref>[^#&]+)").ref'
