//! `holdline`: the agent on each worker and ingress node of a virtax cluster.

mod announce;
mod beats;
mod cluster;
mod command;
mod config;
mod flows;
mod follow;
mod host;
mod ingress;
mod keep;
mod links;
mod node;
#[cfg(test)]
mod packets;
mod programs;
mod pulse;
mod queue;
mod raw;
mod run;
mod seal;
mod state;
mod takeover;
mod view;
mod wake;

use std::path::PathBuf;

use anyhow::bail;

const FILE: &str = "/etc/holdline/holdline.toml";

const USAGE: &str = "\
holdline run [FILE]    keep this node's part (FILE is /etc/holdline/holdline.toml unless given)
holdline status        who has which address, and what became of the packets on this node; --json for programs
holdline undo          take everything of holdline's off this node";

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "holdline=info".into()),
        )
        .with_ansi(false)
        .init();
    let words: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["run"] => run::run(&config::Config::read(&PathBuf::from(FILE))?),
        ["run", file] => run::run(&config::Config::read(&PathBuf::from(file))?),
        ["status"] => {
            println!("{}", state::read()?.told(std::time::SystemTime::now()));
            for (what, count) in programs::counts()? {
                println!("{count:>12}  {what}");
            }
            Ok(())
        }
        ["status", "--json"] => {
            let counts = programs::counts()?
                .into_iter()
                .map(|(what, count)| (what.into(), count.into()));
            let said = state::Said {
                state: state::read()?,
                packets: counts.collect(),
            };
            println!("{}", serde_json::to_string_pretty(&said)?);
            Ok(())
        }
        ["undo"] => {
            host::undo()?;
            programs::undo()?;
            queue::undo()
        }
        _ => bail!("usage:\n{USAGE}"),
    }
}
