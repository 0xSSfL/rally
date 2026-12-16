//! Local TCP listener discovery for the browser start page.
//!
//! One on-demand scan per call. Linux reads `/proc` directly, so it never
//! depends on `lsof`/`ss` being installed or runnable; macOS uses `lsof`.
//! Nothing is polled and no listener is ever contacted; opening one stays an
//! explicit user action.

use serde::Serialize;
use std::{collections::BTreeMap, net::IpAddr};

const SERVER_LIMIT: usize = 512;

/// One listening TCP port. `address` is the bound socket address when known;
/// `cwd` is the process's working directory (Linux only), which scopes a
/// listener to the project that started it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalServer {
    pub port: u16,
    pub process: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

/// List local TCP listeners, sorted by port and deduplicated by port.
///
/// `directory` scopes the result to servers started from that project (the
/// browser start page passes the open project). Without it, obvious system
/// daemons are still dropped: privileged ports and processes rooted at `/`
/// or `/usr`.
#[tauri::command]
pub async fn browser_listeners(directory: Option<String>) -> Result<Vec<LocalServer>, String> {
    tauri::async_runtime::spawn_blocking(move || list(directory.as_deref()))
        .await
        .map_err(|_| "Local server discovery was cancelled.".to_string())?
}

#[cfg(target_os = "linux")]
pub fn list(directory: Option<&str>) -> Result<Vec<LocalServer>, String> {
    proc_net::list(directory)
}

#[cfg(target_os = "macos")]
pub fn list(_directory: Option<&str>) -> Result<Vec<LocalServer>, String> {
    let executable = ["/usr/sbin/lsof", "/usr/bin/lsof", "/sbin/lsof", "/bin/lsof"]
        .into_iter()
        .find(|path| std::path::Path::new(path).is_file());
    let Some(executable) = executable else {
        return Err("Local server discovery requires lsof. You can still enter a URL.".into());
    };
    discovery(
        executable,
        &["-nP", "-iTCP", "-sTCP:LISTEN", "-F0pcfPtTn"],
        true,
    )
    .map(|bytes| parse(&bytes))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn list(_directory: Option<&str>) -> Result<Vec<LocalServer>, String> {
    Err("Local server discovery is unavailable on this platform. You can still enter a URL.".into())
}

/// Run a discovery command with a hard time and output budget.
#[cfg(target_os = "macos")]
fn discovery(executable: &str, args: &[&str], empty_exit: bool) -> Result<Vec<u8>, String> {
    use std::{
        io::Read,
        process::{Command, Stdio},
        sync::mpsc,
        time::Duration,
    };
    let mut child = Command::new(executable)
        .args(args)
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Could not start local server discovery.".to_string())?;
    let stdout = child.stdout.take().ok_or("Server output unavailable.")?;
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout
            .take((OUTPUT_LIMIT + 1) as u64)
            .read_to_end(&mut bytes);
        let _ = sender.send(bytes);
    });
    let bytes = match receiver.recv_timeout(Duration::from_secs(5)) {
        Ok(bytes) => bytes,
        Err(_) => {
            // A hung discovery process must not hang the browser pane.
            let _ = child.kill();
            let _ = child.wait();
            return Err("Local server discovery timed out. Try refreshing.".into());
        }
    };
    if bytes.len() > OUTPUT_LIMIT {
        let _ = child.kill();
        let _ = child.wait();
        return Err("Local server discovery exceeded its output limit.".into());
    }
    let status = child
        .wait()
        .map_err(|_| "Could not finish local server discovery.".to_string())?;
    if !(status.success() || empty_exit && status.code() == Some(1)) {
        return Err("Local server discovery is unavailable. You can still enter a URL.".into());
    }
    Ok(bytes)
}

#[cfg(any(target_os = "macos", test))]
const OUTPUT_LIMIT: usize = 1024 * 1024;

/// Parse `lsof -F0` records (macOS).
#[cfg(any(target_os = "macos", test))]
fn parse(bytes: &[u8]) -> Vec<LocalServer> {
    let bytes = &bytes[..bytes.len().min(OUTPUT_LIMIT)];
    let mut servers = BTreeMap::new();
    let mut process = String::new();
    let mut valid_process = false;
    let mut socket = Socket::default();
    // With -F0, each field ends in NUL and each process/file record in a newline.
    // Parsing field markers avoids depending on column widths or process spaces.
    for field in bytes.split(|byte| *byte == 0) {
        let Ok(field) = std::str::from_utf8(field) else {
            continue;
        };
        let field = field.trim_start_matches(['\r', '\n']);
        let Some((&kind, value)) = field.as_bytes().split_first() else {
            continue;
        };
        let value = std::str::from_utf8(value).unwrap_or_default();
        match kind {
            b'p' => {
                retain_socket(&mut servers, &process, &socket, None);
                socket = Socket::default();
                process.clear();
                valid_process = value.parse::<u32>().is_ok_and(|pid| pid != 0);
            }
            b'c' if valid_process && !socket.active => {
                process = value
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(256)
                    .collect();
            }
            b'f' => {
                retain_socket(&mut servers, &process, &socket, None);
                socket = Socket {
                    active: valid_process && value.parse::<u32>().is_ok(),
                    ..Socket::default()
                };
            }
            b't' => socket.family = value,
            b'P' => socket.tcp = value == "TCP",
            b'T' if value.starts_with("ST=") => socket.listening = value == "ST=LISTEN",
            b'n' => socket.address = if value.len() <= 128 { value } else { "" },
            _ => {}
        }
    }
    retain_socket(&mut servers, &process, &socket, None);
    servers.into_values().map(|(_, server)| server).collect()
}

/// Linux listener discovery from `/proc`, without external tools.
#[cfg(target_os = "linux")]
mod proc_net {
    use super::{LocalServer, Socket};
    use std::{
        collections::{BTreeMap, HashMap, HashSet},
        io::Read,
        net::{Ipv4Addr, Ipv6Addr},
    };

    /// Bound on the bytes read from a process command line.
    const CMDLINE_LIMIT: u64 = 4096;

    /// One listening socket row from `/proc/net/tcp{,6}`.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Listening {
        address: String,
        inode: u64,
    }

    fn ipv4(hex: &str) -> Option<Ipv4Addr> {
        let word = u32::from_str_radix(hex, 16).ok()?;
        Some(Ipv4Addr::from(word.to_le_bytes()))
    }

    /// IPv6 is stored as four 32-bit words, each in host (little-endian) order.
    fn ipv6(hex: &str) -> Option<Ipv6Addr> {
        if hex.len() != 32 {
            return None;
        }
        let mut bytes = [0u8; 16];
        for (index, word) in hex.as_bytes().chunks(8).enumerate() {
            let word = std::str::from_utf8(word).ok()?;
            let value = u32::from_str_radix(word, 16).ok()?;
            bytes[index * 4..index * 4 + 4].copy_from_slice(&value.to_le_bytes());
        }
        Some(Ipv6Addr::from(bytes))
    }

    /// `/proc/net/tcp` and `/proc/net/tcp6` share one table format: local
    /// address and port in hex, socket state (`0A` is LISTEN) and inode.
    fn parse_table(text: &str, family: &str) -> Vec<Listening> {
        let mut rows = Vec::new();
        for line in text.lines().skip(1) {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.len() < 10 || fields[3] != "0A" {
                continue;
            }
            let Some((host, port)) = fields[1].split_once(':') else {
                continue;
            };
            let Ok(port) = u16::from_str_radix(port, 16) else {
                continue;
            };
            let Ok(inode) = fields[9].parse::<u64>() else {
                continue;
            };
            if port == 0 || inode == 0 {
                continue;
            }
            let host = match family {
                "IPv4" => ipv4(host).map(|ip| ip.to_string()),
                _ => ipv6(host).map(|ip| ip.to_string()),
            };
            let Some(host) = host else {
                continue;
            };
            rows.push(Listening {
                address: if host.contains(':') {
                    format!("[{host}]:{port}")
                } else {
                    format!("{host}:{port}")
                },
                inode,
            });
        }
        rows
    }

    /// `socket:[12345]` from a `/proc/<pid>/fd/*` symlink.
    fn socket_inode(target: &str) -> Option<u64> {
        target
            .strip_prefix("socket:[")?
            .strip_suffix(']')?
            .parse()
            .ok()
    }

    fn clean(name: &str) -> String {
        name.chars().filter(|c| !c.is_control()).take(128).collect()
    }

    /// `comm` first, then the command line's basename, then `unknown`.
    fn process_name(comm: &str, cmdline: &[u8]) -> String {
        let comm = clean(comm.trim());
        if !comm.is_empty() {
            return comm;
        }
        let argv0 = cmdline
            .split(|byte| *byte == 0)
            .find(|arg| !arg.is_empty())
            .unwrap_or_default();
        let argv0 = String::from_utf8_lossy(argv0);
        let base = std::path::Path::new(argv0.as_ref())
            .file_name()
            .map(|name| clean(&name.to_string_lossy()))
            .unwrap_or_default();
        if base.is_empty() {
            "unknown".to_owned()
        } else {
            base
        }
    }

    fn read_cmdline(pid: u32) -> Vec<u8> {
        let Ok(file) = std::fs::File::open(format!("/proc/{pid}/cmdline")) else {
            return Vec::new();
        };
        let mut bytes = Vec::new();
        let _ = file.take(CMDLINE_LIMIT).read_to_end(&mut bytes);
        bytes
    }

    fn read_name(pid: u32) -> String {
        let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
        if comm.trim().is_empty() {
            process_name("", &read_cmdline(pid))
        } else {
            process_name(&comm, &[])
        }
    }

    /// A process's display name and working directory, read once per pid.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Proc {
        name: String,
        cwd: Option<String>,
    }

    fn read_proc(pid: u32) -> Proc {
        Proc {
            name: read_name(pid),
            cwd: std::fs::read_link(format!("/proc/{pid}/cwd"))
                .ok()
                .map(|path| path.to_string_lossy().into_owned()),
        }
    }

    /// Map socket inode to its process by matching fd symlinks. Stops as soon
    /// as every inode is resolved; unreadable directories are skipped.
    fn resolve_processes(inodes: &HashSet<u64>) -> HashMap<u64, Proc> {
        let mut found = HashMap::new();
        let mut seen: HashMap<u32, Proc> = HashMap::new();
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return found;
        };
        for entry in entries.flatten() {
            if found.len() == inodes.len() {
                break;
            }
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u32>().ok())
            else {
                continue;
            };
            let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
                continue;
            };
            for fd in fds.flatten() {
                let Ok(target) = std::fs::read_link(fd.path()) else {
                    continue;
                };
                let Some(inode) = socket_inode(&target.to_string_lossy()) else {
                    continue;
                };
                if !inodes.contains(&inode) || found.contains_key(&inode) {
                    continue;
                }
                let process = seen.entry(pid).or_insert_with(|| read_proc(pid));
                found.insert(inode, process.clone());
                if found.len() == inodes.len() {
                    break;
                }
            }
        }
        found
    }

    /// True when `cwd` is `directory` itself or below it. `Path::starts_with`
    /// compares whole components, so `/repo2` is not inside `/repo`.
    fn inside(cwd: &str, directory: &str) -> bool {
        !directory.is_empty() && std::path::Path::new(cwd).starts_with(directory)
    }

    /// Rooted places that only hold system daemons.
    fn system_cwd(cwd: &str) -> bool {
        let path = std::path::Path::new(cwd);
        path == std::path::Path::new("/") || path.starts_with("/usr")
    }

    /// Whether a listener is not a project server: privileged ports, rows with
    /// no working directory to scope them, and (with a project) rows started
    /// outside it. Without a project, system daemons rooted at `/` or `/usr`
    /// are dropped instead.
    fn not_project(port: u16, process: &Proc, directory: Option<&str>) -> bool {
        if port < 1024 {
            return true;
        }
        let Some(cwd) = process.cwd.as_deref() else {
            return true;
        };
        match directory {
            Some(directory) => !inside(cwd, directory),
            None => system_cwd(cwd),
        }
    }

    fn assemble(
        rows: Vec<Listening>,
        processes: &HashMap<u64, Proc>,
        directory: Option<&str>,
    ) -> Vec<LocalServer> {
        let mut servers: BTreeMap<u16, (u8, LocalServer)> = BTreeMap::new();
        for row in rows {
            let Some(process) = processes.get(&row.inode) else {
                continue;
            };
            let family = if row.address.starts_with('[') {
                "IPv6"
            } else {
                "IPv4"
            };
            let Some((port, _, _)) = super::listener_address(&row.address, family) else {
                continue;
            };
            if not_project(port, process, directory) {
                continue;
            }
            super::retain_socket(
                &mut servers,
                &process.name,
                &Socket {
                    active: true,
                    tcp: true,
                    listening: true,
                    family,
                    address: &row.address,
                },
                process.cwd.as_deref(),
            );
        }
        servers.into_values().map(|(_, server)| server).collect()
    }

    pub(super) fn list(directory: Option<&str>) -> Result<Vec<LocalServer>, String> {
        let tcp = std::fs::read_to_string("/proc/net/tcp");
        let tcp6 = std::fs::read_to_string("/proc/net/tcp6");
        if tcp.is_err() && tcp6.is_err() {
            return Err("Local server discovery is unavailable. You can still enter a URL.".into());
        }
        let mut rows = parse_table(&tcp.unwrap_or_default(), "IPv4");
        rows.extend(parse_table(&tcp6.unwrap_or_default(), "IPv6"));
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        let inodes = rows.iter().map(|row| row.inode).collect();
        let processes = resolve_processes(&inodes);
        Ok(assemble(rows, &processes, directory))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        const TCP: &str = "\
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 11111 1 0 100 0 0 10 0
   1: 0100007F:1F91 0100007F:1F90 01 00000000:00000000 00:00000000 00000000  1000        0 22222 1 0 100 0 0 10 0
   2: not-a-row
";
        const TCP6: &str = "\
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 00000000000000000000000001000000:0BB8 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 33333 1 0 100 0 0 10 0
   1: 00000000000000000000000000000000:1388 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 44444 1 0 100 0 0 10 0
   2: 00000000000000000000000001000000:1389 00000000000000000000000000000000:0000 01 00000000:00000000 00:00000000 00000000  1000        0 55555 1 0 100 0 0 10 0
";

        #[test]
        fn parses_tcp_and_tcp6_listeners_and_skips_other_states() {
            let rows = parse_table(TCP, "IPv4");
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].address, "127.0.0.1:8080");
            assert_eq!(rows[0].inode, 11111);

            let rows = parse_table(TCP6, "IPv6");
            assert_eq!(rows.len(), 2);
            // Four little-endian 32-bit words: ::1 and ::.
            assert_eq!(rows[0].address, "[::1]:3000");
            assert_eq!(rows[0].inode, 33333);
            assert_eq!(rows[1].address, "[::]:5000");
        }

        #[test]
        fn reads_socket_inodes_from_fd_targets() {
            assert_eq!(socket_inode("socket:[12345]"), Some(12345));
            assert_eq!(socket_inode("pipe:[12345]"), None);
            assert_eq!(socket_inode("/dev/null"), None);
            assert_eq!(socket_inode("socket:[not-a-number]"), None);
        }

        #[test]
        fn names_processes_from_comm_then_cmdline_then_unknown() {
            assert_eq!(process_name("node\n", b""), "node");
            assert_eq!(
                process_name("", b"/usr/bin/python3\0script.py\0"),
                "python3"
            );
            assert_eq!(process_name("", b""), "unknown");
        }

        #[test]
        fn assembles_sorted_deduplicated_rows_preferring_loopback() {
            let rows = vec![
                Listening {
                    address: "192.168.1.5:3000".into(),
                    inode: 1,
                },
                Listening {
                    address: "[::]:3000".into(),
                    inode: 2,
                },
                Listening {
                    address: "127.0.0.1:4000".into(),
                    inode: 3,
                },
                Listening {
                    address: "[::1]:4000".into(),
                    inode: 4,
                },
                Listening {
                    address: "127.0.0.1:5000".into(),
                    inode: 5,
                },
            ];
            let proc = |name: &str| Proc {
                name: name.to_string(),
                cwd: Some("/home/me/repo/app".into()),
            };
            let mut processes = HashMap::new();
            processes.insert(1, proc("remote"));
            processes.insert(2, proc("wild"));
            processes.insert(3, proc("v4"));
            processes.insert(4, proc("v6"));
            let servers = assemble(rows, &processes, Some("/home/me/repo"));
            assert_eq!(servers.len(), 2);
            assert_eq!(
                servers[0],
                LocalServer {
                    port: 3000,
                    process: "wild".into(),
                    address: Some("[::1]:3000".into()),
                    cwd: Some("/home/me/repo/app".into()),
                }
            );
            assert_eq!(servers[1].process, "v4");
            assert_eq!(servers[1].address.as_deref(), Some("127.0.0.1:4000"));
        }

        #[test]
        fn filters_to_the_project_and_drops_system_rows() {
            let rows = vec![
                Listening {
                    address: "127.0.0.1:22".into(),
                    inode: 1,
                },
                Listening {
                    address: "127.0.0.1:3000".into(),
                    inode: 2,
                },
                Listening {
                    address: "127.0.0.1:3001".into(),
                    inode: 3,
                },
                Listening {
                    address: "127.0.0.1:3002".into(),
                    inode: 4,
                },
                Listening {
                    address: "127.0.0.1:3003".into(),
                    inode: 5,
                },
                Listening {
                    address: "127.0.0.1:3004".into(),
                    inode: 6,
                },
            ];
            let mut processes = HashMap::new();
            processes.insert(1, Proc { name: "sshd".into(), cwd: Some("/".into()) });
            processes.insert(2, Proc { name: "vite".into(), cwd: Some("/home/me/repo/app".into()) });
            processes.insert(3, Proc { name: "node".into(), cwd: Some("/home/me/repo2/app".into()) });
            processes.insert(4, Proc { name: "cupsd".into(), cwd: Some("/usr/sbin".into()) });
            processes.insert(5, Proc { name: "systemd".into(), cwd: Some("/".into()) });
            processes.insert(6, Proc { name: "anon".into(), cwd: None });

            // With a project: only listeners started inside it survive.
            let servers = assemble(rows.clone(), &processes, Some("/home/me/repo"));
            assert_eq!(servers.iter().map(|s| s.port).collect::<Vec<_>>(), vec![3000]);

            // Without one: system roots and unnamed processes are dropped, but
            // two checkouts stay apart.
            let servers = assemble(rows, &processes, None);
            assert_eq!(
                servers.iter().map(|s| s.port).collect::<Vec<_>>(),
                vec![3000, 3001]
            );
        }

        #[test]
        fn project_membership_is_component_wise() {
            assert!(inside("/home/me/repo", "/home/me/repo"));
            assert!(inside("/home/me/repo/app", "/home/me/repo"));
            assert!(!inside("/home/me/repo2/app", "/home/me/repo"));
            assert!(!inside("/", "/home/me/repo"));
            assert!(!inside("/home/me/repo", ""));
        }
    }
}

#[derive(Default)]
struct Socket<'a> {
    active: bool,
    family: &'a str,
    tcp: bool,
    listening: bool,
    address: &'a str,
}

/// Rank and canonicalize a listening address. Lower ranks win when one port is
/// shared: loopback first, then the wildcard, then a concrete remote bind.
/// Returns the port, the address to report, and the rank.
fn listener_address(address: &str, family: &str) -> Option<(u16, String, u8)> {
    let (host, port) = address.rsplit_once(':')?;
    let port = port.parse::<u16>().ok().filter(|port| *port != 0)?;
    let host = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host);
    let (host, rank) = if host == "*" {
        match family {
            "IPv4" => ("127.0.0.1".to_owned(), 0),
            "IPv6" => ("::1".to_owned(), 1),
            _ => return None,
        }
    } else {
        match host.parse::<IpAddr>().ok()? {
            IpAddr::V4(ip) if ip.is_unspecified() || ip == std::net::Ipv4Addr::LOCALHOST => {
                ("127.0.0.1".to_owned(), 0)
            }
            IpAddr::V6(ip) if ip.is_unspecified() || ip.is_loopback() => ("::1".to_owned(), 1),
            IpAddr::V4(ip) if ip.is_loopback() => (ip.to_string(), 2),
            IpAddr::V6(ip) if ip.to_ipv4_mapped().is_some_and(|ip| ip.is_loopback()) => {
                (ip.to_string(), 2)
            }
            IpAddr::V4(ip) => (ip.to_string(), 3),
            IpAddr::V6(ip) => (ip.to_string(), 3),
        }
    };
    let address = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    Some((port, address, rank))
}

fn retain_socket(
    servers: &mut BTreeMap<u16, (u8, LocalServer)>,
    process: &str,
    socket: &Socket<'_>,
    cwd: Option<&str>,
) {
    if process.is_empty()
        || !socket.active
        || !socket.tcp
        || !socket.listening
        || !matches!(socket.family, "IPv4" | "IPv6")
    {
        return;
    }
    let Some((port, address, rank)) = listener_address(socket.address, socket.family) else {
        return;
    };
    // Ties stay deterministic even when several processes share a port.
    if servers.get(&port).is_some_and(|(old_rank, old)| {
        (
            *old_rank,
            old.process.as_str(),
            old.address.as_deref().unwrap_or(""),
        ) <= (rank, process, address.as_str())
    }) {
        return;
    }
    servers.insert(
        port,
        (
            rank,
            LocalServer {
                port,
                process: process.into(),
                address: Some(address),
                cwd: cwd.map(str::to_owned),
            },
        ),
    );
    if servers.len() > SERVER_LIMIT {
        servers.pop_last();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_macos_lsof_records_and_preserves_process_names() {
        // Field order and record separators captured from macOS lsof -F0pcfPtTn.
        let servers = parse(b"p50396\0cDiscord Helper (Renderer)\0\nf38\0tIPv4\0PTCP\0n127.0.0.1:6463\0TST=LISTEN\0TQR=0\0TQS=0\0\np91937\0cnode\0\nf13\0tIPv6\0PTCP\0n*:3000\0TST=LISTEN\0TQR=0\0TQS=0\0\n");
        assert_eq!(
            servers,
            vec![
                LocalServer {
                    port: 3000,
                    process: "node".into(),
                    address: Some("[::1]:3000".into()),
                    cwd: None,
                },
                LocalServer {
                    port: 6463,
                    process: "Discord Helper (Renderer)".into(),
                    address: Some("127.0.0.1:6463".into()),
                    cwd: None,
                },
            ]
        );
    }

    #[test]
    fn deduplicates_wildcards_and_both_loopback_families() {
        let servers = parse(b"p20\0cnode\0\nf4\0tIPv6\0PTCP\0n[::1]:3000\0TST=LISTEN\0\nf5\0tIPv4\0PTCP\0n*:3000\0TST=LISTEN\0\nf6\0tIPv4\0PTCP\0n0.0.0.0:4000\0TST=LISTEN\0\nf7\0tIPv6\0PTCP\0n[::]:4000\0TST=LISTEN\0\n");
        assert_eq!(servers.len(), 2);
        assert_eq!(servers[0].address.as_deref(), Some("127.0.0.1:3000"));
        assert_eq!(servers[1].address.as_deref(), Some("127.0.0.1:4000"));
    }

    #[test]
    fn keeps_remote_binds_with_their_address_but_ranks_loopback_first() {
        let servers = parse(b"p20\0cnode\0\nf4\0tIPv4\0PTCP\0n192.168.1.2:3000\0TST=LISTEN\0\nf5\0tIPv6\0PTCP\0n[fe80::1]:3001\0TST=LISTEN\0\nf6\0tIPv4\0PTCP\0n127.0.0.1:3002->127.0.0.1:4000\0TST=ESTABLISHED\0\nf7\0tIPv4\0PUDP\0n*:3003\0TST=LISTEN\0\nf8\0tunix\0PTCP\0n*:3004\0TST=LISTEN\0\nf9\0tIPv4\0PTCP\0n127.0.0.1:3005\0\nf10\0tIPv4\0PTCP\0n127.0.0.1:3000\0TST=LISTEN\0\n");
        assert_eq!(servers.len(), 2);
        // The loopback bind wins the shared port; the remote bind is reported.
        assert_eq!(servers[0].port, 3000);
        assert_eq!(servers[0].address.as_deref(), Some("127.0.0.1:3000"));
        assert_eq!(servers[1].port, 3001);
        assert_eq!(servers[1].address.as_deref(), Some("[fe80::1]:3001"));
    }

    #[test]
    fn ignores_malformed_records_without_reusing_previous_process() {
        let servers = parse(b"garbage\0p20\0cnode\0\nf4\0tIPv4\0PTCP\0n127.0.0.1:0\0TST=LISTEN\0\nf5\0tIPv4\0PTCP\0n127.0.0.1:65536\0TST=LISTEN\0\nf6\0tIPv4\0PTCP\0nlocalhost:3000\0TST=LISTEN\0\nf7\0tIPv4\0PTCP\0n127.0.0.1:nope\0TST=LISTEN\0\npbad\0cwrong\0\nf8\0tIPv4\0PTCP\0n*:3000\0TST=LISTEN\0\np30\0\nf9\0tIPv4\0PTCP\0n*:4000\0TST=LISTEN\0\n");
        assert!(servers.is_empty());
    }

    #[test]
    fn canonicalizes_loopback_and_keeps_other_addresses() {
        assert_eq!(
            listener_address("127.0.0.2:1234", "IPv4"),
            Some((1234, "127.0.0.2:1234".into(), 2))
        );
        assert_eq!(
            listener_address("[::ffff:127.0.0.1]:1234", "IPv6"),
            Some((1234, "[::ffff:127.0.0.1]:1234".into(), 2))
        );
        assert_eq!(
            listener_address("*:3000", "IPv4"),
            Some((3000, "127.0.0.1:3000".into(), 0))
        );
        assert_eq!(
            listener_address("[::]:4000", "IPv6"),
            Some((4000, "[::1]:4000".into(), 1))
        );
        assert_eq!(
            listener_address("10.0.0.1:5000", "IPv4"),
            Some((5000, "10.0.0.1:5000".into(), 3))
        );
        assert!(listener_address("nonsense", "IPv4").is_none());
    }

    #[test]
    fn bounds_results_and_sorts_independently_of_discovery_order() {
        let mut records = String::from("p1\0cnode\0\n");
        for port in (1024..1700).rev() {
            records.push_str(&format!("f{port}\0tIPv4\0PTCP\0n*:{port}\0TST=LISTEN\0\n"));
        }
        let servers = parse(records.as_bytes());
        assert_eq!(servers.len(), SERVER_LIMIT);
        assert_eq!(servers.first().unwrap().port, 1024);
        assert_eq!(servers.last().unwrap().port, 1024 + SERVER_LIMIT as u16 - 1);
    }
}
