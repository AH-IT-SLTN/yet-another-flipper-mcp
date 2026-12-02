//! Transport resolution: pick USB or BLE, open it, and hand back a client.
//!
//! Adapted from the FlipperHero CLI's connect module (MIT) so the MCP server
//! shares the same connection behaviour.

use std::time::Duration;

#[cfg(feature = "ble")]
use flipper_ble::BleTransport;
use flipper_core::client::Client;
use flipper_usb::UsbTransport;

use crate::config::Config;

/// Both concrete clients behind one enum, so tool dispatch can run against
/// `Client<T>` without dynamic dispatch.
pub enum Link {
    Usb(Client<UsbTransport>),
    #[cfg(feature = "ble")]
    Ble(Client<BleTransport>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportChoice {
    Auto,
    Usb,
    Ble,
}

impl TransportChoice {
    pub fn parse(s: &str) -> anyhow::Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" | "" => Ok(Self::Auto),
            "usb" => Ok(Self::Usb),
            "ble" | "bluetooth" => Ok(Self::Ble),
            other => anyhow::bail!("unknown transport '{other}' (use auto|usb|ble)"),
        }
    }
}

pub struct ConnectOptions {
    pub transport: TransportChoice,
    pub device: Option<String>,
    pub port: Option<String>,
    pub timeout: Duration,
}

impl ConnectOptions {
    pub fn from_config(config: &Config) -> anyhow::Result<Self> {
        Ok(Self {
            transport: TransportChoice::parse(&config.flipper.transport)?,
            device: non_empty(&config.flipper.device),
            port: non_empty(&config.flipper.port),
            timeout: config.timeout(),
        })
    }
}

fn non_empty(s: &str) -> Option<String> {
    if s.trim().is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}

#[cfg(not(feature = "ble"))]
fn no_ble() -> anyhow::Error {
    anyhow::anyhow!(
        "this build has no Bluetooth support; use USB or rebuild with default features"
    )
}

impl Link {
    pub async fn open(options: &ConnectOptions) -> anyhow::Result<Self> {
        match options.transport {
            TransportChoice::Usb => Ok(Self::Usb(Self::usb_client_retried(options).await?)),
            #[cfg(feature = "ble")]
            TransportChoice::Ble => Ok(Self::Ble(Self::ble_client_retried(options).await?)),
            #[cfg(not(feature = "ble"))]
            TransportChoice::Ble => Err(no_ble()),
            TransportChoice::Auto => {
                match flipper_usb::find_port(options.port.as_deref()) {
                    Ok(_) => match Self::usb_client_retried(options).await {
                        Ok(client) => return Ok(Self::Usb(client)),
                        Err(error) => {
                            #[cfg(feature = "ble")]
                            eprintln!("usb connect failed ({error:#}); trying bluetooth");
                            #[cfg(not(feature = "ble"))]
                            return Err(error);
                        }
                    },
                    Err(error) => {
                        #[cfg(not(feature = "ble"))]
                        return Err(anyhow::anyhow!("{error}"));
                        #[cfg(feature = "ble")]
                        let _ = error;
                    }
                }
                #[cfg(feature = "ble")]
                return Ok(Self::Ble(Self::ble_client_retried(options).await?));
            }
        }
    }

    async fn usb_client_retried(options: &ConnectOptions) -> anyhow::Result<Client<UsbTransport>> {
        match Self::usb_client(options).await {
            Ok(client) => Ok(client),
            Err(first) => {
                tokio::time::sleep(Duration::from_millis(400)).await;
                Self::usb_client(options)
                    .await
                    .map_err(|second| anyhow::anyhow!("{first}; retry also failed: {second}"))
            }
        }
    }

    async fn usb_client(options: &ConnectOptions) -> anyhow::Result<Client<UsbTransport>> {
        let port = options.port.clone();
        let transport = tokio::task::spawn_blocking(move || {
            UsbTransport::open(port.as_deref()).map_err(|error| anyhow::anyhow!("{error}"))
        })
        .await??;
        Ok(Client::start(transport, options.timeout))
    }

    #[cfg(feature = "ble")]
    async fn ble_client_retried(options: &ConnectOptions) -> anyhow::Result<Client<BleTransport>> {
        match Self::ble_client(options).await {
            Ok(client) => Ok(client),
            Err(first) => {
                tokio::time::sleep(Duration::from_millis(400)).await;
                Self::ble_client(options)
                    .await
                    .map_err(|second| anyhow::anyhow!("{first}; retry also failed: {second}"))
            }
        }
    }

    #[cfg(feature = "ble")]
    async fn ble_client(options: &ConnectOptions) -> anyhow::Result<Client<BleTransport>> {
        let adapter = flipper_ble::first_adapter()
            .await
            .map_err(|error| anyhow::anyhow!("{error}"))?;
        let transport = BleTransport::connect(&adapter, options.device.as_deref())
            .await
            .map_err(|error| anyhow::anyhow!("{error}"))?;
        Ok(Client::start(transport, options.timeout))
    }
}
