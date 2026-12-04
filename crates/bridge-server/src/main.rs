use std::collections::HashMap;
use std::error::Error;
use std::path::Path;
use std::process::ExitCode;

use bridge_server::app::{AppState, build_app, serve};
use bridge_server::settings::{Settings, with_env_file};
use tokio::net::TcpListener;

fn environment() -> HashMap<String, String> {
    std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .collect()
}

async fn run() -> Result<(), Box<dyn Error>> {
    let vars = with_env_file(Path::new(".env"), environment())
        .map_err(|error| format!("The .env file could not be read: {error}"))?;
    let settings = Settings::from_env(&vars)?;
    let listen = settings.listen;
    let app = build_app(AppState::new(settings)?);
    let listener = TcpListener::bind(listen).await?;
    tracing::info!(%listen, "bridge server started");
    serve(listener, app).await?;
    Ok(())
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt().init();
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!("{error}");
            ExitCode::FAILURE
        }
    }
}
