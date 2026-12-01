// SPDX-License-Identifier: GPL-3.0-only

//! D-Bus client for the Launch Control daemon.

use launch_control_protocol::DeviceInfoDbus;

#[zbus::proxy(
    interface = "com.erinxocon.LaunchControl1",
    default_service = "com.erinxocon.LaunchControl1",
    default_path = "/com/erinxocon/LaunchControl1"
)]
pub trait LaunchControl {
    async fn list_devices(&self) -> zbus::Result<Vec<DeviceInfoDbus>>;
    async fn get_led_state(&self, id: &str) -> zbus::Result<(u8, u8)>;
    async fn set_led_mode(&self, id: &str, mode: u8, speed: u8) -> zbus::Result<()>;
    async fn get_led_brightness(&self, id: &str) -> zbus::Result<(u8, u8)>;
    async fn set_led_brightness(&self, id: &str, brightness: u8) -> zbus::Result<()>;
    async fn save(&self, id: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    fn device_connected(&self, info: DeviceInfoDbus) -> zbus::Result<()>;
    #[zbus(signal)]
    fn device_disconnected(&self, id: &str) -> zbus::Result<()>;
    #[zbus(signal)]
    fn led_state_changed(&self, id: &str, mode: u8, speed: u8) -> zbus::Result<()>;
}
