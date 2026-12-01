// SPDX-License-Identifier: GPL-3.0-only

//! End-to-end tests for the daemon's D-Bus interface.
//!
//! Run with a private session bus:
//!
//! ```sh
//! dbus-run-session -- cargo test -p launch-control-daemon --test dbus
//! ```

use std::sync::Arc;

use futures::StreamExt;
use launch_control_daemon::dbus::{DeviceInfoDbus, LaunchControlIface};
use launch_control_daemon::device::{DeviceBackend, DeviceManager};
use launch_control_protocol::{
    dbus as names, DeviceId, DeviceInfo, DeviceKind, LedCapabilities, LedMode, LedState,
    ProtocolError,
};
use zbus::proxy;

struct FakeBackend {
    info: DeviceInfo,
    state: LedState,
}

impl FakeBackend {
    fn usb(serial: &str) -> Self {
        Self {
            info: DeviceInfo {
                id: DeviceId::usb_serial(serial),
                kind: DeviceKind::Usb,
                board: "launch_1".to_owned(),
                version: "1.0".to_owned(),
                path: Some("/dev/hidraw0".to_owned()),
                capabilities: LedCapabilities {
                    mode: true,
                    brightness: true,
                    color: true,
                    save: true,
                },
            },
            state: LedState {
                mode: LedMode::CycleAll,
                speed: 128,
                brightness: 200,
                brightness_max: 255,
            },
        }
    }

    fn lpc() -> Self {
        Self {
            info: DeviceInfo {
                id: DeviceId::Lpc,
                kind: DeviceKind::Lpc,
                board: "bonw15".to_owned(),
                version: "1.0".to_owned(),
                path: None,
                capabilities: LedCapabilities {
                    mode: false,
                    brightness: true,
                    color: true,
                    save: false,
                },
            },
            state: LedState {
                mode: LedMode::SolidColor,
                speed: 0,
                brightness: 100,
                brightness_max: 255,
            },
        }
    }
}

impl DeviceBackend for FakeBackend {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn get_state(&mut self) -> Result<LedState, ProtocolError> {
        Ok(self.state)
    }

    fn set_mode(&mut self, mode: LedMode, speed: u8) -> Result<(), ProtocolError> {
        self.state.mode = mode;
        self.state.speed = speed;
        Ok(())
    }

    fn get_brightness(&mut self) -> Result<(u8, u8), ProtocolError> {
        Ok((self.state.brightness, self.state.brightness_max))
    }

    fn set_brightness(&mut self, brightness: u8) -> Result<(), ProtocolError> {
        self.state.brightness = brightness;
        Ok(())
    }

    fn save(&mut self) -> Result<(), ProtocolError> {
        Ok(())
    }
}

#[proxy(
    interface = "com.erinxocon.LaunchControl1",
    default_service = "com.erinxocon.LaunchControl1",
    default_path = "/com/erinxocon/LaunchControl1"
)]
trait LaunchControl {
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

#[tokio::test]
async fn dbus_round_trip() -> Result<(), Box<dyn std::error::Error>> {
    let manager = Arc::new(DeviceManager::new());
    manager.insert(Box::new(FakeBackend::usb("ABC")));
    manager.insert(Box::new(FakeBackend::lpc()));

    let iface = LaunchControlIface {
        manager: manager.clone(),
    };
    let connection = zbus::connection::Builder::session()?
        .name(names::BUS_NAME)?
        .serve_at(names::OBJECT_PATH, iface)?
        .build()
        .await?;

    let proxy = LaunchControlProxy::new(&connection).await?;

    let devices = proxy.list_devices().await?;
    assert_eq!(devices.len(), 2);

    let usb_id = "usb:serial:ABC";
    let lpc_id = "lpc";

    // Mode-capable devices sort first, and capabilities survive the wire.
    assert_eq!(devices[0].id, usb_id);
    let usb = devices.iter().find(|d| d.id == usb_id).unwrap();
    assert!(usb.capabilities.mode);
    let lpc = devices.iter().find(|d| d.id == lpc_id).unwrap();
    assert!(!lpc.capabilities.mode);
    assert!(lpc.capabilities.brightness);

    let (mode, speed) = proxy.get_led_state(usb_id).await?;
    assert_eq!(mode, u8::from(LedMode::CycleAll));
    assert_eq!(speed, 128);

    proxy.set_led_mode(usb_id, 3, 42).await?;
    let (mode, speed) = proxy.get_led_state(usb_id).await?;
    assert_eq!(mode, 3);
    assert_eq!(speed, 42);

    let (brightness, brightness_max) = proxy.get_led_brightness(usb_id).await?;
    assert_eq!(brightness, 200);
    assert_eq!(brightness_max, 255);
    proxy.set_led_brightness(usb_id, 42).await?;
    let (brightness, brightness_max) = proxy.get_led_brightness(usb_id).await?;
    assert_eq!(brightness, 42);
    assert_eq!(brightness_max, 255);

    assert!(proxy.save(usb_id).await.is_ok());
    assert!(proxy.save(lpc_id).await.is_err());

    // The laptop EC supports brightness but not modes.
    assert!(proxy.get_led_state(lpc_id).await.is_err());
    let (brightness, brightness_max) = proxy.get_led_brightness(lpc_id).await?;
    assert_eq!(brightness, 100);
    assert_eq!(brightness_max, 255);
    proxy.set_led_brightness(lpc_id, 50).await?;
    let (brightness, _) = proxy.get_led_brightness(lpc_id).await?;
    assert_eq!(brightness, 50);

    // Signals: subscribe first, then emit.
    let mut connected = proxy.receive_device_connected().await?;
    let iface_ref = connection
        .object_server()
        .interface::<_, LaunchControlIface>(names::OBJECT_PATH)
        .await?;
    let info = DeviceInfoDbus::from(DeviceInfo {
        id: DeviceId::usb_serial("XYZ"),
        kind: DeviceKind::Usb,
        board: "launch_2".to_owned(),
        version: "2.0".to_owned(),
        path: Some("/dev/hidraw1".to_owned()),
        capabilities: LedCapabilities {
            mode: true,
            brightness: true,
            color: true,
            save: true,
        },
    });
    LaunchControlIface::device_connected(iface_ref.signal_emitter(), info.clone()).await?;
    let signal = connected.next().await.expect("expected a signal");
    assert_eq!(signal.args()?.info.id, info.id);

    // SetLedMode emits LedStateChanged.
    let mut changed = proxy.receive_led_state_changed().await?;
    proxy.set_led_mode(usb_id, 4, 7).await?;
    let signal = changed.next().await.expect("expected a signal");
    let args = signal.args()?;
    assert_eq!(args.id, usb_id);
    assert_eq!(args.mode, 4);
    assert_eq!(args.speed, 7);

    Ok(())
}
