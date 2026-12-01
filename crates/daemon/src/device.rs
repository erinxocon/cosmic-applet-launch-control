// SPDX-License-Identifier: GPL-3.0-only

//! Device discovery and EC command dispatch.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ectool::{Access, AccessHid, AccessLpcLinux, Ec};
use hidapi::HidApi;
use launch_control_protocol::{
    DeviceDescriptor, DeviceId, DeviceInfo, DeviceKind, Event, LedCapabilities, LedMode, LedState,
    ProtocolError,
};
use log::{error, info, warn};

const SYSTEM76_VENDOR_ID: u16 = 0x3384;
const LAUNCH_PRODUCT_IDS: &[u16] = &[0x0001, 0x0005, 0x0006, 0x0007, 0x0009, 0x000A];
const EC_INTERFACE: i32 = 1;

/// A device the daemon can control.
///
/// Abstracted so the manager can be tested without hardware.
pub trait DeviceBackend: Send {
    fn info(&self) -> &DeviceInfo;
    fn get_state(&mut self) -> Result<LedState, ProtocolError>;
    fn set_mode(&mut self, mode: LedMode, speed: u8) -> Result<(), ProtocolError>;
    /// Read `(brightness, brightness_max)`.
    ///
    /// Separate from [`Self::get_state`] because the laptop EC supports
    /// brightness but not LED modes, so this must work where `get_state` fails.
    fn get_brightness(&mut self) -> Result<(u8, u8), ProtocolError>;
    fn set_brightness(&mut self, brightness: u8) -> Result<(), ProtocolError>;
    fn save(&mut self) -> Result<(), ProtocolError>;
}

/// A real EC accessed over HID (USB) or LPC (internal laptop).
pub struct EcBackend {
    ec: Ec<Box<dyn Access>>,
    info: DeviceInfo,
}

impl EcBackend {
    pub fn new(ec: Ec<Box<dyn Access>>, info: DeviceInfo) -> Self {
        Self { ec, info }
    }

    /// EC index for brightness and color (`CMD_LED_GET/SET_VALUE` and
    /// `CMD_LED_GET/SET_COLOR`).
    ///
    /// The Launch keyboard takes `0xF0 | layer` (layer 0 here); the laptop EC
    /// only accepts `0xFF` (`CMD_LED_INDEX_ALL`).
    fn led_index(&self) -> u8 {
        match self.info.kind {
            DeviceKind::Usb => 0xF0,
            DeviceKind::Lpc => 0xFF,
        }
    }
}

impl DeviceBackend for EcBackend {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn get_state(&mut self) -> Result<LedState, ProtocolError> {
        let (mode, speed) = unsafe {
            self.ec
                .led_get_mode(0)
                .map_err(|err| ProtocolError::Ec(format!("{err:?}")))?
        };
        let mode = LedMode::try_from(mode)?;
        // Brightness is best-effort here so a firmware quirk can't break the
        // mode/speed path that `GetLedState` already relies on. Clients that
        // need brightness use `GetLedBrightness`.
        let (brightness, brightness_max) = match self.get_brightness() {
            Ok(values) => values,
            Err(err) => {
                warn!("failed to read brightness: {err}");
                (0, 0)
            }
        };
        Ok(LedState {
            mode,
            speed,
            brightness,
            brightness_max,
        })
    }

    fn set_mode(&mut self, mode: LedMode, speed: u8) -> Result<(), ProtocolError> {
        unsafe {
            self.ec
                .led_set_mode(0, mode as u8, speed)
                .map_err(|err| ProtocolError::Ec(format!("{err:?}")))
        }
    }

    fn get_brightness(&mut self) -> Result<(u8, u8), ProtocolError> {
        let index = self.led_index();
        unsafe {
            self.ec
                .led_get_value(index)
                .map_err(|err| ProtocolError::Ec(format!("{err:?}")))
        }
    }

    fn set_brightness(&mut self, brightness: u8) -> Result<(), ProtocolError> {
        let index = self.led_index();
        unsafe {
            self.ec
                .led_set_value(index, brightness)
                .map_err(|err| ProtocolError::Ec(format!("{err:?}")))
        }
    }

    fn save(&mut self) -> Result<(), ProtocolError> {
        unsafe {
            self.ec
                .led_save()
                .map_err(|err| ProtocolError::Ec(format!("{err:?}")))
        }
    }
}

/// Owns every open EC and serializes access to each device.
pub struct DeviceManager {
    devices: Arc<Mutex<HashMap<DeviceId, Box<dyn DeviceBackend>>>>,
}

impl DeviceManager {
    pub fn new() -> Self {
        Self {
            devices: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn insert(&self, backend: Box<dyn DeviceBackend>) {
        let id = backend.info().id.clone();
        self.devices.lock().unwrap().insert(id, backend);
    }

    /// List devices with the most capable first.
    ///
    /// Sorting is stable so clients get a deterministic order and can pick a
    /// mode-capable device (e.g. the USB keyboard) for initial selection
    /// instead of landing on the brightness-only laptop EC.
    pub fn list(&self) -> Vec<DeviceInfo> {
        let mut devices: Vec<DeviceInfo> = self
            .devices
            .lock()
            .unwrap()
            .values()
            .map(|backend| backend.info().clone())
            .collect();
        devices.sort_by(|a, b| {
            b.capabilities
                .mode
                .cmp(&a.capabilities.mode)
                .then_with(|| b.capabilities.brightness.cmp(&a.capabilities.brightness))
                .then_with(|| a.id.to_wire().cmp(&b.id.to_wire()))
        });
        devices
    }

    pub fn get_info(&self, id: &str) -> Result<DeviceInfo, ProtocolError> {
        let id: DeviceId = id.parse()?;
        self.devices
            .lock()
            .unwrap()
            .get(&id)
            .map(|backend| backend.info().clone())
            .ok_or(ProtocolError::DeviceNotFound(id))
    }

    pub async fn get_state(&self, id: &str) -> Result<LedState, ProtocolError> {
        let id: DeviceId = id.parse()?;
        let devices = self.devices.clone();
        tokio::task::spawn_blocking(move || {
            let mut devices = devices.lock().unwrap();
            let backend = devices
                .get_mut(&id)
                .ok_or_else(|| ProtocolError::DeviceNotFound(id.clone()))?;
            if !backend.info().capabilities.mode {
                return Err(ProtocolError::Unsupported(id.clone()));
            }
            backend.get_state()
        })
        .await
        .map_err(|err| ProtocolError::Ec(format!("join error: {err}")))?
    }

    pub async fn set_mode(&self, id: &str, mode: u8, speed: u8) -> Result<(), ProtocolError> {
        let id: DeviceId = id.parse()?;
        let mode = LedMode::try_from(mode)?;
        let devices = self.devices.clone();
        tokio::task::spawn_blocking(move || {
            let mut devices = devices.lock().unwrap();
            let backend = devices
                .get_mut(&id)
                .ok_or_else(|| ProtocolError::DeviceNotFound(id.clone()))?;
            if !backend.info().capabilities.mode {
                return Err(ProtocolError::Unsupported(id.clone()));
            }
            backend.set_mode(mode, speed)
        })
        .await
        .map_err(|err| ProtocolError::Ec(format!("join error: {err}")))?
    }

    pub async fn get_brightness(&self, id: &str) -> Result<(u8, u8), ProtocolError> {
        let id: DeviceId = id.parse()?;
        let devices = self.devices.clone();
        tokio::task::spawn_blocking(move || {
            let mut devices = devices.lock().unwrap();
            let backend = devices
                .get_mut(&id)
                .ok_or_else(|| ProtocolError::DeviceNotFound(id.clone()))?;
            if !backend.info().capabilities.brightness {
                return Err(ProtocolError::Unsupported(id.clone()));
            }
            backend.get_brightness()
        })
        .await
        .map_err(|err| ProtocolError::Ec(format!("join error: {err}")))?
    }

    pub async fn set_brightness(&self, id: &str, brightness: u8) -> Result<(), ProtocolError> {
        let id: DeviceId = id.parse()?;
        let devices = self.devices.clone();
        tokio::task::spawn_blocking(move || {
            let mut devices = devices.lock().unwrap();
            let backend = devices
                .get_mut(&id)
                .ok_or_else(|| ProtocolError::DeviceNotFound(id.clone()))?;
            if !backend.info().capabilities.brightness {
                return Err(ProtocolError::Unsupported(id.clone()));
            }
            backend.set_brightness(brightness)
        })
        .await
        .map_err(|err| ProtocolError::Ec(format!("join error: {err}")))?
    }

    pub async fn save(&self, id: &str) -> Result<(), ProtocolError> {
        let id: DeviceId = id.parse()?;
        let devices = self.devices.clone();
        tokio::task::spawn_blocking(move || {
            let mut devices = devices.lock().unwrap();
            let backend = devices
                .get_mut(&id)
                .ok_or_else(|| ProtocolError::DeviceNotFound(id.clone()))?;
            if !backend.info().capabilities.save {
                return Err(ProtocolError::Unsupported(id.clone()));
            }
            backend.save()
        })
        .await
        .map_err(|err| ProtocolError::Ec(format!("join error: {err}")))?
    }

    /// Reconcile a fresh USB scan with the current device set.
    ///
    /// The LPC EC is static and is never removed here.
    pub fn reconcile(
        &self,
        scanned: Vec<(DeviceDescriptor, Box<dyn DeviceBackend>)>,
    ) -> Vec<Event> {
        let mut events = Vec::new();
        let mut devices = self.devices.lock().unwrap();

        let scanned_ids: Vec<DeviceId> = scanned
            .iter()
            .map(|(descriptor, _)| descriptor.id.clone())
            .collect();

        let removed: Vec<DeviceId> = devices
            .keys()
            .filter(|id| id.is_usb())
            .filter(|id| !scanned_ids.contains(*id))
            .cloned()
            .collect();

        for id in removed {
            devices.remove(&id);
            events.push(Event::DeviceDisconnected(id));
        }

        for (descriptor, backend) in scanned {
            if devices.contains_key(&descriptor.id) {
                continue;
            }
            let info = backend.info().clone();
            devices.insert(descriptor.id, backend);
            events.push(Event::DeviceConnected(info));
        }

        events
    }

    /// Rescan USB devices and return the resulting add/remove events.
    pub async fn rescan_usb(&self) -> Vec<Event> {
        let scanned = match tokio::task::spawn_blocking(scan_usb).await {
            Ok(scanned) => scanned,
            Err(err) => {
                error!("USB scan task failed: {err}");
                return Vec::new();
            }
        };
        self.reconcile(scanned)
    }
}

/// Probe which LED commands the EC firmware implements.
///
/// `mode`, `brightness`, and `color` are read-only probes; `RES_ERR` means the
/// command has no dispatch case (e.g. the laptop EC has no `CMD_LED_GET_MODE`).
/// `save` is not probed because `led_save` writes to flash, so it is inferred
/// from the device kind instead.
fn probe_capabilities(ec: &mut Ec<Box<dyn Access>>, kind: DeviceKind) -> LedCapabilities {
    let index = match kind {
        DeviceKind::Usb => 0xF0,
        DeviceKind::Lpc => 0xFF,
    };
    let mode = unsafe { ec.led_get_mode(0) }.is_ok();
    let brightness = unsafe { ec.led_get_value(index) }.is_ok();
    let color = unsafe { ec.led_get_color(index) }.is_ok();
    LedCapabilities {
        mode,
        brightness,
        color,
        save: matches!(kind, DeviceKind::Usb),
    }
}

fn scan_usb() -> Vec<(DeviceDescriptor, Box<dyn DeviceBackend>)> {
    let api = match HidApi::new() {
        Ok(api) => api,
        Err(err) => {
            error!("failed to initialize hidapi: {err}");
            return Vec::new();
        }
    };

    let mut found = Vec::new();
    for info in api.device_list() {
        if info.vendor_id() != SYSTEM76_VENDOR_ID
            || !LAUNCH_PRODUCT_IDS.contains(&info.product_id())
            || info.interface_number() != EC_INTERFACE
        {
            continue;
        }

        let path = info.path().to_string_lossy().into_owned();
        let serial = info.serial_number().map(str::to_owned);
        let id = DeviceId::usb(serial, path.clone());

        let device = match info.open_device(&api) {
            Ok(device) => device,
            Err(err) => {
                error!("failed to open {path}: {err}");
                continue;
            }
        };
        let access = match AccessHid::new(device, 10, 1000) {
            Ok(access) => access,
            Err(err) => {
                error!("failed to create HID access for {path}: {err:?}");
                continue;
            }
        };
        let mut ec = match unsafe { Ec::new(access) } {
            Ok(ec) => ec.into_dyn(),
            Err(err) => {
                error!("failed to probe EC at {path}: {err:?}");
                continue;
            }
        };
        let (board, version) = unsafe { read_board_version(&mut ec) };
        let capabilities = probe_capabilities(&mut ec, DeviceKind::Usb);

        let device_info = DeviceInfo {
            id: id.clone(),
            kind: DeviceKind::Usb,
            board,
            version,
            path: Some(path.clone()),
            capabilities,
        };
        let descriptor = DeviceDescriptor {
            id,
            path,
            vid: info.vendor_id(),
            pid: info.product_id(),
        };
        found.push((
            descriptor,
            Box::new(EcBackend::new(ec, device_info)) as Box<dyn DeviceBackend>,
        ));
    }
    found
}

/// Probe the internal laptop EC. There is no hotplug for LPC devices.
pub fn scan_lpc() -> Option<Box<dyn DeviceBackend>> {
    let access = match unsafe { AccessLpcLinux::new(Duration::from_secs(1)) } {
        Ok(access) => access,
        Err(err) => {
            info!("no internal LPC EC: {err:?}");
            return None;
        }
    };
    let mut ec = match unsafe { Ec::new(access) } {
        Ok(ec) => ec.into_dyn(),
        Err(err) => {
            error!("failed to probe LPC EC: {err:?}");
            return None;
        }
    };
    let (board, version) = unsafe { read_board_version(&mut ec) };
    let capabilities = probe_capabilities(&mut ec, DeviceKind::Lpc);
    let device_info = DeviceInfo {
        id: DeviceId::Lpc,
        kind: DeviceKind::Lpc,
        board,
        version,
        path: None,
        capabilities,
    };
    Some(Box::new(EcBackend::new(ec, device_info)))
}

unsafe fn read_board_version(ec: &mut Ec<Box<dyn Access>>) -> (String, String) {
    let data_size = ec.access().data_size();

    let mut data = vec![0; data_size];
    let board = match ec.board(&mut data) {
        Ok(size) => {
            data.truncate(size);
            String::from_utf8_lossy(&data).into_owned()
        }
        Err(err) => {
            error!("failed to read board: {err:?}");
            String::new()
        }
    };

    let mut data = vec![0; data_size];
    let version = match ec.version(&mut data) {
        Ok(size) => {
            data.truncate(size);
            String::from_utf8_lossy(&data).into_owned()
        }
        Err(err) => {
            error!("failed to read version: {err:?}");
            String::new()
        }
    };

    (board, version)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeBackend {
        info: DeviceInfo,
        state: LedState,
        saved: bool,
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
                saved: false,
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
                saved: false,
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
            self.saved = true;
            Ok(())
        }
    }

    fn descriptor(id: DeviceId) -> DeviceDescriptor {
        DeviceDescriptor {
            id,
            path: "/dev/hidraw0".to_owned(),
            vid: SYSTEM76_VENDOR_ID,
            pid: 0x0001,
        }
    }

    #[tokio::test]
    async fn manager_lists_and_controls_devices() {
        let manager = DeviceManager::new();
        manager.insert(Box::new(FakeBackend::usb("ABC")));
        manager.insert(Box::new(FakeBackend::lpc()));

        let mut ids: Vec<String> = manager
            .list()
            .into_iter()
            .map(|info| info.id.to_wire())
            .collect();
        ids.sort();
        assert_eq!(ids, vec!["lpc".to_owned(), "usb:serial:ABC".to_owned()]);

        assert_eq!(
            manager.get_info("usb:serial:ABC").unwrap().board,
            "launch_1"
        );
        assert_eq!(
            manager.get_state("usb:serial:ABC").await.unwrap(),
            LedState {
                mode: LedMode::CycleAll,
                speed: 128,
                brightness: 200,
                brightness_max: 255,
            }
        );

        manager.set_mode("usb:serial:ABC", 3, 42).await.unwrap();
        assert_eq!(
            manager.get_state("usb:serial:ABC").await.unwrap(),
            LedState {
                mode: LedMode::CycleLeftRight,
                speed: 42,
                brightness: 200,
                brightness_max: 255,
            }
        );

        assert_eq!(
            manager.get_brightness("usb:serial:ABC").await.unwrap(),
            (200, 255)
        );
        manager.set_brightness("usb:serial:ABC", 42).await.unwrap();
        assert_eq!(
            manager.get_brightness("usb:serial:ABC").await.unwrap(),
            (42, 255)
        );

        assert!(manager.save("usb:serial:ABC").await.is_ok());
        assert_eq!(
            manager.save("lpc").await,
            Err(ProtocolError::Unsupported(DeviceId::Lpc))
        );

        // The laptop EC supports brightness but not modes or save.
        assert_eq!(
            manager.get_state("lpc").await,
            Err(ProtocolError::Unsupported(DeviceId::Lpc))
        );
        assert_eq!(
            manager.set_mode("lpc", 3, 42).await,
            Err(ProtocolError::Unsupported(DeviceId::Lpc))
        );
        assert_eq!(manager.get_brightness("lpc").await.unwrap(), (100, 255));
        manager.set_brightness("lpc", 50).await.unwrap();
        assert_eq!(manager.get_brightness("lpc").await.unwrap(), (50, 255));
        assert_eq!(
            manager.get_state("usb:serial:NOPE").await,
            Err(ProtocolError::DeviceNotFound(DeviceId::usb_serial("NOPE")))
        );
        assert_eq!(
            manager.get_state("missing").await,
            Err(ProtocolError::InvalidDeviceId("missing".to_owned()))
        );
    }

    #[tokio::test]
    async fn reconcile_adds_and_removes_usb_but_keeps_lpc() {
        let manager = DeviceManager::new();
        manager.insert(Box::new(FakeBackend::lpc()));

        let events = manager.reconcile(vec![(
            descriptor(DeviceId::usb_serial("ABC")),
            Box::new(FakeBackend::usb("ABC")),
        )]);
        assert_eq!(events.len(), 1);
        assert!(matches!(
            &events[0],
            Event::DeviceConnected(info) if info.id == DeviceId::usb_serial("ABC")
        ));

        let events = manager.reconcile(vec![]);
        assert_eq!(
            events,
            vec![Event::DeviceDisconnected(DeviceId::usb_serial("ABC"))]
        );

        let ids: Vec<String> = manager
            .list()
            .into_iter()
            .map(|info| info.id.to_wire())
            .collect();
        assert_eq!(ids, vec!["lpc".to_owned()]);
    }

    #[tokio::test]
    async fn reconcile_does_not_duplicate_existing_devices() {
        let manager = DeviceManager::new();
        manager.insert(Box::new(FakeBackend::usb("ABC")));
        let events = manager.reconcile(vec![(
            descriptor(DeviceId::usb_serial("ABC")),
            Box::new(FakeBackend::usb("ABC")),
        )]);
        assert!(events.is_empty());
    }
}
