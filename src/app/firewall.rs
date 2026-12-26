//! Asks Windows Firewall whether other PCs can reach this program. Reading needs no special
//! rights. Adding the rule does, so that goes through a Windows permission prompt.

use anyhow::{Context, Result, bail};
use windows::Win32::NetworkManagement::WindowsFirewall::{
    INetFwPolicy2, INetFwRule, NET_FW_ACTION_ALLOW, NET_FW_PROFILE_TYPE2, NET_FW_RULE_DIR_IN,
    NetFwPolicy2,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::System::Ole::IEnumVARIANT;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::{HSTRING, Interface, w};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Allowed,
    /// No rule lets other PCs in.
    NotAllowed,
    /// A rule for this program keeps them out, as Windows makes when its own prompt is cancelled.
    Blocked,
}

/// The parts of an enabled inbound rule that matter here.
struct Rule {
    allow: bool,
    udp: bool,
    program: String,
    ports: String,
    profiles: i32,
    /// Limited to a Windows service or store app.
    special: bool,
}

fn port_listed(ports: &str, port: u16) -> bool {
    ports.split(',').any(|part| {
        let (lo, hi) = part.split_once('-').unwrap_or((part, part));
        let parse = |s: &str| s.trim().parse::<u16>();
        matches!((parse(lo), parse(hi)), (Ok(lo), Ok(hi)) if (lo..=hi).contains(&port))
    })
}

fn judge(rules: &[Rule], exe: &str, port: u16, profile: i32) -> Verdict {
    let mut verdict = Verdict::NotAllowed;
    for r in rules.iter().filter(|r| r.udp && !r.special && r.profiles & profile != 0) {
        let any_port = r.ports.is_empty() || r.ports == "*";
        let for_us = r.program.eq_ignore_ascii_case(exe) && (any_port || port_listed(&r.ports, port));
        let for_port = r.program.is_empty() && port_listed(&r.ports, port);
        if for_us || for_port {
            if !r.allow {
                return Verdict::Blocked;
            }
            verdict = Verdict::Allowed;
        }
    }
    verdict
}

fn read_rule(rule: &INetFwRule) -> windows::core::Result<Option<Rule>> {
    const ANY_PROTOCOL: i32 = 256;
    const UDP: i32 = 17;
    unsafe {
        if !rule.Enabled()?.as_bool() || rule.Direction()? != NET_FW_RULE_DIR_IN {
            return Ok(None);
        }
        let protocol = rule.Protocol()?;
        Ok(Some(Rule {
            allow: rule.Action()? == NET_FW_ACTION_ALLOW,
            udp: protocol == UDP || protocol == ANY_PROTOCOL,
            program: rule.ApplicationName().map(|s| s.to_string()).unwrap_or_default(),
            ports: rule.LocalPorts().map(|s| s.to_string()).unwrap_or_default(),
            profiles: rule.Profiles()?,
            special: rule.ServiceName().is_ok_and(|s| !s.is_empty()),
        }))
    }
}

/// Takes up to a second or so; do not call from the window's thread.
pub fn check(port: u16) -> Result<Verdict> {
    let exe = std::env::current_exe()?.display().to_string();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let policy: INetFwPolicy2 = CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER)?;
        let mut rules = vec![];
        let list: IEnumVARIANT = policy.Rules()?._NewEnum()?.cast()?;
        loop {
            let mut item = [VARIANT::default()];
            let mut got = 0;
            if list.Next(&mut item, &mut got).is_err() || got == 0 {
                break;
            }
            let object = windows::Win32::System::Com::IDispatch::try_from(&item[0]);
            if let Ok(rule) = object.and_then(|d| d.cast::<INetFwRule>()) {
                rules.extend(read_rule(&rule).ok().flatten());
            }
        }
        // More than one profile is active when the PC is on several networks. Report the worst.
        let active = policy.CurrentProfileTypes()?;
        let mut worst = Verdict::Allowed;
        for profile in [1, 2, 4].into_iter().filter(|p| active & p != 0) {
            if !policy.get_FirewallEnabled(NET_FW_PROFILE_TYPE2(profile))?.as_bool() {
                continue;
            }
            match judge(&rules, &exe, port, profile) {
                Verdict::Allowed => {}
                Verdict::Blocked => worst = Verdict::Blocked,
                Verdict::NotAllowed if worst == Verdict::Allowed => worst = Verdict::NotAllowed,
                Verdict::NotAllowed => {}
            }
        }
        Ok(worst)
    }
}

/// The program and arguments that open the port for PCs on the same local network only.
fn allow_command(exe: &str, port: u16, remove_blocks: bool) -> Result<(&'static str, String)> {
    if exe.contains(['"', '%']) {
        bail!("the program's folder name contains a character that cannot be used here");
    }
    let add = format!(
        "advfirewall firewall add rule name=\"ShackPatch\" dir=in action=allow protocol=UDP \
         localport={port} program=\"{exe}\" remoteip=localsubnet profile=any"
    );
    Ok(if remove_blocks {
        // Windows made these when its own prompt was cancelled, and a block outranks an allow.
        let delete = format!("advfirewall firewall delete rule name=all dir=in program=\"{exe}\"");
        ("cmd.exe", format!("/d /s /c \"netsh {delete} & netsh {add}\""))
    } else {
        ("netsh.exe", add)
    })
}

/// Opens the Windows permission prompt; the rule is added only if the user agrees there.
pub fn ask_to_allow(port: u16, verdict: Verdict) -> Result<()> {
    let exe = std::env::current_exe()?.display().to_string();
    let (program, args) = allow_command(&exe, port, verdict == Verdict::Blocked)?;
    let system = std::env::var("SystemRoot").context("SystemRoot is not set")?;
    let program = HSTRING::from(format!(r"{system}\System32\{program}"));
    let args = HSTRING::from(args);
    let result = unsafe { ShellExecuteW(None, w!("runas"), &program, &args, None, SW_HIDE) };
    if result.0 as usize <= 32 {
        bail!("Windows did not get permission, so nothing was changed.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = r"C:\Ham\shackpatch.exe";

    fn rule(allow: bool, program: &str, ports: &str) -> Rule {
        Rule { allow, udp: true, program: program.into(), ports: ports.into(), profiles: 2, special: false }
    }

    #[test]
    fn rules_are_judged_like_windows_does() {
        let v = |rules: &[Rule]| judge(rules, EXE, 47000, 2);
        assert_eq!(v(&[]), Verdict::NotAllowed);
        assert_eq!(v(&[rule(true, r"c:\ham\SHACKPATCH.exe", "*")]), Verdict::Allowed);
        assert_eq!(v(&[rule(true, "", "5000,46999-47001")]), Verdict::Allowed);
        assert_eq!(v(&[rule(true, "", "47001")]), Verdict::NotAllowed);
        assert_eq!(v(&[rule(true, "", "")]), Verdict::NotAllowed);
        assert_eq!(v(&[rule(true, r"C:\other.exe", "47000")]), Verdict::NotAllowed);
        assert_eq!(v(&[rule(true, EXE, ""), rule(false, EXE, "")]), Verdict::Blocked);
        let mut public_only = rule(true, EXE, "");
        public_only.profiles = 4;
        assert_eq!(v(&[public_only]), Verdict::NotAllowed);
    }

    #[test]
    fn command_opens_one_port_for_the_local_network() {
        let (program, args) = allow_command(EXE, 47000, false).unwrap();
        assert_eq!(program, "netsh.exe");
        assert!(args.contains("localport=47000 program=\"C:\\Ham\\shackpatch.exe\" remoteip=localsubnet"));
        let (program, args) = allow_command(EXE, 47000, true).unwrap();
        assert_eq!(program, "cmd.exe");
        assert!(args.contains("delete rule name=all dir=in program=\"C:\\Ham\\shackpatch.exe\" & netsh"));
        assert!(allow_command("C:\\%PATH%\\x.exe", 1, false).is_err());
    }
}
