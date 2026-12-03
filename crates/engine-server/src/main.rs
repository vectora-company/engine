use std::{env, error::Error, net::SocketAddr, path::PathBuf};

use vectora_engine_server::{ServerConfig, build_router, recover_startup};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let config_path = env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .or_else(|| env::var_os("VECTORA_ENGINE_SERVER_CONFIG").map(PathBuf::from));
    let config = ServerConfig::load(config_path.as_deref())?;
    recover_startup(&config).await?;
    let listener = tokio::net::TcpListener::bind(config.bind).await?;
    let address: SocketAddr = listener.local_addr()?;
    eprintln!("vectora-engine-server listening on {address}");
    axum::serve(listener, build_router(config)?).await?;
    Ok(())
}
