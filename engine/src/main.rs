use anyhow::{Context, Result, bail};
use hyperload_engine::{Config, Engine, Event, net, store};
use std::path::PathBuf;

const USAGE: &str = "usage:
  hyperload get <url> [-o <dir>] [-c <connections>]
  hyperload resume <id>
  hyperload cancel <id>
  hyperload list

Ctrl+C pauses a running download. Database: %LOCALAPPDATA%\\HyperLoad\\hyperload.db (override with HYPERLOAD_DB).";

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let mut cfg = Config::default();
    if let Some(c) = flag("-c") {
        cfg.workers = c.parse::<usize>().ok().filter(|&n| (1..=32).contains(&n)).context("-c must be 1-32")?;
    }
    let engine = Engine::new(&db_path(), cfg)?;
    let id_arg = || args.get(1).and_then(|s| s.parse::<i64>().ok()).context(USAGE);

    match args.first().map(String::as_str) {
        Some("get") => {
            let url = args.get(1).context(USAGE)?;
            let dir = flag("-o").map(PathBuf::from).unwrap_or(std::env::current_dir()?);
            let events = engine.subscribe();
            let id = engine.add(url, &dir).await?;
            let d = engine.store().get(id)?;
            println!(
                "#{id} {} ({}, {})",
                d.filename,
                d.size.map_or("unknown size".into(), human),
                if d.ranges { "parallel ranges" } else { "single stream: server does not support ranges" }
            );
            watch(&engine, id, events).await
        }
        Some("resume") => {
            let id = id_arg()?;
            let events = engine.subscribe();
            engine.start(id)?;
            watch(&engine, id, events).await
        }
        Some("cancel") => engine.cancel(id_arg()?).await,
        Some("list") => {
            for d in engine.store().list()? {
                let size = d.size.map_or("?".into(), human);
                println!("#{:<4} {:<11} {:>10} / {:<10} {}  {}", d.id, d.status, human(d.downloaded), size, d.filename, net::redact(&d.url));
                if let Some(e) = d.error {
                    println!("      {e}");
                }
            }
            Ok(())
        }
        _ => bail!(USAGE),
    }
}

async fn watch(engine: &Engine, id: i64, mut events: tokio::sync::broadcast::Receiver<Event>) -> Result<()> {
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                engine.pause(id).await?;
                println!("\npaused; continue with: hyperload resume {id}");
                return Ok(());
            }
            ev = events.recv() => match ev {
                Ok(Event::Progress { id: i, downloaded, total, speed_bps, active }) if i == id => {
                    let pct = total.filter(|&t| t > 0).map_or(String::new(), |t| format!(" {:5.1}%", downloaded as f64 * 100.0 / t as f64));
                    print!("\r{}{pct}  {}/s  {active} connections      ", human(downloaded), human(speed_bps));
                    use std::io::Write;
                    let _ = std::io::stdout().flush();
                }
                Ok(Event::State { id: i, status, error }) if i == id && status != store::DOWNLOADING => {
                    println!();
                    match status.as_str() {
                        store::COMPLETED => println!("saved to {}", engine.store().get(id)?.final_path.unwrap_or_default()),
                        _ => bail!("{status}: {}", error.unwrap_or_default()),
                    }
                    return Ok(());
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return Ok(()),
                _ => {}
            }
        }
    }
}

fn db_path() -> PathBuf {
    if let Some(p) = std::env::var_os("HYPERLOAD_DB") {
        return p.into();
    }
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| ".".into());
    base.join("HyperLoad").join("hyperload.db")
}

fn human(n: u64) -> String {
    let mut v = n as f64;
    for unit in ["B", "KiB", "MiB", "GiB"] {
        if v < 1024.0 {
            return format!("{v:.1} {unit}");
        }
        v /= 1024.0;
    }
    format!("{v:.1} TiB")
}
