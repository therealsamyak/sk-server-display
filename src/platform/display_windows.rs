//! Windows display helpers: list active displays with their output kind,
//! and find the physical status display.

use std::{collections::HashMap, rc::Rc};

use gpui::{DisplayId, PlatformDisplay};
use windows::Win32::{
    Devices::Display::{
        DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
        DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO,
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

use crate::platform::status_display::{
    DisplayOutputKind, rank_physical_display_candidates, windows_display_uuid,
};

struct ActiveDisplayPath {
    gdi_device_name: [u16; 32],
    friendly_name: String,
    kind: DisplayOutputKind,
}

impl ActiveDisplayPath {
    fn display_description(&self) -> String {
        let device = wide_to_string(&self.gdi_device_name);
        let name = if self.friendly_name.is_empty() {
            device.trim_start_matches(r"\\.\")
        } else {
            &self.friendly_name
        };
        format!("{} \"{name}\"", self.kind.display_kind_label())
    }
}

/// Ranks active Windows paths for displays already enumerated by GPUI.
pub(super) fn find_physical_windows_display<'a>(
    displays: impl Iterator<Item = &'a Rc<dyn PlatformDisplay>>,
    primary: Option<DisplayId>,
) -> Option<(&'a Rc<dyn PlatformDisplay>, String)> {
    let paths = query_active_display_paths()?;
    let monitors: HashMap<_, _> = displays
        .filter_map(|display| Some((display.uuid().ok()?, display)))
        .collect();
    let candidates = paths.iter().filter_map(|path| {
        let &display = monitors.get(&windows_display_uuid(&path.gdi_device_name))?;
        Some((path.kind, primary == Some(display.id()), (display, path)))
    });
    let (display, path) = rank_physical_display_candidates(candidates)?;
    Some((display, path.display_description()))
}

fn output_kind(technology: DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY) -> DisplayOutputKind {
    match technology {
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL
        | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED
        | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED => DisplayOutputKind::BuiltIn,
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INDIRECT_WIRED => DisplayOutputKind::IndirectWired,
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INDIRECT_VIRTUAL
        | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_OTHER => DisplayOutputKind::Virtual,
        _ => DisplayOutputKind::External,
    }
}

/// Counts the active display targets (physical monitors), including each
/// monitor of a clone group. One `HMONITOR` can cover a clone group, so the
/// GPUI display list can show fewer monitors than this count.
pub(super) fn active_display_target_count() -> Option<usize> {
    query_active_path_infos().map(|paths| paths.len())
}

/// Reads the active display paths. Each path joins one source to one target,
/// so clone mode gives one path per monitor.
#[expect(unsafe_code, reason = "GPUI does not expose Win32 display paths")]
fn query_active_path_infos() -> Option<Vec<DISPLAYCONFIG_PATH_INFO>> {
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

fn query_active_display_paths() -> Option<Vec<ActiveDisplayPath>> {
    let mut result = Vec::new();
    for path in query_active_path_infos()? {
        let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
        let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
        if query_display_name(
            DisplayName::Target(&mut target),
            path.targetInfo.adapterId,
            path.targetInfo.id,
        ) && query_display_name(
            DisplayName::Source(&mut source),
            path.sourceInfo.adapterId,
            path.sourceInfo.id,
        ) {
            result.push(ActiveDisplayPath {
                gdi_device_name: source.viewGdiDeviceName,
                friendly_name: wide_to_string(&target.monitorFriendlyDeviceName),
                kind: output_kind(target.outputTechnology),
            });
        }
    }
    Some(result)
}

enum DisplayName<'a> {
    Source(&'a mut DISPLAYCONFIG_SOURCE_DEVICE_NAME),
    Target(&'a mut DISPLAYCONFIG_TARGET_DEVICE_NAME),
}

#[expect(
    unsafe_code,
    reason = "Win32 display paths identify physical and virtual outputs"
)]
fn query_display_name(name: DisplayName<'_>, adapter_id: LUID, id: u32) -> bool {
    let header = |kind, size| DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: kind,
        size,
        adapterId: adapter_id,
        id,
    };
    let packet = match name {
        DisplayName::Source(packet) => {
            packet.header = header(
                DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
            );
            std::ptr::from_mut(packet).cast()
        }
        DisplayName::Target(packet) => {
            packet.header = header(
                DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
            );
            std::ptr::from_mut(packet).cast()
        }
    };
    // SAFETY: each pointer covers a writable packet with the matching header type and size.
    let status = unsafe { DisplayConfigGetDeviceInfo(packet) };
    status == 0
}

fn wide_to_string(wide: &[u16]) -> String {
    let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..end])
}
