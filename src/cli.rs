use std::path::PathBuf;

use clap::Parser;

#[derive(Debug, Parser)]
#[command(
    name = "emmylua-to-ts2lua",
    version,
    about = "Convert EmmyLua metadata files into TypeScriptToLua (.d.ts) declarations"
)]
pub struct CliArgs {
    /// Path to the ``EmmyLua`` workspace directory
    pub workspace: PathBuf,

    /// Path to the output .d.ts file
    #[arg(short, long)]
    pub output: PathBuf,

    /// Optional configuration file paths (.emmyrc.json, .luarc.json)
    #[arg(short, long, value_delimiter = ',')]
    pub config: Option<Vec<PathBuf>>,

    /// Comma-separated list of exclude globs
    #[arg(long = "exclude", alias = "ignore", value_delimiter = ',')]
    pub exclude_pattern: Option<Vec<String>>,

    /// Comma-separated list of include globs
    #[arg(long = "include", value_delimiter = ',')]
    pub include_pattern: Option<Vec<String>>,

    /// Enable verbose logging
    #[arg(short, long)]
    pub verbose: bool,
}
