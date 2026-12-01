// SPDX-License-Identifier: GPL-3.0-only

use cosmic::app::{Core, Task};
use cosmic::iced::futures::{channel::mpsc::channel, SinkExt, StreamExt};
use cosmic::iced::window::Id;
use cosmic::iced::{Limits, Subscription};
use cosmic::iced_winit::commands::popup::{destroy_popup, get_popup};
use cosmic::widget::{self, list, settings, Column};
use cosmic::Apply;

use cosmic::iced::widget::row;
use cosmic::{Application, Element};
use launch_control_protocol::{DeviceInfoDbus, LedCapabilities, LedMode};

use crate::dbus::LaunchControlProxy;
use crate::fl;

/// LED state of the selected keyboard, as loaded from the daemon.
///
/// Fields for unsupported capabilities keep their defaults; the view hides
/// those controls based on [`LedCapabilities`].
#[derive(Debug, Clone, Copy)]
pub struct LoadedState {
    pub mode: u8,
    pub speed: u8,
    pub brightness: u8,
    pub brightness_max: u8,
}

impl Default for LoadedState {
    fn default() -> Self {
        Self {
            mode: 0,
            speed: 128,
            brightness: 0,
            brightness_max: 255,
        }
    }
}

#[derive(Default)]
pub struct LaunchControl {
    /// Application state which is managed by the COSMIC runtime.
    core: Core,
    /// The popup id.
    popup: Option<Id>,
    /// Keyboards reported by the daemon.
    devices: Vec<DeviceInfoDbus>,
    /// Wire id of the selected keyboard.
    selected: Option<String>,
    /// Current LED mode, speed, and brightness of the selected keyboard.
    led_state: Option<LoadedState>,
    /// Last error reported by the daemon or the bus.
    error: Option<String>,
}

#[derive(Debug, Clone)]
pub enum Message {
    TogglePopup,
    PopupClosed(Id),
    DevicesLoaded(Result<Vec<DeviceInfoDbus>, String>),
    LedStateLoaded(Result<LoadedState, String>),
    SelectDevice(String),
    /// Live slider movement: update local state only.
    SpeedChange(u8),
    /// Slider released: commit the speed to the daemon.
    SpeedCommit(u8),
    /// Live slider movement: update local state only.
    BrightnessChange(u8),
    /// Slider released: commit the brightness to the daemon.
    BrightnessCommit(u8),
    ChangeLedMode(LedMode),
    DeviceConnected(DeviceInfoDbus),
    DeviceDisconnected(String),
    LedStateChanged {
        id: String,
        mode: u8,
        speed: u8,
    },
    CommandFinished(Result<(), String>),
    Error(String),
}

pub fn led_mode_option<'a, Msg: Clone + 'static>(
    item: impl Into<cosmic::Element<'a, Msg>>,
    msg_opt: impl Into<Option<Msg>> + Clone,
) -> cosmic::Element<'a, Msg> {
    settings::item_row(vec![widget::row::with_capacity(2)
        .push(item)
        .push(widget::horizontal_space())
        .push(widget::icon::from_name("go-next-symbolic").size(16).icon())
        .align_y(cosmic::iced::Alignment::Center)
        .spacing(cosmic::theme::spacing().space_s)
        .into()])
    .apply(widget::container)
    .class(cosmic::theme::Container::List)
    .apply(widget::button::custom)
    .padding(0)
    .class(cosmic::theme::Button::Transparent)
    .on_press_maybe(msg_opt.into())
    .into()
}

async fn connection() -> Result<zbus::Connection, String> {
    match std::env::var("LAUNCH_CONTROL_BUS").as_deref() {
        Ok("session") => zbus::Connection::session()
            .await
            .map_err(|err| err.to_string()),
        _ => zbus::Connection::system()
            .await
            .map_err(|err| err.to_string()),
    }
}

async fn load_devices() -> Result<Vec<DeviceInfoDbus>, String> {
    let connection = connection().await?;
    let proxy = LaunchControlProxy::new(&connection)
        .await
        .map_err(|err| err.to_string())?;
    proxy.list_devices().await.map_err(|err| err.to_string())
}

async fn load_state(id: String, capabilities: LedCapabilities) -> Result<LoadedState, String> {
    let connection = connection().await?;
    let proxy = LaunchControlProxy::new(&connection)
        .await
        .map_err(|err| err.to_string())?;
    let mut state = LoadedState::default();
    if capabilities.mode {
        let (mode, speed) = proxy
            .get_led_state(&id)
            .await
            .map_err(|err| err.to_string())?;
        state.mode = mode;
        state.speed = speed;
    }
    if capabilities.brightness {
        let (brightness, brightness_max) = proxy
            .get_led_brightness(&id)
            .await
            .map_err(|err| err.to_string())?;
        state.brightness = brightness;
        state.brightness_max = brightness_max;
    }
    Ok(state)
}

async fn set_mode(id: String, mode: u8, speed: u8) -> Result<(), String> {
    let connection = connection().await?;
    let proxy = LaunchControlProxy::new(&connection)
        .await
        .map_err(|err| err.to_string())?;
    proxy
        .set_led_mode(&id, mode, speed)
        .await
        .map_err(|err| err.to_string())
}

async fn set_brightness(id: String, brightness: u8) -> Result<(), String> {
    let connection = connection().await?;
    let proxy = LaunchControlProxy::new(&connection)
        .await
        .map_err(|err| err.to_string())?;
    proxy
        .set_led_brightness(&id, brightness)
        .await
        .map_err(|err| err.to_string())
}

impl Application for LaunchControl {
    type Executor = cosmic::executor::Default;

    type Flags = ();

    type Message = Message;

    const APP_ID: &'static str = "com.erinxocon.LaunchControlApplet";

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(core: Core, _flags: Self::Flags) -> (Self, Task<Self::Message>) {
        let app = LaunchControl {
            core,
            ..Default::default()
        };

        (
            app,
            Task::perform(load_devices(), |result| {
                Message::DevicesLoaded(result).into()
            }),
        )
    }

    fn on_close_requested(&self, id: Id) -> Option<Message> {
        Some(Message::PopupClosed(id))
    }

    fn subscription(&self) -> Subscription<Self::Message> {
        Subscription::run(|| {
            let (mut tx, rx) = channel(16);

            tokio::spawn(async move {
                let connection = match connection().await {
                    Ok(connection) => connection,
                    Err(err) => {
                        let _ = tx
                            .send(Message::Error(format!("D-Bus connection failed: {err}")))
                            .await;
                        return;
                    }
                };
                let proxy = match LaunchControlProxy::new(&connection).await {
                    Ok(proxy) => proxy,
                    Err(err) => {
                        let _ = tx
                            .send(Message::Error(format!("D-Bus proxy failed: {err}")))
                            .await;
                        return;
                    }
                };

                let mut connected = match proxy.receive_device_connected().await {
                    Ok(stream) => Box::pin(stream),
                    Err(err) => {
                        let _ = tx
                            .send(Message::Error(format!("signal subscription failed: {err}")))
                            .await;
                        return;
                    }
                };
                let mut disconnected = match proxy.receive_device_disconnected().await {
                    Ok(stream) => Box::pin(stream),
                    Err(err) => {
                        let _ = tx
                            .send(Message::Error(format!("signal subscription failed: {err}")))
                            .await;
                        return;
                    }
                };
                let mut state_changed = match proxy.receive_led_state_changed().await {
                    Ok(stream) => Box::pin(stream),
                    Err(err) => {
                        let _ = tx
                            .send(Message::Error(format!("signal subscription failed: {err}")))
                            .await;
                        return;
                    }
                };

                loop {
                    tokio::select! {
                        Some(signal) = connected.next() => {
                            if let Ok(args) = signal.args() {
                                let _ = tx.send(Message::DeviceConnected(args.info.clone())).await;
                            }
                        }
                        Some(signal) = disconnected.next() => {
                            if let Ok(args) = signal.args() {
                                let _ = tx
                                    .send(Message::DeviceDisconnected(args.id.to_string()))
                                    .await;
                            }
                        }
                        Some(signal) = state_changed.next() => {
                            if let Ok(args) = signal.args() {
                                let _ = tx
                                    .send(Message::LedStateChanged {
                                        id: args.id.to_string(),
                                        mode: args.mode,
                                        speed: args.speed,
                                    })
                                    .await;
                            }
                        }
                        else => break,
                    }
                }
            });

            rx
        })
    }

    fn view(&self) -> Element<'_, Self::Message> {
        self.core
            .applet
            .icon_button("display-symbolic")
            .on_press(Message::TogglePopup)
            .into()
    }

    fn view_window(&self, _id: Id) -> Element<'_, Self::Message> {
        let selected_info = self
            .selected
            .as_ref()
            .and_then(|id| self.devices.iter().find(|device| &device.id == id));
        let caps = self
            .selected
            .as_deref()
            .map_or(LedCapabilities::default(), |id| self.capabilities_of(id));

        let connected = widget::text::body(if selected_info.is_some() {
            fl!("connected")
        } else {
            fl!("disconnected")
        });
        let model = widget::text::body(
            selected_info.map_or(fl!("not-available"), |device| device.board.clone()),
        );
        let firmware_version = widget::text::body(
            selected_info.map_or(fl!("not-available"), |device| device.version.clone()),
        );
        let speed_val = self.led_state.map_or(128, |state| state.speed);
        let brightness_val = self.led_state.map_or(0, |state| state.brightness);
        let brightness_max = self
            .led_state
            .map_or(255, |state| state.brightness_max)
            .max(1);
        let current_mode = self
            .led_state
            .and_then(|state| LedMode::try_from(state.mode).ok());

        let mut device_list = list::ListColumn::new();
        for device in &self.devices {
            let text = widget::text::body(format!("{} ({})", device.board, device.kind));
            let label: Element<'_, Self::Message> =
                if self.selected.as_deref() == Some(device.id.as_str()) {
                    text.font(cosmic::font::bold()).into()
                } else {
                    text.into()
                };
            device_list = device_list.add(led_mode_option(
                label,
                Message::SelectDevice(device.id.clone()),
            ));
        }

        let mut launch_modes = list::ListColumn::new();
        for mode in LedMode::iter_selectable() {
            let text = widget::text::body(format!("{}", mode));
            let label: Element<'_, Self::Message> = if Some(mode) == current_mode {
                text.font(cosmic::font::bold()).into()
            } else {
                text.into()
            };

            launch_modes = launch_modes.add(led_mode_option(label, Message::ChangeLedMode(mode)));
        }

        let theme = cosmic::theme::active();
        let mut muted: cosmic::iced::Color = theme.cosmic().on_bg_color().into();
        muted.a = 0.5;

        let padding = if self.core.is_condensed() {
            theme.cosmic().space_s()
        } else {
            theme.cosmic().space_l()
        };

        let mut content = Column::new();

        let mut device_information = Column::new().push(model).push(firmware_version);

        device_information = device_information.push(Element::from(row!(
            widget::horizontal_space(),
            connected,
            widget::horizontal_space()
        )));

        content = content.push(device_information);

        if let Some(error) = &self.error {
            content = content.push(widget::text::body(error.as_str()));
        }

        if self.devices.is_empty() {
            content = content.push(widget::text::body(fl!("no-keyboards")));
        } else {
            content = content.push(device_list);

            if caps.mode {
                content = content.push(widget::text::body(fl!("speed"))).push(
                    widget::slider(0..=255, speed_val, Self::Message::SpeedChange)
                        .on_release(Self::Message::SpeedCommit(speed_val)),
                );
            } else {
                content = content.push(
                    widget::text::body(fl!("speed-unsupported"))
                        .class(cosmic::theme::Text::Color(muted)),
                );
            }

            if caps.brightness {
                content = content.push(widget::text::body(fl!("brightness"))).push(
                    widget::slider(
                        0..=brightness_max,
                        brightness_val,
                        Self::Message::BrightnessChange,
                    )
                    .on_release(Self::Message::BrightnessCommit(brightness_val)),
                );
            } else {
                content = content.push(
                    widget::text::body(fl!("brightness-unsupported"))
                        .class(cosmic::theme::Text::Color(muted)),
                );
            }

            if caps.mode {
                content = content.push(launch_modes);
            } else {
                content = content.push(
                    widget::text::body(fl!("modes-unsupported"))
                        .class(cosmic::theme::Text::Color(muted)),
                );
            }
        }

        content = content.padding(padding).spacing(padding);

        self.core.applet.popup_container(content).into()
    }

    fn update(&mut self, message: Self::Message) -> Task<Self::Message> {
        match message {
            Message::TogglePopup => return self.toggle_popup(),
            Message::PopupClosed(id) => {
                if self.popup.as_ref() == Some(&id) {
                    self.popup = None;
                }
            }
            Message::DevicesLoaded(Ok(devices)) => {
                self.devices = devices;
                self.error = None;
                let selection_valid = self
                    .selected
                    .as_ref()
                    .is_some_and(|id| self.devices.iter().any(|device| &device.id == id));
                if !selection_valid {
                    self.selected = self.devices.first().map(|device| device.id.clone());
                }
                if let Some(id) = self.selected.clone() {
                    let capabilities = self.capabilities_of(&id);
                    return Task::perform(load_state(id, capabilities), |result| {
                        Message::LedStateLoaded(result).into()
                    });
                }
            }
            Message::DevicesLoaded(Err(err)) => self.error = Some(err),
            Message::LedStateLoaded(Ok(state)) => {
                self.led_state = Some(state);
                self.error = None;
            }
            Message::LedStateLoaded(Err(err)) => self.error = Some(err),
            Message::SelectDevice(id) => {
                self.selected = Some(id.clone());
                self.led_state = None;
                let capabilities = self.capabilities_of(&id);
                return Task::perform(load_state(id, capabilities), |result| {
                    Message::LedStateLoaded(result).into()
                });
            }
            Message::SpeedChange(speed) => {
                if let Some(state) = &mut self.led_state {
                    state.speed = speed;
                }
            }
            Message::SpeedCommit(speed) => {
                if let (Some(id), Some(state)) = (self.selected.clone(), self.led_state) {
                    if self.capabilities_of(&id).mode {
                        return Task::perform(set_mode(id, state.mode, speed), |result| {
                            Message::CommandFinished(result).into()
                        });
                    }
                }
            }
            Message::BrightnessChange(brightness) => {
                if let Some(state) = &mut self.led_state {
                    state.brightness = brightness;
                }
            }
            Message::BrightnessCommit(brightness) => {
                if let (Some(id), Some(_)) = (self.selected.clone(), self.led_state) {
                    if self.capabilities_of(&id).brightness {
                        return Task::perform(set_brightness(id, brightness), |result| {
                            Message::CommandFinished(result).into()
                        });
                    }
                }
            }
            Message::ChangeLedMode(mode) => {
                if let (Some(id), Some(state)) = (self.selected.clone(), self.led_state) {
                    if self.capabilities_of(&id).mode {
                        let mode = u8::from(mode);
                        self.led_state = Some(LoadedState { mode, ..state });
                        return Task::perform(set_mode(id, mode, state.speed), |result| {
                            Message::CommandFinished(result).into()
                        });
                    }
                }
            }
            Message::DeviceConnected(device) => {
                if !self.devices.iter().any(|known| known.id == device.id) {
                    self.devices.push(device.clone());
                }
                if self.selected.is_none() {
                    self.selected = Some(device.id.clone());
                    let capabilities = device.capabilities;
                    return Task::perform(load_state(device.id, capabilities), |result| {
                        Message::LedStateLoaded(result).into()
                    });
                }
            }
            Message::DeviceDisconnected(id) => {
                self.devices.retain(|device| device.id != id);
                if self.selected.as_deref() == Some(id.as_str()) {
                    self.selected = self.devices.first().map(|device| device.id.clone());
                    self.led_state = None;
                    if let Some(selected) = self.selected.clone() {
                        let capabilities = self.capabilities_of(&selected);
                        return Task::perform(load_state(selected, capabilities), |result| {
                            Message::LedStateLoaded(result).into()
                        });
                    }
                }
            }
            Message::LedStateChanged { id, mode, speed } => {
                if self.selected.as_deref() == Some(id.as_str()) {
                    if let Some(state) = &mut self.led_state {
                        state.mode = mode;
                        state.speed = speed;
                    }
                }
            }
            Message::CommandFinished(Ok(())) => self.error = None,
            Message::CommandFinished(Err(err)) => self.error = Some(err),
            Message::Error(err) => self.error = Some(err),
        }
        Task::none()
    }

    fn style(&self) -> Option<cosmic::iced_runtime::Appearance> {
        Some(cosmic::applet::style())
    }
}

impl LaunchControl {
    /// LED capabilities of the device with the given wire id.
    fn capabilities_of(&self, id: &str) -> LedCapabilities {
        self.devices
            .iter()
            .find(|device| device.id == id)
            .map_or(LedCapabilities::default(), |device| device.capabilities)
    }

    fn toggle_popup(&mut self) -> Task<Message> {
        if let Some(p) = self.popup.take() {
            destroy_popup(p)
        } else {
            let new_id = Id::unique();
            self.popup.replace(new_id);
            let mut popup_settings = self.core.applet.get_popup_settings(
                self.core.main_window_id().unwrap(),
                new_id,
                None,
                None,
                None,
            );
            popup_settings.positioner.size_limits = Limits::NONE
                .max_width(672.0)
                .min_width(600.0)
                .min_height(200.0)
                .max_height(1080.0);
            get_popup(popup_settings)
        }
    }
}
