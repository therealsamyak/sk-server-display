//! Stand-in for the system's updates in desktop QA. Release builds do not have it.
//!
//! `STATUS_DISPLAY_SYSTEM_UPDATE_FIXTURE` names a folder with these files:
//!
//! - `state`: `restart`, `install`, or `available` or `available-no-screen` with one title on
//!   each further line. `fail` is a failed check. Without the file, nothing waits.
//! - `restart-error`: optional Win32 error code for the restart.
//! - `requests`: the app adds one line for each action, and does nothing else.

use std::{
    fs::{self, OpenOptions},
    io::Write as _,
    path::{Path, PathBuf},
};

use super::{SystemRestartError, SystemUpdateNotice};

pub(super) fn system_update_fixture() -> Option<PathBuf> {
    std::env::var_os("STATUS_DISPLAY_SYSTEM_UPDATE_FIXTURE").map(PathBuf::from)
}

pub(super) fn read_system_update_fixture(
    folder: &Path,
) -> anyhow::Result<Option<SystemUpdateNotice>> {
    let Ok(state) = fs::read_to_string(folder.join("state")) else {
        return Ok(None);
    };
    let mut lines = state.lines();
    let kind = lines.next().unwrap_or_default();
    Ok(Some(match kind {
        "restart" => SystemUpdateNotice::RestartWaiting { installs: false },
        "install" => SystemUpdateNotice::RestartWaiting { installs: true },
        "available" | "available-no-screen" => SystemUpdateNotice::Available {
            titles: lines.map(str::to_owned).collect(),
            has_update_screen: kind == "available",
        },
        _ => anyhow::bail!("the fixture check failed"),
    }))
}

pub(super) fn record_system_restart(
    folder: &Path,
    installs: bool,
) -> Result<(), SystemRestartError> {
    record_fixture_request(
        folder,
        if installs {
            "install and restart"
        } else {
            "restart"
        },
    );
    match fs::read_to_string(folder.join("restart-error")) {
        Ok(code) => Err(SystemRestartError::from_win32_code(
            code.trim().parse().expect("a Win32 error code"),
        )),
        Err(_) => Ok(()),
    }
}

pub(super) fn record_fixture_request(folder: &Path, request: &str) {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(folder.join("requests"))
        .and_then(|mut file| writeln!(file, "{request}"))
        .expect("write the fixture request");
}
