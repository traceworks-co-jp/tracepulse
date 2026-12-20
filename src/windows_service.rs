use std::ffi::OsString;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use windows_service::service::{
    ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::{define_windows_service, service_dispatcher};

const SERVICE_NAME: &str = "TracePulse Community";
const REGISTRY_KEY: &str = r"HKLM\SOFTWARE\TracePulse\Community";
define_windows_service!(ffi_service_main, service_main);

pub fn dispatch() -> Result<(), Box<dyn std::error::Error>> {
    service_dispatcher::start(SERVICE_NAME, ffi_service_main)?;
    Ok(())
}

pub fn open_web_ui() -> Result<(), Box<dyn std::error::Error>> {
    let output = registry_command()?
        .args(["query", REGISTRY_KEY, "/v", "WebPort"])
        .output()?;
    if !output.status.success() {
        return Err("Cannot read the service Web port; ensure TracePulse is installed.".into());
    }
    let port = parse_registry_port(&String::from_utf8_lossy(&output.stdout))?;
    let status = std::process::Command::new("cmd")
        .args(["/C", "start", "", &format!("http://127.0.0.1:{port}/")])
        .status()?;
    if !status.success() {
        return Err(format!("Could not open the Web UI: {status}").into());
    }
    Ok(())
}

fn registry_command() -> Result<std::process::Command, Box<dyn std::error::Error>> {
    let root = std::env::var_os("SystemRoot").ok_or("SystemRoot is not set")?;
    Ok(std::process::Command::new(
        std::path::PathBuf::from(root)
            .join("System32")
            .join("reg.exe"),
    ))
}

fn parse_registry_port(output: &str) -> Result<u16, Box<dyn std::error::Error>> {
    let value = output
        .lines()
        .find_map(|line| {
            let mut fields = line.split_whitespace();
            match (fields.next(), fields.next(), fields.next()) {
                (Some("WebPort"), Some("REG_DWORD"), Some(value)) => Some(value),
                _ => None,
            }
        })
        .ok_or("Service Web port is missing")?;
    let port = if let Some(hex) = value.strip_prefix("0x") {
        u16::from_str_radix(hex, 16)?
    } else {
        value.parse()?
    };
    if port == 0 {
        return Err("Service Web port is invalid".into());
    }
    Ok(port)
}

fn publish_port(port: u16) -> Result<(), Box<dyn std::error::Error>> {
    let output = registry_command()?
        .args([
            "add",
            REGISTRY_KEY,
            "/v",
            "WebPort",
            "/t",
            "REG_DWORD",
            "/d",
            &port.to_string(),
            "/f",
        ])
        .output()?;
    if !output.status.success() {
        return Err(format!("Cannot publish the service Web port: {}", output.status).into());
    }
    Ok(())
}

fn web_port(config: &std::path::Path) -> Result<u16, Box<dyn std::error::Error>> {
    let port = match std::fs::read_to_string(config) {
        Ok(content) => {
            let config: toml::Value = toml::from_str(&content)?;
            match config.get("web").and_then(|web| web.get("port")) {
                Some(value) => {
                    let port = value
                        .as_integer()
                        .ok_or("Invalid web port in config.toml")?;
                    u16::try_from(port)
                        .ok()
                        .filter(|port| *port != 0)
                        .ok_or("Invalid web port in config.toml")?
                }
                None => 8080,
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => 8080,
        Err(error) => return Err(error.into()),
    };
    Ok(port)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_uses_configured_port_and_rejects_invalid_values() {
        let directory = tempfile::tempdir().unwrap();
        let config = directory.path().join("config.toml");
        assert_eq!(web_port(&config).unwrap(), 8080);
        std::fs::write(&config, "[web]\nport = 9090\n").unwrap();
        assert_eq!(web_port(&config).unwrap(), 9090);
        for value in ["0", "65536", "'invalid'"] {
            std::fs::write(&config, format!("[web]\nport = {value}\n")).unwrap();
            assert!(web_port(&config).is_err());
        }
        assert_eq!(
            parse_registry_port("    WebPort    REG_DWORD    0x2382").unwrap(),
            9090
        );
        for value in ["", "WebPort REG_DWORD 0x0", "WebPort REG_DWORD 0x10000"] {
            assert!(parse_registry_port(value).is_err());
        }
    }
}

fn service_main(_: Vec<OsString>) {
    let shutdown = Arc::new(AtomicBool::new(false));
    let shutdown_handler = Arc::clone(&shutdown);
    let status = match service_control_handler::register(SERVICE_NAME, move |control| match control
    {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            shutdown_handler.store(true, Ordering::Release);
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    }) {
        Ok(status) => status,
        Err(error) => {
            eprintln!("Cannot register service control handler: {error}");
            return;
        }
    };

    if let Err(error) = report(status, ServiceState::StartPending, 0) {
        eprintln!("Cannot report service status: {error}");
        return;
    }

    let result = run_service(shutdown, status);
    if let Err(error) = &result {
        tracing::error!("Service failed: {error}");
    }
    if let Err(error) = report(status, ServiceState::Stopped, u32::from(result.is_err())) {
        tracing::error!("Cannot report stopped service status: {error}");
    }
}

fn report(
    status: service_control_handler::ServiceStatusHandle,
    state: ServiceState,
    code: u32,
) -> windows_service::Result<()> {
    status.set_service_status(ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: if state == ServiceState::Running {
            ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
        } else {
            ServiceControlAccept::empty()
        },
        exit_code: ServiceExitCode::Win32(code),
        checkpoint: u32::from(state == ServiceState::StartPending),
        wait_hint: if state == ServiceState::StartPending {
            Duration::from_secs(120)
        } else {
            Duration::ZERO
        },
        process_id: None,
    })
}

fn run_service(
    shutdown: Arc<AtomicBool>,
    status: service_control_handler::ServiceStatusHandle,
) -> Result<(), Box<dyn std::error::Error>> {
    let program_data = std::env::var_os("PROGRAMDATA").ok_or("PROGRAMDATA is not set")?;
    let data_dir = std::path::PathBuf::from(program_data).join("TracePulse");
    std::fs::create_dir_all(&data_dir)?;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(data_dir.join("service.log"))?;
    tracing_subscriber::fmt()
        .with_writer(std::sync::Mutex::new(log))
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();
    let port = web_port(&data_dir.join("config.toml"))?;
    // Windows environment access is synchronized by the operating system.
    unsafe { std::env::set_var("TRACEPULSE_DATA_DIR", &data_dir) };
    tracepulse::run_as_service(
        shutdown,
        Box::new(move || {
            publish_port(port)
                .map_err(|error| tracepulse::error::AppError::Io(error.to_string()))?;
            report(status, ServiceState::Running, 0)
                .map_err(|error| tracepulse::error::AppError::Io(error.to_string()))
        }),
    )?;
    Ok(())
}
