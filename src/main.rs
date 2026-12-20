#[cfg(windows)]
mod windows_service;

fn main() {
    #[cfg(windows)]
    if std::env::args_os().any(|arg| arg == "--service") {
        if let Err(err) = windows_service::dispatch() {
            eprintln!("{err}");
            std::process::exit(1);
        }
        return;
    }
    #[cfg(windows)]
    if std::env::args_os().any(|arg| arg == "--open-web-ui") {
        if let Err(err) = windows_service::open_web_ui() {
            eprintln!("{err}");
            std::process::exit(1);
        }
        return;
    }
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();
    if let Err(err) = tracepulse::run() {
        eprintln!("{err}");
        std::process::exit(1);
    }
}
