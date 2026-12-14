use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// 本机可绑定的 IPv4 地址（供桌面端下拉选择）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NetworkAddress {
    pub address: String,
    pub label: String,
    /// `loopback` | `lan` | `tailscale` | `other`
    pub kind: String,
}

// ---------------------------------------------------------------------------
// 本机 IPv4 探测
// ---------------------------------------------------------------------------

/// 根据 IPv4 地址段判断用途（供 UI 标注与安全提示）。
pub(crate) fn classify_ip(ip: &str) -> &'static str {
    let Ok(address) = ip.parse::<Ipv4Addr>() else {
        return "other";
    };
    if address.is_loopback() {
        return "loopback";
    }
    let octets = address.octets();
    // Tailscale 使用 100.64.0.0/10（CGNAT 段）。
    if octets[0] == 100 && (64..=127).contains(&octets[1]) {
        return "tailscale";
    }
    let lan = octets[0] == 10
        || (octets[0] == 172 && (16..=31).contains(&octets[1]))
        || (octets[0] == 192 && octets[1] == 168);
    if lan {
        "lan"
    } else {
        "other"
    }
}


#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn is_virtual_adapter(alias: &str) -> bool {
    let lower = alias.trim().to_ascii_lowercase();
    if lower.is_empty() || lower.contains("tailscale") || lower.contains("zerotier") {
        return false;
    }
    const VIRTUAL_PATTERNS: &[&str] = &[
        "karing",
        "clash",
        "mihomo",
        "sing-box",
        "v2ray",
        "nekobox",
        "wintun",
        "tap-windows",
        "tun",
        "wsl",
        "hyper-v",
        "vethernet",
        "vmware",
        "virtualbox",
        "docker",
        "bluetooth",
        "蓝牙",
        "npcap",
    ];
    VIRTUAL_PATTERNS.iter().any(|pattern| lower.contains(pattern))
}

pub(super) fn kind_priority(kind: &str) -> u8 {
    match kind {
        "loopback" => 0,
        "tailscale" => 1,
        "lan" => 2,
        "other" => 3,
        "virtual" => 4,
        _ => 5,
    }
}

#[cfg(any(windows, test))]
pub(super) fn push_detected_address(found: &mut Vec<NetworkAddress>, address: &str, alias: &str) {
    let mut kind = classify_ip(address);
    if kind != "loopback"
        && is_virtual_adapter(alias)
        && !alias.to_ascii_lowercase().contains("tailscale")
    {
        kind = "virtual";
    }
    let prefix = match kind {
        "loopback" => "本机",
        "lan" => "局域网",
        "tailscale" => "Tailscale",
        "virtual" => "虚拟网卡",
        _ => "其他网卡",
    };
    let label = if alias.is_empty() {
        format!("{prefix} {address}")
    } else {
        format!("{prefix} {address}（{alias}）")
    };
    if !found.iter().any(|item| item.address == address) {
        found.push(NetworkAddress {
            address: address.to_string(),
            label,
            kind: kind.to_string(),
        });
    }
}

#[cfg(windows)]
unsafe fn utf16_ptr_to_string(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while unsafe { *ptr.add(len) } != 0 {
        len += 1;
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
    String::from_utf16_lossy(slice).trim().to_string()
}

#[cfg(windows)]
fn detect_windows_ipv4_adapters(found: &mut Vec<NetworkAddress>) {
    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
        GAA_FLAG_SKIP_MULTICAST, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows_sys::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size: u32 = 32 * 1024;
    // 8 字节对齐缓冲区以满足 IP_ADAPTER_ADDRESSES_LH 对齐要求。
    let mut buf: Vec<u64> = Vec::new();
    let mut status = ERROR_BUFFER_OVERFLOW;

    for _ in 0..4 {
        let words = (size as usize).div_ceil(8);
        buf.resize(words.max(1), 0);
        let mut actual_size = (buf.len() * 8) as u32;
        status = unsafe {
            GetAdaptersAddresses(
                AF_INET as u32,
                flags,
                std::ptr::null(),
                buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH,
                &mut actual_size,
            )
        };
        if status != ERROR_BUFFER_OVERFLOW {
            break;
        }
        size = actual_size.max(size.saturating_mul(2));
    }

    if status != NO_ERROR || buf.is_empty() {
        return;
    }

    let mut adapter = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
    while !adapter.is_null() {
        let node = unsafe { &*adapter };
        if node.OperStatus == IfOperStatusUp {
            let alias = unsafe { utf16_ptr_to_string(node.FriendlyName) };
            let mut unicast = node.FirstUnicastAddress;
            while !unicast.is_null() {
                let uaddr = unsafe { &*unicast };
                let lp_sockaddr = uaddr.Address.lpSockaddr;
                if !lp_sockaddr.is_null()
                    && (uaddr.Address.iSockaddrLength as usize)
                        >= std::mem::size_of::<SOCKADDR_IN>()
                    && unsafe { (*lp_sockaddr).sa_family } == AF_INET
                {
                    let sa = lp_sockaddr as *const SOCKADDR_IN;
                    let octets = unsafe { (*sa).sin_addr.S_un.S_addr.to_ne_bytes() };
                    let ip = Ipv4Addr::from(octets);
                    if !ip.is_link_local() {
                        let address = ip.to_string();
                        push_detected_address(found, &address, &alias);
                    }
                }
                unicast = uaddr.Next;
            }
        }
        adapter = node.Next;
    }
}

pub(super) fn detect_addresses_uncached() -> Vec<NetworkAddress> {
    let mut found: Vec<NetworkAddress> = Vec::new();
    #[cfg(windows)]
    detect_windows_ipv4_adapters(&mut found);
    let has_real_interface = found
        .iter()
        .any(|item| item.kind == "tailscale" || item.kind == "lan");
    if !has_real_interface {
        if let Ok(socket) = std::net::UdpSocket::bind(("0.0.0.0", 0)) {
            if socket.connect(("8.8.8.8", 80)).is_ok() {
                if let Ok(local) = socket.local_addr() {
                    let address = local.ip().to_string();
                    if !found.iter().any(|item| item.address == address) {
                        let kind = classify_ip(&address);
                        let prefix = match kind {
                            "loopback" => "本机",
                            "tailscale" => "Tailscale",
                            "lan" => "局域网",
                            _ => "其他网卡",
                        };
                        found.push(NetworkAddress {
                            label: format!("{prefix} {address}"),
                            kind: kind.to_string(),
                            address,
                        });
                    }
                }
            }
        }
    }
    if !found.iter().any(|item| item.kind == "loopback") {
        found.insert(
            0,
            NetworkAddress {
                address: "127.0.0.1".to_string(),
                label: "本机 127.0.0.1".to_string(),
                kind: "loopback".to_string(),
            },
        );
    }
    found.sort_by_key(|item| kind_priority(&item.kind));
    found
}

/// 本机 IPv4 列表缓存 15 秒，避免高频刷新时重复枚举网卡。
pub fn detect_network_addresses() -> Vec<NetworkAddress> {
    type Cache = Mutex<Option<(Instant, Vec<NetworkAddress>)>>;
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(cache) = cache.lock() {
        if let Some((stamp, addresses)) = cache.as_ref() {
            if stamp.elapsed() < Duration::from_secs(15) && !addresses.is_empty() {
                return addresses.clone();
            }
        }
    }
    let addresses = detect_addresses_uncached();
    if let Ok(mut cache) = cache.lock() {
        *cache = Some((Instant::now(), addresses.clone()));
    }
    addresses
}
