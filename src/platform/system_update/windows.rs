//! Windows Update Agent queries and the Win32 restart request.

use anyhow::{Context as _, Result, ensure};
use gpui::App;
use windows::{
    Win32::{
        Foundation::{
            ERROR_SUCCESS, GetLastError, HANDLE, LUID, RPC_E_CHANGED_MODE, VARIANT_FALSE,
            WIN32_ERROR,
        },
        Security::{
            AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW,
            SE_PRIVILEGE_ENABLED, SE_SHUTDOWN_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
            TOKEN_QUERY,
        },
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
            Shutdown::{
                InitiateShutdownW, SHTDN_REASON_FLAG_PLANNED, SHTDN_REASON_MAJOR_OPERATINGSYSTEM,
                SHTDN_REASON_MINOR_UPGRADE, SHUTDOWN_ARSO, SHUTDOWN_INSTALL_UPDATES,
                SHUTDOWN_RESTART,
            },
            Threading::{GetCurrentProcess, OpenProcessToken, SetProcessShutdownParameters},
            UpdateAgent::{
                ISystemInformation, IUpdate, IUpdate3, IUpdateSession, SystemInformation,
                UpdateSession, orcSucceeded, orcSucceededWithErrors,
            },
        },
    },
    core::{BSTR, Interface as _, Owned, w},
};
use windows_registry::LOCAL_MACHINE;

use super::{SystemRestartError, SystemUpdateNotice};

/// Category of the Windows product.
/// https://learn.microsoft.com/en-us/intune/configmgr/sum/deploy-use/integrate-windows-update-client-policies
const WINDOWS_PRODUCT: &str = "6964AAB4-C5B5-43BD-A17D-FFB4346A8E1D";
/// Critical updates, security updates, updates, and upgrades, which are feature updates.
/// https://learn.microsoft.com/en-us/previous-versions/windows/desktop/ff357803(v=vs.85)
const SYSTEM_CLASSIFICATIONS: &[&str] = &[
    "E6CF1350-C01B-414D-A61F-263D14D133B4",
    "0FA1201D-4330-4FA8-8AE9-B877473B6441",
    "CD5FFD1E-E932-4E3A-BF74-18BF0B1BBD83",
    "3689BDC8-B205-4AF4-8D4A-A63924C5E9D5",
];
/// Exists while Windows servicing needs a restart.
const REBOOT_PENDING_KEY: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\RebootPending";
const FILE_NOT_FOUND: i32 = 0x8007_0002_u32.cast_signed();
const UNINSTALLED_SOFTWARE: &str = "IsInstalled=0 and IsHidden=0 and Type='Software'";

pub(super) async fn read_waiting_restart() -> Result<Option<SystemUpdateNotice>> {
    let waits = servicing_restart_pending()? || {
        // Declared first, so COM closes after the objects are released.
        let _com = ComApartment::enter()?;
        update_restart_required().context("could not read the Windows Update restart state")?
    };
    Ok(waits.then_some(SystemUpdateNotice::RestartWaiting { installs: true }))
}

/// Finds updates for Windows itself among those that Windows already knows.
pub(super) async fn find_available_update() -> Result<Option<SystemUpdateNotice>> {
    let _com = ComApartment::enter()?;
    find_uninstalled_updates()
        .context("could not search the known Windows updates")
        .map(windows_update_notice)
}

/// Opens Windows Update in the Windows Settings app.
pub(super) fn open_update_screen(cx: &App) {
    cx.open_url("ms-settings:windowsupdate");
}

/// An update that Windows found and has not installed.
struct UninstalledUpdate {
    title: String,
    /// IDs of the categories and of their parents.
    category_ids: Vec<String>,
    /// Windows offers the update as optional and does not install it alone.
    browse_only: bool,
}

/// Selects cumulative, security and feature updates for Windows. Other
/// products, drivers, Defender and the malicious software removal tool have
/// another product or another classification.
fn windows_update_notice(updates: Vec<UninstalledUpdate>) -> Option<SystemUpdateNotice> {
    let titles: Vec<_> = updates
        .into_iter()
        .filter(|update| {
            let has = |id: &&str| {
                let mut ids = update.category_ids.iter();
                ids.any(|category| category.eq_ignore_ascii_case(id))
            };
            !update.browse_only && has(&WINDOWS_PRODUCT) && SYSTEM_CLASSIFICATIONS.iter().any(has)
        })
        .map(|update| update.title)
        .collect();
    (!titles.is_empty()).then_some(SystemUpdateNotice::Available {
        titles,
        has_update_screen: true,
    })
}

fn servicing_restart_pending() -> Result<bool> {
    match LOCAL_MACHINE.open(REBOOT_PENDING_KEY) {
        Ok(_) => Ok(true),
        Err(error) if error.code().0 == FILE_NOT_FOUND => Ok(false),
        Err(error) => Err(error).context("could not read the Windows servicing state"),
    }
}

/// COM on the current thread until drop.
struct ComApartment {
    /// Another library can own the COM mode of a pool thread. Do not end it then.
    entered: bool,
}

impl ComApartment {
    #[expect(unsafe_code, reason = "Windows Update has only a COM interface")]
    fn enter() -> Result<Self> {
        // SAFETY: the call has no pointer arguments. Drop balances each success.
        let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if result == RPC_E_CHANGED_MODE {
            return Ok(Self { entered: false });
        }
        result.ok().context("could not start COM")?;
        Ok(Self { entered: true })
    }
}

impl Drop for ComApartment {
    #[expect(unsafe_code, reason = "Win32 requires balancing CoInitializeEx")]
    fn drop(&mut self) {
        if self.entered {
            // SAFETY: `enter` initialized COM on this thread, and its caller
            // drops every COM object before this value.
            unsafe { CoUninitialize() };
        }
    }
}

/// The caller holds a [`ComApartment`].
#[expect(unsafe_code, reason = "Windows Update has only a COM interface")]
fn update_restart_required() -> windows::core::Result<bool> {
    // SAFETY: COM runs on this thread. The class implements the requested
    // interface, and the returned object releases itself on drop.
    unsafe {
        let information: ISystemInformation =
            CoCreateInstance(&SystemInformation, None, CLSCTX_INPROC_SERVER)?;
        Ok(information.RebootRequired()?.as_bool())
    }
}

/// Searches the local results of the last Windows check. The caller holds a [`ComApartment`].
#[expect(unsafe_code, reason = "Windows Update has only a COM interface")]
fn find_uninstalled_updates() -> Result<Vec<UninstalledUpdate>> {
    // SAFETY: COM runs on this thread. Every object comes from a successful
    // call and releases itself on drop, and each index is below its count.
    unsafe {
        let session: IUpdateSession = CoCreateInstance(&UpdateSession, None, CLSCTX_INPROC_SERVER)?;
        let searcher = session.CreateUpdateSearcher()?;
        // Windows searches online on its own schedule.
        searcher.SetOnline(VARIANT_FALSE)?;
        let result = searcher.Search(&BSTR::from(UNINSTALLED_SOFTWARE))?;
        let code = result.ResultCode()?;
        ensure!(
            code == orcSucceeded || code == orcSucceededWithErrors,
            "the search ended with result {}",
            code.0
        );
        let updates = result.Updates()?;
        (0..updates.Count()?)
            .map(|index| Ok(read_uninstalled_update(&updates.get_Item(index)?)?))
            .collect()
    }
}

/// The caller holds a [`ComApartment`].
#[expect(unsafe_code, reason = "Windows Update has only a COM interface")]
fn read_uninstalled_update(update: &IUpdate) -> windows::core::Result<UninstalledUpdate> {
    // SAFETY: `update` is a live object, the objects from it release
    // themselves on drop, and each index is below the count.
    unsafe {
        let categories = update.Categories()?;
        let mut category_ids = Vec::new();
        for index in 0..categories.Count()? {
            let category = categories.get_Item(index)?;
            category_ids.push(category.CategoryID()?.to_string());
            // A product such as Windows 11 belongs to the Windows product. A
            // category at the top has no parent.
            if let Ok(parent) = category.Parent() {
                category_ids.push(parent.CategoryID()?.to_string());
            }
        }
        Ok(UninstalledUpdate {
            title: update.Title()?.to_string(),
            category_ids,
            browse_only: update.cast::<IUpdate3>()?.BrowseOnly()?.as_bool(),
        })
    }
}

/// Restarts this computer and installs the waiting updates, without closing
/// other apps by force.
#[expect(unsafe_code, reason = "GPUI has no restart request")]
pub(super) async fn request_system_restart(_installs: bool) -> Result<(), SystemRestartError> {
    enable_shutdown_privilege().map_err(|error| {
        let code = WIN32_ERROR::from_error(&error).map_or(error.code().0.cast_unsigned(), |c| c.0);
        SystemRestartError::from_win32_code(code)
    })?;
    // Close this app after the other apps, so that the dashboard is still open
    // if one of them cancels the restart. 0x100 is the last level for apps.
    // SAFETY: the call has no pointer arguments and changes only this process.
    if let Err(error) = unsafe { SetProcessShutdownParameters(0x100, 0) } {
        log::debug!("could not close the dashboard last: {error}");
    }
    // No force flag: other apps can ask about unsaved work.
    // SAFETY: both strings are static, and no machine name means this computer.
    let code = unsafe {
        InitiateShutdownW(
            None,
            w!("Restart to finish a Windows update"),
            0,
            SHUTDOWN_RESTART | SHUTDOWN_INSTALL_UPDATES | SHUTDOWN_ARSO,
            SHTDN_REASON_MAJOR_OPERATINGSYSTEM
                | SHTDN_REASON_MINOR_UPGRADE
                | SHTDN_REASON_FLAG_PLANNED,
        )
    };
    if code == ERROR_SUCCESS.0 {
        Ok(())
    } else {
        Err(SystemRestartError::from_win32_code(code))
    }
}

/// Windows gives users the restart privilege, but a process must turn it on.
#[expect(unsafe_code, reason = "Win32 requires the shutdown privilege")]
fn enable_shutdown_privilege() -> windows::core::Result<()> {
    let mut token = Owned::<HANDLE>::default();
    let mut privilege = LUID::default();
    // SAFETY: the pseudo handle of this process needs no close, the outputs are
    // writable, and `token` closes the handle that it receives.
    unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut *token,
        )?;
        LookupPrivilegeValueW(None, SE_SHUTDOWN_NAME, &mut privilege)?;
    }
    let privileges = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [LUID_AND_ATTRIBUTES {
            Luid: privilege,
            Attributes: SE_PRIVILEGE_ENABLED,
        }],
    };
    // SAFETY: the token is open with the needed access, and the structure
    // holds the one privilege that it counts.
    unsafe {
        AdjustTokenPrivileges(*token, false, Some(&privileges), 0, None, None)?;
        // The call also succeeds when the account does not have the privilege.
        // The last error is then ERROR_NOT_ALL_ASSIGNED.
        GetLastError().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OTHER_PRODUCT: &str = "00000000-0000-0000-0000-000000000001";
    const SECURITY_UPDATES: &str = "0FA1201D-4330-4FA8-8AE9-B877473B6441";
    const DEFINITION_UPDATES: &str = "E0789628-CE08-4437-BE74-2495B842F43B";
    const UPDATE_ROLLUPS: &str = "28BC880E-0592-4CBF-8F95-C79B17911D5F";

    fn update(title: &str, category_ids: &[&str]) -> UninstalledUpdate {
        UninstalledUpdate {
            title: title.into(),
            category_ids: category_ids.iter().map(|id| id.to_lowercase()).collect(),
            browse_only: false,
        }
    }

    fn other_updates() -> Vec<UninstalledUpdate> {
        let mut preview = update("Preview", &[WINDOWS_PRODUCT, SECURITY_UPDATES]);
        preview.browse_only = true;
        vec![
            preview,
            update("Office", &[OTHER_PRODUCT, SECURITY_UPDATES]),
            update("Defender", &[WINDOWS_PRODUCT, DEFINITION_UPDATES]),
            update("Removal tool", &[WINDOWS_PRODUCT, UPDATE_ROLLUPS]),
            update("No classification", &[WINDOWS_PRODUCT]),
            update("No category", &[]),
        ]
    }

    #[test]
    fn windows_list_shows_only_updates_for_windows() {
        assert_eq!(windows_update_notice(Vec::new()), None);
        assert_eq!(windows_update_notice(other_updates()), None);

        let mut updates = other_updates();
        updates.push(update("Cumulative", &[WINDOWS_PRODUCT, SECURITY_UPDATES]));
        updates.push(update(
            "Feature",
            &[WINDOWS_PRODUCT, SYSTEM_CLASSIFICATIONS[3]],
        ));
        assert_eq!(
            windows_update_notice(updates),
            Some(SystemUpdateNotice::Available {
                titles: vec!["Cumulative".into(), "Feature".into()],
                has_update_screen: true,
            })
        );
    }
}
