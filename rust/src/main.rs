use std::env;
use std::sync::Arc;
use tiny_engine::client::TinyClient;
use tiny_engine::config::EngineConfig;
use tiny_engine::runner::run_live;
use tiny_engine::strategy::build_strategy;

#[tokio::main]
async fn main() {
    let _ = dotenvy::dotenv().or_else(|_| dotenvy::from_filename("../.env"));
    let mut config = match EngineConfig::from_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("config error: {e}");
            std::process::exit(1);
        }
    };

    let args: Vec<String> = env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--dry-run" | "--paper" => config.dry_run = true,
            "--strategy" if i + 1 < args.len() => {
                i += 1;
                config.strategy = args[i].clone();
            }
            _ => {}
        }
        i += 1;
    }

    let strategy = match build_strategy(&config) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("strategy error: {e}");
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
    if let Err(e) = run_live(client, config, strategy).await {
        eprintln!("tiny-engine failed: {e}");
        std::process::exit(1);
    }
}
