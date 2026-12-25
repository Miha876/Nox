/// Распознаёт активные пользовательские VPN/TUN-адаптеры по имени и описанию.
/// Системные и виртуальные адаптеры (Hyper-V, VMware, Teredo, LAN и др.) исключаются.
pub fn is_vpn_adapter_name(
    friendly_name: &str,
    description: &str,
    ignore_wireguard: bool,
) -> Option<&'static str> {
    let f = friendly_name.to_ascii_lowercase();
    let d = description.to_ascii_lowercase();
    let hay = format!("{f} {d}");

    // Заведомо не-VPN / системные / виртуальные интерфейсы
    const IGNORE_KEYWORDS: &[&str] = &[
        "teredo",
        "isatap",
        "6to4",
        "ip-https",
        "hyper-v",
        "vethernet",
        "vmware",
        "virtualbox",
        "bluetooth",
        "loopback",
        "wan miniport",
        "tailscale",
        "zerotier",
        "radmin",
        "hamachi",
    ];
    if IGNORE_KEYWORDS.iter().any(|kw| hay.contains(kw)) {
        return None;
    }

    let matched = if hay.contains("happ") {
        Some("Happ")
    } else if hay.contains("sing-box") || hay.contains("singbox") {
        Some("sing-box")
    } else if hay.contains("hiddify") {
        Some("Hiddify")
    } else if hay.contains("nekobox") || hay.contains("nekoray") {
        Some("NekoBox")
    } else if hay.contains("clash") || hay.contains("mihomo") || hay.contains("flclash") {
        Some("Clash")
    } else if hay.contains("v2ray") || hay.contains("xray") {
        Some("v2ray / Xray")
    } else if hay.contains("amnezia") {
        Some("AmneziaVPN")
    } else if hay.contains("wireguard") {
        Some("WireGuard")
    } else if hay.contains("tap-windows") || hay.contains("openvpn") || hay.contains("ovpn") {
        Some("OpenVPN")
    } else if hay.contains("outline") {
        Some("Outline")
    } else if hay.contains("cloudflarewarp") || hay.contains("cloudflare warp") {
        Some("Cloudflare WARP")
    } else if hay.contains("nordlynx") {
        Some("NordVPN")
    } else if hay.contains("proton") {
        Some("Proton VPN")
    } else if hay.contains("mullvad") {
        Some("Mullvad")
    } else if hay.contains("surfshark") {
        Some("Surfshark")
    } else if hay.contains("adguard vpn") {
        Some("AdGuard VPN")
    } else if hay.contains("wintun") {
        Some("VPN (TUN)")
    } else {
        None
    };

    if ignore_wireguard && matches!(matched, Some("WireGuard" | "AmneziaVPN")) {
        return None;
    }

    matched
}

/// Проверяет, включён ли системный прокси Windows (используется Happ/v2rayN/Clash без TUN).
pub fn is_system_proxy_active(proxy_enable: u32, proxy_server: &str) -> bool {
    proxy_enable != 0 && !proxy_server.trim().is_empty()
}

/// Возвращает имя **реально активного** VPN-туннеля (интерфейс `Up` с назначенным IP)
/// либо `"Системный прокси"`, если включён системный прокси Windows.
/// Закрытый или висящий в трее VPN-клиент без активного туннеля НЕ считается активным.
pub fn detect_active_vpn(ignore_wireguard: bool) -> Option<String> {
    #[cfg(windows)]
    {
        if let Some(name) = detect_active_vpn_adapter(ignore_wireguard) {
            return Some(name);
        }
        if detect_system_proxy_windows() {
            return Some("Системный прокси".to_string());
        }
        None
    }

    #[cfg(not(windows))]
    {
        let _ = ignore_wireguard;
        None
    }
}

#[cfg(windows)]
unsafe fn wide_ptr_to_string(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while *ptr.add(len) != 0 && len < 1024 {
        len += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
}

#[cfg(windows)]
fn detect_active_vpn_adapter(ignore_wireguard: bool) -> Option<String> {
    use std::ptr;
    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
        GAA_FLAG_SKIP_MULTICAST, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows_sys::Win32::Networking::WinSock::AF_UNSPEC;

    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size: u32 = 16 * 1024;
    let mut buffer: Vec<u8> = vec![0; size as usize];

    for _ in 0..3 {
        let ret = unsafe {
            GetAdaptersAddresses(
                AF_UNSPEC as u32,
                flags,
                ptr::null_mut(),
                buffer.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH,
                &mut size,
            )
        };
        if ret == NO_ERROR {
            let mut current = buffer.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
            while !current.is_null() {
                unsafe {
                    let adapter = &*current;
                    if adapter.OperStatus == IfOperStatusUp
                        && !adapter.FirstUnicastAddress.is_null()
                    {
                        let friendly = wide_ptr_to_string(adapter.FriendlyName);
                        let desc = wide_ptr_to_string(adapter.Description);
                        if let Some(vpn_name) =
                            is_vpn_adapter_name(&friendly, &desc, ignore_wireguard)
                        {
                            return Some(vpn_name.to_string());
                        }
                    }
                    current = adapter.Next;
                }
            }
            return None;
        } else if ret == ERROR_BUFFER_OVERFLOW && size > 0 && size <= 4 * 1024 * 1024 {
            buffer.resize(size as usize, 0);
        } else {
            return None;
        }
    }

    None
}

#[cfg(windows)]
fn detect_system_proxy_windows() -> bool {
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
    };

    let subkey: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings\0"
        .encode_utf16()
        .collect();
    let enable_name: Vec<u16> = "ProxyEnable\0".encode_utf16().collect();
    let server_name: Vec<u16> = "ProxyServer\0".encode_utf16().collect();

    let mut proxy_enable: u32 = 0;
    let mut enable_size: u32 = std::mem::size_of::<u32>() as u32;
    let rc_enable = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            enable_name.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut proxy_enable as *mut u32).cast::<c_void>(),
            &mut enable_size,
        )
    };
    if rc_enable != ERROR_SUCCESS || proxy_enable == 0 {
        return false;
    }

    let mut server_buf: Vec<u16> = vec![0; 512];
    let mut server_size: u32 = (server_buf.len() * 2) as u32;
    let rc_server = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            server_name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            server_buf.as_mut_ptr().cast::<c_void>(),
            &mut server_size,
        )
    };
    if rc_server != ERROR_SUCCESS {
        return false;
    }

    let len = server_buf
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(server_buf.len());
    let proxy_server = String::from_utf16_lossy(&server_buf[..len]);
    is_system_proxy_active(proxy_enable, &proxy_server)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_real_vpn_tun_adapters_and_ignores_regular_or_virtual_ones() {
        assert_eq!(
            is_vpn_adapter_name("happ", "Wintun Userspace Tunnel", false),
            Some("Happ")
        );
        assert_eq!(
            is_vpn_adapter_name("singbox_tun", "sing-box Tunnel", false),
            Some("sing-box")
        );
        assert_eq!(
            is_vpn_adapter_name("tun0", "Wintun Userspace Tunnel", false),
            Some("VPN (TUN)")
        );
        assert_eq!(
            is_vpn_adapter_name("Hiddify", "Wintun Userspace Tunnel", false),
            Some("Hiddify")
        );
        assert_eq!(
            is_vpn_adapter_name("Mihomo", "Meta Tunnel", false),
            Some("Clash")
        );
        assert_eq!(
            is_vpn_adapter_name("Ethernet", "Realtek PCIe GbE Family Controller", false),
            None
        );
        assert_eq!(
            is_vpn_adapter_name("vEthernet (WSL)", "Hyper-V Virtual Ethernet Adapter", false),
            None
        );
        assert_eq!(
            is_vpn_adapter_name(
                "Teredo Tunneling Pseudo-Interface",
                "Microsoft Teredo",
                false
            ),
            None
        );
        assert_eq!(
            is_vpn_adapter_name(
                "VMware Network Adapter VMnet8",
                "VMware Virtual Ethernet",
                false
            ),
            None
        );
        assert_eq!(
            is_vpn_adapter_name("Tailscale", "Tailscale Tunnel", false),
            None
        );
    }

    #[test]
    fn respects_ignore_wireguard_when_user_enabled_wireguard_bypass() {
        assert_eq!(
            is_vpn_adapter_name("wg0", "WireGuard Tunnel", false),
            Some("WireGuard")
        );
        assert_eq!(is_vpn_adapter_name("wg0", "WireGuard Tunnel", true), None);
        assert_eq!(
            is_vpn_adapter_name("AmneziaWG", "AmneziaVPN Tunnel", false),
            Some("AmneziaVPN")
        );
        assert_eq!(
            is_vpn_adapter_name("AmneziaWG", "AmneziaVPN Tunnel", true),
            None
        );
        // Другие VPN всё равно определяются
        assert_eq!(
            is_vpn_adapter_name("happ", "Wintun Userspace Tunnel", true),
            Some("Happ")
        );
    }

    #[test]
    fn checks_system_proxy_flag_and_server() {
        assert!(!is_system_proxy_active(0, "127.0.0.1:10808"));
        assert!(!is_system_proxy_active(1, ""));
        assert!(!is_system_proxy_active(1, "   "));
        assert!(is_system_proxy_active(1, "127.0.0.1:10808"));
    }
}
