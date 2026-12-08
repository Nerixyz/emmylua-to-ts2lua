use clap::Parser;
use emmylua_to_ts2lua::cli::CliArgs;
use emmylua_to_ts2lua::convert_workspace_to_file;
use emmylua_to_ts2lua::loader::setup_logger;

fn main() {
    let args = CliArgs::parse();
    setup_logger(args.verbose);

    if let Err(err) = convert_workspace_to_file(
        &args.workspace,
        &args.output,
        args.config,
        args.exclude_pattern,
        args.include_pattern,
    ) {
        eprintln!("Error: {err}");
        std::process::exit(1);
    }
}
