use std::path::PathBuf;

use anyhow::Result;
use lofty::error::LoftyError;
use log::error;
use serde::{Serialize, ser::Serializer};
use tauri::Runtime;
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
use thiserror::Error;

use crate::plugins::config::get_storage_dir;

/**
 * Create the error type that represents all errors possible in our program
 * Stolen from https://github.com/tauri-apps/tauri/discussions/3913
 */
#[derive(Debug, Error)]
pub enum MuseeksError {
    #[error(transparent)]
    IO(#[from] std::io::Error),

    #[error(transparent)]
    Tauri(#[from] tauri::Error),

    #[error(transparent)]
    Lofty(#[from] LoftyError),

    #[error(transparent)]
    Sqlx(#[from] sqlx::Error),

    #[error(transparent)]
    SqlxMigrate(#[from] sqlx::migrate::MigrateError),

    #[error(transparent)]
    NoSleep(#[from] nosleep::Error),

    #[error("An error occurred while manipulating the config: {0}")]
    Config(String),

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),

    /**
     * Custom errors
     */
    #[error("Playlist not found")]
    PlaylistNotFound,

    #[error("Failed to generate ID for path: {0}")]
    IDGeneration(PathBuf),

    #[allow(dead_code)]
    #[error("Failed to find ID3 tags for path: {0}")]
    ID3NoTags(PathBuf),
}

impl MuseeksError {
    fn variant_name(&self) -> &'static str {
        match self {
            Self::IO(_) => "MuseeksError::IO",
            Self::Tauri(_) => "MuseeksError::Tauri",
            Self::Lofty(_) => "MuseeksError::Lofty",
            Self::Sqlx(_) => "MuseeksError::Sqlx",
            Self::SqlxMigrate(_) => "MuseeksError::SqlxMigrate",
            Self::NoSleep(_) => "MuseeksError::NoSleep",
            Self::Config(_) => "MuseeksError::Config",
            Self::Unknown(_) => "MuseeksError::Unknown",
            Self::PlaylistNotFound => "MuseeksError::PlaylistNotFound",
            Self::IDGeneration(_) => "MuseeksError::IDGeneration",
            Self::ID3NoTags(_) => "MuseeksError::ID3NoTags",
        }
    }

    fn sqlite_code(&self) -> Option<String> {
        if let Self::Sqlx(sqlx::Error::Database(db_err)) = self {
            return db_err.code().map(|c| c.into_owned());
        }
        None
    }
}

/**
 * Let's make anyhow's errors Tauri friendly, so they can be used for commands
 */
impl Serialize for MuseeksError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let msg = self.to_string();
        crate::libs::diagnostics::record_error(
            "ERROR",
            "rust_ipc",
            self.variant_name(),
            &msg,
            Some(format!("{self:#?}")),
            self.sqlite_code(),
            true,
        );
        serializer.serialize_str(msg.as_ref())
    }
}

pub type AnyResult<T, E = MuseeksError> = Result<T, E>;

/**
 * Log an error, show blocking dialog with the error message, then exit the app
 */
pub fn handle_fatal_error<R: Runtime>(app_handle: &tauri::AppHandle<R>, err: MuseeksError) {
    let dump_path = crate::libs::diagnostics::record_error(
        "FATAL",
        "rust_runtime",
        err.variant_name(),
        err.to_string(),
        Some(format!("{err:#?}")),
        err.sqlite_code(),
        true,
    );
    error!("Something went terribly wrong: {:?}", err);
    let log_hint = dump_path
        .map(|p| format!("\n\nDetalle forense guardado en:\n{}", p.display()))
        .unwrap_or_else(|| {
            format!(
                "\n\nLogs en:\n{}",
                crate::libs::diagnostics::get_logs_dir().display()
            )
        });
    let result = app_handle
        .dialog()
        .message(format!(
            "Something went terribly wrong: \"{}\". Resetting HERA may help. If this keeps happening, please report an issue.{log_hint}",
            err
        ))
        .kind(MessageDialogKind::Error)
        .buttons(tauri_plugin_dialog::MessageDialogButtons::OkCancelCustom(
            "Reset settings".to_string(),
            "Exit".to_string(),
        ))
        .blocking_show();

    if result {
        std::fs::remove_dir_all(get_storage_dir()).unwrap_or_else(|e| {
            error!("Failed to reset settings: {:?}", e);
        });
    }

    app_handle.exit(1);
}
