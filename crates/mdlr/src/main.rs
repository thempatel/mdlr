use anyhow::Result;
use clap::Parser;
use std::path::{Path, PathBuf};

mod check;
mod check_output;
mod check_scope;
mod cli;
mod config;
mod display_scope;
mod git_diff;
mod ignore_commands;
mod ignores_store;
mod impact;
mod json_output;
mod metrics_commands;
mod metrics_rows;
mod path_scope;
mod progress;
mod project;
mod symbol_commands;
mod timing;

use cli::{Cli, Command};
use symbol_commands::{handle_get, handle_ls};

/// Resolve the project root: the explicit root if given, otherwise the
/// nearest directory at or above `start_dir` that holds `.git` (a directory,
/// or a file in a worktree). Falls back to `start_dir`.
pub fn find_project_root(
    start_dir: &Path,
    explicit_root: Option<&Path>,
) -> PathBuf {
    if let Some(root) = explicit_root {
        return root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    }
    let start =
        start_dir.canonicalize().unwrap_or_else(|_| start_dir.to_path_buf());
    start
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .unwrap_or(&start)
        .to_path_buf()
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let root = cli.root;

    match cli.command {
        Command::Check {
            target,
            k,
            pretty,
            format,
            timing,
            all,
            filter,
            quiet,
            cov,
        } => check::handle_check(check::CheckArgs {
            target,
            k,
            pretty,
            format,
            timing,
            all,
            filter,
            quiet,
            cov,
            root,
        }),
        Command::Impact { target, format, quiet } => {
            impact::handle_impact(target, format, quiet, root.as_deref())
        }
        Command::Metrics { command } => {
            metrics_commands::handle_metrics(command, root.as_deref())
        }
        Command::Prompt => handle_prompt(),
        Command::Ls { path, kind, format } => {
            handle_ls(&path, kind, format, root.as_deref())
        }
        Command::Get { symbol, format } => {
            handle_get(&symbol, format, root.as_deref())
        }
        Command::Ignore { metric, symbol, remove, list } => {
            ignore_commands::handle_ignore(
                metric,
                symbol,
                remove,
                list,
                root.as_deref(),
            )
        }
    }
}

fn handle_prompt() -> Result<()> {
    print!("{}", include_str!("prompt.md"));
    Ok(())
}
