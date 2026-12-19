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
    #[arg(long)]
    catalog: Option<PathBuf>,
}

pub fn run(opts: Options) -> Report {
    if opts.candidate.len() > 32 {
        return Err("at most 32 candidates".into());
    }
    let bytes = fs::read(opts.suite)?;
    let f = opts.fixture.as_ref().map(fs::read).transpose()?;
    let cat = opts
        .catalog
        .map(fs::read)
        .transpose()?
        .as_deref()
        .map(codel::ResourceCatalog::from_json)
        .transpose()?;
    let load = |root: &PathBuf| {
        let p = opts.policy.load_in(root)?;
        if let Some(c) = &cat {
            p.with_catalog(c)
        } else {
            Ok(p)
        }
    };
    let baseline = load(&opts.policy.source.root)?;
    let candidates = opts
        .candidate
        .iter()
        .map(load)
        .collect::<codel::Result<Vec<_>>>()?;
    let mut report = baseline.verify_domain(&candidates, &bytes, f.as_deref())?;
    report["catalog_revision"] = json!(cat.map(|c| c.revision().to_owned()));
    if report["passed"] == true {
        Ok(report)
    } else {
        Err(Rejected(report).into())
    }
}
