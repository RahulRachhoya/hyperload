//! End-to-end tests against a local HTTP server that misbehaves on demand.

use hyperload_engine::{Config, Engine, Event, store};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const SIZE: u64 = 3 * 1024 * 1024 + 123;
const BIG_SIZE: u64 = 512 * 1024 * 1024;

fn data(version: u64, len: u64) -> Vec<u8> {
    (0..len).map(|i| ((i * 7 + i / 251 + version * 13) % 256) as u8).collect()
}

#[derive(Default)]
struct Server {
    version: AtomicU64,
    flaky_left: AtomicUsize,
    cut_left: AtomicUsize,
    inflight: AtomicUsize,
    by_peer: Mutex<HashMap<IpAddr, u64>>,
    /// Per peer: connections open now, and the most at once.
    conns: Mutex<HashMap<IpAddr, (usize, usize)>>,
}

/// Counts a connection as open for as long as it lives.
struct Open(Arc<Server>, IpAddr);
impl Open {
    fn new(s: &Arc<Server>, peer: IpAddr) -> Self {
        let mut m = s.conns.lock().unwrap();
        let e = m.entry(peer).or_default();
        e.0 += 1;
        e.1 = e.1.max(e.0);
        Open(s.clone(), peer)
    }
}
impl Drop for Open {
    fn drop(&mut self) {
        self.0.conns.lock().unwrap().get_mut(&self.1).unwrap().0 -= 1;
    }
}

const PATH_B: IpAddr = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2));
/// `/kill2` cuts every connection from PATH_B once it has received this much.
const KILL_AFTER: u64 = 400_000;

async fn serve() -> (String, Arc<Server>) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let s = Arc::new(Server { flaky_left: 3.into(), cut_left: 4.into(), ..Default::default() });
    let s2 = s.clone();
    tokio::spawn(async move {
        loop {
            let (c, peer) = l.accept().await.unwrap();
            tokio::spawn(handle(c, peer.ip(), s2.clone()));
        }
    });
    (base, s)
}

async fn handle(mut c: TcpStream, peer: IpAddr, s: Arc<Server>) {
    let mut req = Vec::new();
    let mut b = [0u8; 1024];
    while !req.windows(4).any(|w| w == b"\r\n\r\n") {
        match c.read(&mut b).await {
            Ok(0) | Err(_) => return,
            Ok(n) => req.extend_from_slice(&b[..n]),
        }
    }
    let req = String::from_utf8_lossy(&req).to_lowercase();
    let path = req.split_whitespace().nth(1).unwrap_or("/").to_owned();
    let hdr = |name: &str| req.lines().find_map(|l| l.strip_prefix(&format!("{name}: ")).map(str::trim).map(str::to_owned));
    let range = hdr("range").and_then(|r| {
        let (a, b) = r.strip_prefix("bytes=")?.split_once('-')?;
        Some((a.parse::<u64>().ok()?, b.parse::<u64>().ok()))
    });
    let is_probe = range == Some((0, Some(0)));
    let v = s.version.load(SeqCst);
    let etag = format!("\"v{v}\"");
    static BIG: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    let size = if path.starts_with("/empty") { 0 } else if path.starts_with("/big") { BIG_SIZE } else { SIZE };
    let body = if size == BIG_SIZE { BIG.get_or_init(|| data(0, BIG_SIZE)).clone() } else { data(v, size) };
    // `slowb`: only path B is slow, so path A has to steal its work.
    let slow = if path.contains("slowb") { peer == PATH_B } else { path.contains("slow") };

    let send = |status: &str, headers: String, body: Vec<u8>, cut: bool| {
        (format!("HTTP/1.1 {status}\r\nConnection: close\r\n{headers}\r\n"), body, cut)
    };
    // `/deadb`: path B cannot reach this server at all (like a carrier that blocks it).
    if path.starts_with("/deadb") && peer == PATH_B && !is_probe {
        return;
    }
    let _open = Open::new(&s, peer);
    let killed = path.starts_with("/kill2") && peer == PATH_B;
    let sent = |s: &Server| *s.by_peer.lock().unwrap().get(&peer).unwrap_or(&0);
    if killed && sent(&s) > KILL_AFTER {
        return; // this path is "down": drop the connection without answering
    }
    let limited = path.starts_with("/limit") && !is_probe;
    if limited {
        s.inflight.fetch_add(1, SeqCst);
    }
    let (head, body, cut) = if limited && s.inflight.load(SeqCst) > 2 {
        send("429 Too Many Requests", "Retry-After: 0\r\nContent-Length: 0\r\n".into(), vec![], false)
    } else if path.starts_with("/flaky") && !is_probe && s.flaky_left.try_update(SeqCst, SeqCst, |n| n.checked_sub(1)).is_ok() {
        send("503 Service Unavailable", "Retry-After: 0\r\nContent-Length: 0\r\n".into(), vec![], false)
    } else if path.starts_with("/norange") || path.starts_with("/nolen") || range.is_none() {
        let len = if path.starts_with("/nolen") { String::new() } else { format!("Content-Length: {size}\r\n") };
        send("200 OK", format!("{len}ETag: {etag}\r\n"), body, false)
    } else if size == 0 {
        send("416 Range Not Satisfiable", "Content-Range: bytes */0\r\nContent-Length: 0\r\n".into(), vec![], false)
    } else if hdr("if-range").is_some_and(|ir| ir != etag) {
        send("200 OK", format!("Content-Length: {size}\r\nETag: {etag}\r\n"), body, false)
    } else {
        let (a, b) = range.unwrap();
        let b = b.unwrap_or(size - 1).min(size - 1);
        let reported = if path.starts_with("/badrange") && !is_probe { b + 1 } else { b };
        let cut = path.starts_with("/cut") && !is_probe && s.cut_left.try_update(SeqCst, SeqCst, |n| n.checked_sub(1)).is_ok();
        let headers = format!("Content-Range: bytes {a}-{reported}/{size}\r\nContent-Length: {}\r\nETag: {etag}\r\nAccept-Ranges: bytes\r\n", b - a + 1);
        send("206 Partial Content", headers, body[a as usize..=b as usize].to_vec(), cut)
    };

    if c.write_all(head.as_bytes()).await.is_err() {
        return;
    }
    let limit = if cut { body.len() / 2 } else { body.len() };
    for chunk in body[..limit].chunks(if slow { 16 * 1024 } else { 256 * 1024 }) {
        if c.write_all(chunk).await.is_err() {
            return;
        }
        *s.by_peer.lock().unwrap().entry(peer).or_default() += chunk.len() as u64;
        if killed && sent(&s) > KILL_AFTER {
            return;
        }
        if slow {
            let pause = if path.starts_with("/deadb") { 60 } else { 15 };
            tokio::time::sleep(Duration::from_millis(pause)).await;
        }
    }
    let _ = c.shutdown().await;
    if limited {
        s.inflight.fetch_sub(1, SeqCst);
    }
}

fn tmp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hyperload-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn engine(dir: &PathBuf) -> Engine {
    engine_with(dir, Some(vec![]))
}

fn engine_with(dir: &PathBuf, paths: Option<Vec<(String, IpAddr)>>) -> Engine {
    engine_cfg(dir, Config { paths, ..test_cfg() })
}

fn test_cfg() -> Config {
    Config { workers: 4, segment_size: 256 * 1024, min_split: 64 * 1024, tick: Duration::from_millis(50), ..Config::default() }
}

fn engine_cfg(dir: &PathBuf, cfg: Config) -> Engine {
    Engine::new(&dir.join("db.sqlite"), cfg).unwrap()
}

fn two_paths() -> Option<Vec<(String, IpAddr)>> {
    Some(vec![("A".into(), IpAddr::V4(Ipv4Addr::LOCALHOST)), ("B".into(), PATH_B)])
}

/// Wait for a terminal state; returns (status, error).
async fn finished(rx: &mut tokio::sync::broadcast::Receiver<Event>) -> (String, Option<String>) {
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            if let Ok(Event::State { status, error, .. }) = rx.recv().await
                && status != store::DOWNLOADING
            {
                return (status, error);
            }
        }
    })
    .await
    .expect("download did not finish")
}

async fn wait_progress(rx: &mut tokio::sync::broadcast::Receiver<Event>, at_least: u64) {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            match rx.recv().await {
                Ok(Event::Progress { downloaded, .. }) if downloaded >= at_least => return,
                Ok(Event::State { status, .. }) if status != store::DOWNLOADING => panic!("finished ({status}) before reaching {at_least} bytes"),
                _ => {}
            }
        }
    })
    .await
    .expect("no progress");
}

async fn get(name: &str, path: &str) -> (Engine, i64, (String, Option<String>), PathBuf) {
    let (base, _s) = serve().await;
    let dir = tmp_dir(name);
    let e = engine(&dir);
    let mut rx = e.subscribe();
    let id = e.add(&format!("{base}{path}"), &dir).await.unwrap();
    let r = finished(&mut rx).await;
    (e, id, r, dir)
}

fn saved(e: &Engine, id: i64) -> Vec<u8> {
    std::fs::read(e.store().get(id).unwrap().final_path.expect("final path")).unwrap()
}

#[tokio::test]
async fn parallel_ranges() {
    let (e, id, r, _) = get("parallel", "/file.bin").await;
    assert_eq!(r.0, store::COMPLETED, "{r:?}");
    assert_eq!(saved(&e, id), data(0, SIZE));
    let d = e.store().get(id).unwrap();
    assert!(d.ranges);
    assert!(e.store().segments(id).unwrap().len() > 4);
}

#[tokio::test]
async fn single_stream_when_ranges_ignored() {
    let (e, id, r, _) = get("norange", "/norange.bin").await;
    assert_eq!(r.0, store::COMPLETED, "{r:?}");
    assert!(!e.store().get(id).unwrap().ranges);
    assert_eq!(e.store().segments(id).unwrap().len(), 1);
    assert_eq!(saved(&e, id), data(0, SIZE));
}

#[tokio::test]
async fn unknown_length() {
    let (e, id, r, _) = get("nolen", "/nolen.bin").await;
    assert_eq!(r.0, store::COMPLETED, "{r:?}");
    assert_eq!(e.store().get(id).unwrap().size, None);
    assert_eq!(saved(&e, id), data(0, SIZE));
}

#[tokio::test]
async fn empty_file() {
    let (e, id, r, _) = get("empty", "/empty.bin").await;
    assert_eq!(r.0, store::COMPLETED, "{r:?}");
    assert!(saved(&e, id).is_empty());
}

#[tokio::test]
async fn retries_503_and_truncated_bodies() {
    let (e, id, r, _) = get("flaky", "/flaky.bin").await;
    assert_eq!(r.0, store::COMPLETED, "{r:?}");
    assert_eq!(saved(&e, id), data(0, SIZE));
    let (e, id, r, _) = get("cut", "/cut.bin").await;
    assert_eq!(r.0, store::COMPLETED, "{r:?}");
    assert_eq!(saved(&e, id), data(0, SIZE));
}

#[tokio::test]
async fn backs_off_to_what_the_server_allows() {
    let (e, id, r, _) = get("limit", "/limit.bin?slow").await;
    assert_eq!(r.0, store::COMPLETED, "{r:?}");
    assert_eq!(saved(&e, id), data(0, SIZE));
}

#[tokio::test]
async fn wrong_content_range_fails_safely() {
    let (_, _, r, _) = get("badrange", "/badrange.bin").await;
    assert_eq!(r.0, store::FAILED);
    assert!(r.1.unwrap().contains("wrong byte range"));
}

#[tokio::test]
async fn pause_resume_and_crash_recovery() {
    let (base, _s) = serve().await;
    let dir = tmp_dir("pause");
    let e = engine(&dir);
    let mut rx = e.subscribe();
    let id = e.add(&format!("{base}/file.bin?slow"), &dir).await.unwrap();
    wait_progress(&mut rx, SIZE / 4).await;
    e.pause(id).await.unwrap();
    let d = e.store().get(id).unwrap();
    assert_eq!(d.status, store::PAUSED);
    assert!(d.downloaded > 0 && d.downloaded < SIZE, "{}", d.downloaded);

    // Simulate a crash mid-download: the row says "downloading" and a fresh engine opens the DB.
    e.store().set_status(id, store::DOWNLOADING, None).unwrap();
    drop(e);
    let e = engine(&dir);
    assert_eq!(e.store().get(id).unwrap().status, store::PAUSED);
    let mut rx = e.subscribe();
    e.start(id).unwrap();
    let r = finished(&mut rx).await;
    assert_eq!(r.0, store::COMPLETED, "{r:?}");
    assert_eq!(saved(&e, id), data(0, SIZE));
}

#[tokio::test]
async fn changed_resource_restarts_instead_of_mixing_versions() {
    let (base, s) = serve().await;
    let dir = tmp_dir("changed");
    let e = engine(&dir);
    let mut rx = e.subscribe();
    let id = e.add(&format!("{base}/file.bin?slow"), &dir).await.unwrap();
    wait_progress(&mut rx, SIZE / 4).await;
    e.pause(id).await.unwrap();
    s.version.store(1, SeqCst);
    let mut rx = e.subscribe();
    e.start(id).unwrap();
    let r = finished(&mut rx).await;
    assert_eq!(r.0, store::COMPLETED, "{r:?}");
    assert_eq!(saved(&e, id), data(1, SIZE));
}

#[tokio::test]
async fn cancel_removes_partial_file() {
    let (base, _s) = serve().await;
    let dir = tmp_dir("cancel");
    let e = engine(&dir);
    let mut rx = e.subscribe();
    let id = e.add(&format!("{base}/file.bin?slow"), &dir).await.unwrap();
    wait_progress(&mut rx, 1).await;
    e.cancel(id).await.unwrap();
    assert_eq!(e.store().get(id).unwrap().status, store::CANCELLED);
    let leftovers: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().filter(|f| f.path().extension().is_some_and(|x| x == "hlpart")).collect();
    assert!(leftovers.is_empty());
    assert!(e.start(id).is_err());
}

#[tokio::test]
async fn never_overwrites_existing_file() {
    let (base, _s) = serve().await;
    let dir = tmp_dir("unique");
    std::fs::write(dir.join("file.bin"), b"keep me").unwrap();
    let e = engine(&dir);
    let mut rx = e.subscribe();
    let id = e.add(&format!("{base}/file.bin"), &dir).await.unwrap();
    assert_eq!(finished(&mut rx).await.0, store::COMPLETED);
    assert_eq!(std::fs::read(dir.join("file.bin")).unwrap(), b"keep me");
    assert!(e.store().get(id).unwrap().final_path.unwrap().ends_with("file (1).bin"));
}

#[tokio::test]
async fn blocks_metadata_endpoint() {
    let dir = tmp_dir("blocked");
    let err = engine(&dir).add("http://169.254.169.254/latest/meta-data", &dir).await.unwrap_err();
    assert!(err.to_string().contains("blocked"), "{err}");
}

/// `cargo test --release -- --ignored --nocapture` : engine throughput with no network in the way.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn local_throughput() {
    let (base, _s) = serve().await;
    for workers in [1, 4] {
        let dir = tmp_dir(&format!("speed{workers}"));
        let cfg = Config { workers, ..Config::default() };
        let e = Engine::new(&dir.join("db.sqlite"), cfg).unwrap();
        let mut rx = e.subscribe();
        let t = std::time::Instant::now();
        let id = e.add(&format!("{base}/big.bin"), &dir).await.unwrap();
        assert_eq!(finished(&mut rx).await.0, store::COMPLETED);
        let secs = t.elapsed().as_secs_f64();
        assert_eq!(std::fs::metadata(e.store().get(id).unwrap().final_path.unwrap()).unwrap().len(), BIG_SIZE);
        println!("{workers} worker(s): {:.0} MiB/s", BIG_SIZE as f64 / secs / 1048576.0);
    }
}

#[tokio::test]
async fn splits_work_across_two_paths() {
    let (base, s) = serve().await;
    let dir = tmp_dir("twopaths");
    let e = engine_with(&dir, two_paths());
    let mut rx = e.subscribe();
    let id = e.add(&format!("{base}/file.bin?slow"), &dir).await.unwrap();
    let mut seen = std::collections::HashSet::new();
    let r = tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            match rx.recv().await {
                Ok(Event::Progress { paths, .. }) => seen.extend(paths.into_iter().filter(|p| p.connections > 0).map(|p| p.name)),
                Ok(Event::State { status, error, .. }) if status != store::DOWNLOADING => return (status, error),
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(r.0, store::COMPLETED, "{r:?}");
    assert_eq!(saved(&e, id), data(0, SIZE));
    let by_peer = s.by_peer.lock().unwrap().clone();
    assert!(by_peer.len() == 2 && by_peer.values().all(|&b| b > 256 * 1024), "{by_peer:?}");
    assert_eq!(seen, ["A".to_string(), "B".to_string()].into());
    let segs = e.store().segments(id).unwrap();
    assert!(segs.iter().any(|g| g.interface.as_deref() == Some("A")) && segs.iter().any(|g| g.interface.as_deref() == Some("B")));
}

#[tokio::test]
async fn fails_over_when_a_path_dies() {
    let (base, s) = serve().await;
    let dir = tmp_dir("failover");
    let e = engine_with(&dir, two_paths());
    let mut rx = e.subscribe();
    let id = e.add(&format!("{base}/kill2.bin?slow"), &dir).await.unwrap();
    let r = finished(&mut rx).await;
    assert_eq!(r.0, store::COMPLETED, "{r:?}");
    assert_eq!(saved(&e, id), data(0, SIZE));
    let b = s.by_peer.lock().unwrap().get(&PATH_B).copied().unwrap_or(0);
    assert!(b > 0 && b < SIZE / 2, "path B carried {b} bytes");
}

#[tokio::test]
async fn fast_path_steals_from_slow_path() {
    let (base, s) = serve().await;
    let dir = tmp_dir("steal");
    // Two big pieces, one per path: without stealing, slow B would download half the file.
    let e = engine_cfg(&dir, Config { workers: 2, segment_size: 2 * 1024 * 1024, paths: two_paths(), ..test_cfg() });
    let mut rx = e.subscribe();
    let id = e.add(&format!("{base}/file.bin?slowb"), &dir).await.unwrap();
    let r = finished(&mut rx).await;
    assert_eq!(r.0, store::COMPLETED, "{r:?}");
    assert_eq!(saved(&e, id), data(0, SIZE));
    let segs = e.store().segments(id).unwrap();
    assert!(segs.len() > 2, "no steal happened: {} pieces", segs.len());
    // pieces still tile the file exactly
    let mut tiles: Vec<(u64, u64)> = segs.iter().map(|g| (g.start, g.end.unwrap())).collect();
    tiles.sort();
    assert_eq!(tiles[0].0, 0);
    assert_eq!(tiles.last().unwrap().1, SIZE - 1);
    assert!(tiles.windows(2).all(|w| w[1].0 == w[0].1 + 1), "{tiles:?}");
    assert!(segs.iter().all(|g| g.done == g.end.unwrap() - g.start + 1));
    // Bytes path B actually wrote; the server also pushed some it discarded after its piece shrank.
    let b: u64 = segs.iter().filter(|g| g.interface.as_deref() == Some("B")).map(|g| g.done).sum();
    assert!(b > 0 && b < SIZE / 3, "slow path B still wrote {b} of {SIZE} bytes");
    assert!(s.by_peer.lock().unwrap().contains_key(&PATH_B));
}

#[tokio::test]
async fn queues_beyond_the_active_limit() {
    let (base, _s) = serve().await;
    let dir = tmp_dir("queue");
    let e = engine(&dir);
    e.set_limits(4, 1);
    let mut rx = e.subscribe();
    let a = e.add(&format!("{base}/file.bin?slow"), &dir).await.unwrap();
    let b = e.add(&format!("{base}/norange.bin"), &dir).await.unwrap();
    assert_eq!(e.store().get(b).unwrap().status, store::QUEUED);
    let mut done = std::collections::HashSet::new();
    tokio::time::timeout(Duration::from_secs(60), async {
        while done.len() < 2 {
            if let Ok(Event::State { id, status, .. }) = rx.recv().await
                && status == store::COMPLETED
            {
                done.insert(id);
            }
        }
    })
    .await
    .expect("queued download never ran");
    assert_eq!(saved(&e, a), data(0, SIZE));
    assert_eq!(saved(&e, b), data(0, SIZE));
}

#[tokio::test]
async fn adding_the_same_link_again_reuses_the_download() {
    let (base, _s) = serve().await;
    let dir = tmp_dir("dup");
    let e = engine(&dir);
    let url = format!("{base}/file.bin?slow");
    let a = e.add(&url, &dir).await.unwrap();
    let b = e.add(&url, &dir).await.unwrap();
    assert_eq!(a, b);
    assert_eq!(e.store().list().unwrap().len(), 1);
    e.cancel(a).await.unwrap();
}

#[tokio::test]
async fn unreachable_path_hands_its_connections_to_the_working_one() {
    let (base, s) = serve().await;
    let dir = tmp_dir("deadb");
    let e = engine_with(&dir, two_paths());
    let mut rx = e.subscribe();
    let id = e.add(&format!("{base}/deadb.bin?slow"), &dir).await.unwrap();
    let r = finished(&mut rx).await;
    assert_eq!(r.0, store::COMPLETED, "{r:?}");
    assert_eq!(saved(&e, id), data(0, SIZE));
    let peak_a = s.conns.lock().unwrap().get(&IpAddr::V4(Ipv4Addr::LOCALHOST)).map_or(0, |c| c.1);
    assert!(peak_a >= 4, "working path only ever had {peak_a} connections");
}
