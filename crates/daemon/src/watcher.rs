// SPDX-License-Identifier: GPL-3.0-only

//! Event-driven hotplug detection via udev.

use std::io;

use futures::StreamExt;
use tokio_udev::{AsyncMonitorSocket, Event, MonitorBuilder};

/// Watches the `hidraw` subsystem for add/remove events.
///
/// udev is used only as a trigger: the daemon rescans with hidapi after an
/// event, so hidapi remains the source of truth for device metadata.
pub struct UdevWatcher {
    monitor: AsyncMonitorSocket,
}

impl UdevWatcher {
    pub fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let builder = MonitorBuilder::new()?.match_subsystem("hidraw")?;
        let monitor: AsyncMonitorSocket = builder.listen()?.try_into()?;
        Ok(Self { monitor })
    }

    pub async fn next(&mut self) -> Option<Result<Event, io::Error>> {
        self.monitor.next().await
    }
}
