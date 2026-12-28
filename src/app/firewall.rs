//! Asks Windows Firewall whether other PCs can reach this program. Reading needs no special
//! rights. Adding the rule does, so that goes through a Windows permission prompt.

use anyhow::{Result, bail, ensure};
use windows::Win32::NetworkManagement::WindowsFirewall::{
    INetFwPolicy2, INetFwRule, NET_FW_ACTION_ALLOW, NET_FW_PROFILE_TYPE2, NET_FW_RULE_DIR_IN,
    NetFwPolicy2,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::System::Ole::IEnumVARIANT;
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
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

/// What Windows PowerShell has to do to open the port for PCs on the same local network only.
///
/// For all three kinds of network, because Windows calls most home networks public. `lift_blocks`
/// also switches off the rules that keep this program from being reached. Windows makes those when
/// its own prompt is cancelled, and they outrank a rule that allows. They stay in the list, and
/// whatever else there is about this program is left alone.
fn allow_script(exe: &str, port: u16, lift_blocks: bool) -> Result<String> {
    // PowerShell takes the curly quotes as quotes too.
    if exe.contains(['"', '‘', '’', '‚', '‛', '“', '”', '„']) || exe.chars().any(char::is_control) {
        bail!("the program's folder name contains a character that cannot be used here");
    }
    let exe = exe.replace('\'', "''");
    let lift = format!(
        "$f.Rules | Where-Object {{ $_.Enabled -and $_.Direction -eq 1 -and $_.Action -eq 0 -and $_.ApplicationName -eq $p \
         -and (17,256) -contains $_.Protocol -and (!$_.LocalPorts -or ($_.LocalPorts -split ',') -contains '*' \
         -or ($_.LocalPorts -split ',') -contains '{port}') }} | ForEach-Object {{ $_.Enabled = $false }}; "
    );
    Ok(format!(
        "$p = '{exe}'; $f = New-Object -ComObject HNetCfg.FwPolicy2; {}\
         $r = New-Object -ComObject HNetCfg.FWRule; $r.Name = 'ShackPatch'; $r.ApplicationName = $p; \
         $r.Protocol = 17; $r.LocalPorts = '{port}'; $r.RemoteAddresses = 'LocalSubnet'; $r.Direction = 1; \
         $r.Action = 1; $r.Profiles = 2147483647; $r.Enabled = $true; $f.Rules.Add($r)",
        if lift_blocks { &lift } else { "" }
    ))
}

/// Not from the environment, which any program of this user can change, while this runs with all
/// rights.
fn system_folder() -> Result<String> {
    let mut path = [0; 300];
    let n = unsafe { GetSystemDirectoryW(Some(&mut path)) } as usize;
    ensure!((1..path.len()).contains(&n), "Windows does not say where it is");
    Ok(String::from_utf16(&path[..n])?)
}

/// Opens the Windows permission prompt; the rule is added only if the user agrees there.
pub fn ask_to_allow(port: u16, verdict: Verdict) -> Result<()> {
    let exe = std::env::current_exe()?.display().to_string();
    let script = allow_script(&exe, port, verdict == Verdict::Blocked)?;
    let program = HSTRING::from(format!(r"{}\WindowsPowerShell\v1.0\powershell.exe", system_folder()?));
    let args = HSTRING::from(format!("-NoProfile -NonInteractive -Command \"{script}\""));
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
    fn the_script_opens_one_port_for_the_local_network() {
        let plain = allow_script(EXE, 47000, false).unwrap();
        assert!(plain.contains(r"$p = 'C:\Ham\shackpatch.exe'; ") && !plain.contains("Where-Object"));
        assert!(plain.contains("LocalPorts = '47000'") && plain.contains("RemoteAddresses = 'LocalSubnet'"));
        let lift = allow_script(r"C:\Pete's radio\x.exe", 47000, true).unwrap();
        assert!(lift.contains(r"$p = 'C:\Pete''s radio\x.exe'") && lift.contains("$_.Action -eq 0"));
        assert!(!lift.contains('"') && !lift.contains("Remove"));
        assert!(allow_script("C:\\Pete’s radio\\x.exe", 1, false).is_err());
        assert!(system_folder().unwrap().to_lowercase().ends_with(r"\system32"));
    }

    /// Runs the part that picks the rules on pretend ones, in the real Windows PowerShell. Nothing is
    /// read from the firewall or changed there.
    #[test]
    fn only_rules_that_block_this_program_are_switched_off() {
        let script = allow_script(EXE, 47000, true).unwrap();
        let picks = &script[script.find("$f.Rules |").unwrap()..script.find("$r = New-Object").unwrap()];
        let rule = |name: &str, action, program: &str, protocol, ports: &str, direction| {
            format!("[pscustomobject]@{{ Name='{name}'; Enabled=$true; Direction={direction}; Action={action}; ApplicationName='{program}'; Protocol={protocol}; LocalPorts='{ports}' }}")
        };
        let rules = [
            rule("made by Windows", 0, r"c:\ham\SHACKPATCH.EXE", 17, "*", 1),
            rule("any protocol", 0, EXE, 256, "", 1),
            rule("our port", 0, EXE, 17, "5000,47000", 1),
            rule("tcp", 0, EXE, 6, "*", 1),
            rule("allows", 1, EXE, 17, "*", 1),
            rule("outbound", 0, EXE, 17, "*", 2),
            rule("other port", 0, EXE, 17, "5000", 1),
            rule("other program", 0, r"C:\other.exe", 17, "*", 1),
        ];
        let test = format!(
            "$p = '{EXE}'; $f = [pscustomobject]@{{ Rules = @({}) }}; {picks}($f.Rules | Where-Object {{ !$_.Enabled }} | ForEach-Object Name) -join ';'",
            rules.join(", ")
        );
        use std::os::windows::process::CommandExt;
        let out = std::process::Command::new(format!(r"{}\WindowsPowerShell\v1.0\powershell.exe", system_folder().unwrap()))
            .raw_arg(format!("-NoProfile -NonInteractive -Command \"{test}\""))
            .creation_flags(0x0800_0000) // no window
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "made by Windows;any protocol;our port", "{err}");
    }
}
