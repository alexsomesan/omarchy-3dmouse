//! The spacenavd session over sixdof (spec §4.2). sixdof does the codec,
//! handshake, requests and event queueing; it has no reconnect, so each
//! `connect` builds a fresh client and the engine decides when.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use sixdof::{Client, Error, Event, EventMask};

use crate::engine::{Daemon, DaemonError, DaemonEvent, Snapshot};
use crate::protocol::DaemonStatus;

/// The name spacenavd shows for this client in its log.
const CLIENT_NAME: &str = "omarchy-3dmouse";

pub struct SpnavDaemon {
    socket: PathBuf,
    spacenavd_installed: fn() -> bool,
    client: Option<Client>,
}

impl SpnavDaemon {
    /// `socket` is where spacenavd listens; `spacenavd_installed` tells
    /// `NotRunning` from `NotInstalled` when connecting fails.
    pub fn new(socket: PathBuf, spacenavd_installed: fn() -> bool) -> SpnavDaemon {
        SpnavDaemon {
            socket,
            spacenavd_installed,
            client: None,
        }
    }

    /// The system's spacenavd: `$SPNAV_SOCKET`, a `socket =` line in
    /// `/etc/spnavrc`, else the default (sixdof resolves it).
    pub fn system() -> SpnavDaemon {
        SpnavDaemon::new(sixdof::socket_path(), spacenavd_on_system)
    }

    fn client(&mut self) -> Result<&mut Client, DaemonError> {
        self.client
            .as_mut()
            .ok_or_else(|| DaemonError::Lost("not connected".into()))
    }

    fn not_connected(&self) -> DaemonStatus {
        if (self.spacenavd_installed)() {
            DaemonStatus::NotRunning
        } else {
            DaemonStatus::NotInstalled
        }
    }
}

/// Whether a `spacenavd` binary exists: `/usr/bin/spacenavd`, or on `PATH`.
pub fn spacenavd_on_system() -> bool {
    if Path::new("/usr/bin/spacenavd").is_file() {
        return true;
    }
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|dir| dir.join("spacenavd").is_file())
    })
}

fn lost_or_refused(err: Error) -> DaemonError {
    match err {
        Error::Refused => DaemonError::Refused("spacenavd refused the request".into()),
        other => DaemonError::Lost(other.to_string()),
    }
}

impl Daemon for SpnavDaemon {
    fn connect(&mut self) -> Result<(), DaemonStatus> {
        self.client = None;
        let mut client = match Client::connect_at(&self.socket) {
            Ok(client) => client,
            Err(Error::Io(err))
                if matches!(
                    err.kind(),
                    ErrorKind::NotFound | ErrorKind::ConnectionRefused
                ) =>
            {
                return Err(self.not_connected());
            }
            Err(err) => {
                eprintln!(
                    "spacenavd: connecting to {} failed: {err}",
                    self.socket.display()
                );
                return Err(DaemonStatus::NotRunning);
            }
        };
        if client.protocol_version() < 1 {
            eprintln!("spacenavd: protocol v0 only; it can't be configured");
            return Err(DaemonStatus::NotRunning);
        }
        let setup = client
            .set_event_mask(EventMask::DEVICE | EventMask::CONFIG)
            .and_then(|()| client.set_name(CLIENT_NAME));
        if let Err(err) = setup {
            eprintln!("spacenavd: setting up the connection failed: {err}");
            return Err(DaemonStatus::NotRunning);
        }
        self.client = Some(client);
        Ok(())
    }

    fn disconnect(&mut self) {
        self.client = None;
    }

    fn read(&mut self) -> Result<Snapshot, DaemonError> {
        let mut config = self.client()?.config();
        let overall = config.sensitivity().map_err(lost_or_refused)?;
        let axes = config.axis_sensitivity().map_err(lost_or_refused)?;
        let swap_yz = config.swap_yz().map_err(lost_or_refused)?;
        Ok(Snapshot {
            overall,
            axes,
            swap_yz,
        })
    }

    fn device_name(&mut self) -> Result<Option<String>, DaemonError> {
        let device = self.client()?.refresh_device().map_err(lost_or_refused)?;
        Ok(device.map(|d| d.name.clone()))
    }

    fn set_overall(&mut self, value: f32) -> Result<(), DaemonError> {
        self.client()?
            .config()
            .set_sensitivity(value)
            .map_err(lost_or_refused)
    }

    fn set_axes(&mut self, axes: [f32; 6]) -> Result<(), DaemonError> {
        self.client()?
            .config()
            .set_axis_sensitivity(axes)
            .map_err(lost_or_refused)
    }

    fn save(&mut self) -> Result<(), DaemonError> {
        self.client()?.config().save().map_err(lost_or_refused)
    }

    fn restore(&mut self) -> Result<(), DaemonError> {
        self.client()?.config().restore().map_err(lost_or_refused)
    }

    fn events(&mut self) -> Result<Vec<DaemonEvent>, DaemonError> {
        let client = self.client()?;
        let mut events = Vec::new();
        while let Some(event) = client.poll().map_err(lost_or_refused)? {
            match event {
                Event::Config { .. } => events.push(DaemonEvent::Config),
                Event::Device { .. } => events.push(DaemonEvent::Device),
                _ => {} // motion and buttons are masked out; drop strays
            }
        }
        Ok(events)
    }
}
