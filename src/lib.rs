#![warn(clippy::pedantic)]
#![allow(clippy::missing_errors_doc)]

pub mod cli;
pub mod emitter;
pub mod extract;
pub mod ir;
pub mod loader;
pub mod types;

use std::path::Path;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConvertError {
    #[error(transparent)]
    Load(#[from] loader::LoadError),
    #[error("failed to write output file {}: {source}", path.display())]
    WriteOutput {
        path: std::path::PathBuf,
        #[source]
        source: std::io::Error,
    },
}

pub fn convert_workspace(
    workspace: &Path,
    config: Option<Vec<std::path::PathBuf>>,
    exclude: Option<Vec<String>>,
    include: Option<Vec<String>>,
) -> Result<String, ConvertError> {
    let analysis = loader::load_workspace(workspace, config, exclude, include)?;
    let ts_file = extract::extract_ts_file(&analysis);
    Ok(emitter::emit_ts_file(&ts_file))
}

pub fn convert_workspace_to_file(
    workspace: &Path,
    output: &Path,
    config: Option<Vec<std::path::PathBuf>>,
    exclude: Option<Vec<String>>,
    include: Option<Vec<String>>,
) -> Result<(), ConvertError> {
    let dts = convert_workspace(workspace, config, exclude, include)?;
    if let Some(parent) = output.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|source| ConvertError::WriteOutput {
            path: output.to_path_buf(),
            source,
        })?;
    }
    std::fs::write(output, dts).map_err(|source| ConvertError::WriteOutput {
        path: output.to_path_buf(),
        source,
    })?;
    Ok(())
}
