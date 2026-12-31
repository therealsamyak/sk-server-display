//! Heartbeat strips for the Services summary and service rows.

use gpui::{Div, Hsla, ParentElement as _, Styled as _, div, relative};

use crate::metrics::{ServiceHealth, ServiceState};

use super::theme::{Scale, StatusTheme};

pub(super) use crate::metrics::HISTORY_SLOTS;

/// Width of one bar and its gap, in design pixels.
const SLOT_WIDTH: f32 = 7.;

pub(super) fn service_state_color(theme: StatusTheme, state: ServiceState) -> Hsla {
    match state {
        ServiceState::Up => theme.ok(),
        ServiceState::Down => theme.bad(),
        ServiceState::Pending => theme.warn(),
        ServiceState::Maintenance => theme.info(),
        ServiceState::Unknown => theme.track(),
    }
}

/// A compact strip of recent check results for one service, with `slots` bars.
pub(super) fn service_history_strip(
    s: Scale,
    theme: StatusTheme,
    service: &ServiceHealth,
    slots: usize,
    dim: bool,
) -> Div {
    let recent = &service.heartbeats[service.heartbeats.len().saturating_sub(slots)..];
    let mut states = vec![ServiceState::Unknown; slots - recent.len()];
    states.extend(recent.iter().map(|beat| beat.state));
    heartbeat_strip(s, theme, &states, dim)
}

/// A compact strip that shows the worst known service result of each minute.
pub(super) fn service_summary_strip(
    s: Scale,
    theme: StatusTheme,
    states: &[ServiceState; HISTORY_SLOTS],
    dim: bool,
) -> Div {
    heartbeat_strip(s, theme, states, dim)
}

/// Fewer bars make a shorter strip. Each bar keeps its width.
fn heartbeat_strip(s: Scale, theme: StatusTheme, states: &[ServiceState], dim: bool) -> Div {
    let slots = states.len() as f32;
    div()
        .flex_none()
        .w(relative(0.42 * slots / HISTORY_SLOTS as f32))
        .max_w(s(slots * SLOT_WIDTH))
        .h(s(10.))
        .flex()
        .gap(s(1.5))
        .children(states.iter().map(|&state| {
            let color = if dim && state != ServiceState::Unknown {
                theme.faint()
            } else {
                service_state_color(theme, state)
            };
            div().flex_1().min_w_0().h_full().rounded(s(2.)).bg(color)
        }))
}
