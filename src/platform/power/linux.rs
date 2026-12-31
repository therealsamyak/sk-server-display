use std::{sync::Mutex, time::Duration};

use anyhow::{Context as _, Result, anyhow, bail};
use ashpd::{
    desktop::inhibit::{InhibitFlags, InhibitOptions, InhibitProxy},
    zbus::{
        self, Connection, Proxy,
        proxy::{Builder, CacheProperties},
    },
};
use futures_lite::{StreamExt as _, future::race};

use super::{BatteryReading, IdleRequest, battery::BatteryPowerState};

mod display;
pub(crate) use display::set_display_power;

const PORTAL_DEADLINE: Duration = Duration::from_secs(5);

pub(crate) fn connected_display_count(cx: &gpui::App) -> usize {
    cx.displays().len()
}

pub(crate) fn display_sleep_power_limit() -> Option<String> {
    None
}

/// A Linux desktop locks after its idle time, which the app can block.
pub(crate) fn stay_signed_in_supported() -> bool {
    true
}

/// Reads the system battery from UPower's combined display device.
pub(super) async fn read_battery_status() -> Option<BatteryReading> {
    read_upower_battery().await.unwrap_or_else(|error| {
        log::debug!("could not read local battery status: {error}");
        None
    })
}

/// The system bus for the battery, which stays open between two readings.
async fn battery_bus() -> zbus::Result<Connection> {
    static BUS: Mutex<Option<Connection>> = Mutex::new(None);
    let lock = || {
        BUS.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    let open = lock().clone().filter(|bus| !bus.is_closed());
    if let Some(bus) = open {
        return Ok(bus);
    }
    let bus = zbus::connection::Builder::system()?
        .method_timeout(Duration::from_secs(2))
        .build()
        .await?;
    *lock() = Some(bus.clone());
    Ok(bus)
}

async fn read_upower_battery() -> zbus::Result<Option<BatteryReading>> {
    const UPOWER: &str = "org.freedesktop.UPower";
    const DISPLAY_DEVICE: &str = "/org/freedesktop/UPower/devices/DisplayDevice";
    const CHARGING: u32 = 1;
    let bus = battery_bus().await?;
    let power = dbus_proxy(&bus, UPOWER, "/org/freedesktop/UPower", UPOWER).await?;
    let interface = "org.freedesktop.UPower.Device";
    let device = dbus_proxy(&bus, UPOWER, DISPLAY_DEVICE, interface).await?;
    let on_battery: bool = power.get_property("OnBattery").await?;
    if !device.get_property::<bool>("IsPresent").await? {
        let mains = (!on_battery).then(BatteryReading::without_battery);
        return Ok(mains.flatten());
    }
    let percent = device.get_property("Percentage").await?;
    let charging = device.get_property::<u32>("State").await? == CHARGING;
    let state = BatteryPowerState::from_flags(charging, !on_battery);
    let Some(mut reading) = BatteryReading::new(Some(percent), Some(state)) else {
        return Ok(None);
    };
    reading.on_battery = on_battery;
    let rate = device.get_property::<f64>("EnergyRate").await.ok();
    let rate = rate.filter(|rate| rate.is_finite() && *rate >= 0.0);
    reading.net_watts = match state {
        BatteryPowerState::Charging => rate,
        BatteryPowerState::OnBattery => rate.map(|rate| -rate),
        BatteryPowerState::PluggedIn => rate.filter(|rate| *rate == 0.0),
    };
    if on_battery {
        let seconds = device.get_property::<i64>("TimeToEmpty").await.ok();
        reading.remaining_seconds = seconds
            .and_then(|seconds| u64::try_from(seconds).ok())
            .filter(|seconds| *seconds > 0);
    }
    Ok(Some(reading))
}

/// Asks the desktop portal to block idle sleep. The returned future holds the request, and
/// ends with the reason if the desktop drops it.
pub(super) async fn hold_idle_request(
    request: IdleRequest,
    reason: &'static str,
) -> Result<impl Future<Output = anyhow::Error>> {
    let flags = match request {
        IdleRequest::DisplayAndSystem => InhibitFlags::Idle | InhibitFlags::Suspend,
        IdleRequest::SystemOnly => InhibitFlags::Suspend.into(),
    };
    let acquire = async {
        // The portal releases the request when its connection closes, so it has its own.
        let session = Connection::session()
            .await
            .context("could not open the desktop session bus")?;
        let portal = InhibitProxy::with_connection(session.clone()).await?;
        let owner_changes = portal.receive_owner_changed().await?;
        portal
            .inhibit(None, flags, InhibitOptions::default().set_reason(reason))
            .await?
            .response()
            .context("desktop portal rejected idle inhibition")?;
        Ok((session, owner_changes))
    };
    let (session, mut owner_changes) = race(acquire, async {
        async_io::Timer::after(PORTAL_DEADLINE).await;
        bail!("desktop portal did not confirm idle inhibition")
    })
    .await?;
    Ok(async move {
        race(session.closed(), async {
            owner_changes.next().await;
        })
        .await;
        anyhow!("desktop idle inhibition connection closed")
    })
}

/// A proxy that reads each property from the service.
pub(in crate::platform) async fn dbus_proxy<'a>(
    bus: &Connection,
    destination: &'a str,
    path: &'a str,
    interface: &'a str,
) -> zbus::Result<Proxy<'a>> {
    Builder::<Proxy<'_>>::new(bus)
        .destination(destination)?
        .path(path)?
        .interface(interface)?
        .cache_properties(CacheProperties::No)
        .build()
        .await
}
