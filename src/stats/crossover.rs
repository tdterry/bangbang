//! You and your coding agents, side by side, over the span the agents' logs cover.

use jiff::Timestamp;
use serde::Serialize;

use super::ShellReport;
use crate::agents::AgentReport;

/// How many shared programs the comparison keeps.
const SHARED: usize = 6;

#[derive(Debug, Clone, Serialize)]
pub struct Crossover {
    /// The span compared: from the agents' first activity of the year to their last.
    pub from: Timestamp,
    pub to: Timestamp,
    /// Commands you typed in the span.
    pub you: usize,
    /// Shell commands your agents ran in it.
    pub agent: usize,
    /// Programs you both ran, the ones that make up most of both your work first.
    pub programs: Vec<Shared>,
    /// Programs run in all, counting each program in a pipeline: what [`Shared`] counts are
    /// shares of.
    pub you_runs: usize,
    pub agent_runs: usize,
    /// `git commit`s: who made more of them.
    pub commits: Shared,
    /// When you typed and when your agents worked (API responses), by weekday (Monday
    /// first) and hour.
    pub you_heatmap: [[usize; 24]; 7],
    pub agent_heatmap: [[usize; 24]; 7],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Shared {
    pub name: String,
    pub you: usize,
    pub agent: usize,
}

/// Compares the two sides. `None` unless both have something in the span.
pub fn build(shell: &ShellReport, agents: &AgentReport) -> Option<Crossover> {
    let window = shell.window.as_ref()?;
    let (from, to) = (agents.first?, agents.last?);
    let you_runs: usize = window.programs.values().sum();
    let agent_runs: usize = agents.programs.values().sum();
    if window.commands == 0 || you_runs == 0 || agent_runs == 0 {
        return None;
    }
    let share = |p: &Shared| p.you as f64 / you_runs as f64 + p.agent as f64 / agent_runs as f64;
    let mut programs: Vec<Shared> = window
        .programs
        .iter()
        .filter_map(|(name, &you)| {
            let &agent = agents.programs.get(name)?;
            Some(Shared {
                name: name.clone(),
                you,
                agent,
            })
        })
        .collect();
    programs.sort_by(|a, b| {
        share(b)
            .total_cmp(&share(a))
            .then_with(|| a.name.cmp(&b.name))
    });
    programs.truncate(SHARED);
    let commit = ("git".to_string(), "commit".to_string());
    Some(Crossover {
        from,
        to,
        you: window.commands,
        agent: agents.shell_commands,
        programs,
        you_runs,
        agent_runs,
        commits: Shared {
            name: "git commit".into(),
            you: window.subcommands.get(&commit).copied().unwrap_or(0),
            agent: agents.subcommands.get(&commit).copied().unwrap_or(0),
        },
        you_heatmap: window.heatmap,
        agent_heatmap: agents.heatmap,
    })
}
