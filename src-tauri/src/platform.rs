//! What Windows and Linux do differently. Both halves have the same functions.

use std::{ffi::OsStr, path::PathBuf, process::Command};

pub use system::*;

/// Runs without waiting for it to end.
fn spawn(command: &mut Command) -> Result<(), String> {
    command.spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// The portable package has a `portable.txt` next to the program: everything is kept there too.
pub fn portable_data() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    dir.join("portable.txt").is_file().then(|| dir.join("data"))
}

#[cfg(windows)]
mod system {
    use super::*;
    use std::{
        net::Ipv4Addr,
        os::windows::{ffi::OsStrExt, process::CommandExt},
        path::Path,
    };

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    /// A program of Windows itself. By name alone, one put next to the app would run instead.
    fn windows(program: &str) -> PathBuf {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        PathBuf::from(root).join(program)
    }

    /// Opens a file, folder or web page with the program the user chose for it.
    pub fn open(what: impl AsRef<OsStr>) -> Result<(), String> {
        spawn(Command::new(windows("explorer.exe")).arg(what))
    }

    /// Shows a file selected in its folder.
    pub fn reveal(file: &Path) -> Result<(), String> {
        // Windows file names can't contain quotes, so this can't be broken out of.
        spawn(Command::new(windows("explorer.exe")).raw_arg(format!("/select,\"{}\"", file.display())))
    }

    /// The user's own Run key: no admin rights, and only for this Windows account.
    pub fn start_at_login(on: bool) -> Result<(), String> {
        let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
        let mut reg = Command::new(windows(r"System32\reg.exe"));
        reg.creation_flags(CREATE_NO_WINDOW);
        if on {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            reg.args(["add", key, "/v", "Torrent Enchanted", "/t", "REG_SZ", "/f", "/d"])
                .arg(format!("\"{}\"", exe.display()));
        } else {
            reg.args(["delete", key, "/v", "Torrent Enchanted", "/f"]);
        }
        let out = reg.output().map_err(|e| e.to_string())?;
        // Deleting a value that isn't there is fine.
        if out.status.success() || !on {
            Ok(())
        } else {
            Err("can't change the Windows startup list".into())
        }
    }

    /// Turns the PC off in a minute.
    pub fn shut_down(note: &str) -> Result<(), String> {
        let mut c = Command::new(windows(r"System32\shutdown.exe"));
        spawn(c.args(["/s", "/t", "60", "/c", note]).creation_flags(CREATE_NO_WINDOW))
    }

    pub fn cancel_shut_down() -> Result<(), String> {
        spawn(Command::new(windows(r"System32\shutdown.exe")).arg("/a").creation_flags(CREATE_NO_WINDOW))
    }

    /// Minutes after midnight, local time.
    pub fn time_of_day() -> u16 {
        // SAFETY: only fills the struct it's given, which is valid as zeros.
        let t = unsafe {
            let mut t = std::mem::zeroed();
            windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t);
            t
        };
        t.wHour * 60 + t.wMinute
    }

    /// Free bytes on the drive that holds this folder.
    pub fn free_space(dir: &Path) -> Option<u64> {
        let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
        let mut free = 0u64;
        // SAFETY: `wide` is NUL-terminated and outlives the call; the null out-pointers are optional.
        let ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut free,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(free)
    }

    /// The router's address.
    pub fn gateway() -> Option<Ipv4Addr> {
        // SAFETY: the row is plain numbers, valid as zeros, and outlives the call.
        let row = unsafe {
            let mut row = std::mem::zeroed();
            let to = u32::from_ne_bytes([1, 1, 1, 1]); // any internet address; nothing is sent to it
            if windows_sys::Win32::NetworkManagement::IpHelper::GetBestRoute(to, 0, &mut row) != 0 {
                return None;
            }
            row
        };
        Some(Ipv4Addr::from(row.dwForwardNextHop.to_ne_bytes()))
    }
}

#[cfg(target_os = "linux")]
mod system {
    use super::*;
    use std::{ffi::CString, net::Ipv4Addr, os::unix::ffi::OsStrExt, path::Path};

    /// Opens a file, folder or web page with the program the user chose for it.
    pub fn open(what: impl AsRef<OsStr>) -> Result<(), String> {
        let mut c = Command::new("xdg-open");
        // The AppImage's own libraries would break the program that opens.
        if std::env::var_os("APPIMAGE").is_some() {
            for name in [
                "LD_LIBRARY_PATH", "GTK_PATH", "GTK_EXE_PREFIX", "GTK_DATA_PREFIX", "GTK_IM_MODULE_FILE",
                "GDK_PIXBUF_MODULE_FILE", "GIO_EXTRA_MODULES", "GSETTINGS_SCHEMA_DIR", "GDK_BACKEND", "GTK_THEME",
            ] {
                c.env_remove(name);
            }
        }
        spawn(c.arg(what))
    }

    /// Shows the folder a file is in: Linux has no one way to select the file as well.
    pub fn reveal(file: &Path) -> Result<(), String> {
        open(file.parent().unwrap_or(file))
    }

    /// A path as one argument in a desktop file.
    pub(super) fn quoted(path: &str) -> String {
        let mut out = String::from("\"");
        for c in path.chars() {
            match c {
                '%' => out.push_str("%%"),
                // The file format and the command line in it each undo one level.
                '\\' => out.push_str(r"\\\\"),
                '"' | '`' | '$' => out.extend(['\\', '\\', c]),
                _ => out.push(c),
            }
        }
        out + "\""
    }

    /// A file in the user's own autostart folder.
    pub fn start_at_login(on: bool) -> Result<(), String> {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| Some(std::env::home_dir()?.join(".config")))
            .ok_or("no home folder")?;
        let file = config.join("autostart/torrent-enchanted.desktop");
        let done = if on {
            // An AppImage runs from a temporary folder: its real place is in APPIMAGE.
            let exe = std::env::var_os("APPIMAGE")
                .map(PathBuf::from)
                .map_or_else(std::env::current_exe, Ok)
                .map_err(|e| e.to_string())?;
            let exe = exe.to_str().ok_or("the program's folder has an unreadable name")?;
            let entry = format!("[Desktop Entry]\nType=Application\nName=Torrent Enchanted\nExec={}\n", quoted(exe));
            std::fs::create_dir_all(config.join("autostart")).and_then(|_| std::fs::write(&file, entry))
        } else {
            std::fs::remove_file(&file)
        };
        match done {
            Err(e) if on || e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }

    /// Turns the PC off in a minute.
    pub fn shut_down(note: &str) -> Result<(), String> {
        spawn(Command::new("shutdown").args(["-h", "+1", note]))
    }

    pub fn cancel_shut_down() -> Result<(), String> {
        spawn(Command::new("shutdown").arg("-c"))
    }

    /// Minutes after midnight, local time.
    pub fn time_of_day() -> u16 {
        // SAFETY: only fills the struct it's given, which is valid as zeros.
        let t = unsafe {
            let now = libc::time(std::ptr::null_mut());
            let mut t = std::mem::zeroed();
            libc::localtime_r(&now, &mut t);
            t
        };
        (t.tm_hour * 60 + t.tm_min) as u16
    }

    /// Free bytes on the drive that holds this folder.
    pub fn free_space(dir: &Path) -> Option<u64> {
        let dir = CString::new(dir.as_os_str().as_bytes()).ok()?;
        // SAFETY: `dir` is NUL-terminated, and the struct is valid as zeros. Both outlive the call.
        let s = unsafe {
            let mut s = std::mem::zeroed();
            if libc::statvfs(dir.as_ptr(), &mut s) != 0 {
                return None;
            }
            s
        };
        Some(s.f_bavail * s.f_frsize)
    }

    /// The router's address.
    pub fn gateway() -> Option<Ipv4Addr> {
        default_route(&std::fs::read_to_string("/proc/net/route").ok()?)
    }

    /// The gateway of the default route with the lowest metric.
    pub(super) fn default_route(table: &str) -> Option<Ipv4Addr> {
        let routes = table.lines().skip(1).filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            let hex = |i: usize| u32::from_str_radix(f.get(i)?, 16).ok();
            // Destination and mask 0: the way to everywhere else.
            (hex(1)? == 0 && hex(7)? == 0 && hex(2)? != 0).then_some(())?;
            Some((f[6].parse::<u32>().ok()?, Ipv4Addr::from(hex(2)?.to_ne_bytes())))
        });
        routes.min_by_key(|(metric, _)| *metric).map(|(_, ip)| ip)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_answers() {
        assert!(time_of_day() < 24 * 60);
        assert!(free_space(&std::env::temp_dir()).unwrap() > 0);
        assert_eq!(portable_data(), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_files() {
        let table = "Iface Destination Gateway Flags RefCnt Use Metric Mask MTU Window IRTT\n\
            wlan0 00000000 0100A8C0 0003 0 0 600 00000000 0 0 0\n\
            eth0 00000000 0101A8C0 0003 0 0 100 00000000 0 0 0\n\
            eth0 0001A8C0 00000000 0001 0 0 100 00FFFFFF 0 0 0\n";
        assert_eq!(system::default_route(table).unwrap().to_string(), "192.168.1.1");
        assert_eq!(system::default_route("header\n"), None);
        assert_eq!(system::quoted("/opt/a b%$"), r#""/opt/a b%%\\$""#);
    }
}
