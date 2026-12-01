// SPDX-License-Identifier: GPL-3.0-only

//! D-Bus interface exposed by the daemon.

use std::sync::Arc;

pub use launch_control_protocol::DeviceInfoDbus;
use zbus::interface;
use zbus::object_server::SignalEmitter;

use crate::device::DeviceManager;

pub struct LaunchControlIface {
    pub manager: Arc<DeviceManager>,
}

#[interface(name = "com.erinxocon.LaunchControl1")]
impl LaunchControlIface {
    async fn list_devices(&self) -> Vec<DeviceInfoDbus> {
        self.manager
            .list()
            .into_iter()
            .map(DeviceInfoDbus::from)
            .collect()
    }

    async fn get_device_info(&self, id: &str) -> zbus::fdo::Result<DeviceInfoDbus> {
        self.manager
            .get_info(id)
            .map(DeviceInfoDbus::from)
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))
    }

    async fn get_led_state(&self, id: &str) -> zbus::fdo::Result<(u8, u8)> {
        let state = self
            .manager
            .get_state(id)
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
        Ok((state.mode as u8, state.speed))
    }

    async fn set_led_mode(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        id: &str,
        mode: u8,
        speed: u8,
    ) -> zbus::fdo::Result<()> {
        self.manager
            .set_mode(id, mode, speed)
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
        Self::led_state_changed(&emitter, id, mode, speed).await?;
        Ok(())
    }

    async fn get_led_brightness(&self, id: &str) -> zbus::fdo::Result<(u8, u8)> {
        self.manager
            .get_brightness(id)
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))
    }

    async fn set_led_brightness(&self, id: &str, brightness: u8) -> zbus::fdo::Result<()> {
        self.manager
            .set_brightness(id, brightness)
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))
    }

    async fn save(&self, id: &str) -> zbus::fdo::Result<()> {
        self.manager
            .save(id)
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))
    }

    #[zbus(signal)]
    pub async fn device_connected(
        emitter: &SignalEmitter<'_>,
        info: DeviceInfoDbus,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    pub async fn device_disconnected(emitter: &SignalEmitter<'_>, id: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    pub async fn led_state_changed(
        emitter: &SignalEmitter<'_>,
        id: &str,
        mode: u8,
        speed: u8,
    ) -> zbus::Result<()>;
}
