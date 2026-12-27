use std::sync::Arc;
use tiny_engine::client::TinyClient;
use tiny_engine::config::EngineConfig;
use tiny_engine::runner::run_live;

#[tokio::main]
async fn main() {
    let _ = dotenvy::dotenv().or_else(|_| dotenvy::from_filename("../.env"));
    let config = match EngineConfig::from_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("config error: {e}");
            std::process::exit(1);
        }
    };
    let client = match TinyClient::from_env() {
        Ok(c) => Arc::new(c),
        Err(e) => {
            eprintln!("client error: {e}");
            std::process::exit(1);
        }
    };
    if let Err(e) = run_live(client, config).await {
        eprintln!("tiny-engine failed: {e}");
        std::process::exit(1);
    }
}
