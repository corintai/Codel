# Sourced by both package entry points, from the repository root.
connector_names=(postgres mysql risingwave clickhouse redis neo4j file-s3 file-gcs file-oss file-sftp file-hdfs kafka rabbitmq model-xgboost model-lightgbm)
selection=none
npm=false
seen=false
while (( $# )); do
  case "$1" in
    --list-connectors)
      [[ $# == 1 && "$seen" == false && "$npm" == false ]] || exit 2
      printf '%s\n' "${connector_names[@]}"
      exit 0 ;;
    --connectors)
      if [[ $# -lt 2 || "$seen" == true ]]; then
        echo 'Expected one --connectors none|all|<comma-separated names>' >&2
        exit 2
      fi
      seen=true
      selection=$2
      shift ;;
    --npm)
      [[ "$package" == codel-cli && "$npm" == false ]] || exit 2
      npm=true ;;
    *) echo "Unknown argument $1. Use --list-connectors or --connectors none|all|<names>" >&2; exit 2 ;;
  esac
  shift
done
if [[ "$selection" != all && "$selection" != none ]]; then
  selection=$(python3 - "$selection" "${connector_names[@]}" <<'PY'
import difflib, sys
names = sys.argv[2:]
requested = sys.argv[1].split(",")
for item in requested:
    if item not in names or requested.count(item) != 1:
        match = difflib.get_close_matches(item, names, n=1)
        hint = f". Did you mean {match[0]}?" if match and item not in names else ""
        print(f"Invalid or duplicate connector {item!r}{hint}. Use --list-connectors", file=sys.stderr)
        sys.exit(2)
print(",".join(n for n in names if n in requested))
PY
  )
fi

export CODEL_DIST=${CODEL_DIST:-dist}
features=$selection
case "$selection" in
  none) features="" ;;
  all) features=all-connectors ;;
esac
# Keep custom builds out of release staging. Only Standard is published to npm.
if [[ "$selection" != none && "$npm" == true ]]; then
  echo 'Only the standard CLI can be packaged for npm.' >&2
  exit 2
fi
if [[ "$selection" != none && ( "$package" != codel-cli || "$selection" != all ) ]]; then
  CODEL_DIST="$CODEL_DIST/custom/$selection"
fi
cargo build --release --locked -p "$package" --no-default-features --features "$features"
mkdir -p "$CODEL_DIST"
manifest="$CODEL_DIST/connectors.json"
if [[ "$selection" == all && "$package" == codel-cli ]]; then
  manifest="$CODEL_DIST/connectors-full.json"
fi
python3 - "$manifest" "$selection" "${connector_names[@]}" <<'PY'
import json, sys
from pathlib import Path
target, features, *names = sys.argv[1:]
enabled = names if features == "all" else [] if features == "none" else features.split(",")
manifest = dict(builtin=["sqlite","http","file-https","model-http","action-http"],
                enabled=enabled, disabled=[n for n in names if n not in enabled])
Path(target).write_text(json.dumps(manifest, indent=2) + "\n")
PY
