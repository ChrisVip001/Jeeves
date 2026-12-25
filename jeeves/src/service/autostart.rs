//! Register the local service with the user's launchd or systemd session.
use std::{
    io,
    path::{Path, PathBuf},
    process::Command,
};

const USAGE: &str = "usage: jeeves service install|uninstall|status";
#[cfg(target_os = "macos")]
const LABEL: &str = "com.jeeves.service";
#[cfg(not(target_os = "macos"))]
const UNIT: &str = "jeeves.service";

/// `running` is whether a service already answers for this data directory.
pub(super) fn run(
    home: &Path,
    args: &[String],
    subcommand: Option<&str>,
    running: bool,
) -> Result<i32, String> {
    let [action] = args else {
        return Err(USAGE.into());
    };
    let path = definition_path()?;
    match action.as_str() {
        "install" => {
            let home = std::path::absolute(home).map_err(text)?;
            let exe = std::env::current_exe().map_err(text)?;
            let mut command = vec![utf8(&exe)?];
            command.extend(subcommand);
            command.extend(["--daemon", "--json", "--no-open"]);
            save(&path, &definition(&command, utf8(&home)?)).map_err(text)?;
            enable(&path, !running)?;
            println!("Starts at login: {}", path.display());
            if running {
                println!("A service is already running. This one takes over at the next login.");
            }
            #[cfg(not(target_os = "macos"))]
            println!("To start at boot without signing in, run: loginctl enable-linger");
            Ok(0)
        }
        "uninstall" => {
            if path.try_exists().map_err(text)? {
                disable(&path)?;
                std::fs::remove_file(&path).map_err(text)?;
                #[cfg(not(target_os = "macos"))]
                systemctl(&["daemon-reload"])?;
            }
            println!("Automatic start is off.");
            Ok(0)
        }
        "status" => {
            let installed = path.try_exists().map_err(text)?;
            println!(
                "Starts at login: {}\nRunning: {}",
                if installed { "yes" } else { "no" },
                if running { "yes" } else { "no" }
            );
            Ok(0)
        }
        _ => Err(USAGE.into()),
    }
}

fn text(error: io::Error) -> String {
    error.to_string()
}

fn utf8(path: &Path) -> Result<&str, String> {
    path.to_str()
        .filter(|path| !path.chars().any(char::is_control))
        .ok_or_else(|| format!("Unsupported path: {}", path.display()))
}

fn save(path: &Path, body: &str) -> io::Result<()> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    io::Write::write_all(&mut file, body.as_bytes())?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn checked(command: &mut Command) -> Result<(), String> {
    let output = command.output().map_err(text)?;
    if output.status.success() {
        return Ok(());
    }
    Err(format!(
        "{} failed: {}",
        command.get_program().display(),
        String::from_utf8_lossy(&output.stderr).trim()
    ))
}

fn user_dir(variable: &str, default: &str) -> Result<PathBuf, String> {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| Path::new(&home).join(default)))
        .ok_or_else(|| "HOME is not set".into())
}

// The launch URL on stdout holds a bearer token, so neither definition records stdout.

#[cfg(target_os = "macos")]
fn definition_path() -> Result<PathBuf, String> {
    Ok(user_dir("", "Library/LaunchAgents")?.join(format!("{LABEL}.plist")))
}

#[cfg(target_os = "macos")]
fn definition(command: &[&str], home: &str) -> String {
    let xml = |value: &str| {
        value
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let arguments: String = command
        .iter()
        .map(|part| format!("    <string>{}</string>\n", xml(part)))
        .collect();
    let home = xml(home);
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array>
{arguments}  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>JEEVES_HOME</key>
    <string>{home}</string>
  </dict>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <dict>
    <key>SuccessfulExit</key>
    <false/>
  </dict>
  <key>AbandonProcessGroup</key>
  <true/>
  <key>StandardErrorPath</key>
  <string>{home}/general/service.log</string>
</dict>
</plist>
"#
    )
}

#[cfg(target_os = "macos")]
fn domain() -> String {
    format!("gui/{}", nix::unistd::Uid::current())
}

#[cfg(target_os = "macos")]
fn loaded() -> bool {
    checked(Command::new("launchctl").args(["print", &format!("{}/{LABEL}", domain())])).is_ok()
}

/// launchd loads the file at login. Loading it now would also start it now.
#[cfg(target_os = "macos")]
fn enable(path: &Path, start: bool) -> Result<(), String> {
    if !start || loaded() {
        return Ok(());
    }
    checked(
        Command::new("launchctl")
            .args(["bootstrap", &domain()])
            .arg(path),
    )
}

#[cfg(target_os = "macos")]
fn disable(_path: &Path) -> Result<(), String> {
    if !loaded() {
        return Ok(());
    }
    checked(Command::new("launchctl").args(["bootout", &format!("{}/{LABEL}", domain())]))
}

#[cfg(not(target_os = "macos"))]
fn definition_path() -> Result<PathBuf, String> {
    Ok(user_dir("XDG_CONFIG_HOME", ".config")?
        .join("systemd/user")
        .join(UNIT))
}

#[cfg(not(target_os = "macos"))]
fn definition(command: &[&str], home: &str) -> String {
    let quote = |value: &str| {
        let value = value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%");
        format!("\"{value}\"")
    };
    let start: Vec<String> = command
        .iter()
        .map(|part| quote(part).replace('$', "$$"))
        .collect();
    format!(
        "[Unit]\nDescription=Jeeves local service\n\n\
         [Service]\nExecStart={}\nEnvironment={}\nRestart=on-failure\nRestartSec=5\n\
         KillMode=process\nStandardOutput=null\n\n\
         [Install]\nWantedBy=default.target\n",
        start.join(" "),
        quote(&format!("JEEVES_HOME={home}")),
    )
}

#[cfg(not(target_os = "macos"))]
fn systemctl(args: &[&str]) -> Result<(), String> {
    checked(Command::new("systemctl").arg("--user").args(args))
}

#[cfg(not(target_os = "macos"))]
fn enable(_path: &Path, start: bool) -> Result<(), String> {
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", UNIT])?;
    if start {
        systemctl(&["start", UNIT])?;
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn disable(_path: &Path) -> Result<(), String> {
    systemctl(&["disable", "--now", UNIT])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn unit_quotes_paths_and_never_records_the_launch_url() {
        let unit = definition(
            &["/opt/my $app/100%/jeeves", "web", "--daemon"],
            "/data/a \"b\"",
        );
        assert!(unit.contains(r#"ExecStart="/opt/my $$app/100%%/jeeves" "web" "--daemon""#));
        assert!(unit.contains(r#"Environment="JEEVES_HOME=/data/a \"b\"""#));
        assert!(unit.contains("StandardOutput=null"));
        assert!(unit.contains("Restart=on-failure"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn plist_is_valid_and_never_records_the_launch_url() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("service.plist");
        save(&path, &definition(&["/a & <b>/jeeves", "web"], "/data/a b")).unwrap();
        checked(Command::new("plutil").arg("-lint").arg(&path)).unwrap();
        let body = std::fs::read_to_string(path).unwrap();
        assert!(!body.contains("StandardOutPath"));
        assert!(body.contains("/a &amp; &lt;b&gt;/jeeves"));
    }
}
