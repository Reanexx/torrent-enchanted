//! NAT-PMP: asks routers that don't speak UPnP (often Apple's and some VPNs) to open our port.

use std::{
    net::Ipv4Addr,
    sync::atomic::{AtomicU16, Ordering::Relaxed},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use tokio::net::UdpSocket;

/// The outside port the router gave us, 0 if it didn't.
pub static OPEN_PORT: AtomicU16 = AtomicU16::new(0);
const LIFETIME: u32 = 3600;

fn gateway() -> Option<Ipv4Addr> {
    // SAFETY: the row is plain numbers, valid as zeros, and outlives the call.
    let row = unsafe {
        let mut row = std::mem::zeroed();
        let to = u32::from_ne_bytes([1, 1, 1, 1]); // any internet address; nothing is sent to it
        if windows_sys::Win32::NetworkManagement::IpHelper::GetBestRoute(to, 0, &mut row) != 0 {
            return None;
        }
        row
    };
    Some(Ipv4Addr::from(row.dwForwardNextHop.to_ne_bytes())).filter(|ip| ip.is_private())
}

fn request(tcp: bool, port: u16) -> [u8; 12] {
    let mut r = [0; 12];
    r[1] = if tcp { 2 } else { 1 };
    r[4..6].copy_from_slice(&port.to_be_bytes());
    r[6..8].copy_from_slice(&port.to_be_bytes());
    r[8..].copy_from_slice(&LIFETIME.to_be_bytes());
    r
}

/// The outside port in a good answer to `request`.
fn answer(request: &[u8; 12], a: &[u8]) -> Result<u16> {
    if a.len() < 16 || a[0] != 0 || a[1] != request[1] + 128 || a[8..10] != request[4..6] {
        bail!("not an answer to our question");
    }
    match u16::from_be_bytes([a[2], a[3]]) {
        0 => Ok(u16::from_be_bytes([a[10], a[11]])),
        code => bail!("the router refused with code {code}"),
    }
}

async fn open(port: u16) -> Result<u16> {
    let router = gateway().context("no router found")?;
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
    socket.connect((router, 5351)).await?;
    let mut outside = 0;
    for tcp in [false, true] {
        let request = request(tcp, port);
        let mut buf = [0; 64];
        let mut wait = Duration::from_millis(250);
        outside = loop {
            socket.send(&request).await?;
            match tokio::time::timeout(wait, socket.recv(&mut buf)).await {
                Ok(n) => break answer(&request, &buf[..n?])?,
                Err(_) if wait > Duration::from_secs(3) => bail!("the router didn't answer"),
                Err(_) => wait *= 2,
            }
        };
    }
    Ok(outside)
}

/// Keeps the port open for as long as the app runs. The router closes it within an hour after.
pub async fn keep_open(port: u16) {
    loop {
        let result = open(port).await;
        OPEN_PORT.store(result.as_ref().copied().unwrap_or(0), Relaxed);
        let wait = if result.is_ok() { LIFETIME as u64 / 2 } else { 900 };
        tokio::time::sleep(Duration::from_secs(wait)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_checked() {
        let r = request(true, 4240);
        let ok = [0, 130, 0, 0, 0, 0, 0, 9, 0x10, 0x90, 0x10, 0x91, 0, 0, 14, 16];
        assert_eq!(answer(&r, &ok).unwrap(), 4241);
        let mut refused = ok;
        refused[3] = 2;
        assert!(answer(&r, &refused).is_err());
        assert!(answer(&request(false, 4240), &ok).is_err());
        assert!(answer(&r, &ok[..8]).is_err());
    }
}
