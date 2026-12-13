//! Saved machines backed by an already running Herdr server. Keep the URI in
//! the existing catalog target so profile IDs, selection and reconnects work
//! unchanged. Only the socket directory needs to be shared with the server.

use std::io;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use crate::api::client::{ApiClient, ConnectionTarget};
use crate::server::socket_paths::derive_client_socket_from_api_socket;

const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
pub(crate) struct UnixMachine<'a>(&'a Path);

impl<'a> UnixMachine<'a> {
    pub(crate) fn from_target(target: &'a str) -> Option<Self> {
        target
            .strip_prefix("unix://")
            .map(|path| Self(Path::new(path)))
    }

    pub(crate) fn validate(self, session: &str) -> Result<(), String> {
        if !cfg!(unix) {
            return Err("Unix socket machines require a Unix client".into());
        }
        if !self.0.is_absolute() || self.0.file_name().is_none() {
            return Err("expected an absolute API socket path: unix:///path/to/herdr.sock".into());
        }
        if session != crate::session::DEFAULT_SESSION_NAME {
            return Err("the Unix socket already selects a session".into());
        }
        Ok(())
    }

    pub(crate) fn default_label(self) -> String {
        self.0
            .parent()
            .and_then(Path::file_name)
            .or_else(|| self.0.file_stem())
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }

    pub(crate) fn api_client(self) -> ApiClient {
        ApiClient::for_target(ConnectionTarget::SocketPath(self.0.to_owned()))
    }

    pub(crate) fn connect(self, cancelled: &AtomicBool) -> io::Result<crate::ipc::LocalStream> {
        let path = derive_client_socket_from_api_socket(self.0);
        crate::ipc::connect_local_stream_cancellable(&path, cancelled, Instant::now() + TIMEOUT)
            .map_err(|error| {
                // A sandbox may be stopped temporarily. Keep retrying when its sockets vanish.
                let kind = match error.kind() {
                    io::ErrorKind::NotFound => io::ErrorKind::ConnectionRefused,
                    kind => kind,
                };
                io::Error::new(kind, format!("client socket {}: {error}", path.display()))
            })
    }

    pub(crate) fn check(self) -> io::Result<()> {
        self.api_client()
            .status_with_timeout(TIMEOUT)
            .map_err(|error| {
                io::Error::other(format!("API socket {}: {error}", self.0.display()))
            })?;
        let mut stream = self.connect(&AtomicBool::new(false))?;
        let negotiation = crate::client::probe_endpoint_negotiation(&mut stream)?;
        if !negotiation.supports_surface_interest() || !negotiation.supports_health_check() {
            return Err(io::Error::other("Herdr server lacks multi-machine support"));
        }
        Ok(())
    }
}
