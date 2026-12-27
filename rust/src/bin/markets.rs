use std::env;
use tiny_engine::client::TinyClient;
use tiny_engine::markets::{DEFAULT_MARKETS_FILE, MarketStore};
use tiny_engine::units::ppm_to_cents;

fn fmt_price(ppm: Option<u32>) -> String {
    ppm.map_or_else(|| "-".into(), |p| format!("{}c", ppm_to_cents(p)))
}

#[tokio::main]
async fn main() {
    let _ = dotenvy::dotenv().or_else(|_| dotenvy::from_filename("../.env"));
    let args: Vec<String> = env::args().skip(1).collect();
    let mut sync = false;
    let mut all = false;
    let mut quoted_only = false;
    let mut no_live = false;
    let mut limit: usize = 25;
    let mut search: Option<String> = None;
    let mut id: Option<String> = None;
    let mut file = DEFAULT_MARKETS_FILE.to_string();
    let mut status = "MARKET_STATUS_TRADING".to_string();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--sync" => sync = true,
            "--all" => all = true,
            "--quoted" => quoted_only = true,
            "--no-live" => no_live = true,
            "--search" if i + 1 < args.len() => {
                i += 1;
                search = Some(args[i].clone());
            }
            "--id" if i + 1 < args.len() => {
                i += 1;
                id = Some(args[i].clone());
            }
            "--limit" if i + 1 < args.len() => {
                i += 1;
                limit = args[i].parse().unwrap_or(25).max(1);
            }
            "--file" if i + 1 < args.len() => {
                i += 1;
                file = args[i].clone();
            }
            "--status" if i + 1 < args.len() => {
                i += 1;
                status = args[i].clone();
            }
            _ => {}
        }
        i += 1;
    }

    let mut store = MarketStore::new(file);
    let loaded = store.load().unwrap_or(false);
    if sync || !loaded || (search.is_none() && id.is_none() && !all && !quoted_only) {
        let client = TinyClient::new(None, None, None).expect("http client");
        match store.sync(&client, &status, !no_live).await {
            Ok((synced, live)) => eprintln!("Synced {synced} market(s) ({live} live) -> {}", store.path.display()),
            Err(e) => {
                eprintln!("sync failed: {e}");
                std::process::exit(1);
            }
        }
    }

    if let Some(target) = id {
        match store.get(&target) {
            Some(rec) => println!("{}", serde_json::to_string_pretty(rec).unwrap()),
            None => {
                eprintln!("market not found: {target}");
                std::process::exit(1);
            }
        }
        return;
    }

    let lim = if all { None } else { Some(limit) };
    let rows = match search {
        Some(q) => store.search(&q, lim),
        None => store.list(quoted_only, lim),
    };
    if rows.is_empty() {
        println!("No matching markets found.");
        return;
    }
    println!("market_id | bid | ask | spread | tick | slug | title");
    for m in rows {
        println!(
            "{} | {} | {} | {} | {} | {} | {}",
            m.market_id,
            fmt_price(m.best_bid),
            fmt_price(m.best_ask),
            fmt_price(m.spread_ppm),
            fmt_price(m.tick_size),
            m.slug.as_deref().unwrap_or("-"),
            m.title.as_deref().unwrap_or("-"),
        );
    }
}
