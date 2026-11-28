use crate::dockerfile::CmdForm;
use crate::plan::{Checkpoint, Plan};
use std::fmt::Write;

const STEP_WIDTH: usize = 52;

/// What the cache lookup found: the position of the last cached step, or why there was no lookup.
pub type CacheView = std::result::Result<Option<usize>, String>;

pub fn text(plan: &Plan, checkpoint_after_secs: u64, tag: Option<&str>, cache: &CacheView) -> String {
    let cached = |i: usize| i > 0 && matches!(cache, Ok(Some(k)) if i <= *k);
    let mut out = String::new();
    let _ = writeln!(out, "boat-build plan for `{}`: {} steps", plan.project, plan.steps.len());
    let _ = writeln!(out, "{:>3}  {:>4}  {:<STEP_WIDTH$}  {:<8}  CHECKPOINT", "#", "LINE", "STEP", "KEY");
    for s in &plan.steps {
        let checkpoint = match s.checkpoint {
            _ if cached(s.index) => "cached".to_string(),
            Checkpoint::None => String::new(),
            Checkpoint::IfSlow => format!("if slower than {checkpoint_after_secs}s"),
            Checkpoint::Forced => format!("yes → {}", s.snapshot),
            Checkpoint::Final => format!("final → {}", s.snapshot),
        };
        let mut step = one_line(s.source.lines().next().unwrap_or(""));
        if let Some(d) = &s.context {
            step = format!("{step} [{} files, {}]", d.files, bytes(d.bytes));
        }
        let _ = writeln!(
            out,
            "{:>3}  {:>4}  {:<STEP_WIDTH$}  {:<8}  {checkpoint}",
            s.index,
            s.line,
            clip(&step),
            &s.key[..8]
        );
    }
    if let Some(start) = &plan.start {
        let cmd = match &start.command {
            CmdForm::Shell(s) | CmdForm::Script(s) => s.clone(),
            CmdForm::Exec(argv) => serde_json::to_string(argv).unwrap_or_default(),
        };
        let _ = writeln!(out, "\nOn every boot: {cmd}  (user {}, in {})", start.user, start.workdir);
    }
    if let Some(tag) = tag {
        let _ = writeln!(out, "Tag: also saved as `{tag}`; start boxes with `boat new --from {tag}`");
    }
    if !plan.warnings.is_empty() {
        let _ = writeln!(out, "\nWarnings:");
        for w in &plan.warnings {
            let _ = writeln!(out, "  {w}");
        }
    }
    let last = plan.steps.len() - 1;
    let _ = match cache {
        Err(why) => writeln!(out, "\nCache lookup skipped ({why}): showing the plan only."),
        Ok(None) | Ok(Some(0)) => writeln!(out, "\nNothing cached: every step runs."),
        Ok(Some(k)) if *k == last => writeln!(out, "\nUp to date: {} is cached; nothing runs.", plan.final_snapshot()),
        Ok(Some(k)) => writeln!(out, "\nSteps 1-{k} cached: the build starts from {}.", plan.steps[*k].snapshot),
    };
    out
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clip(s: &str) -> String {
    if s.chars().count() <= STEP_WIDTH {
        return s.to_string();
    }
    let mut c: String = s.chars().take(STEP_WIDTH - 1).collect();
    c.push('…');
    c
}

pub fn bytes(n: u64) -> String {
    match n {
        n if n >= 1 << 30 => format!("{:.1} GB", n as f64 / (1u64 << 30) as f64),
        n if n >= 1 << 20 => format!("{:.1} MB", n as f64 / (1u64 << 20) as f64),
        n if n >= 1 << 10 => format!("{:.1} KB", n as f64 / 1024.0),
        n => format!("{n} B"),
    }
}
