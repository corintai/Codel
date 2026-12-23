#!/usr/bin/env bash
# Use a fresh directory so the demo never changes the user's registered plugins.
set -eu
source_dir=$(cd "$(dirname "$0")" && pwd -P)
work=${1:-drools-demo}
umask 077
mkdir -- "$work"
work=$(cd "$work" && pwd -P)
export CORINT_INSTALL_PREFIX="$work/deployment"

# Keep CLI receipts for inspection and show diagnostics on error.
run_step() {
    local log="$work/$1.log"
    shift
    if ! codel "$@" >"$log"; then
        cat "$log" >&2
        exit 1
    fi
}

printf '1. Importing purchase.drl into Codel\n'
run_step package plugin package --source "$source_dir" --output-dir "$work"
archive="$work/drools.tar.gz"
# This digest is for the local build. Verify third-party packages independently.
digest=$(python3 -c 'import hashlib,sys; print(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest())' "$archive")
run_step install plugin install "$archive" --archive-sha256 "$digest" --instance local-review
run_step inspect plugin inspect --instance local-review
run_step import plugin import --instance local-review --scope "$source_dir/purchase.drl" --out "$work/original"
run_step validate repo validate "$work/original"
original="$work/original/policies/drools-purchase"
candidate="$work/candidate"
package="$work/exported"
printf '2. Changing the Codel threshold from 100 to 120\n'
cp -R "$original" "$candidate"
sed 's/facts[.]amount >= 100$/facts.amount >= 120/' "$original/registry.yaml" > "$candidate/registry.yaml"
grep -q 'facts[.]amount >= 120$' "$candidate/registry.yaml"
run_step compile compile --offline --policy "$candidate"

printf '3. Exporting both DRL conditions and verifying the package offline\n'
run_step export plugin export --instance local-review --offline \
    --source "$work/original" --codel "$candidate" --out "$package"
run_step verify plugin verify --instance local-review --offline \
    --source "$work/original" --package "$package"

# Re-import from disk. Both files must match the candidate byte for byte.
drl="$package/native/purchase.drl"
run_step reimport plugin import --instance local-review --scope "$drl" --out "$work/reimported"
diff -r "$candidate" "$work/reimported/policies/drools-purchase"
printf '4. Re-imported policy matches the edited Codel files.\nExported DRL: %s\n' "$drl"
(cd "$work" && { diff -U1 original/.codel/imports/drools-purchase/snapshot/purchase.drl exported/native/purchase.drl || test "$?" -eq 1; })

printf '\n%-8s %-12s %s\n' "amount" "original" "reimported"
for amount in 99 100 110 119 120 121; do
    request="$work/request-$amount.json"
    printf '{"amount":%s}\n' "$amount" > "$request"
    before=$(codel execute --offline --policy "$original" --facts "$request")
    after=$(codel execute --offline --policy "$work/reimported/policies/drools-purchase" --facts "$request")
    python3 -c 'import json, sys
amount, before, after = sys.argv[1:]
print("%-8s %-12s %s" % (amount, json.loads(before)["outcome"], json.loads(after)["outcome"]))' \
        "$amount" "$before" "$after"
done
