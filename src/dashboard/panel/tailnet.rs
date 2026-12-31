use super::FeedView;
use super::frame::list_row;
use super::layout::LIST_ROW_GAP;
use crate::dashboard::elements::{centered_row, status_column};
use crate::metrics::{StatusCollector, StatusFeed, TailnetDevice};
use gpui::{Div, div, prelude::*, relative};

/// Tailnet devices without a host card of their own.
pub(super) fn visible_devices<'a>(
    feeds: &[StatusFeed],
    devices: &'a [TailnetDevice],
) -> Vec<&'a TailnetDevice> {
    let has_card = |device: &TailnetDevice| {
        feeds.iter().any(|feed| {
            let collector = &feed.spec.collector;
            let named = collector.tailnet_device_name();
            named.is_some_and(|name| name.eq_ignore_ascii_case(&device.name))
                || device.is_self && matches!(collector, StatusCollector::Local(_))
        })
    };
    devices.iter().filter(|device| !has_card(device)).collect()
}

pub(super) fn tailnet_panel(view: &FeedView, devices: &[TailnetDevice]) -> Div {
    let (s, theme) = (view.s, view.theme);
    let devices = visible_devices(view.feeds, devices);
    let online = devices.iter().filter(|device| device.online).count();
    let fact = format!("{online}/{} online", devices.len());
    let rows = devices.into_iter().map(|device| {
        let details = centered_row()
            .flex_none()
            .max_w(relative(0.6))
            .gap(s(10.))
            .text_color(theme.muted())
            .when(!device.os.is_empty(), |details| {
                details.child(div().min_w_0().truncate().child(device.os.clone()))
            });
        if device.online {
            return list_row(s, view.values.ok(), device.name.clone()).child(details);
        }
        let seen = device.last_seen;
        let seen = seen.map_or_else(|| "offline".into(), |at| view.ago(at));
        list_row(s, theme.faint(), device.name.clone())
            .text_color(theme.muted())
            .child(details.child(div().flex_none().whitespace_nowrap().child(seen)))
    });
    let list = status_column().gap(s(LIST_ROW_GAP)).children(rows);
    view.panel_frame(None, Some(fact), Some(list.into_any_element()))
}
