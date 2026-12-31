//! Offline candidate analysis. Patches operate on an immutable, explicitly scoped source set.
use super::*;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

const SCHEMAS: &[(&str, &str)] = &[
    ("evidence", include_str!("../schema/evidence.json")),
    (
        "verification-report",
        include_str!("../schema/verification-report.json"),
    ),
    ("expected", include_str!("../schema/expected.json")),
    ("fixture", include_str!("../schema/fixture.json")),
    ("patch", include_str!("../schema/patch.json")),
    ("verify", include_str!("../schema/verify.json")),
];
pub fn schema(name: &str) -> Report {
    let (_, raw) = SCHEMAS
        .iter()
        .find(|(k, _)| *k == name)
        .ok_or("unknown tool schema")?;
    Ok(serde_json::from_str(raw)?)
}

pub fn capabilities() -> Value {
    let mut info = codel::capabilities();
    info["edition"] = json!(crate::upgrade::edition());
    let mut app = Cli::command();
    app.build();
    let commands: BTreeMap<_, _> = app
        .get_subcommands()
        .filter(|cmd| !cmd.is_hide_set())
        .map(|cmd| {
            let flags: Vec<_> = cmd
                .get_arguments()
                .filter(|a| !a.is_hide_set())
                .filter_map(|a| a.get_long())
                .collect();
            (
                cmd.get_name(),
                json!({"flags":flags,"description":cmd.get_about().map(ToString::to_string)}),
            )
        })
        .collect();
    info["tool_schemas"] = json!(SCHEMAS.iter().map(|(k, _)| k).collect::<Vec<_>>());
    info["commands"] = json!(commands);
    info["offline"] = json!([
        "execute",
        "explain",
        "diff",
        "replay",
        "mcp",
        "playground",
        "lsp",
        "schema",
        "capabilities",
        "validate",
        "check",
        "resolve",
        "compile",
        "test",
        "lint",
        "inspect",
        "graph",
        "impact",
        "references",
        "verify",
        "verify-changes",
        "generate-cases",
        "counterexamples",
        "coverage",
        "patch",
        "backtest",
        "migrate"
    ]);
    info["analysis"] = json!({
        "schema_version": 1,
        "lint_analysis": true,
        "conflict_semantics": ["provable_conflict", "potential_conflict", "equivalent", "unknown"],
        "gaps": true,
        "dataflow": true,
        "combinatorial_cases": true,
        "counterexamples": true,
        "unified_impact": true
    });
    info["adapter"] = json!({"protocol":1,"offline":["list","inspect","export","verify"],"live":["import","publish"]});
    info["offline_flag"] = json!("--offline");
    info["effects"] = json!({"execute":"may call providers, commit State and dispatch when enabled","explain":"may call providers and commit State","recover-actions":"live","execute_with_fixture":"offline","explain_with_fixture":"offline"});
    info
}

#[derive(Args)]
pub struct Query {
    #[command(flatten)]
    policy: PolicyArgs,
    /// Qualified ID such as feature.used_tokens or asset.inference_usage.
    #[arg(long)]
    resource: Option<String>,
    /// Derive the effective contracts from resources.yaml without opening connectors.
    #[arg(long, value_name = "FILE")]
    resources: Option<PathBuf>,
    #[arg(conflicts_with = "resource")]
    id: Option<String>,
}
pub fn query(q: Query, kind: &str) -> Report {
    let key = q.resource.or(q.id);
    if kind != "inspect" && kind != "graph" && key.is_none() {
        return Err("specify a qualified resource".into());
    }
    let mut p = q.policy.load()?;
    let snapshot = catalog::load(q.resources.as_deref())?;
    if let Some(c) = &snapshot {
        p = p.with_catalog(c)?;
    }
    if kind == "graph" {
        return Ok(p.dependency_graph(key.as_deref())?);
    }
    let mut result = p.inspect(key.as_deref())?;
    if kind != "inspect" {
        result["node"].as_object_mut().unwrap().remove("definition");
    }
    if kind == "references" {
        result.as_object_mut().unwrap().remove("impact");
    }
    Ok(result)
}

#[derive(Args)]
pub struct ImpactQuery {
    #[command(flatten)]
    policy: PolicyArgs,
    /// Qualified ID such as feature.used_tokens or rule.grade_b_rate.
    #[arg(long)]
    resource: Option<String>,
    /// Candidate policy directory to compute change impact against baseline.
    #[arg(long)]
    against: Option<PathBuf>,
    /// Derive the effective contracts from resources.yaml without opening connectors.
    #[arg(long, value_name = "FILE")]
    resources: Option<PathBuf>,
    #[arg(conflicts_with = "resource")]
    id: Option<String>,
}

pub fn impact(q: ImpactQuery) -> Report {
    let key = q.resource.or(q.id);
    let Some(against) = q.against else {
        let target = key.ok_or("specify a qualified resource")?;
        let mut p = q.policy.load()?;
        if let Some(c) = catalog::load(q.resources.as_deref())? {
            p = p.with_catalog(&c)?;
        }
        return Ok(p.impact_of(&target)?);
    };
    let mut base = q.policy.load()?;
    let mut candidate = q.policy.load_in(&against)?;
    if let Some(c) = catalog::load(q.resources.as_deref())? {
        base = base.with_catalog(&c)?;
        candidate = candidate.with_catalog(&c)?;
    }
    Ok(base.change_impact(&candidate, key.as_deref())?)
}

#[derive(Args)]
pub struct Counterexamples {
    #[command(flatten)]
    policy: PolicyArgs,
    /// Optional candidate policy directory for behavior-change counterexamples.
    #[arg(long)]
    against: Option<PathBuf>,
    /// Optional seed request JSON file relative to the policy root (or absolute path).
    #[arg(
        short = 'f',
        long = "facts",
        visible_alias = "seed",
        value_name = "FILE"
    )]
    facts: Option<PathBuf>,
    /// Optional JSON file describing assertions/constraints to try to violate.
    #[arg(long, value_name = "FILE")]
    constraints: Option<PathBuf>,
    /// Evaluation time in Unix seconds.
    #[arg(long, default_value_t = 0)]
    as_of: i64,
    /// Maximum number of counterexamples to emit (1 to 128).
    #[arg(long, default_value_t = 16, value_parser = clap::value_parser!(u32).range(1..=128))]
    limit: u32,
    /// Derive the effective contracts from resources.yaml without opening connectors.
    #[arg(long, value_name = "FILE")]
    resources: Option<PathBuf>,
}

pub fn counterexamples(args: Counterexamples) -> Report {
    let mut base = args.policy.load()?;
    let mut candidate = args
        .against
        .as_deref()
        .map(|dir| args.policy.load_in(dir))
        .transpose()?;
    if let Some(c) = catalog::load(args.resources.as_deref())? {
        base = base.with_catalog(&c)?;
        if let Some(cand) = candidate.take() {
            candidate = Some(cand.with_catalog(&c)?);
        }
    }
    let resolve_opt =
        |p: Option<PathBuf>| -> std::result::Result<Option<Value>, Box<dyn std::error::Error>> {
            match p {
                Some(path) => {
                    let full = if path.is_absolute() {
                        path
                    } else {
                        args.policy.source.root.join(&path)
                    };
                    Ok(Some(codel::strict_json(&fs::read(full)?)?))
                }
                None => Ok(None),
            }
        };
    let seed = resolve_opt(args.facts)?;
    let constraints = resolve_opt(args.constraints)?;
    Ok(base.generate_counterexamples(
        candidate.as_ref(),
        seed.as_ref(),
        constraints.as_ref(),
        args.as_of,
        args.limit as usize,
    )?)
}

#[derive(Args)]
pub struct GenerateCases {
    #[command(flatten)]
    policy: PolicyArgs,
    /// Optional candidate policy directory; its thresholds and enums are prioritized.
    #[arg(long)]
    against: Option<PathBuf>,
    /// Seed request JSON file relative to the policy root (or absolute path).
    #[arg(
        short = 'f',
        long = "facts",
        visible_alias = "seed",
        value_name = "FILE",
        default_value = "request.json"
    )]
    facts: PathBuf,
    /// Optional JSON file containing an array of requests to exclude.
    #[arg(long, value_name = "FILE")]
    exclude: Option<PathBuf>,
    /// Maximum number of generated cases (1 to 256).
    #[arg(long, default_value_t = 12, value_parser = clap::value_parser!(u32).range(1..=256))]
    limit: u32,
    /// Generate only rule-boundary cases and omit generic perturbations.
    #[arg(long)]
    no_perturbations: bool,
    /// Derive the effective contracts from resources.yaml without opening connectors.
    #[arg(long, value_name = "FILE")]
    resources: Option<PathBuf>,
}

pub fn generate_cases(args: GenerateCases) -> Report {
    let mut base = args.policy.load()?;
    let mut candidate = args
        .against
        .as_deref()
        .map(|dir| args.policy.load_in(dir))
        .transpose()?;
    if let Some(c) = catalog::load(args.resources.as_deref())? {
        base = base.with_catalog(&c)?;
        if let Some(cand) = candidate.take() {
            candidate = Some(cand.with_catalog(&c)?);
        }
    }
    let seed_path = if args.facts.is_absolute() {
        args.facts
    } else {
        args.policy.source.root.join(&args.facts)
    };
    let seed: Value = codel::strict_json(&fs::read(seed_path)?)?;
    let exclude: Vec<Value> = match args.exclude {
        Some(path) => {
            let full = if path.is_absolute() {
                path
            } else {
                args.policy.source.root.join(path)
            };
            let v: Value = codel::strict_json(&fs::read(full)?)?;
            match v {
                Value::Array(arr) => arr,
                _ => return Err("exclude file must contain a JSON array".into()),
            }
        }
        None => Vec::new(),
    };
    Ok(base.generate_boundary_cases(
        candidate.as_ref(),
        &seed,
        &exclude,
        args.limit as usize,
        !args.no_perturbations,
    )?)
}

#[derive(Args)]
pub struct Patch {
    #[command(flatten)]
    policy: PolicyArgs,
    /// Preview only. No file is ever written.
    #[arg(long, required = true)]
    dry_run: bool,
    /// JSON with revision and edits containing file, before and after.
    edits: PathBuf,
    /// Derive the effective contracts from resources.yaml without opening connectors.
    #[arg(long, value_name = "FILE")]
    resources: Option<PathBuf>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edits {
    revision: String,
    edits: Vec<Edit>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    file: String,
    before: String,
    after: String,
    sha256: Option<String>,
}

fn sources(p: &PolicyArgs) -> Result<BTreeMap<String, String>, Box<dyn std::error::Error>> {
    let root = &p.source.root;
    let mut files = codel::resolve_for_format(root, p.source.entry_in(root)?)?;
    files.insert(p.input.clone(), codel::read_source(root, &p.input)?);
    Ok(files)
}
fn compile(p: &PolicyArgs, s: &BTreeMap<String, String>) -> codel::Result<Policy> {
    Policy::from_sources(&[p.source.entry_in(&p.source.root)?], &s[&p.input], s)
}
pub(crate) fn delta(base: &Policy, other: &Policy) -> Value {
    let impact_analysis = base.change_impact(other, None).ok();
    let (changes, impact) = if let Some(ref ia) = impact_analysis {
        (
            ia["changed_resources"].clone(),
            ia["possible_consumers"].clone(),
        )
    } else {
        let old = base.usage_index();
        let new = other.usage_index();
        let mut impact = BTreeSet::new();
        let mut changes = Vec::new();
        for id in old.keys().chain(new.keys()).collect::<BTreeSet<_>>() {
            let (kind, name) = id.split_once('.').unwrap();
            let different = if kind == "registry" {
                let i = name.parse::<usize>().unwrap();
                base.registry().get(i) != other.registry().get(i)
            } else {
                base.definition(kind, name) != other.definition(kind, name)
            };
            if different {
                changes.push(id);
                impact.extend(old.impact(id));
                impact.extend(new.impact(id));
            }
        }
        (json!(changes), json!(impact))
    };
    let mut out = json!({"schema_version":1,"baseline":base.identity(),"candidate":other.identity(),"changed_resources":changes,
      "possible_consumers":impact,"compatibility":base.compatibility(other),"warnings":other.warnings(),"behavior":"unverified"});
    if let Some(ia) = impact_analysis {
        out["impact_analysis"] = ia;
    }
    out
}
pub fn patch(args: Patch) -> Report {
    let edits: Edits = codel_lang::strict_json_rows(&fs::read(&args.edits)?, "edits")?;
    let mut files = sources(&args.policy)?;
    let before = compile(&args.policy, &files)?;
    if before.revision() != edits.revision {
        return Err("stale policy revision".into());
    }
    if edits.edits.is_empty() {
        return Err("empty patch".into());
    }
    use sha2::{Digest, Sha256};
    for e in &edits.edits {
        if let Some(hash) = &e.sha256 {
            let file = files.get(&e.file).ok_or("edit outside resolved policy")?;
            if *hash != format!("{:x}", Sha256::digest(file.as_bytes())) {
                return Err("stale file digest".into());
            }
        }
    }
    let mut touched = BTreeSet::new();
    for edit in edits.edits {
        let source = files
            .get_mut(&edit.file)
            .ok_or("edit outside resolved policy")?;
        if edit.before.is_empty()
            || source.matches(&edit.before).count() != 1
            || edit.before == edit.after
        {
            return Err("edit must uniquely match and change existing text".into());
        }
        *source = source.replacen(&edit.before, &edit.after, 1);
        touched.insert(edit.file);
    }
    let next = compile(&args.policy, &files)?;
    if before.revision() == next.revision() {
        return Err("patch leaves revision unchanged".into());
    }
    let mut report = delta(&before, &next);
    if let Some(c) = catalog::load(args.resources.as_deref())? {
        next.check_catalog(&c)?;
        report["catalog_revision"] = json!(c.revision());
    }
    report["changed_files"] = json!(touched);
    report["dry_run"] = json!(true);
    Ok(report)
}
#[derive(Args)]
pub struct Compare {
    #[command(flatten)]
    policy: PolicyArgs,
    /// Candidate directory.
    #[arg(long)]
    against: PathBuf,
    /// Restrict source changes to these paths, one per flag.
    #[arg(long)]
    allow_file: Vec<String>,
    /// Restrict changed normalized resources.
    #[arg(long)]
    allow_resource: Vec<String>,
    /// Freeze an additional input relative to both policy roots. Use / between components.
    #[arg(long, value_name = "PATH")]
    protect_file: Vec<String>,
    /// Probe integer thresholds in both policies using a seed JSON request.
    #[arg(long, value_name = "FILE")]
    probe_boundaries: Option<PathBuf>,
    /// Fail if probes differ, cannot execute or exceed the sample budget.
    #[arg(long, requires = "probe_boundaries")]
    deny_counterexamples: bool,
    /// Frozen evaluation time for boundary probes, in Unix seconds.
    #[arg(long, requires = "probe_boundaries", default_value_t = 0)]
    probe_as_of: i64,
}

fn protected_digest(root: &Path, path: &str) -> std::io::Result<Option<[u8; 32]>> {
    use sha2::{Digest, Sha256};
    use std::io::{Error, ErrorKind};
    if path.contains(['\\', ':']) || path.split('/').any(|part| matches!(part, "" | "." | "..")) {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "expected a policy-relative protected file",
        ));
    }
    let mut file = root.to_owned();
    let mut parts = path.split('/').peekable();
    while let Some(part) = parts.next() {
        file.push(part);
        // Do not follow links through an intermediate directory either.
        match file.symlink_metadata() {
            Ok(m) if parts.peek().is_some() && m.is_dir() => (),
            Ok(m) if parts.peek().is_none() && m.is_file() => (),
            Ok(_) => {
                return Err(Error::other(
                    "expected a regular protected file without symlinks",
                ))
            }
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        }
    }
    let mut hash = Sha256::new();
    std::io::copy(&mut fs::File::open(file)?, &mut hash)?;
    Ok(Some(hash.finalize().into()))
}

fn probe_boundaries(base: &Policy, candidate: &Policy, path: &Path, as_of: i64) -> Report {
    let bytes = fs::read(path)?;
    let seed = base.parse_facts(&bytes)?;
    candidate.check_request_numbers(&bytes, &[])?;
    if !seed.is_object() {
        return Err("boundary probe seed must be a JSON object".into());
    }
    if base.needs_resources() || candidate.needs_resources() {
        return Err(
            "boundary probes require self-contained policies. Use backtest for frozen observations"
                .into(),
        );
    }
    let mut cases = BTreeSet::new();
    for (name, n) in base
        .integer_thresholds()
        .into_iter()
        .chain(candidate.integer_thresholds())
    {
        for value in [n - 1, n, n + 1] {
            if value.unsigned_abs() <= codel_lang::MAX_INT as u64 {
                cases.insert((name.clone(), value));
            }
        }
    }
    const LIMIT: usize = 128;
    let mut examples = vec![];
    let mut excluded = vec![];
    let tested = cases.len().min(LIMIT);
    for (field, value) in cases.iter().take(LIMIT) {
        let mut facts = seed.clone();
        facts[field] = json!(value);
        let left = base.record_with(facts.clone(), as_of, &Unbound, Default::default(), false);
        let right = candidate.record_with(facts, as_of, &Unbound, Default::default(), false);
        match (&left.result, &right.result) {
            (Ok(a), Ok(b)) => {
                let effects = base.changed_effects(candidate, &left, &right);
                if a != b || !effects.is_empty() {
                    let (fields, outputs) = codel::backtest::changed_fields(a, b);
                    examples.push(json!({"field":field,"value":value,"changed_fields":fields,
                        "output_fields":outputs,"effects":effects,"before":a["outcome"],"after":b["outcome"]}));
                }
            }
            (a, b) => excluded.push(json!({"field":field,"value":value,
                "baseline_error":a.as_ref().err().map(|e| &e.code),
                "candidate_error":b.as_ref().err().map(|e| &e.code)})),
        }
    }
    Ok(
        json!({"as_of":as_of,"tested":tested,"truncated":cases.len()>LIMIT,
        "counterexamples":examples,"excluded":excluded}),
    )
}

pub fn changes(args: Compare) -> Report {
    let mut p = args.policy;
    let mut paths = BTreeSet::from([
        "expected.json".into(),
        "fixtures.json".into(),
        "request.json".into(),
        "resources.yaml".into(),
        "resources.yml".into(),
        "resources.json".into(),
        "bindings.yaml".into(),
        "bindings.yml".into(),
        "bindings.json".into(),
        "catalog.yaml".into(),
        "catalog.yml".into(),
        "catalog.json".into(),
        p.source.default_fixture(&p.source.root)?,
        p.source.default_fixture(&args.against)?,
    ]);
    paths.extend(args.protect_file.iter().cloned());
    let mut protected = BTreeSet::new();
    for path in paths {
        let old = protected_digest(&p.source.root, &path)?;
        let new = protected_digest(&args.against, &path)?;
        if old != new {
            protected.insert(path);
        } else if old.is_none() && args.protect_file.contains(&path) {
            return Err(format!("missing protected file {path}").into());
        }
    }
    let before = sources(&p)?;
    let base = compile(&p, &before)?;
    p.source.root = args.against;
    let after = sources(&p)?;
    let candidate = compile(&p, &after)?;
    let mut report = delta(&base, &candidate);
    let changed: BTreeSet<_> = before
        .keys()
        .chain(after.keys())
        .filter(|n| before.get(*n) != after.get(*n))
        .collect();
    report["changed_files"] = json!(changed);
    report["protected_changes"] = json!(protected);
    let mut unexpected: Vec<_> = protected.iter().map(|s| json!(s)).collect();
    for (field, allow) in [
        ("changed_files", args.allow_file),
        ("changed_resources", args.allow_resource),
    ] {
        if !allow.is_empty() {
            for v in codel_lang::items(&report[field]) {
                if !allow.iter().any(|a| v == a) {
                    unexpected.push(v.clone())
                }
            }
        }
    }
    if let Some(path) = args.probe_boundaries {
        let probes = probe_boundaries(&base, &candidate, &path, args.probe_as_of)?;
        if args.deny_counterexamples
            && (probes["tested"] == 0
                || probes["truncated"] == true
                || !codel_lang::items(&probes["excluded"]).is_empty()
                || !codel_lang::items(&probes["counterexamples"]).is_empty())
        {
            unexpected.push(json!("boundary_probes"));
        }
        report["boundary_probes"] = probes;
    }
    if !unexpected.is_empty() {
        report["unexpected"] = json!(unexpected);
        return Err(Rejected(report).into());
    }
    Ok(report)
}

#[derive(Args)]
pub struct Migration {
    #[command(flatten)]
    policy: PolicyArgs,
    /// Validate and report only.
    #[arg(long, required = true)]
    dry_run: bool,
    /// Originating product release, when known. Never inferred from the language label.
    #[arg(long)]
    from_release: Option<String>,
    /// Target language must be supported by this binary.
    #[arg(long)]
    to: Option<String>,
}
pub fn migrate(args: Migration) -> Report {
    let mut result = json!({"dry_run":true,"schema_version":1});
    let target = &codel::capabilities()["language"]["latest_supported"];
    if args.to.as_deref().is_some_and(|v| v != target) {
        return Err("unsupported migration target".into());
    }
    result["target"] = target.clone();
    result["from_release"] = json!(args.from_release);
    match args.policy.load() {
        Ok(p) => {
            result["revision"] = json!(p.revision());
            result["diagnostics"] = json!(p.warnings());
            let status = if p.warnings().is_empty() {
                "compatible"
            } else if p
                .warnings()
                .iter()
                .all(|w| w["code"] == "deprecated_expression_feature")
            {
                result["hint"] = json!(
                    "Keep id and expression. Remove the deprecated type and method selectors."
                );
                "mechanical"
            } else {
                "review_warnings"
            };
            result["status"] = json!(status);
            Ok(result)
        }
        Err(e) => {
            result["status"] = json!("requires_review");
            let hint=match e.code.as_str(){
                "E_INVALID_VERSION"=>"Check the originating release. Historical language 0.2 cannot be relabelled as 0.1.",
                _ if e.field.contains("actions")=>"Replace string intents with {action: ID}. Review each delivery destination.",
                _=>"Check singular declarations, step and route lists, define external resources in resources.yaml, review null branches and ResourceConfig event time."
            };
            result["diagnostic"] = json!(e);
            result["hint"] = json!(hint);
            Err(Rejected(result).into())
        }
    }
}
