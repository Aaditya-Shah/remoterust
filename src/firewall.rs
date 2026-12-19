//! Spots a firewall on this PC that would keep other devices out of a port RemoteRust listens
//! on, and gives the exact command to let them in. RemoteRust never changes the firewall
//! itself: the person runs the command if they want to.

/// What to tell the person: which firewall, and the command that opens the port.
#[derive(Debug, Clone, PartialEq)]
pub struct Advice {
    pub firewall: &'static str,
    pub command: String,
}

/// The command to allow incoming connections on `port` (TCP), for each kind of PC.
pub fn ufw_command(port: u16) -> String {
    format!("sudo ufw allow {port}/tcp")
}

pub fn firewalld_command(port: u16) -> String {
    format!("sudo firewall-cmd --add-port={port}/tcp && sudo firewall-cmd --permanent --add-port={port}/tcp")
}

pub fn windows_command(port: u16) -> String {
    format!("netsh advfirewall firewall add rule name=\"RemoteRust {port}\" dir=in action=allow protocol=TCP localport={port}")
}

/// Checks this PC (Linux: ufw and firewalld) for a firewall that is on and doesn't already
/// allow `port`. `None` when nothing was found in the way (or it can't be told).
#[cfg(target_os = "linux")]
pub fn check(port: u16) -> Option<Advice> {
    if ufw_enabled(&std::fs::read_to_string("/etc/ufw/ufw.conf").unwrap_or_default()) {
        // The rules file is usually readable by root only; when it is readable, trust it.
        let allowed = std::fs::read_to_string("/etc/ufw/user.rules").map(|r| ufw_allows(&r, port)).unwrap_or(false);
        if !allowed {
            return Some(Advice { firewall: "ufw", command: ufw_command(port) });
        }
    }
    let state = std::process::Command::new("firewall-cmd").arg("--state").output().ok();
    if state.map(|o| String::from_utf8_lossy(&o.stdout).trim() == "running").unwrap_or(false) {
        let ports = std::process::Command::new("firewall-cmd").arg("--list-ports").output().ok();
        let open = ports.map(|o| String::from_utf8_lossy(&o.stdout).split_whitespace().any(|p| p == format!("{port}/tcp"))).unwrap_or(false);
        if !open {
            return Some(Advice { firewall: "firewalld", command: firewalld_command(port) });
        }
    }
    None
}

#[cfg(not(target_os = "linux"))]
pub fn check(_port: u16) -> Option<Advice> {
    None
}

fn ufw_enabled(conf: &str) -> bool {
    conf.lines().map(str::trim).any(|l| l.eq_ignore_ascii_case("ENABLED=yes"))
}

fn ufw_allows(rules: &str, port: u16) -> bool {
    let want = format!("--dport {port} ");
    rules.lines().any(|l| l.contains(&want) && l.contains("ACCEPT"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_ufw_settings() {
        assert!(ufw_enabled("# comment\nENABLED=yes\nLOGLEVEL=low\n"));
        assert!(!ufw_enabled("ENABLED=no\n"));
        assert!(ufw_allows("-A ufw-user-input -p tcp --dport 3390 -j ACCEPT\n", 3390));
        assert!(!ufw_allows("-A ufw-user-input -p tcp --dport 22 -j ACCEPT\n", 3390));
        assert_eq!(ufw_command(3390), "sudo ufw allow 3390/tcp");
        assert!(windows_command(3390).contains("localport=3390"));
    }
}
