//! The `wifi` scheme (protocol: wl_kpid_logic::wifictl): a settings program
//! reads `status` and `networks` and writes commands to `ctl`. Served on its
//! own thread; commands go to the wifi thread (wifi.rs), which keeps
//! [`Shared`] up to date.
use std::collections::BTreeMap;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard};

use redox_scheme::scheme::SchemeSync;
use redox_scheme::{CallerCtx, OpenResult, Socket};
use scheme_utils::{Blocking, FpathWriter};
use syscall::schemev2::NewFdFlags;
use syscall::{Error, Result, Stat, EACCES, EBADF, EINVAL, EIO, ENOENT, MODE_DIR, MODE_FILE};
use wl_kpid_logic::wifictl::{self, Command, Network, Status};

/// What the wifi thread knows, for `status` and `networks`
#[derive(Default)]
pub struct Shared {
    pub status: Status,
    pub networks: Vec<Network>,
}

pub type SharedRef = Arc<Mutex<Shared>>;

/// A poisoned lock still holds the last state written: use it
pub fn lock(shared: &SharedRef) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

const ROOT: usize = 1;
/// A `join` is three short lines; nothing longer is a command
const COMMAND_MAX: usize = 256;

enum Handle {
    /// `status` or `networks`: the text as it was when the file was opened
    Text(&'static str, Vec<u8>),
    Ctl,
}

pub struct WifiScheme {
    shared: SharedRef,
    commands: Sender<Command>,
    handles: BTreeMap<usize, Handle>,
    next_id: usize,
}

/// Registers the scheme (before the daemon leaves its namespace) and
/// serves it on a thread of its own
pub fn spawn(shared: SharedRef, commands: Sender<Command>) {
    let socket = match Socket::create() {
        Ok(socket) => socket,
        Err(err) => {
            log::error!("no {} scheme: {err}", wifictl::SCHEME);
            return;
        }
    };
    let mut scheme = WifiScheme { shared, commands, handles: BTreeMap::new(), next_id: ROOT + 1 };
    let handler = Blocking::new(Box::new(socket), 16);
    if let Err(err) = redox_scheme::scheme::register_sync_scheme(handler.socket(), wifictl::SCHEME, &mut scheme) {
        // A second adapter: the first one has the name
        log::warn!("the {} scheme is not ours ({err}): no Wi-Fi settings for this adapter", wifictl::SCHEME);
        return;
    }
    std::thread::Builder::new()
        .name("wifictl".into())
        .spawn(move || {
            let Err(err) = handler.process_requests_blocking(scheme);
            log::error!("{} scheme stopped: {err}", wifictl::SCHEME);
        })
        .expect("wl-kpid: wifictl thread");
}

impl SchemeSync for WifiScheme {
    fn scheme_root(&mut self) -> Result<usize> {
        Ok(ROOT)
    }

    fn openat(&mut self, dirfd: usize, path: &str, _flags: usize, _fcntl_flags: u32, ctx: &CallerCtx) -> Result<OpenResult> {
        if dirfd != ROOT {
            return Err(Error::new(EACCES));
        }
        let handle = match path.trim_matches('/') {
            "status" => Handle::Text("status", lock(&self.shared).status.to_text().into_bytes()),
            "networks" => {
                Handle::Text("networks", wifictl::networks_to_text(&lock(&self.shared).networks).into_bytes())
            }
            // Joining takes a passphrase and changes the machine's network
            "ctl" if ctx.uid == 0 => Handle::Ctl,
            "ctl" => return Err(Error::new(EACCES)),
            _ => return Err(Error::new(ENOENT)),
        };
        let id = self.next_id;
        self.next_id += 1;
        self.handles.insert(id, handle);
        Ok(OpenResult::ThisScheme { number: id, flags: NewFdFlags::POSITIONED })
    }

    fn read(&mut self, id: usize, buf: &mut [u8], offset: u64, _flags: u32, _ctx: &CallerCtx) -> Result<usize> {
        let Some(Handle::Text(_, text)) = self.handles.get(&id) else {
            return Err(Error::new(EBADF));
        };
        let rest = text.get(usize::try_from(offset).unwrap_or(usize::MAX)..).unwrap_or(&[]);
        let n = rest.len().min(buf.len());
        buf[..n].copy_from_slice(&rest[..n]);
        Ok(n)
    }

    fn write(&mut self, id: usize, buf: &[u8], _offset: u64, _flags: u32, _ctx: &CallerCtx) -> Result<usize> {
        let Some(Handle::Ctl) = self.handles.get(&id) else {
            return Err(Error::new(EBADF));
        };
        if buf.len() > COMMAND_MAX {
            return Err(Error::new(EINVAL));
        }
        let text = std::str::from_utf8(buf).map_err(|_| Error::new(EINVAL))?;
        let command = Command::parse(text).map_err(|err| {
            log::warn!("{} ctl: command refused ({err:?})", wifictl::SCHEME);
            Error::new(EINVAL)
        })?;
        self.commands.send(command).map_err(|_| Error::new(EIO))?;
        Ok(buf.len())
    }

    fn fsize(&mut self, id: usize, _ctx: &CallerCtx) -> Result<u64> {
        match self.handles.get(&id) {
            Some(Handle::Text(_, text)) => Ok(text.len() as u64),
            Some(Handle::Ctl) => Ok(0),
            None => Err(Error::new(EBADF)),
        }
    }

    fn fcntl(&mut self, _id: usize, _cmd: usize, _arg: usize, _ctx: &CallerCtx) -> Result<usize> {
        Ok(0)
    }

    fn fpath(&mut self, id: usize, buf: &mut [u8], _ctx: &CallerCtx) -> Result<usize> {
        let name = match self.handles.get(&id) {
            Some(Handle::Text(name, _)) => *name,
            Some(Handle::Ctl) => "ctl",
            None if id == ROOT => "",
            None => return Err(Error::new(EBADF)),
        };
        FpathWriter::with(buf, wifictl::SCHEME, |w| {
            w.push_str(name);
            Ok(())
        })
    }

    fn fstat(&mut self, id: usize, stat: &mut Stat, _ctx: &CallerCtx) -> Result<()> {
        let (mode, size) = match self.handles.get(&id) {
            Some(Handle::Text(_, text)) => (MODE_FILE | 0o444, text.len() as u64),
            Some(Handle::Ctl) => (MODE_FILE | 0o200, 0),
            None if id == ROOT => (MODE_DIR | 0o555, 0),
            None => return Err(Error::new(EBADF)),
        };
        stat.st_mode = mode;
        stat.st_size = size;
        Ok(())
    }

    fn fsync(&mut self, _id: usize, _ctx: &CallerCtx) -> Result<()> {
        Ok(())
    }

    fn on_close(&mut self, id: usize) {
        self.handles.remove(&id);
    }
}
