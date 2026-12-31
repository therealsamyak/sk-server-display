//! Windows display helpers: list active displays with their output kind,
//! and find the physical status display.

use gpui::{App, DisplayId};
use uuid::Uuid;
use windows::Win32::{
    Devices::Display::{
        DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
        DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_DEVICE_INFO_TYPE, DISPLAYCONFIG_MODE_INFO,
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED,
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INDIRECT_VIRTUAL,
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INDIRECT_WIRED, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL,
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_OTHER, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED,
        DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
        DISPLAYCONFIG_TARGET_DEVICE_NAME, DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY,
        DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS,
        QueryDisplayConfig,
    },
    Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, LUID},
};

/// Physical outputs, the preferred kind first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum PhysicalOutput {
    BuiltInPanel,
    ExternalMonitor,
    UsbDisplay,
}

impl PhysicalOutput {
    /// Virtual and unknown outputs, such as an indirect display driver, have none.
    fn from_technology(technology: DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY) -> Option<Self> {
        match technology {
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED => Some(Self::BuiltInPanel),
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INDIRECT_WIRED => Some(Self::UsbDisplay),
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INDIRECT_VIRTUAL
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_OTHER => None,
            _ => Some(Self::ExternalMonitor),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::BuiltInPanel => "built-in panel",
            Self::ExternalMonitor => "external monitor",
            Self::UsbDisplay => "USB display",
        }
    }
}

/// The preferred physical display and its description. Of two displays of the
/// same kind, the primary one wins, and then the first.
pub(super) fn find_physical_windows_display(cx: &App) -> Option<(DisplayId, String)> {
    let displays = cx.displays();
    let primary = cx.primary_display().map(|display| display.id());
    let candidates = active_display_paths()?.into_iter().filter_map(|path| {
        let source = read_display_name::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>(
            DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
            path.sourceInfo.adapterId,
            path.sourceInfo.id,
            |packet| &mut packet.header,
        )?;
        let target = read_display_name::<DISPLAYCONFIG_TARGET_DEVICE_NAME>(
            DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            path.targetInfo.adapterId,
            path.targetInfo.id,
            |packet| &mut packet.header,
        )?;
        let output = PhysicalOutput::from_technology(target.outputTechnology)?;
        let uuid = windows_display_uuid(&source.viewGdiDeviceName);
        let display = displays
            .iter()
            .find(|display| display.uuid().is_ok_and(|it| it == uuid))?;
        let mut name = wide_to_string(&target.monitorFriendlyDeviceName);
        if name.is_empty() {
            name = wide_to_string(&source.viewGdiDeviceName).replace(r"\\.\", "");
        }
        let description = format!("{} \"{name}\"", output.label());
        Some((output, display.id(), description))
    });
    candidates
        .min_by_key(|(output, id, _)| (*output, primary != Some(*id)))
        .map(|(_, id, description)| (id, description))
}

/// The display ID of the pinned GPUI, see `generate_uuid` in gpui_windows/src/display.rs.
/// It hashes all 32 UTF-16 code units, including trailing zeros, in big-endian order.
fn windows_display_uuid(name: &[u16; 32]) -> Uuid {
    let bytes = name.map(u16::to_be_bytes);
    Uuid::new_v5(&Uuid::NAMESPACE_DNS, bytes.as_flattened())
}

/// Counts the active display targets (physical monitors), including each
/// monitor of a clone group. One `HMONITOR` can cover a clone group, so the
/// GPUI display list can show fewer monitors than this count.
pub(super) fn active_display_target_count() -> Option<usize> {
    active_display_paths().map(|paths| paths.len())
}

/// Reads the active display paths. Each path joins one source to one target,
/// so clone mode gives one path per monitor.
#[expect(unsafe_code, reason = "GPUI does not expose Win32 display paths")]
fn active_display_paths() -> Option<Vec<DISPLAYCONFIG_PATH_INFO>> {
    // Temporary unsafe for connector types and names. wgpu uses the same Win32 queries.
    // https://github.com/gfx-rs/wgpu/blob/60cef2be828e03ba54e2e1598001b4625c0c2163/wgpu-hal/src/auxil/dxgi/hdr.rs#L296-L351
    for _ in 0..3 {
        let mut path_count = 0u32;
        let mut mode_count = 0u32;
        // SAFETY: both counts are initialized, writable u32s.
        let status = unsafe {
            GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count)
        };
        if status != ERROR_SUCCESS {
            return None;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count.max(1) as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count.max(1) as usize];
        // SAFETY: both initialized buffers cover the mutable element counts.
        let status = unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut path_count,
                paths.as_mut_ptr(),
                &mut mode_count,
                modes.as_mut_ptr(),
                None,
            )
        };
        match status {
            ERROR_SUCCESS => {
                paths.truncate(path_count as usize);
                return Some(paths);
            }
            // A topology change can make the sizes from the first call stale.
            ERROR_INSUFFICIENT_BUFFER => continue,
            _ => return None,
        }
    }
    None
}

/// Reads the names of one end of a display path. `T` is the packet for `kind`,
/// and `header` returns its first field.
#[expect(unsafe_code, reason = "GPUI does not expose Win32 display paths")]
fn read_display_name<T: Default>(
    kind: DISPLAYCONFIG_DEVICE_INFO_TYPE,
    adapter: LUID,
    id: u32,
    header: fn(&mut T) -> &mut DISPLAYCONFIG_DEVICE_INFO_HEADER,
) -> Option<T> {
    let mut packet = T::default();
    *header(&mut packet) = DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: kind,
        size: size_of::<T>() as u32,
        adapterId: adapter,
        id,
    };
    // SAFETY: the pointer covers a writable packet, and its header has the matching type and size.
    let status = unsafe { DisplayConfigGetDeviceInfo(std::ptr::from_mut(&mut packet).cast()) };
    (status == 0).then_some(packet)
}

fn wide_to_string(wide: &[u16]) -> String {
    let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_display_identity_matches_gpui() {
        let mut name = [0; 32];
        for (unit, value) in name.iter_mut().zip(r"\\.\DISPLAY1".encode_utf16()) {
            *unit = value;
        }
        assert_eq!(
            windows_display_uuid(&name).to_string(),
            "78692035-3a04-52f3-a2bf-1133155ae828"
        );
    }
}
