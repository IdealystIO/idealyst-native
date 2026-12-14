//! `idealyst design` — design-model tooling outside the design-mcp server.
//!
//! ```text
//! idealyst design vocabulary [--project <dir>] [--out vocabulary.json]
//! ```
//!
//! `vocabulary` builds the project's preview host (as design-mcp does) and
//! writes its vocabulary: every component the project links, in model
//! terms. A live design palette (`design_live::Palette::new(set,
//! Vocabulary::parse(…))`) reads it, and so can anything that checks models
//! for that app (Lumicode's daemon). See `docs/design-live.md`.

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Args as ClapArgs, Subcommand};

#[derive(ClapArgs, Debug)]
pub struct Args {
    #[command(subcommand)]
    pub command: DesignCommand,
}

#[derive(Subcommand, Debug)]
pub enum DesignCommand {
    /// Write the project's design vocabulary as JSON.
    Vocabulary {
        /// The app crate (or a directory inside it). Default: the current
        /// directory.
        #[arg(long)]
        project: Option<PathBuf>,
        /// Where to write it. Default: standard output.
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

pub fn run(args: Args) -> Result<()> {
    match args.command {
        DesignCommand::Vocabulary { project, out } => {
            let dir = match project {
                Some(dir) => dir,
                None => std::env::current_dir().context("the current directory")?,
            };
            let vocab = design_mcp::vocabulary(&dir)?;
            let json = serde_json::to_string_pretty(&vocab).context("serialize the vocabulary")?;
            match out {
                Some(path) => {
                    std::fs::write(&path, json + "\n").with_context(|| format!("write {}", path.display()))?;
                    eprintln!("wrote {} ({} components)", path.display(), vocab.components.len());
                }
                None => println!("{json}"),
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    #[derive(Parser)]
    struct Cli {
        #[command(subcommand)]
        command: DesignCommand,
    }

    #[test]
    fn vocabulary_takes_a_project_and_an_output() {
        let cli = Cli::try_parse_from(["design", "vocabulary", "--project", "apps/lumicode", "--out", "vocabulary.json"]).unwrap();
        let DesignCommand::Vocabulary { project, out } = cli.command;
        assert_eq!(project.as_deref(), Some(std::path::Path::new("apps/lumicode")));
        assert_eq!(out.as_deref(), Some(std::path::Path::new("vocabulary.json")));
        let bare = Cli::try_parse_from(["design", "vocabulary"]).unwrap();
        let DesignCommand::Vocabulary { project, out } = bare.command;
        assert!(project.is_none() && out.is_none(), "the current directory, to standard output");
    }
}
