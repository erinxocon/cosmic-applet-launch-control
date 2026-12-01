// SPDX-License-Identifier: GPL-3.0-only

//! Privileged D-Bus service for controlling System76 keyboard LEDs.
//!
//! The daemon owns all EC access. Clients (the applet, and later PyEctool and
//! the web server) talk to it over the system bus.

use std::sync::Arc;
use std::time::Duration;

use launch_control_daemon::{dbus, device, watcher};
use launch_control_protocol::{dbus as names, DeviceInfoDbus, Event};
use log::{error, info};
use tokio::sync::mpsc;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Default to `warn` globally so zbus's INFO-level `#[instrument]` spans (and
    // the `tracing::span` records the tracing/log bridge emits for them) stay out
    // of the journal, while keeping this crate's own logs at `info`.
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("warn,launch_control_daemon=info"),
    )
    .init();

    let manager = Arc::new(device::DeviceManager::new());

    // The internal laptop EC is static: probe it once at startup.
    if let Some(backend) = device::scan_lpc() {
        let info = backend.info().clone();
        info!("found internal LPC EC: {} ({})", info.board, info.version);
        manager.insert(backend);
    }

    // Initial USB scan.
    for event in manager.rescan_usb().await {
        if let Event::DeviceConnected(info) = event {
            info!("found USB keyboard: {} ({})", info.board, info.version);
        }
    }

    let iface = dbus::LaunchControlIface {
        manager: manager.clone(),
    };

    let builder = match std::env::var("LAUNCH_CONTROL_BUS").as_deref() {
        Ok("session") => zbus::connection::Builder::session()?,
        _ => zbus::connection::Builder::system()?,
    };

    let connection = builder
        .name(names::BUS_NAME)?
        .serve_at(names::OBJECT_PATH, iface)?
        .build()
        .await?;

    let iface_ref = connection
        .object_server()
        .interface::<_, dbus::LaunchControlIface>(names::OBJECT_PATH)
        .await?;

    // `LAUNCH_CONTROL_NO_UDEV` lets tests run without a udev monitor.
    let mut watcher = if std::env::var("LAUNCH_CONTROL_NO_UDEV").is_ok() {
        None
    } else {
        Some(watcher::UdevWatcher::new()?)
    };

    // Coalesce bursts of udev events (one per interface, etc.) before rescanning.
    let (trigger_tx, trigger_rx) = mpsc::channel(1);
    let (scan_tx, mut scan_rx) = mpsc::channel(1);
    tokio::spawn(debounce(trigger_rx, scan_tx));

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                info!("shutting down");
                break;
            }
            event = async {
                match watcher.as_mut() {
                    Some(watcher) => watcher.next().await,
                    None => std::future::pending().await,
                }
            } => {
                match event {
                    Some(Ok(_)) => {
                        let _ = trigger_tx.try_send(());
                    }
                    Some(Err(err)) => error!("udev error: {err}"),
                    None => break,
                }
            }
            Some(()) = scan_rx.recv() => {
                for event in manager.rescan_usb().await {
                    match event {
                        Event::DeviceConnected(info) => {
                            dbus::LaunchControlIface::device_connected(
                                iface_ref.signal_emitter(),
                                DeviceInfoDbus::from(info),
                            )
                            .await?;
                        }
                        Event::DeviceDisconnected(id) => {
                            dbus::LaunchControlIface::device_disconnected(
                                iface_ref.signal_emitter(),
                                &id.to_wire(),
                            )
                            .await?;
                        }
                        Event::LedStateChanged { .. } => {}
                    }
                }
            }
        }
    }

    Ok(())
}

/// Emit one scan trigger after a burst of udev events settles.
async fn debounce(mut triggers: mpsc::Receiver<()>, out: mpsc::Sender<()>) {
    while triggers.recv().await.is_some() {
        tokio::time::sleep(Duration::from_millis(250)).await;
        while triggers.try_recv().is_ok() {}
        if out.send(()).await.is_err() {
            break;
        }
    }
}
