//! Windows Setup customization through answer files.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub bypass_checks: bool,
    pub no_online_account: bool,
    pub no_telemetry: bool,
    pub no_bitlocker: bool,
    pub local_user: bool,
    pub username: String,
    pub debloat: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { bypass_checks: false, no_online_account: false, no_telemetry: false, no_bitlocker: false, local_user: false, username: String::new(), debloat: false }
    }
}

const BLOCKED: &[&str] = &["administrator", "guest", "defaultaccount", "wdagutilityaccount", "helpassistant", "krbtgt", "local", "none", "system"];

pub fn clean_user(s: &str) -> Option<String> {
    let s: String = s.trim().chars().map(|c| if c.is_alphanumeric() || " -_.".contains(c) { c } else { '_' }).take(20).collect();
    let s = s.trim_end_matches(['.', ' ']).to_string();
    (!s.is_empty() && !BLOCKED.contains(&s.to_lowercase().as_str())).then_some(s)
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn component(name: &str, arch: &str, body: &str) -> String {
    format!(
        "    <component name=\"{name}\" processorArchitecture=\"{arch}\" language=\"neutral\" xmlns:wcm=\"http://schemas.microsoft.com/WMIConfig/2002/State\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" publicKeyToken=\"31bf3856ad364e35\" versionScope=\"nonSxS\">\n{body}    </component>\n"
    )
}

fn wrap(body: &str) -> String {
    format!("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<unattend xmlns=\"urn:schemas-microsoft-com:unattend\">\n{body}</unattend>\n")
}

fn run_sync(cmds: &[String]) -> String {
    let mut s = String::from("      <RunSynchronous>\n");
    for (i, c) in cmds.iter().enumerate() {
        s += &format!("        <RunSynchronousCommand wcm:action=\"add\">\n          <Order>{}</Order>\n          <Path>{}</Path>\n        </RunSynchronousCommand>\n", i + 1, esc(c));
    }
    s + "      </RunSynchronous>\n"
}

impl Options {
    pub fn any(&self) -> bool {
        self.bypass_checks || self.no_online_account || self.no_telemetry || self.no_bitlocker || self.debloat || (self.local_user && clean_user(&self.username).is_some())
    }

    /// The answer file read while Windows Setup starts.
    pub fn setup_xml(&self, arch: &str) -> Option<String> {
        if !self.bypass_checks {
            return None;
        }
        let cmds: Vec<String> = ["BypassTPMCheck", "BypassSecureBootCheck", "BypassRAMCheck"].iter().map(|k| format!(r"reg add HKLM\SYSTEM\Setup\LabConfig /v {k} /t REG_DWORD /d 1 /f")).collect();
        let body = format!("      <UserData>\n        <AcceptEula>true</AcceptEula>\n        <ProductKey>\n          <Key />\n        </ProductKey>\n      </UserData>\n{}", run_sync(&cmds));
        Some(wrap(&format!("  <settings pass=\"windowsPE\">\n{}  </settings>\n", component("Microsoft-Windows-Setup", arch, &body))))
    }

    /// The answer file applied after Windows is copied to the PC.
    pub fn oobe_xml(&self, arch: &str) -> Option<String> {
        let user = if self.local_user { clean_user(&self.username) } else { None };
        let mut out = String::new();

        let mut spec = vec![];
        if self.no_online_account {
            spec.push(r#"reg add "HKLM\Software\Microsoft\Windows\CurrentVersion\OOBE" /v BypassNRO /t REG_DWORD /d 1 /f"#.to_string());
        }
        if self.debloat {
            spec.push(r#"reg add "HKLM\Software\Policies\Microsoft\Windows\OneDrive" /v DisableFileSyncNGSC /t REG_DWORD /d 1 /f"#.into());
            for app in ["Outlook", "Teams"] {
                spec.push(format!(r#"PowerShell -NonInteractive -WindowStyle Hidden -Command "Get-AppxProvisionedPackage -Online | Where-Object {{$_.PackageName -like '*{app}*'}} | Remove-AppxProvisionedPackage -Online""#));
            }
        }
        if !spec.is_empty() {
            out += &format!("  <settings pass=\"specialize\">\n{}  </settings>\n", component("Microsoft-Windows-Deployment", arch, &run_sync(&spec)));
        }

        let mut oobe = String::new();
        let mut shell = String::new();
        let mut first = vec![];
        if self.no_telemetry {
            shell += "      <OOBE>\n        <HideEULAPage>true</HideEULAPage>\n        <ProtectYourPC>3</ProtectYourPC>\n      </OOBE>\n";
        }
        if let Some(u) = &user {
            shell += &format!(
                "      <UserAccounts>\n        <LocalAccounts>\n          <LocalAccount wcm:action=\"add\">\n            <Name>{u}</Name>\n            <DisplayName>{u}</DisplayName>\n            <Group>Administrators;Power Users</Group>\n            <Password>\n              <Value>UABhAHMAcwB3AG8AcgBkAA==</Value>\n              <PlainText>false</PlainText>\n            </Password>\n          </LocalAccount>\n        </LocalAccounts>\n      </UserAccounts>\n"
            );
            first.push(format!(r#"net user "{u}" /logonpasswordchg:yes"#));
            first.push("net accounts /maxpwage:unlimited".into());
        }
        if self.debloat {
            for c in [
                r#"reg add "HKLM\System\CurrentControlSet\Control\Session Manager\Power" /v HiberbootEnabled /t REG_DWORD /d 0 /f"#,
                r#"reg add "HKLM\Software\Policies\Microsoft\Windows\WindowsCopilot" /v TurnOffWindowsCopilot /t REG_DWORD /d 1 /f"#,
                r#"reg add "HKLM\Software\Policies\Microsoft\Windows\CloudContent" /v DisableWindowsConsumerFeatures /t REG_DWORD /d 1 /f"#,
                r#"reg add "HKCU\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager" /v SystemPaneSuggestionsEnabled /t REG_DWORD /d 0 /f"#,
                r#"reg add "HKCU\Software\Microsoft\Windows\CurrentVersion\Search" /v BingSearchEnabled /t REG_DWORD /d 0 /f"#,
                r#"reg add "HKLM\Software\Policies\Microsoft\Dsh" /v AllowNewsAndInterests /t REG_DWORD /d 0 /f"#,
                r#"reg add "HKLM\Software\Policies\Microsoft\Edge" /v HideFirstRunExperience /t REG_DWORD /d 1 /f"#,
            ] {
                first.push(c.into());
            }
        }
        if !first.is_empty() {
            shell += "      <FirstLogonCommands>\n";
            for (i, c) in first.iter().enumerate() {
                shell += &format!("        <SynchronousCommand wcm:action=\"add\">\n          <Order>{}</Order>\n          <CommandLine>{}</CommandLine>\n        </SynchronousCommand>\n", i + 1, esc(c));
            }
            shell += "      </FirstLogonCommands>\n";
        }
        if !shell.is_empty() {
            oobe += &component("Microsoft-Windows-Shell-Setup", arch, &shell);
        }
        if self.no_bitlocker {
            oobe += &component("Microsoft-Windows-SecureStartup-FilterDriver", arch, "      <PreventDeviceEncryption>true</PreventDeviceEncryption>\n");
            oobe += &component("Microsoft-Windows-EnhancedStorage-Adm", arch, "      <TCGSecurityActivationDisabled>1</TCGSecurityActivationDisabled>\n");
        }
        if !oobe.is_empty() {
            out += &format!("  <settings pass=\"oobeSystem\">\n{oobe}  </settings>\n");
        }
        (!out.is_empty()).then(|| wrap(&out))
    }
}
