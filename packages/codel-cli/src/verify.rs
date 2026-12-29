//! Finite, offline checks. The caller owns both the expected behavior and the domain.
use super::*;

#[derive(Args)]
pub struct Options {
    #[command(flatten)]
    policy: PolicyArgs,
    /// Frozen facts, domains and assertions, version 1.
    #[arg(long)]
    suite: PathBuf,
    /// Evaluate additional candidate directories on exactly the same evidence.
    #[arg(long)]
    candidate: Vec<PathBuf>,
    /// Optional offline provider replies, never dispatch.
    #[arg(long)]
    fixture: Option<PathBuf>,
    /// Derive contracts in memory without opening providers.
    #[arg(long, value_name = "FILE")]
    resources: Option<PathBuf>,
}

pub fn run(opts: Options) -> Report {
    if opts.candidate.len() > 32 {
        return Err("at most 32 candidates".into());
    }
    let bytes = fs::read(&opts.suite)?;
    let f = opts.fixture.as_ref().map(fs::read).transpose()?;
    let baseline = opts.policy.load()?;
    let cat = catalog::for_input(
        opts.resources.as_deref(),
        &opts.policy.source.root,
        Some(&opts.suite),
        &baseline,
    )?;
    let bind = |p: codel::Policy| match &cat {
        Some(c) => p.with_catalog(c),
        None => Ok(p),
    };
    let baseline = bind(baseline)?;
    let candidates = opts
        .candidate
        .iter()
        .map(|root| opts.policy.load_in(root).and_then(bind))
        .collect::<codel::Result<Vec<_>>>()?;
    let mut report = baseline.verify_domain(&candidates, &bytes, f.as_deref())?;
    report["catalog_revision"] = json!(cat.map(|c| c.revision().to_owned()));
    if report["passed"] == true {
        Ok(report)
    } else {
        Err(Rejected(report).into())
    }
}
