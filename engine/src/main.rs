use anyhow::{Context, Result, bail};
use hyperload_engine::{Config, Engine, Event, net, store};
use std::path::PathBuf;

const USAGE: &str = "usage:
  hyperload-cli get <url> [-o <dir>] [-c <connections>]
  hyperload-cli resume <id>
  hyperload-cli cancel <id>
  hyperload-cli list
  hyperload-cli interfaces [--test <url>]   list adapters; --test measures each one alone
  hyperload-cli enable|disable <name>       use an adapter for downloads or not

Ctrl+C pauses a running download. Database: %LOCALAPPDATA%\\app.hyperload.desktop\\hyperload.db (override with HYPERLOAD_DB).";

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
        Some(cmd @ ("enable" | "disable")) => {
            let name = args.get(1).context(USAGE)?;
            let i = engine.set_interface_enabled(name, cmd == "enable")?;
            println!("{} {cmd}d", i.name);
            Ok(())
        }
        Some("interfaces") => {
            let all = engine.interfaces()?;
            for i in &all {
                println!(
                    "{:<3} {:<28} {:<9} {:<26} {}{}{}",
                    if i.enabled { "on" } else { "off" },
                    i.name,
                    i.kind,
                    i.ip.map_or("-".into(), |ip| ip.to_string()),
                    if i.usable() { "connected" } else if i.up { "no gateway" } else { "down" },
                    if i.default_route { ", default route" } else { "" },
                    if i.physical { "" } else { ", virtual" },
                );
            }
            if let Some(url) = flag("--test") {
                net::check_url(&url.parse().context("invalid URL")?)?;
                for i in all.iter().filter(|i| i.usable()) {
                    print!("testing {:<28} ", i.name);
                    use std::io::Write;
                    let _ = std::io::stdout().flush();
                    match speed_test(&url, i.ip).await {
                        Ok(bps) => println!("{}/s", human(bps)),
                        Err(e) => println!("failed: {e:#}"),
                    }
                }
            }
            Ok(())
        }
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
                Ok(Event::Progress { id: i, downloaded, total, speed_bps, active, paths }) if i == id => {
                    let pct = total.filter(|&t| t > 0).map_or(String::new(), |t| format!(" {:5.1}%", downloaded as f64 * 100.0 / t as f64));
                    let per: Vec<String> = paths.iter().map(|p| format!("{} {}/s x{}", p.name, human(p.speed_bps), p.connections)).collect();
                    let per = if paths.len() > 1 { format!("  [{}]", per.join(" | ")) } else { String::new() };
                    print!("\r{}{pct}  {}/s  {active} conn{per}      ", human(downloaded), human(speed_bps));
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

/// Download from `url` for a few seconds through one local address and report the rate.
async fn speed_test(url: &str, ip: Option<std::net::IpAddr>) -> Result<u64> {
    let client = net::client(ip)?;
    let start = std::time::Instant::now();
    let mut resp = client.get(url).send().await?.error_for_status()?;
    let mut got = 0u64;
    let window = std::time::Duration::from_secs(8);
    while start.elapsed() < window {
        match tokio::time::timeout(window.saturating_sub(start.elapsed()), resp.chunk()).await {
            Ok(Ok(Some(c))) => got += c.len() as u64,
            Ok(Ok(None)) | Err(_) => break,
            Ok(Err(e)) => return Err(e.into()),
        }
    }
    Ok((got as f64 / start.elapsed().as_secs_f64()) as u64)
}

fn db_path() -> PathBuf {
    if let Some(p) = std::env::var_os("HYPERLOAD_DB") {
        return p.into();
    }
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| ".".into());
    base.join("app.hyperload.desktop").join("hyperload.db") // shared with the desktop app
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
