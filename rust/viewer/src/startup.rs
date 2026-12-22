//! Start exactly one local review server. A second launch gets its own state.
use std::{
    ffi::OsString,
    io::ErrorKind,
    net::{Ipv4Addr, SocketAddrV4},
    path::PathBuf,
};
use tokio::net::TcpListener;

const DEFAULT_PORT: u16 = 5077;
pub const HELP: &str = "\
openplantrace-viewer [--port PORT] [--open | --no-browser] [--root DIRECTORY] [--legacy-files]
Double-click on Windows to open a local browser tab. Keep the terminal running.
Use --no-browser to start manually or --open to request a browser on Windows.
With arguments or redirected input/output, automatic opening is off by default.
The default port is 5077 with a free port as fallback. --port N requires that
port. --port 0 selects a free port. Copy the printed address on the same PC.
Save your work and press Ctrl+C here to stop.
By default only uploaded files are available. --legacy-files allows supported
files under --root to be read through the legacy interface. Use a dedicated
folder containing only files for review.";

pub struct Options {
    pub root: PathBuf,
    pub legacy_files: bool,
    pub port: Option<u16>,
    open: bool,
}

pub fn parse(
    mut args: impl Iterator<Item = OsString>,
    desktop: bool,
) -> Result<Option<Options>, String> {
    let mut root = PathBuf::from(".");
    let mut legacy_files = false;
    let mut port = None;
    let mut browser = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--root") => root = args.next().ok_or("missing viewer root")?.into(),
            Some("--legacy-files") => legacy_files = true,
            Some("--port") => {
                port = Some(
                    args.next()
                        .and_then(|v| v.to_str()?.parse().ok())
                        .ok_or("Invalid viewer port. Use a number from 0 to 65535.")?,
                );
            }
            Some("--open" | "--no-browser") => {
                let open = arg == "--open";
                if browser.is_some_and(|previous| previous != open) {
                    return Err("Choose either --open or --no-browser.".into());
                }
                browser = Some(open);
            }
            Some("-h" | "--help") => return Ok(None),
            _ => {
                return Err(format!(
                    "Unknown argument {}. Try --help.",
                    arg.to_string_lossy()
                ));
            }
        }
    }
    Ok(Some(Options {
        root,
        legacy_files,
        port,
        open: browser.unwrap_or(desktop),
    }))
}

pub async fn bind(port: Option<u16>) -> Result<TcpListener, String> {
    bind_with_default(port, DEFAULT_PORT).await
}

async fn bind_with_default(port: Option<u16>, default: u16) -> Result<TcpListener, String> {
    let listen = |p| TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, p));
    let requested = port.unwrap_or(default);
    match listen(requested).await {
        Ok(listener) => Ok(listener),
        // An occupied port can also return permission denied on Windows.
        Err(e) if port.is_none() && matches!(e.kind(), ErrorKind::AddrInUse | ErrorKind::PermissionDenied) =>
            listen(0).await.map_err(|fallback| format!(
                "Local port {default} is unavailable. Could not assign a free port. Check local network permissions. {fallback}")),
        Err(e) if requested == 0 => Err(format!("Could not bind a free local port. Check local network permissions. {e}")),
        Err(e) => Err(format!("Cannot open local port {requested}. Try --port 0 to select a free port. {e}")),
    }
}

pub fn announce(port: u16, options: &Options) {
    let url = format!("http://127.0.0.1:{port}");
    // Other clients parse the first line of stdout.
    println!("OpenPlanTrace Viewer at {url}");
    if options.port.is_none() && port != DEFAULT_PORT {
        eprintln!(
            "Port {DEFAULT_PORT} was busy or reserved. This window runs a separate review on port {port}."
        );
    }
    if options.legacy_files {
        eprintln!("Legacy local file access is enabled for supported files under --root.");
    }
    eprintln!("Keep this window open. Save your downloads before pressing Ctrl+C here to stop.");
    if cfg!(windows) && options.open {
        eprintln!("If no browser opens, copy the address above into your browser on this PC.");
        #[cfg(windows)]
        if let Err(error) = std::thread::Builder::new().spawn(move || {
            if let Err(reason) = open_local_viewer(port) {
                eprintln!(
                    "Windows could not open the default browser ({reason}). Open {url} manually."
                );
            }
        }) {
            eprintln!(
                "Could not start the browser ({error}). Open http://127.0.0.1:{port} manually."
            );
        }
    } else {
        eprintln!("Open the address above in your browser on this PC.");
    }
}

// Only the assigned port enters the URL. No shell command, file path or
// drawing name is ever passed to the system URL handler.
#[cfg(windows)]
fn open_local_viewer(port: u16) -> Result<(), isize> {
    use std::ptr::null;
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            window: isize,
            operation: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show: i32,
        ) -> isize;
    }
    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(reserved: *const std::ffi::c_void, flags: u32) -> i32;
        fn CoUninitialize();
    }
    let address: Vec<_> = format!("http://127.0.0.1:{port}\0")
        .encode_utf16()
        .collect();
    // SAFETY: The dedicated thread initializes a single-threaded COM apartment
    // for shell extensions and balances each successful initialization. All
    // optional pointers are null. The URL remains NUL-terminated and alive
    // throughout ShellExecuteW. SW_SHOWNORMAL shows the requested browser.
    unsafe {
        let hr = CoInitializeEx(null(), 2);
        if hr < 0 {
            return Err(hr as isize);
        }
        let status = ShellExecuteW(0, null(), address.as_ptr(), null(), null(), 1);
        CoUninitialize();
        if status > 32 { Ok(()) } else { Err(status) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(args: &[&str], desktop: bool) -> Options {
        parse(args.iter().copied().map(OsString::from), desktop)
            .unwrap()
            .unwrap()
    }

    #[test]
    fn browser_is_opt_in_for_automated_sessions() {
        assert!(options(&[], true).open);
        assert!(!options(&[], false).open);
        assert!(!options(&["--no-browser"], true).open);
        assert!(!options(&["--port", "0"], false).open);
        let explicit = options(&["--port", "0", "--open"], false);
        assert_eq!(explicit.port, Some(0));
        assert!(explicit.open);
        assert!(
            parse(
                ["--open", "--no-browser"].map(OsString::from).into_iter(),
                false
            )
            .is_err()
        );
        assert!(parse(["--port", "65536"].map(OsString::from).into_iter(), false).is_err());
    }

    #[tokio::test]
    async fn busy_default_falls_back_on_loopback_but_explicit_port_fails() {
        let busy = bind(Some(0)).await.unwrap();
        let port = busy.local_addr().unwrap().port();
        let fallback = bind_with_default(None, port).await.unwrap();
        let second = fallback.local_addr().unwrap();
        assert_eq!(second.ip(), Ipv4Addr::LOCALHOST);
        assert_ne!(second.port(), port);
        assert!(bind(Some(port)).await.unwrap_err().contains("--port 0"));
    }
}
