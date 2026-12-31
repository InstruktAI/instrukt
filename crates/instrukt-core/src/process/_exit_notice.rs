//! The system's notice that a child ended.
//!
//! Waiting for a child takes no limit, so a limited wait looks at the child
//! again and again. This notice ends the pause between two looks as soon as
//! the child ends. It reaps nothing and decides nothing: the look that follows
//! does both.

use std::os::fd::OwnedFd;
use std::time::Duration;

#[cfg(target_os = "macos")]
use nix::sys::event::{EvFlags, EventFilter, FilterFlag, KEvent, Kqueue};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::process::Pid;
#[cfg(target_os = "linux")]
use rustix::process::{PidfdFlags, pidfd_open};

/// A descriptor that becomes readable when the child it was opened for ends.
pub(super) struct ExitNotice(OwnedFd);

impl ExitNotice {
    /// Watches `child`, which its parent has not reaped yet.
    #[cfg(target_os = "linux")]
    pub(super) fn watch(child: Pid) -> std::io::Result<Self> {
        Ok(Self(pidfd_open(child, PidfdFlags::empty())?))
    }

    /// Watches `child`, which its parent has not reaped yet. A child that is
    /// already ending can no longer be watched, which is an error.
    #[cfg(target_os = "macos")]
    pub(super) fn watch(child: Pid) -> std::io::Result<Self> {
        let queue = Kqueue::new()?;
        let exit = KEvent::new(
            child.as_raw_nonzero().get() as usize,
            EventFilter::EVFILT_PROC,
            EvFlags::EV_ADD,
            FilterFlag::NOTE_EXIT,
            0,
            0,
        );
        queue.kevent(&[exit], &mut [], None)?;
        Ok(Self(queue.into()))
    }

    /// Waits up to `pause` for the child to end, and tells whether it did. A
    /// signal this process handles meanwhile ends the wait early.
    pub(super) fn ended_within(&self, pause: Duration) -> std::io::Result<bool> {
        let pause = Timespec::try_from(pause).map_err(|_| Errno::INVAL)?;
        match poll(&mut [PollFd::new(&self.0, PollFlags::IN)], Some(&pause)) {
            Ok(ready) => Ok(ready > 0),
            Err(Errno::INTR) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }
}
