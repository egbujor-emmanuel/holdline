//! Puts whole frames on a device of this host.

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use anyhow::Context;

pub struct Raw(OwnedFd);

impl Raw {
    pub fn open() -> anyhow::Result<Self> {
        // SAFETY: socket has no preconditions; what it returns is checked.
        let socket =
            unsafe { libc::socket(libc::AF_PACKET, libc::SOCK_RAW | libc::SOCK_CLOEXEC, 0) };
        if socket < 0 {
            return Err(std::io::Error::last_os_error()).context("no socket for whole frames");
        }
        // SAFETY: the descriptor was just opened and is nobody else's.
        Ok(Self(unsafe { OwnedFd::from_raw_fd(socket) }))
    }

    /// Sends an Ethernet frame, header and all, out of the device `index`.
    pub fn send(&self, index: u32, frame: &[u8]) -> std::io::Result<()> {
        let (Some(to_whom), Some(kind)) = (frame.first_chunk::<6>(), frame.get(12..14)) else {
            return Err(std::io::ErrorKind::InvalidInput.into());
        };
        // SAFETY: sockaddr_ll is plain integers, for which zero is a valid value.
        let mut to: libc::sockaddr_ll = unsafe { std::mem::zeroed() };
        to.sll_family = libc::AF_PACKET as u16;
        to.sll_protocol = u16::from_ne_bytes([kind[0], kind[1]]);
        to.sll_ifindex = i32::try_from(index).map_err(|_| std::io::ErrorKind::InvalidInput)?;
        to.sll_halen = 6;
        to.sll_addr[..6].copy_from_slice(to_whom);
        // SAFETY: the frame and the address live through the call, with their own sizes given.
        let sent = unsafe {
            libc::sendto(
                self.0.as_raw_fd(),
                frame.as_ptr().cast(),
                frame.len(),
                0,
                (&raw const to).cast(),
                size_of::<libc::sockaddr_ll>() as u32,
            )
        };
        if sent < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }
}
