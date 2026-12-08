use std::path::{Path, PathBuf};
use std::sync::Arc;

use emmylua_code_analysis::{
    EmmyLuaAnalysis, LuaFileInfo, WorkspaceFolder, build_workspace_folders,
    collect_workspace_files, load_configs,
};
use fern::Dispatch;
use log::LevelFilter;
use thiserror::Error;

// Mostly based on emmylua_doc_cli.

#[derive(Debug, Error)]
pub enum LoadError {
    #[error("workspace path does not exist: {0}")]
    MissingWorkspace(PathBuf),
    #[error("failed to resolve current directory: {0}")]
    Io(#[from] std::io::Error),
}

pub fn setup_logger(verbose: bool) {
    let logger = Dispatch::new()
        .format(move |out, message, record| {
            let (color, reset) = match record.level() {
                log::Level::Error => ("\x1b[31m", "\x1b[0m"),
                log::Level::Warn => ("\x1b[33m", "\x1b[0m"),
                log::Level::Info | log::Level::Debug | log::Level::Trace => ("", ""),
            };
            out.finish(format_args!(
                "{}{}: {}{}",
                color,
                record.level(),
                if verbose {
                    format!("({}) {}", record.target(), message)
                } else {
                    message.to_string()
                },
                reset
            ));
        })
        .level(if verbose {
            LevelFilter::Info
        } else {
            LevelFilter::Warn
        })
        .chain(std::io::stderr());

    let _ = logger.apply();
}

fn root_from_configs(config_paths: &[PathBuf], fallback: &Path) -> PathBuf {
    if config_paths.len() == 1 {
        let config_path = &config_paths[0];
        match config_path.canonicalize() {
            Ok(path) => path.parent().unwrap_or(fallback).to_path_buf(),
            Err(err) => {
                log::error!(
                    "Failed to canonicalize config path: \"{}\": {}",
                    config_path.display(),
                    err
                );
                fallback.to_path_buf()
            }
        }
    } else {
        fallback.to_path_buf()
    }
}

pub fn load_workspace(
    workspace: &Path,
    config_paths: Option<Vec<PathBuf>>,
    exclude_pattern: Option<Vec<String>>,
    include_pattern: Option<Vec<String>>,
) -> Result<EmmyLuaAnalysis, LoadError> {
    let cwd = std::env::current_dir()?;
    let main_path = if workspace.is_absolute() {
        workspace.to_path_buf()
    } else {
        cwd.join(workspace)
    };
    if !main_path.exists() {
        return Err(LoadError::MissingWorkspace(main_path));
    }

    let (config_files, config_root): (Vec<PathBuf>, PathBuf) = if let Some(configs) = config_paths {
        let resolved: Vec<PathBuf> = configs
            .into_iter()
            .map(|p| if p.is_absolute() { p } else { cwd.join(p) })
            .collect();
        let root = root_from_configs(&resolved, &main_path);
        (resolved, root)
    } else {
        (
            vec![
                main_path.join(".luarc.json"),
                main_path.join(".emmyrc.json"),
                main_path.join(".emmyrc.lua"),
            ]
            .into_iter()
            .filter(|path| path.exists())
            .collect(),
            main_path.clone(),
        )
    };

    let mut emmyrc = load_configs(config_files, None);
    log::info!(
        "Pre-processing configurations using root: \"{}\"",
        config_root.display()
    );
    emmyrc.pre_process_emmyrc(&config_root);

    let workspace_folders = vec![WorkspaceFolder::new(main_path, false)];
    let mut analysis = EmmyLuaAnalysis::new();
    analysis.update_config(Arc::new(emmyrc));
    analysis.init_std_lib(None);

    let workspace_folders = build_workspace_folders(&workspace_folders, &analysis.emmyrc);
    for folder in &workspace_folders {
        if folder.is_library {
            analysis.add_library_workspace(folder);
        } else {
            analysis.add_main_workspace(folder.root.clone());
        }
    }

    let file_infos = collect_workspace_files(
        &workspace_folders,
        &analysis.emmyrc,
        include_pattern,
        exclude_pattern,
    );
    let files = file_infos
        .into_iter()
        .map(LuaFileInfo::into_tuple)
        .collect();
    analysis.update_files_by_path(files);

    Ok(analysis)
}
