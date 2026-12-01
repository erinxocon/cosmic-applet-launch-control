// SPDX-License-Identifier: GPL-3.0-only

//! Shared protocol types for the Launch Control daemon and its clients.
//!
//! These types are transport-agnostic. The D-Bus interface mirrors them;
//! [`DeviceId`] has a string wire form and [`LedMode`] is a `u8` on the wire,
//! matching the EC firmware.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_repr::{Deserialize_repr, Serialize_repr};
use strum::{EnumCount, EnumIter, IntoEnumIterator};
use thiserror::Error;

/// D-Bus bus name, object path, and interface for the service.
pub mod dbus {
    pub const BUS_NAME: &str = "com.erinxocon.LaunchControl1";
    pub const OBJECT_PATH: &str = "/com/erinxocon/LaunchControl1";
    pub const INTERFACE: &str = "com.erinxocon.LaunchControl1";
}

/// LED animation modes supported by the System76 EC firmware.
///
/// `Last` is a firmware sentinel, not a selectable mode; use
/// [`LedMode::iter_selectable`] for UI lists.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize_repr, Deserialize_repr, EnumIter, EnumCount,
)]
#[repr(u8)]
pub enum LedMode {
    SolidColor = 0,
    PerKey,
    CycleAll,
    CycleLeftRight,
    CycleUpDown,
    CycleOutIn,
    CycleOutInDual,
    RainbowMovingChevron,
    CyclePinwheel,
    CycleSpiral,
    Raindrops,
    Splash,
    Multisplash,
    ActiveKeys,
    Disabled,
    Last,
}

impl LedMode {
    /// Iterate over selectable modes, excluding the `Last` sentinel.
    pub fn iter_selectable() -> impl Iterator<Item = LedMode> {
        Self::iter().filter(|mode| *mode != LedMode::Last)
    }
}

impl TryFrom<u8> for LedMode {
    type Error = ProtocolError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::SolidColor),
            1 => Ok(Self::PerKey),
            2 => Ok(Self::CycleAll),
            3 => Ok(Self::CycleLeftRight),
            4 => Ok(Self::CycleUpDown),
            5 => Ok(Self::CycleOutIn),
            6 => Ok(Self::CycleOutInDual),
            7 => Ok(Self::RainbowMovingChevron),
            8 => Ok(Self::CyclePinwheel),
            9 => Ok(Self::CycleSpiral),
            10 => Ok(Self::Raindrops),
            11 => Ok(Self::Splash),
            12 => Ok(Self::Multisplash),
            13 => Ok(Self::ActiveKeys),
            14 => Ok(Self::Disabled),
            15 => Ok(Self::Last),
            other => Err(ProtocolError::UnknownLedMode(other)),
        }
    }
}

impl From<LedMode> for u8 {
    fn from(mode: LedMode) -> Self {
        mode as u8
    }
}

impl fmt::Display for LedMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::SolidColor => "Solid Color",
            Self::PerKey => "Per Key",
            Self::CycleAll => "Cycle All",
            Self::CycleLeftRight => "Cycle Left to Right",
            Self::CycleUpDown => "Cycle Up to Down",
            Self::CycleOutIn => "Cycle Out to In",
            Self::CycleOutInDual => "Cycle Out to In Dual",
            Self::RainbowMovingChevron => "Rainbow Chevron",
            Self::CyclePinwheel => "Pinwheel",
            Self::CycleSpiral => "Spiral",
            Self::Raindrops => "Raindrops",
            Self::Splash => "Splash",
            Self::Multisplash => "Multisplash",
            Self::ActiveKeys => "Active Keys",
            Self::Disabled => "Disabled",
            Self::Last => "Last",
        };
        f.write_str(name)
    }
}

/// Stable identifier for a connected keyboard.
///
/// USB devices are identified by serial number when available, falling back to
/// the hidraw path. The internal laptop EC has no path and uses [`DeviceId::Lpc`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DeviceId {
    /// A USB keyboard with a stable serial number.
    UsbSerial(String),
    /// A USB keyboard identified by its hidraw path (no serial available).
    UsbPath(String),
    /// The internal laptop EC, accessed over LPC.
    Lpc,
}

impl DeviceId {
    /// Build a USB id from an optional serial and a path, preferring the serial.
    pub fn usb(serial: Option<String>, path: impl Into<String>) -> Self {
        match serial {
            Some(serial) if !serial.is_empty() => Self::UsbSerial(serial),
            _ => Self::UsbPath(path.into()),
        }
    }

    pub fn usb_serial(serial: impl Into<String>) -> Self {
        Self::UsbSerial(serial.into())
    }

    pub fn usb_path(path: impl Into<String>) -> Self {
        Self::UsbPath(path.into())
    }

    /// String form used on the D-Bus wire.
    pub fn to_wire(&self) -> String {
        match self {
            Self::UsbSerial(serial) => format!("usb:serial:{serial}"),
            Self::UsbPath(path) => format!("usb:path:{path}"),
            Self::Lpc => "lpc".to_owned(),
        }
    }

    /// Whether this is a USB device (as opposed to the internal LPC EC).
    pub fn is_usb(&self) -> bool {
        matches!(self, Self::UsbSerial(_) | Self::UsbPath(_))
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_wire())
    }
}

impl FromStr for DeviceId {
    type Err = ProtocolError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value == "lpc" {
            return Ok(Self::Lpc);
        }
        if let Some(serial) = value.strip_prefix("usb:serial:") {
            if serial.is_empty() {
                return Err(ProtocolError::InvalidDeviceId(value.to_owned()));
            }
            return Ok(Self::UsbSerial(serial.to_owned()));
        }
        if let Some(path) = value.strip_prefix("usb:path:") {
            if path.is_empty() {
                return Err(ProtocolError::InvalidDeviceId(value.to_owned()));
            }
            return Ok(Self::UsbPath(path.to_owned()));
        }
        Err(ProtocolError::InvalidDeviceId(value.to_owned()))
    }
}

impl Serialize for DeviceId {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.to_wire())
    }
}

impl<'de> Deserialize<'de> for DeviceId {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        value.parse().map_err(serde::de::Error::custom)
    }
}

/// Where a device comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceKind {
    Usb,
    Lpc,
}

/// LED features a device's EC firmware implements.
///
/// `mode`, `brightness`, and `color` are probed at startup. `save` is inferred
/// from the device kind instead, because `led_save` writes to flash and is not
/// safe to probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, zvariant::Type)]
pub struct LedCapabilities {
    /// Supports `CMD_LED_GET_MODE`/`SET_MODE` (animation mode + speed).
    pub mode: bool,
    /// Supports `CMD_LED_GET_VALUE`/`SET_VALUE` (brightness).
    pub brightness: bool,
    /// Supports `CMD_LED_GET_COLOR`/`SET_COLOR`.
    pub color: bool,
    /// Supports `CMD_LED_SAVE` (persist settings to flash).
    pub save: bool,
}

/// Information about a connected keyboard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub id: DeviceId,
    pub kind: DeviceKind,
    pub board: String,
    pub version: String,
    /// hidraw path for USB devices; `None` for the internal LPC EC.
    pub path: Option<String>,
    /// LED features this device's EC firmware implements.
    pub capabilities: LedCapabilities,
}

/// D-Bus-friendly device information.
///
/// The protocol crate is transport-agnostic; this is the wire form used by the
/// D-Bus interface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, zvariant::Type)]
pub struct DeviceInfoDbus {
    pub id: String,
    pub kind: String,
    pub board: String,
    pub version: String,
    pub path: String,
    pub capabilities: LedCapabilities,
}

impl From<DeviceInfo> for DeviceInfoDbus {
    fn from(info: DeviceInfo) -> Self {
        let kind = match info.kind {
            DeviceKind::Usb => "usb",
            DeviceKind::Lpc => "lpc",
        };
        Self {
            id: info.id.to_wire(),
            kind: kind.to_owned(),
            board: info.board,
            version: info.version,
            path: info.path.unwrap_or_default(),
            capabilities: info.capabilities,
        }
    }
}

/// Current LED mode, speed, and brightness for a device.
///
/// `brightness_max` differs per device: the Launch keyboard reports the
/// RGB matrix maximum, while the laptop EC reports `kbled_max()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedState {
    pub mode: LedMode,
    pub speed: u8,
    pub brightness: u8,
    pub brightness_max: u8,
}

/// Descriptor produced by device discovery, before the EC is probed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceDescriptor {
    pub id: DeviceId,
    pub path: String,
    pub vid: u16,
    pub pid: u16,
}

/// Device listener events (daemon-internal, shared for tests and tools).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeviceListenerMessage {
    DeviceConnected(DeviceDescriptor),
    DeviceDisconnected(DeviceId),
}

/// Unsolicited events emitted by the daemon to clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Event {
    DeviceConnected(DeviceInfo),
    DeviceDisconnected(DeviceId),
    LedStateChanged { device: DeviceId, state: LedState },
}

/// Requests from a client to the daemon (for non-D-Bus transports and tests).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum Request {
    ListDevices,
    GetDeviceInfo {
        device: DeviceId,
    },
    GetLedState {
        device: DeviceId,
    },
    SetLedMode {
        device: DeviceId,
        mode: LedMode,
        speed: u8,
    },
    GetLedBrightness {
        device: DeviceId,
    },
    SetLedBrightness {
        device: DeviceId,
        brightness: u8,
    },
    Save {
        device: DeviceId,
    },
}

/// Responses from the daemon (for non-D-Bus transports and tests).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum Response {
    Devices(Vec<DeviceInfo>),
    DeviceInfo(DeviceInfo),
    LedState(LedState),
    LedBrightness { brightness: u8, brightness_max: u8 },
    Ok,
}

/// Protocol errors.
#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum ProtocolError {
    #[error("device not found: {0}")]
    DeviceNotFound(DeviceId),
    #[error("device does not support this operation: {0}")]
    Unsupported(DeviceId),
    #[error("unknown LED mode: {0}")]
    UnknownLedMode(u8),
    #[error("invalid device id: {0}")]
    InvalidDeviceId(String),
    #[error("EC error: {0}")]
    Ec(String),
    #[error("HID error: {0}")]
    Hid(String),
    #[error("invalid request: {0}")]
    InvalidRequest(String),
}

pub type ProtocolResult<T> = std::result::Result<T, ProtocolError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn led_mode_round_trips() {
        for value in 0..=15u8 {
            let mode = LedMode::try_from(value).unwrap();
            assert_eq!(u8::from(mode), value);
        }
        assert_eq!(
            LedMode::try_from(16),
            Err(ProtocolError::UnknownLedMode(16))
        );
    }

    #[test]
    fn selectable_modes_exclude_last() {
        let modes: Vec<_> = LedMode::iter_selectable().collect();
        assert_eq!(modes.len(), 15);
        assert!(!modes.contains(&LedMode::Last));
    }

    #[test]
    fn device_id_wire_round_trips() {
        for id in [
            DeviceId::usb_serial("ABC123"),
            DeviceId::usb_path("/dev/hidraw0"),
            DeviceId::Lpc,
        ] {
            let wire = id.to_wire();
            let parsed: DeviceId = wire.parse().unwrap();
            assert_eq!(parsed, id);
        }
    }

    #[test]
    fn device_id_rejects_invalid_wire_values() {
        for value in ["bogus", "usb:serial:", "usb:path:", "usb:"] {
            assert!(matches!(
                value.parse::<DeviceId>(),
                Err(ProtocolError::InvalidDeviceId(_))
            ));
        }
    }

    #[test]
    fn device_id_serializes_as_wire_string() {
        let id = DeviceId::usb_serial("ABC123");
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(json, "\"usb:serial:ABC123\"");
        let parsed: DeviceId = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, id);
    }

    #[test]
    fn request_round_trips_through_json() {
        let request = Request::SetLedMode {
            device: DeviceId::Lpc,
            mode: LedMode::CycleAll,
            speed: 128,
        };
        let json = serde_json::to_string(&request).unwrap();
        let parsed: Request = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, request);
    }

    #[test]
    fn brightness_request_round_trips_through_json() {
        let request = Request::SetLedBrightness {
            device: DeviceId::Lpc,
            brightness: 200,
        };
        let json = serde_json::to_string(&request).unwrap();
        let parsed: Request = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, request);
    }

    #[test]
    fn brightness_response_round_trips_through_json() {
        let response = Response::LedBrightness {
            brightness: 200,
            brightness_max: 255,
        };
        let json = serde_json::to_string(&response).unwrap();
        let parsed: Response = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, response);
    }

    #[test]
    fn response_round_trips_through_json() {
        let response = Response::Devices(vec![DeviceInfo {
            id: DeviceId::Lpc,
            kind: DeviceKind::Lpc,
            board: "launch_1".to_owned(),
            version: "1.0".to_owned(),
            path: None,
            capabilities: LedCapabilities::default(),
        }]);
        let json = serde_json::to_string(&response).unwrap();
        let parsed: Response = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, response);
    }

    #[test]
    fn device_info_dbus_conversion() {
        let capabilities = LedCapabilities {
            mode: true,
            brightness: true,
            color: true,
            save: true,
        };
        let info = DeviceInfo {
            id: DeviceId::usb_serial("ABC"),
            kind: DeviceKind::Usb,
            board: "launch_1".to_owned(),
            version: "1.0".to_owned(),
            path: Some("/dev/hidraw0".to_owned()),
            capabilities,
        };
        let wire = DeviceInfoDbus::from(info);
        assert_eq!(wire.id, "usb:serial:ABC");
        assert_eq!(wire.kind, "usb");
        assert_eq!(wire.board, "launch_1");
        assert_eq!(wire.version, "1.0");
        assert_eq!(wire.path, "/dev/hidraw0");
        assert_eq!(wire.capabilities, capabilities);
    }

    #[test]
    fn capabilities_round_trip_through_json() {
        let capabilities = LedCapabilities {
            mode: false,
            brightness: true,
            color: true,
            save: false,
        };
        let json = serde_json::to_string(&capabilities).unwrap();
        let parsed: LedCapabilities = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, capabilities);
    }
}
