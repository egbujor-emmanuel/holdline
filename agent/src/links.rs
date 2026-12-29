//! Hears from the kernel that a network device came or went, a machine's tap
//! among them: virtax makes it before the machine runs on it.

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use anyhow::Context;
use tokio::io::unix::AsyncFd;

pub struct Links(AsyncFd<OwnedFd>);

impl Links {
    pub fn listen() -> anyhow::Result<Self> {
        let kind = libc::SOCK_RAW | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK;
        // SAFETY: socket has no preconditions; what it returns is checked.
        let socket = unsafe { libc::socket(libc::AF_NETLINK, kind, libc::NETLINK_ROUTE) };
        if socket < 0 {
            return Err(std::io::Error::last_os_error()).context("the kernel's news is not heard");
        }
        // SAFETY: the descriptor was just opened and is nobody else's.
        let socket = unsafe { OwnedFd::from_raw_fd(socket) };
        // SAFETY: sockaddr_nl is plain integers, for which zero is a valid value.
        let mut at: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
        at.nl_family = libc::AF_NETLINK as u16;
        at.nl_groups = libc::RTMGRP_LINK as u32;
        // SAFETY: the address lives through the call, with its own size given.
        let bound = unsafe {
            libc::bind(
                socket.as_raw_fd(),
                (&raw const at).cast(),
                size_of::<libc::sockaddr_nl>() as u32,
            )
        };
        if bound < 0 {
            return Err(std::io::Error::last_os_error()).context("the kernel's news is not heard");
        }
        // SAFETY: the descriptor is this socket's alone, and stays open for as
        // long as it is registered: both end when what is made here is dropped.
        Ok(Self(unsafe { AsyncFd::register(socket) }?))
    }

    /// Returns once there is news. What it says is not read, only that it is:
    /// some may have been lost, and who asks looks for itself anyway.
    pub async fn changed(&self) -> anyhow::Result<()> {
        let mut ready = self.0.readable().await?;
        let mut news = [0_u8; 8192];
        loop {
            // SAFETY: the buffer lives through the call, with its own size given.
            let got = unsafe {
                libc::recv(
                    self.0.as_raw_fd(),
                    news.as_mut_ptr().cast(),
                    news.len(),
                    libc::MSG_TRUNC,
                )
            };
            if got >= 0 {
                continue;
            }
            let error = std::io::Error::last_os_error();
            match error.raw_os_error() {
                // More came than was kept for us: that is news as well.
                Some(libc::ENOBUFS | libc::EINTR) => {}
                Some(libc::EAGAIN) => {
                    ready.clear_ready();
                    return Ok(());
                }
                _ => return Err(error).context("the kernel's news is not heard any more"),
            }
        }
    }
}
