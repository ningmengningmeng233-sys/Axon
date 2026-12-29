//! Network hygiene & OS socket hardening primitives shared across Axon:
//! - Windows `SO_EXCLUSIVEADDRUSE` TCP listener binding (anti port-hijacking)
//! - Complete 45-header reverse-proxy sanitization (credentials, proxy-chain spoofing, hop-by-hop framing)
//! - Order-preserving `NO_PROXY` merge that preserves existing user bypass lists (e.g. Tailscale / Clash)

use std::net::TcpListener;

#[cfg(windows)]
fn ensure_winsock_initialized() -> std::io::Result<()> {
    use std::sync::OnceLock;
    use windows::Win32::Networking::WinSock::{WSAStartup, WSADATA};

    static INIT: OnceLock<Result<(), i32>> = OnceLock::new();
    INIT.get_or_init(|| {
        let mut data = WSADATA::default();
        let rc = unsafe { WSAStartup(0x0202, &mut data) };
        if rc == 0 {
            Ok(())
        } else {
            Err(rc)
        }
    })
    .map_err(|rc| {
        std::io::Error::new(
            std::io::ErrorKind::Other,
            format!("WSAStartup failed: error code {}", rc),
        )
    })
}

/// Binds an IPv4 TCP listener with `SO_EXCLUSIVEADDRUSE` on Windows (preventing same-host
/// `SO_REUSEADDR` port hijacking) and without `SO_REUSEADDR` on Unix.
pub fn bind_exclusive_v4(ip: [u8; 4], port: u16) -> std::io::Result<TcpListener> {
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        use std::os::windows::io::FromRawSocket;
        use windows::Win32::Foundation::{
            SetHandleInformation, HANDLE, HANDLE_FLAGS, HANDLE_FLAG_INHERIT,
        };
        use windows::Win32::Networking::WinSock::{
            bind, closesocket, getsockname, listen, setsockopt, WSAGetLastError, WSASocketW,
            AF_INET, IN_ADDR, IN_ADDR_0, IPPROTO_TCP, SOCKADDR, SOCKADDR_IN, SOCKET, SOCKET_ERROR,
            SOCK_STREAM, SOL_SOCKET, SO_EXCLUSIVEADDRUSE, WSAEACCES, WSAEADDRINUSE, WSAEINVAL,
            WSAEPROTOTYPE, WSA_FLAG_NO_HANDLE_INHERIT, WSA_FLAG_OVERLAPPED,
        };

        ensure_winsock_initialized()?;
        // Use WSASocketW with WSA_FLAG_NO_HANDLE_INHERIT so detached child processes
        // spawned by Axon (e.g. DreamSkin Prism / local tools) never inherit listening
        // sockets and hold zombie ports across Axon restarts.
        let sock: SOCKET = match unsafe {
            WSASocketW(
                AF_INET.0 as i32,
                SOCK_STREAM.0 as i32,
                IPPROTO_TCP.0,
                None,
                0,
                WSA_FLAG_OVERLAPPED | WSA_FLAG_NO_HANDLE_INHERIT,
            )
        } {
            Ok(s) => s,
            Err(_) => {
                let err = unsafe { WSAGetLastError() };
                if err == WSAEPROTOTYPE || err == WSAEINVAL {
                    unsafe {
                        WSASocketW(
                            AF_INET.0 as i32,
                            SOCK_STREAM.0 as i32,
                            IPPROTO_TCP.0,
                            None,
                            0,
                            WSA_FLAG_OVERLAPPED,
                        )
                    }
                    .map_err(|_| std::io::Error::from_raw_os_error(unsafe { WSAGetLastError().0 }))?
                } else {
                    return Err(std::io::Error::from_raw_os_error(err.0));
                }
            }
        };
        if unsafe {
            SetHandleInformation(
                HANDLE(sock.0 as *mut c_void),
                HANDLE_FLAG_INHERIT.0,
                HANDLE_FLAGS(0),
            )
        }
        .is_err()
        {
            let err = std::io::Error::last_os_error();
            unsafe {
                let _ = closesocket(sock);
            }
            return Err(err);
        }

        let exclusive: i32 = 1;
        let opt_bytes = exclusive.to_ne_bytes();
        let rc_opt = unsafe {
            setsockopt(
                sock,
                SOL_SOCKET,
                SO_EXCLUSIVEADDRUSE,
                Some(&opt_bytes),
            )
        };
        if rc_opt == SOCKET_ERROR {
            let err = unsafe { WSAGetLastError() };
            unsafe {
                let _ = closesocket(sock);
            }
            return Err(std::io::Error::from_raw_os_error(err.0));
        }

        let mut addr = SOCKADDR_IN::default();
        addr.sin_family = AF_INET;
        addr.sin_port = port.to_be();
        addr.sin_addr = IN_ADDR {
            S_un: IN_ADDR_0 {
                S_addr: u32::from_ne_bytes(ip),
            },
        };

        let rc_bind = unsafe {
            bind(
                sock,
                (&addr as *const SOCKADDR_IN).cast::<SOCKADDR>(),
                std::mem::size_of::<SOCKADDR_IN>() as i32,
            )
        };
        if rc_bind == SOCKET_ERROR {
            let err = unsafe { WSAGetLastError() };
            unsafe {
                let _ = closesocket(sock);
            }
            if err == WSAEADDRINUSE || err == WSAEACCES {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AddrInUse,
                    format!(
                        "exclusive bind {}.{}.{}.{}:{} failed: WSA {}",
                        ip[0], ip[1], ip[2], ip[3], port, err.0
                    ),
                ));
            }
            return Err(std::io::Error::from_raw_os_error(err.0));
        }

        let rc_listen = unsafe { listen(sock, 128) };
        if rc_listen == SOCKET_ERROR {
            let err = unsafe { WSAGetLastError() };
            unsafe {
                let _ = closesocket(sock);
            }
            return Err(std::io::Error::from_raw_os_error(err.0));
        }

        let mut out_addr = SOCKADDR_IN::default();
        let mut out_len = std::mem::size_of::<SOCKADDR_IN>() as i32;
        let _ = unsafe {
            getsockname(
                sock,
                (&mut out_addr as *mut SOCKADDR_IN).cast::<SOCKADDR>(),
                &mut out_len,
            )
        };

        let listener = unsafe { TcpListener::from_raw_socket(sock.0 as u64) };
        Ok(listener)
    }

    #[cfg(not(windows))]
    {
        let addr = std::net::SocketAddr::from((ip, port));
        let listener = TcpListener::bind(addr)?;
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            let zero: libc::c_int = 0;
            unsafe {
                let _ = libc::setsockopt(
                    listener.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_REUSEADDR,
                    (&zero as *const libc::c_int).cast(),
                    std::mem::size_of::<libc::c_int>() as libc::socklen_t,
                );
            }
        }
        Ok(listener)
    }
}

/// Credential & identity headers stripped before forwarding to managed upstream relays
/// (prevents cross-account leakage and stray local tokens).
pub fn is_credential_or_identity_header(lower: &str) -> bool {
    matches!(
        lower,
        "authorization"
            | "x-api-key"
            | "x-goog-api-key"
            | "api-key"
            | "x-auth-token"
            | "x-access-token"
            | "x-authorization"
            | "x-api-token"
            | "x-axon-token"
            | "x-lingo-token"
            | "cf-access-token"
            | "cf-access-jwt-assertion"
            | "cf-access-client-id"
            | "cf-access-client-secret"
            | "cookie"
            | "set-cookie"
            | "proxy-authorization"
    )
}

/// Proxy-chain and origin-spoofing headers stripped on all local reverse proxies.
pub fn is_proxy_chain_spoof_header(lower: &str) -> bool {
    matches!(
        lower,
        "host"
            | "forwarded"
            | "x-forwarded-for"
            | "x-forwarded-host"
            | "x-forwarded-proto"
            | "x-forwarded-port"
            | "x-forwarded-server"
            | "x-forwarded-prefix"
            | "x-real-ip"
            | "cf-connecting-ip"
            | "true-client-ip"
            | "x-client-ip"
            | "x-original-forwarded-for"
            | "x-ssl-client-cert"
            | "x-c1-ingress"
            | "x-organization-uuid"
            | "anthropic-organization-id"
    )
}

/// Hop-by-hop & framing integrity headers stripped to prevent HTTP request smuggling
/// and content-length / encoding desyncs.
pub fn is_hop_by_hop_or_framing_header(lower: &str) -> bool {
    matches!(
        lower,
        "connection"
            | "content-encoding"
            | "content-md5"
            | "content-digest"
            | "digest"
            | "content-length"
            | "transfer-encoding"
            | "expect"
            | "te"
            | "trailer"
            | "trailers"
            | "upgrade"
            | "proxy-connection"
            | "keep-alive"
            | "accept-encoding"
    ) || lower.starts_with("proxy-")
}

/// Full 45+ header sanitization predicate for upstream AI relays (strips credentials,
/// proxy-chain headers, hop-by-hop framing headers, and dynamic `Connection` tokens).
pub fn should_strip_relay_request_header(lower: &str, connection_tokens: &[String]) -> bool {
    is_credential_or_identity_header(lower)
        || is_proxy_chain_spoof_header(lower)
        || is_hop_by_hop_or_framing_header(lower)
        || connection_tokens.iter().any(|t| t == lower)
}

/// Reverse-proxy gatekeeper request header filter: strips proxy-chain spoofing,
/// Cloudflare Access tokens, and hop-by-hop/framing headers while allowing the
/// gatekeeper itself to filter `cookie` (`axon_gate_sess=` / `lingo_gate_sess=`) and forward upstream app auth.
pub fn should_strip_gatekeeper_request_header(lower: &str, connection_tokens: &[String]) -> bool {
    is_proxy_chain_spoof_header(lower)
        || is_hop_by_hop_or_framing_header(lower)
        || matches!(
            lower,
            "cf-access-token"
                | "cf-access-jwt-assertion"
                | "cf-access-client-id"
                | "cf-access-client-secret"
                | "proxy-authorization"
                | "x-axon-token"
                | "x-lingo-token"
        )
        || connection_tokens.iter().any(|t| t == lower)
}

/// Merges required bypass entries (e.g. `127.0.0.1`, `localhost`) with an existing
/// `NO_PROXY` / `no_proxy` value using case-insensitive deduplication while preserving order.
pub fn merge_no_proxy(existing: Option<&str>, required: &[&str]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut push_unique = |raw: &str| {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return;
        }
        if !out.iter().any(|e| e.eq_ignore_ascii_case(trimmed)) {
            out.push(trimmed.to_string());
        }
    };
    for req in required {
        push_unique(req);
    }
    if let Some(ex) = existing {
        for part in ex.split([',', ';']) {
            push_unique(part);
        }
    }
    out.join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclusive_bind_v4_binds_loopback_and_rejects_duplicate_bind() {
        let first = bind_exclusive_v4([127, 0, 0, 1], 0).expect("first exclusive bind");
        let port = first.local_addr().unwrap().port();
        assert!(port > 0);
        let second = bind_exclusive_v4([127, 0, 0, 1], port);
        assert!(second.is_err(), "duplicate bind on same exclusive port must fail");
        assert_eq!(second.unwrap_err().kind(), std::io::ErrorKind::AddrInUse);
    }

    #[cfg(windows)]
    #[test]
    fn exclusive_bind_v4_marks_socket_non_inheritable_across_child_process() {
        use std::ffi::c_void;
        use std::os::windows::io::AsRawSocket;
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        use windows::Win32::Foundation::{GetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT};

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let first = bind_exclusive_v4([127, 0, 0, 1], 0).expect("first exclusive bind");
        let port = first.local_addr().unwrap().port();
        let mut flags: u32 = 0;
        unsafe {
            GetHandleInformation(HANDLE(first.as_raw_socket() as *mut c_void), &mut flags)
                .expect("GetHandleInformation");
        }
        assert_eq!(
            flags & HANDLE_FLAG_INHERIT.0,
            0,
            "listening socket must not have HANDLE_FLAG_INHERIT set"
        );

        let mut child = Command::new("cmd")
            .args(["/C", "ping -n 6 127.0.0.1 >nul"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .expect("spawn helper child");

        // Drop the parent listener while the child is still alive; if the socket handle leaked
        // into the child, rebinding the exact same port would fail with AddrInUse.
        drop(first);
        let rebind = bind_exclusive_v4([127, 0, 0, 1], port);
        let _ = child.kill();
        let _ = child.wait();
        assert!(
            rebind.is_ok(),
            "rebind after parent drop while child stays alive must succeed: {:?}",
            rebind.err()
        );
    }

    #[test]
    fn relay_header_hygiene_covers_all_45_categories_and_keeps_content_type() {
        let must_strip = [
            "authorization",
            "x-api-key",
            "x-goog-api-key",
            "api-key",
            "x-auth-token",
            "x-access-token",
            "x-authorization",
            "x-api-token",
            "cf-access-token",
            "cf-access-jwt-assertion",
            "cf-access-client-id",
            "cf-access-client-secret",
            "cookie",
            "set-cookie",
            "proxy-authorization",
            "host",
            "forwarded",
            "x-forwarded-for",
            "x-forwarded-host",
            "x-forwarded-proto",
            "x-forwarded-port",
            "x-forwarded-server",
            "x-forwarded-prefix",
            "x-real-ip",
            "cf-connecting-ip",
            "true-client-ip",
            "x-client-ip",
            "x-original-forwarded-for",
            "x-ssl-client-cert",
            "x-c1-ingress",
            "x-organization-uuid",
            "anthropic-organization-id",
            "connection",
            "content-encoding",
            "content-md5",
            "content-digest",
            "digest",
            "content-length",
            "transfer-encoding",
            "expect",
            "te",
            "trailer",
            "upgrade",
            "proxy-connection",
            "keep-alive",
        ];
        assert_eq!(must_strip.len(), 45);
        for h in must_strip {
            assert!(
                should_strip_relay_request_header(h, &[]),
                "relay hygiene must strip {}",
                h
            );
        }
        assert!(!should_strip_relay_request_header("content-type", &[]));
        assert!(!should_strip_relay_request_header("accept", &[]));
        assert!(should_strip_relay_request_header(
            "x-custom-hop",
            &["x-custom-hop".to_string()]
        ));
        assert!(should_strip_gatekeeper_request_header("x-forwarded-for", &[]));
        assert!(!should_strip_gatekeeper_request_header("authorization", &[]));
    }

    #[test]
    fn merge_no_proxy_preserves_existing_rules_without_duplicates() {
        assert_eq!(
            merge_no_proxy(None, &["127.0.0.1", "localhost"]),
            "127.0.0.1,localhost"
        );
        assert_eq!(
            merge_no_proxy(
                Some("localhost, *.ts.net, 10.0.0.0/8, 127.0.0.1"),
                &["127.0.0.1", "localhost"]
            ),
            "127.0.0.1,localhost,*.ts.net,10.0.0.0/8"
        );
    }
}
