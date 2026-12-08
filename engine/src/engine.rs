//! Job lifecycle: probe, plan, parallel segment workers, checkpointing, finalization.

use crate::disk;
use crate::iface::{self, NetIf};
use crate::net;
use crate::probe::{self, Probe};
use crate::store::{self, Download, Store};
use anyhow::{Context, Result, anyhow, bail, ensure};
use reqwest::header::{CONTENT_RANGE, HeaderMap, HeaderName, HeaderValue, IF_RANGE, RANGE, RETRY_AFTER};
use serde::Serialize;
use reqwest::{Client, StatusCode, Url};
use std::collections::HashMap;
use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};
use tokio::sync::broadcast;
use tokio::task::{JoinHandle, JoinSet};

#[derive(Debug, Clone)]
pub struct Config {
    /// Parallel connections per download.
    pub workers: usize,
    /// Bytes per piece: the unit of resume and of work sharing. A connection streams through many
    /// consecutive pieces in one request, so small pieces cost no extra requests.
    pub segment_size: u64,
    /// Files smaller than this are fetched with one connection.
    pub min_split: u64,
    /// Consecutive attempts without progress before a segment fails the job.
    pub max_retries: u32,
    /// Progress event and checkpoint interval.
    pub tick: Duration,
    /// Network paths as (label, local address to bind). `None` discovers adapters and follows the
    /// user's on/off choices; an empty list uses the OS default route only.
    pub paths: Option<Vec<(String, IpAddr)>>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            workers: 4,
            segment_size: 4 << 20,
            min_split: 1 << 20,
            max_retries: 5,
            tick: Duration::from_millis(500),
            paths: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Progress { id: i64, downloaded: u64, total: Option<u64>, speed_bps: u64, active: usize, paths: Vec<PathStat> },
    State { id: i64, status: String, error: Option<String> },
}

/// Per network path numbers for one download. `id` is empty for the OS default route.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PathStat {
    pub id: String,
    pub name: String,
    pub connections: usize,
    pub bytes: u64,
    pub speed_bps: u64,
}

/// How long a path that kept failing sits out before it is tried again.
/// First bench for a failing path; doubles each time it fails again, until it delivers data.
const PATH_COOLDOWN: Duration = Duration::from_secs(20);
const MAX_PATH_COOLDOWN: Duration = Duration::from_secs(300);
/// How often adapters are re-checked and idle paths refilled with workers.
const PATH_CHECK: Duration = Duration::from_secs(3);

const PENDING: u8 = 0;
const ACTIVE: u8 = 1;
const DONE: u8 = 2;
const FAILED: u8 = 3;
const STATE_NAMES: [&str; 4] = ["pending", "active", "done", "failed"];

/// Bytes buffered per worker before a write. Progress only counts bytes already written.
const WRITE_BUF: usize = 64 << 10;
/// A steal splits at least this far past the owner's written position: more than its buffer,
/// which never exceeds WRITE_BUF, can hold.
const STEAL_MARGIN: u64 = 2 * WRITE_BUF as u64;
/// Each half of a steal gets at least this much, or it is not worth a new request.
const MIN_STEAL: u64 = 128 << 10;
const NO_END: u64 = u64::MAX;

struct Seg {
    id: i64,
    start: u64,
    end: AtomicU64,
    done: AtomicU64,
    state: AtomicU8,
    claimed: AtomicBool,
    iface: Mutex<Option<String>>,
}

struct Job {
    url: String,
    tmp: PathBuf,
    size: Option<u64>,
    ranges: bool,
    validator: Option<String>,
    /// Cookie/Referer/User-Agent handed over by the browser; memory only, never stored.
    headers: HeaderMap,
    /// Pieces in file order, then pieces split off by steals. Only grows.
    segs: Mutex<Vec<Arc<Seg>>>,
    /// Per network path: live workers, limits and byte counts.
    paths: Mutex<HashMap<String, PathState>>,
}

struct PathState {
    name: String,
    live: usize,
    /// Max workers; lowered when the server rate-limits.
    cap: usize,
    failed_at: Option<Instant>,
    /// Benches in a row without delivering data (some networks cannot reach some servers at all).
    strikes: u32,
    bytes: u64,
}

impl PathState {
    fn benched(&self) -> bool {
        let cooldown = PATH_COOLDOWN.saturating_mul(1 << self.strikes.saturating_sub(1).min(4)).min(MAX_PATH_COOLDOWN);
        self.failed_at.is_some_and(|t| t.elapsed() < cooldown)
    }
}

#[derive(Clone)]
pub struct Engine(Arc<Inner>);

struct Inner {
    store: Store,
    client: Client,
    cfg: Config,
    events: broadcast::Sender<Event>,
    running: Mutex<HashMap<i64, JoinHandle<()>>>,
    headers: Mutex<HashMap<i64, HeaderMap>>,
    /// Live-adjustable limits (settings): connections per download, downloads at once.
    workers: AtomicUsize,
    max_active: AtomicUsize,
}

/// Extra details for `Engine::add_with`, typically from a browser.
#[derive(Debug, Clone, Default)]
pub struct AddOptions {
    /// Name the browser chose (from Content-Disposition, etc.); sanitized before use.
    pub filename: Option<String>,
    /// Request headers such as Cookie, Referer and User-Agent. Kept in memory only.
    pub headers: Vec<(String, String)>,
}

impl Engine {
    pub fn new(db: &Path, cfg: Config) -> Result<Engine> {
        let store = Store::open(db)?;
        store.park_interrupted()?;
        Ok(Engine(Arc::new(Inner {
            store,
            client: net::client(None)?,
            workers: AtomicUsize::new(cfg.workers),
            max_active: AtomicUsize::new(5),
            cfg,
            events: broadcast::channel(1024).0,
            running: Mutex::new(HashMap::new()),
            headers: Mutex::new(HashMap::new()),
        })))
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.0.events.subscribe()
    }

    pub fn store(&self) -> &Store {
        &self.0.store
    }

    /// Connections per download and downloads at once; applies to downloads started afterwards.
    pub fn set_limits(&self, workers: usize, max_active: usize) {
        self.0.workers.store(workers.clamp(1, 32), Relaxed);
        self.0.max_active.store(max_active.clamp(1, 20), Relaxed);
        self.pump();
    }

    pub fn limits(&self) -> (usize, usize) {
        (self.0.workers.load(Relaxed), self.0.max_active.load(Relaxed))
    }

    /// Start queued downloads while there are free slots, oldest first.
    fn pump(&self) {
        let free = self.0.max_active.load(Relaxed).saturating_sub(self.running().len());
        if free == 0 {
            return;
        }
        let Ok(all) = self.0.store.list() else { return };
        let queued = all.iter().rev().filter(|d| d.status == store::QUEUED && !self.is_running(d.id));
        for d in queued.take(free) {
            let _ = self.start(d.id);
        }
    }

    /// Adapters with the user's on/off choices applied.
    pub fn interfaces(&self) -> Result<Vec<NetIf>> {
        let prefs = self.0.store.interface_prefs()?;
        let mut all = iface::discover();
        for i in &mut all {
            if let Some(&on) = prefs.get(&i.id) {
                i.enabled = on;
            }
        }
        Ok(all)
    }

    /// Turn an adapter on or off for downloads, by id or display name.
    pub fn set_interface_enabled(&self, id_or_name: &str, on: bool) -> Result<NetIf> {
        let mut i = self
            .interfaces()?
            .into_iter()
            .find(|i| i.id == id_or_name || i.name.eq_ignore_ascii_case(id_or_name))
            .with_context(|| format!("no network interface named '{id_or_name}'"))?;
        self.0.store.set_interface_enabled(&i.id, on)?;
        i.enabled = on;
        Ok(i)
    }

    /// Paths to download over right now: (id, display name, address to bind, or None for the
    /// OS default route). One enabled adapter that already holds the default route needs no binding.
    fn paths(&self) -> Result<Vec<(String, String, Option<IpAddr>)>> {
        if let Some(fixed) = &self.0.cfg.paths {
            if fixed.is_empty() {
                return Ok(vec![(String::new(), "default route".into(), None)]);
            }
            return Ok(fixed.iter().map(|(id, ip)| (id.clone(), id.clone(), Some(*ip))).collect());
        }
        let all = self.interfaces()?;
        let on: Vec<&NetIf> = all.iter().filter(|i| i.enabled && i.usable()).collect();
        match on.as_slice() {
            [] => {
                ensure!(!all.iter().any(NetIf::usable), "every connected network interface is disabled for downloads");
                Ok(vec![(String::new(), "default route".into(), None)])
            }
            [one] if one.default_route => Ok(vec![(one.id.clone(), one.name.clone(), None)]),
            many => Ok(many.iter().map(|i| (i.id.clone(), i.name.clone(), i.ip)).collect()),
        }
    }

    pub fn is_running(&self, id: i64) -> bool {
        self.running().contains_key(&id)
    }

    fn running(&self) -> std::sync::MutexGuard<'_, HashMap<i64, JoinHandle<()>>> {
        self.0.running.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn emit_state(&self, id: i64, status: &str, error: Option<&str>) {
        let _ = self.0.events.send(Event::State { id, status: status.into(), error: error.map(Into::into) });
    }

    fn set_state(&self, id: i64, status: &str, error: Option<&str>) -> Result<()> {
        self.0.store.set_status(id, status, error)?;
        self.emit_state(id, status, error);
        Ok(())
    }

    /// Inspect `url`, create the job, and start it (or queue it when enough are running).
    pub async fn add(&self, url: &str, dest_dir: &Path) -> Result<i64> {
        self.add_with(url, dest_dir, AddOptions::default()).await
    }

    pub async fn add_with(&self, url: &str, dest_dir: &Path, opts: AddOptions) -> Result<i64> {
        net::check_url(&Url::parse(url).context("invalid URL")?)?;
        let mut headers = HeaderMap::new();
        for (k, v) in &opts.headers {
            headers.insert(HeaderName::try_from(k.as_str())?, HeaderValue::try_from(v.as_str())?);
        }
        // Clicking the same link again resumes the existing download (with fresh cookies).
        let existing = self.0.store.list()?.into_iter().find(|d| {
            d.url == url && [store::QUEUED, store::DOWNLOADING, store::PAUSED, store::FAILED].contains(&d.status.as_str())
        });
        if let Some(d) = existing {
            self.0.headers.lock().unwrap_or_else(|e| e.into_inner()).insert(d.id, headers);
            if !self.is_running(d.id) {
                self.start(d.id)?;
            }
            return Ok(d.id);
        }
        let mut p = probe::probe(&self.0.client, url, &headers).await?;
        if let Some(name) = opts.filename.as_deref().filter(|n| !n.trim().is_empty()) {
            p.filename = probe::sanitize(name);
        }
        std::fs::create_dir_all(dest_dir)?;
        let dest_dir = std::path::absolute(dest_dir)?;
        let d = Download {
            id: 0,
            url: url.into(),
            dest_dir: dest_dir.to_string_lossy().into(),
            filename: p.filename.clone(),
            size: p.size,
            etag: p.etag.clone(),
            last_modified: p.last_modified.clone(),
            ranges: p.ranges,
            status: store::QUEUED.into(),
            error: None,
            final_path: None,
            downloaded: 0,
        };
        let id = self.0.store.insert(&d, &self.plan(p.size, p.ranges))?;
        self.0.headers.lock().unwrap_or_else(|e| e.into_inner()).insert(id, headers);
        self.start(id)?;
        Ok(id)
    }

    fn plan(&self, size: Option<u64>, ranges: bool) -> Vec<(u64, Option<u64>)> {
        let c = &self.0.cfg;
        match size {
            None => vec![(0, None)],
            Some(0) => vec![],
            Some(n) if !ranges || n < c.min_split => vec![(0, Some(n - 1))],
            Some(n) => probe::plan(n, n.div_ceil(c.segment_size).max(self.0.workers.load(Relaxed) as u64))
                .into_iter()
                .map(|(a, b)| (a, Some(b)))
                .collect(),
        }
    }

    /// Start or resume a job. Also used to retry failed jobs.
    pub fn start(&self, id: i64) -> Result<()> {
        let mut running = self.running();
        if running.contains_key(&id) {
            return Ok(());
        }
        let d = self.0.store.get(id)?;
        if d.status == store::COMPLETED || d.status == store::CANCELLED {
            bail!("download {id} is {}", d.status);
        }
        if running.len() >= self.0.max_active.load(Relaxed) {
            if d.status != store::QUEUED {
                self.set_state(id, store::QUEUED, None)?;
            }
            return Ok(());
        }
        // Just added: the probe from `add` is seconds old, so skip a second round trip.
        let fresh = d.status == store::QUEUED;
        self.set_state(id, store::DOWNLOADING, None)?;
        let me = self.clone();
        running.insert(
            id,
            tokio::spawn(async move {
                let res = me.download(id, fresh).await;
                // Whoever removes the job from `running` owns its final status.
                if me.running().remove(&id).is_none() {
                    return;
                }
                let res = match res {
                    Ok(()) => me.finalize(id).await,
                    Err(e) => Err(e),
                };
                match res {
                    Ok(path) => {
                        let _ = me.0.store.complete(id, &path);
                        me.emit_state(id, store::COMPLETED, None);
                    }
                    Err(e) => {
                        let _ = me.set_state(id, store::FAILED, Some(&format!("{e:#}")));
                    }
                }
                me.pump();
            }),
        );
        Ok(())
    }

    /// Stop workers and keep the partial file for `start`.
    pub async fn pause(&self, id: i64) -> Result<()> {
        self.stop(id).await;
        let d = self.0.store.get(id)?;
        if d.status == store::DOWNLOADING || d.status == store::QUEUED {
            self.set_state(id, store::PAUSED, None)?;
        }
        Ok(())
    }

    /// Stop workers and delete the partial file.
    pub async fn cancel(&self, id: i64) -> Result<()> {
        self.stop(id).await;
        let d = self.0.store.get(id)?;
        if d.status != store::COMPLETED {
            let _ = std::fs::remove_file(temp_path(&d));
            self.set_state(id, store::CANCELLED, None)?;
        }
        Ok(())
    }

    // ponytail: aborting loses at most one tick of checkpointed progress, never correctness:
    // stored progress only ever counts bytes already written.
    async fn stop(&self, id: i64) {
        let handle = self.running().remove(&id);
        if let Some(h) = handle {
            h.abort();
            let _ = h.await;
            self.pump();
        }
    }

    /// Forget a download. Partial data is always deleted; the finished file only if asked.
    pub async fn remove(&self, id: i64, delete_file: bool) -> Result<()> {
        self.stop(id).await;
        let d = self.0.store.get(id)?;
        let _ = std::fs::remove_file(temp_path(&d));
        if delete_file && let Some(f) = &d.final_path {
            let _ = std::fs::remove_file(f);
        }
        self.0.headers.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
        self.0.store.delete(id)
    }

    async fn download(&self, id: i64, fresh: bool) -> Result<()> {
        let store = &self.0.store;
        let d = store.get(id)?;
        let p = if fresh {
            let (size, etag, last_modified) = (d.size, d.etag.clone(), d.last_modified.clone());
            Probe { size, ranges: d.ranges, etag, last_modified, filename: d.filename.clone() }
        } else {
            probe::probe(&self.0.client, &d.url, &self.headers(id)).await?
        };
        let tmp = temp_path(&d);
        let progressed = store.segments(id)?.iter().any(|s| s.done > 0);
        let changed = (p.size, &p.etag, &p.last_modified, p.ranges) != (d.size, &d.etag, &d.last_modified, d.ranges);
        let restart = changed || (progressed && (!p.ranges || !tmp.exists()));
        if restart {
            store.replan(id, p.size, p.etag.as_deref(), p.last_modified.as_deref(), p.ranges, &self.plan(p.size, p.ranges))?;
        }

        if let Some(n) = p.size {
            let have = if restart { 0 } else { store.segments(id)?.iter().map(|s| s.done).sum() };
            let dir = Path::new(&d.dest_dir);
            if let Some(free) = disk::free_space(dir) {
                ensure!(
                    free >= n - have.min(n),
                    "not enough disk space in {}: needs {} more, {} free",
                    dir.display(),
                    disk::gib(n - have.min(n)),
                    disk::gib(free)
                );
            }
        }
        let new = restart || !tmp.exists();
        let file = std::fs::OpenOptions::new().create(true).write(true).truncate(restart).open(&tmp)?;
        if new {
            // Without this NTFS reserves the whole size and zero-fills up to every far write.
            disk::set_sparse(&file)?;
        }
        if let Some(n) = p.size
            && file.metadata()?.len() != n
        {
            file.set_len(n)?;
        }
        drop(file);

        let mut base = 0;
        let mut segs = Vec::new();
        for s in store.segments(id)? {
            let complete = s.status == STATE_NAMES[DONE as usize] || s.end.is_some_and(|e| s.done > e - s.start);
            if complete {
                base += s.done;
                continue;
            }
            segs.push(Seg::new(s.id, s.start, s.end, s.done, false));
        }
        let job = Arc::new(Job {
            url: d.url,
            tmp,
            size: p.size,
            ranges: p.ranges,
            validator: Probe::validator(p.etag.as_deref(), p.last_modified.as_deref()),
            headers: self.headers(id),
            paths: Mutex::new(HashMap::new()),
            segs: Mutex::new(segs),
        });

        let mut saved: HashMap<i64, (u64, u8)> = job.segs().iter().map(|s| (s.id, (s.done.load(Relaxed), PENDING))).collect();
        let mut ticker = JoinSet::new();
        {
            let (me, job) = (self.clone(), job.clone());
            let mut saved = saved.clone();
            ticker.spawn(async move {
                let (mut last, mut at, mut speed) = (base + job.done(), Instant::now(), 0.0);
                let mut path_speed: HashMap<String, (u64, f64)> = HashMap::new();
                let ema = |old: f64, new: f64| if old == 0.0 { new } else { 0.7 * old + 0.3 * new };
                loop {
                    tokio::time::sleep(me.0.cfg.tick).await;
                    let _ = me.checkpoint(&job, &mut saved);
                    let now = base + job.done();
                    let secs = at.elapsed().as_secs_f64();
                    speed = ema(speed, now.saturating_sub(last) as f64 / secs);
                    (last, at) = (now, Instant::now());
                    let mut paths: Vec<PathStat> = job
                        .paths()
                        .iter()
                        .map(|(pid, p)| {
                            let (prev, sp) = path_speed.entry(pid.clone()).or_insert((p.bytes, 0.0));
                            *sp = ema(*sp, p.bytes.saturating_sub(*prev) as f64 / secs);
                            *prev = p.bytes;
                            PathStat { id: pid.clone(), name: p.name.clone(), connections: p.live, bytes: p.bytes, speed_bps: *sp as u64 }
                        })
                        .collect();
                    paths.sort_by(|a, b| a.name.cmp(&b.name));
                    let active = paths.iter().map(|p| p.connections).sum();
                    let _ = me.0.events.send(Event::Progress { id, downloaded: now, total: job.size, speed_bps: speed as u64, active, paths });
                }
            });
        }

        // Every PATH_CHECK, re-read the adapters and top each path up to its worker count. Paths
        // that failed sit out a cooldown; workers that leave (rate limits, dead links) hand their
        // piece back, and someone on another path picks it up.
        let cfg = &self.0.cfg;
        // Binding to an adapter only makes sense toward the internet: a NIC address cannot reach
        // loopback, and LAN hosts are usually reachable through one adapter only.
        let local_dest = cfg.paths.is_none() && Url::parse(&job.url).ok().is_some_and(|u| net::is_local(&u));
        let mut clients: HashMap<String, (Option<IpAddr>, Client)> = HashMap::new();
        let mut workers = JoinSet::new();
        let mut check = tokio::time::interval(PATH_CHECK);
        let mut stalled_since: Option<Instant> = None;
        let res: Result<()> = 'run: loop {
            tokio::select! {
                _ = check.tick() => {
                    if job.unclaimed() == 0 {
                        if workers.is_empty() {
                            break 'run Ok(());
                        }
                        continue;
                    }
                    let paths = if local_dest { Ok(vec![(String::new(), "default route".into(), None)]) } else { self.paths() };
                    let paths = match paths {
                        Ok(p) => p,
                        Err(e) if workers.is_empty() => break 'run Err(e),
                        Err(_) => continue,
                    };
                    // Share connections among the paths that work right now, so a path that
                    // cannot reach this server does not leave the others with half the workers.
                    let workers_cfg = self.0.workers.load(Relaxed);
                    let working = paths.iter().filter(|(pid, ..)| !job.benched(pid)).count();
                    let per = if working <= 1 { workers_cfg } else { workers_cfg.div_ceil(working).max(2) };
                    for (pid, name, ip) in paths {
                        let n = job.room(&pid, &name, per);
                        if n == 0 {
                            continue;
                        }
                        let client = match clients.get(&pid) {
                            Some((cip, c)) if *cip == ip => c.clone(),
                            _ => {
                                let c = match ip {
                                    None => self.0.client.clone(),
                                    Some(_) => match net::client(ip) {
                                        Ok(c) => c,
                                        Err(e) => break 'run Err(e),
                                    },
                                };
                                clients.insert(pid.clone(), (ip, c.clone()));
                                c
                            }
                        };
                        for _ in 0..n {
                            workers.spawn(worker(self.clone(), job.clone(), client.clone(), pid.clone(), cfg.max_retries));
                        }
                    }
                    if workers.is_empty() {
                        if stalled_since.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(60) {
                            break 'run Err(anyhow!("no working network path for 60 seconds"));
                        }
                    } else {
                        stalled_since = None;
                    }
                }
                Some(r) = workers.join_next() => {
                    if let Err(e) = r.map_err(|e| anyhow!(e)).and_then(|r| r) {
                        break 'run Err(e);
                    }
                    if workers.is_empty() {
                        check.reset_immediately();
                    }
                }
            }
        };
        // Wait for both to stop so the final checkpoint can't be overwritten by a stale one.
        workers.shutdown().await;
        ticker.shutdown().await;
        saved.clear(); // force a full final write
        self.checkpoint(&job, &mut saved)?;
        res?;
        ensure!(job.segs().iter().all(|s| s.state.load(Relaxed) == DONE), "download ended with unfinished segments");
        Ok(())
    }

    fn headers(&self, id: i64) -> HeaderMap {
        self.0.headers.lock().unwrap_or_else(|e| e.into_inner()).get(&id).cloned().unwrap_or_default()
    }

    /// Write segments whose progress or state changed since the last checkpoint.
    fn checkpoint(&self, job: &Job, saved: &mut HashMap<i64, (u64, u8)>) -> Result<()> {
        let mut rows = Vec::new();
        for s in job.segs().iter() {
            let now = (s.done.load(Relaxed), s.state.load(Relaxed));
            if saved.insert(s.id, now) != Some(now) {
                let iface = s.iface.lock().unwrap_or_else(|e| e.into_inner()).clone();
                rows.push((s.id, now.0, STATE_NAMES[now.1 as usize], iface));
            }
        }
        if !rows.is_empty() {
            self.0.store.checkpoint(&rows)?;
        }
        Ok(())
    }

    async fn finalize(&self, id: i64) -> Result<String> {
        let d = self.0.store.get(id)?;
        let tmp = temp_path(&d);
        if let Some(n) = d.size {
            ensure!(d.downloaded == n, "expected {n} bytes, have {}", d.downloaded);
        }
        let f = std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(&tmp)?;
        f.set_len(d.downloaded)?;
        f.sync_all()?;
        drop(f);
        let dest = unique_path(Path::new(&d.dest_dir), &d.filename);
        std::fs::rename(&tmp, &dest).with_context(|| format!("moving download to {}", dest.display()))?;
        Ok(dest.to_string_lossy().into())
    }
}

impl Seg {
    fn new(id: i64, start: u64, end: Option<u64>, done: u64, claimed: bool) -> Arc<Seg> {
        Arc::new(Seg {
            id,
            start,
            end: AtomicU64::new(end.unwrap_or(NO_END)),
            done: AtomicU64::new(done),
            state: AtomicU8::new(PENDING),
            claimed: AtomicBool::new(claimed),
            iface: Mutex::new(None),
        })
    }

    /// Inclusive end; `None` when the size is unknown. Shrinks when another worker steals the tail.
    fn end(&self) -> Option<u64> {
        Some(self.end.load(Relaxed)).filter(|&e| e != NO_END)
    }

    /// Bytes still to fetch beyond `extra` already-buffered bytes (u64::MAX when unbounded).
    fn left(&self, extra: u64) -> u64 {
        self.end().map_or(u64::MAX, |e| (e + 1).saturating_sub(self.start + self.done.load(Relaxed) + extra))
    }
}

impl Job {
    fn segs(&self) -> std::sync::MutexGuard<'_, Vec<Arc<Seg>>> {
        self.segs.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn seg(&self, i: usize) -> Arc<Seg> {
        self.segs()[i].clone()
    }

    fn done(&self) -> u64 {
        self.segs().iter().map(|s| s.done.load(Relaxed)).sum()
    }

    fn unclaimed(&self) -> usize {
        self.segs().iter().filter(|s| !s.claimed.load(Relaxed)).count()
    }

    /// Take the start of the largest unclaimed stretch, or its middle when another stream is
    /// already running into it, so connections split the remaining work evenly.
    fn claim_new(&self) -> Option<usize> {
        let segs = self.segs();
        let free = |i: usize| !segs[i].claimed.load(Relaxed);
        let adjacent = |a: usize, b: usize| segs[a].end().is_some_and(|e| e + 1 == segs[b].start);
        let mut best: Option<(usize, usize)> = None;
        let mut i = 0;
        while i < segs.len() {
            if !free(i) {
                i += 1;
                continue;
            }
            let start = i;
            while i + 1 < segs.len() && free(i + 1) && adjacent(i, i + 1) {
                i += 1;
            }
            let len = i - start + 1;
            if best.is_none_or(|(_, l)| len > l) {
                best = Some((start, len));
            }
            i += 1;
        }
        let (start, len) = best?;
        let fed = start > 0 && adjacent(start - 1, start) && segs[start - 1].state.load(Relaxed) == ACTIVE;
        let pick = if fed { start + len / 2 } else { start };
        segs[pick].claimed.store(true, Relaxed);
        Some(pick)
    }

    /// Continue the current stream into the next piece if nobody has it and it has no partial data.
    fn claim_next(&self, i: usize) -> Option<usize> {
        let segs = self.segs();
        let n = i + 1;
        let ok = n < segs.len()
            && !segs[n].claimed.load(Relaxed)
            && segs[i].end().is_some_and(|e| e + 1 == segs[n].start)
            && segs[n].done.load(Relaxed) == 0;
        ok.then(|| {
            segs[n].claimed.store(true, Relaxed);
            n
        })
    }

    /// Nothing left to claim: split the active piece with the most bytes left and take its back
    /// half. The owner stops at the new end; the split point stays STEAL_MARGIN past everything the
    /// owner may hold in its buffer, so the two never write the same bytes.
    fn steal(&self, store: &Store) -> Option<usize> {
        if !self.ranges {
            return None;
        }
        let mut segs = self.segs();
        let (victim, split, end) = segs
            .iter()
            .enumerate()
            .filter(|(_, s)| s.state.load(Relaxed) == ACTIVE)
            .filter_map(|(i, s)| {
                let end = s.end()?;
                let pos = s.start + s.done.load(Relaxed) + STEAL_MARGIN;
                (end >= pos + 2 * MIN_STEAL).then(|| (i, pos + (end - pos) / 2, end))
            })
            .max_by_key(|&(_, split, end)| end - split)?;
        let id = store.split_segment(segs[victim].id, split).ok()?;
        segs[victim].end.store(split - 1, Relaxed);
        segs.push(Seg::new(id, split, Some(end), 0, true));
        Some(segs.len() - 1)
    }

    fn paths(&self) -> std::sync::MutexGuard<'_, HashMap<String, PathState>> {
        self.paths.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn benched(&self, pid: &str) -> bool {
        self.paths().get(pid).is_some_and(PathState::benched)
    }

    /// Register `pid` and reserve room for new workers on it, up to `want` (0 while benched).
    fn room(&self, pid: &str, name: &str, want: usize) -> usize {
        let unclaimed = self.unclaimed();
        let mut m = self.paths();
        let p = m.entry(pid.to_owned()).or_insert_with(|| PathState {
            name: name.to_owned(),
            live: 0,
            cap: usize::MAX,
            failed_at: None,
            strikes: 0,
            bytes: 0,
        });
        if p.benched() {
            return 0;
        }
        let n = want.min(p.cap).saturating_sub(p.live).min(unclaimed);
        p.live += n;
        n
    }

    /// The server rate-limited us: lower this path's worker count and let this worker go,
    /// unless it is the last one standing.
    fn shed(&self, pid: &str) -> bool {
        let mut m = self.paths();
        if m.values().map(|p| p.live).sum::<usize>() <= 1 {
            return false;
        }
        let p = m.get_mut(pid).expect("registered path");
        p.cap = p.live.saturating_sub(1).max(1);
        true
    }

    /// This path keeps failing: bench it for a cooldown if another path is available. That path
    /// may have no workers left (they finished everything else); the supervisor starts new ones.
    fn abandon(&self, pid: &str) -> bool {
        let mut m = self.paths();
        if !m.iter().any(|(id, p)| id != pid && !p.benched()) {
            return false;
        }
        let p = m.get_mut(pid).expect("registered path");
        if !p.benched() {
            // Several workers of one path give up together; that is one strike, not several.
            p.strikes += 1;
        }
        p.failed_at = Some(Instant::now());
        true
    }

    fn release(&self, i: usize) {
        let s = self.seg(i);
        s.state.store(PENDING, Relaxed);
        s.claimed.store(false, Relaxed);
    }

    fn activate(&self, i: usize, pid: &str) {
        let s = self.seg(i);
        s.state.store(ACTIVE, Relaxed);
        *s.iface.lock().unwrap_or_else(|e| e.into_inner()) = (!pid.is_empty()).then(|| pid.to_owned());
    }
}

fn temp_path(d: &Download) -> PathBuf {
    Path::new(&d.dest_dir).join(format!("{}.{}.hlpart", d.filename, d.id))
}

// ponytail: check-then-rename has a tiny race with another program creating the same name.
fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    };
    std::iter::once(dir.join(name))
        .chain((1..).map(|n| dir.join(format!("{stem} ({n}){ext}"))))
        .find(|p| !p.exists())
        .expect("unbounded iterator")
}

enum SegErr {
    Retry(Option<Duration>, anyhow::Error),
    /// 429/503: the server wants fewer connections.
    Throttled(Option<Duration>, anyhow::Error),
    Fatal(anyhow::Error),
}

fn fatal(e: impl Into<anyhow::Error>) -> SegErr {
    SegErr::Fatal(e.into())
}

fn net_err(e: reqwest::Error) -> SegErr {
    if e.is_builder() || e.is_redirect() { SegErr::Fatal(e.into()) } else { SegErr::Retry(None, e.into()) }
}

/// Claim (or steal) pieces and stream them until nothing is left.
async fn worker(me: Engine, job: Arc<Job>, client: Client, pid: String, max_retries: u32) -> Result<()> {
    let res = work(&me.0.store, &job, &client, &pid, max_retries).await;
    if let Some(p) = job.paths().get_mut(&pid) {
        p.live -= 1;
    }
    res
}

async fn work(store: &Store, job: &Job, client: &Client, pid: &str, max_retries: u32) -> Result<()> {
    while let Some(mut cur) = job.claim_new().or_else(|| job.steal(store)) {
        job.activate(cur, pid);
        let mut failures = 0;
        loop {
            let before = job.done();
            match fetch(job, client, &mut cur, pid).await {
                Ok(()) => break,
                Err(SegErr::Fatal(e)) => {
                    job.seg(cur).state.store(FAILED, Relaxed);
                    return Err(e);
                }
                Err(SegErr::Throttled(..)) if job.shed(pid) => {
                    job.release(cur); // the remaining connections finish the file
                    return Ok(());
                }
                Err(SegErr::Retry(after, e) | SegErr::Throttled(after, e)) => {
                    failures = if job.done() > before { 1 } else { failures + 1 };
                    if failures >= 2 && job.abandon(pid) {
                        job.release(cur); // failover: another path takes this piece
                        return Ok(());
                    }
                    if failures > max_retries {
                        job.seg(cur).state.store(FAILED, Relaxed);
                        return Err(e.context(format!("gave up after {max_retries} retries")));
                    }
                    tokio::time::sleep(after.unwrap_or_else(|| backoff(failures))).await;
                }
            }
        }
    }
    Ok(())
}

fn backoff(attempt: u32) -> Duration {
    let jitter = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().subsec_millis() % 500;
    Duration::from_millis((500u64 << attempt.min(6)).min(30_000) + jitter as u64)
}

/// Stream from piece `*cur` onward in one request, rolling into each following piece while it is
/// unclaimed. Long-lived streams matter: TCP needs seconds to reach full speed on far-away servers.
/// Returns Ok once `*cur` is done and the next piece belongs to someone else (or the file ended).
async fn fetch(job: &Job, client: &Client, cur: &mut usize, pid: &str) -> Result<(), SegErr> {
    let mut seg = job.seg(*cur);
    if !job.ranges {
        seg.done.store(0, Relaxed); // no ranges: every attempt restarts from byte 0
    }
    if seg.left(0) == 0 {
        seg.state.store(DONE, Relaxed); // its tail was stolen before we got going
        return Ok(());
    }
    let from = seg.start + seg.done.load(Relaxed);
    let mut req = client.get(&job.url).headers(job.headers.clone());
    if job.ranges {
        req = req.header(RANGE, format!("bytes={from}-"));
        if let Some(v) = &job.validator {
            req = req.header(IF_RANGE, v);
        }
    }
    let mut resp = req.send().await.map_err(net_err)?;
    let st = resp.status();
    if st == StatusCode::TOO_MANY_REQUESTS || st.is_server_error() {
        let after = probe::header(&resp, RETRY_AFTER)
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map(|s| Duration::from_secs(s.min(300)));
        let e = anyhow!("server answered HTTP {st}");
        return Err(match st {
            StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE => SegErr::Throttled(after, e),
            _ => SegErr::Retry(after, e),
        });
    }
    if job.ranges {
        if st == StatusCode::OK {
            return Err(fatal(anyhow!("server ignored the byte range or the file changed on the server; retry to restart it")));
        }
        if st != StatusCode::PARTIAL_CONTENT {
            return Err(fatal(anyhow!("server answered HTTP {st}")));
        }
        let size = job.size.expect("ranged jobs have a size");
        let cr = probe::header(&resp, CONTENT_RANGE).as_deref().and_then(probe::parse_content_range);
        if cr != Some((from, size - 1, Some(size))) {
            return Err(fatal(anyhow!("server returned the wrong byte range ({cr:?})")));
        }
    } else if st != StatusCode::OK {
        return Err(fatal(anyhow!("server answered HTTP {st}")));
    }

    let mut file = tokio::fs::OpenOptions::new().write(true).open(&job.tmp).await.map_err(fatal)?;
    file.seek(SeekFrom::Start(from)).await.map_err(fatal)?;
    let mut buf = Vec::with_capacity(WRITE_BUF);
    loop {
        let chunk = match resp.chunk().await {
            Ok(Some(c)) => c,
            Ok(None) => break,
            Err(e) => {
                write(&mut file, &mut buf, job, &seg, pid).await?; // keep what arrived
                return Err(net_err(e));
            }
        };
        let mut data = &chunk[..];
        while !data.is_empty() {
            let left = seg.left(buf.len() as u64);
            let room = (WRITE_BUF - buf.len()) as u64; // the buffer never exceeds WRITE_BUF
            let take = (data.len() as u64).min(left).min(room) as usize;
            buf.extend_from_slice(&data[..take]);
            data = &data[take..];
            if buf.len() >= WRITE_BUF || take as u64 == left {
                write(&mut file, &mut buf, job, &seg, pid).await?;
            }
            if take as u64 == left {
                seg.state.store(DONE, Relaxed);
                match job.claim_next(*cur) {
                    Some(next) => {
                        *cur = next;
                        job.activate(next, pid);
                        seg = job.seg(next);
                    }
                    None => return Ok(()), // dropping the response closes this stream
                }
            }
        }
    }
    write(&mut file, &mut buf, job, &seg, pid).await?;
    match seg.end() {
        None => {
            seg.state.store(DONE, Relaxed); // unknown size: end of stream is end of file
            Ok(())
        }
        Some(_) => Err(SegErr::Retry(None, anyhow!("connection closed early at byte {}", seg.start + seg.done.load(Relaxed)))),
    }
}

async fn write(file: &mut tokio::fs::File, buf: &mut Vec<u8>, job: &Job, seg: &Seg, pid: &str) -> Result<(), SegErr> {
    if buf.is_empty() {
        return Ok(());
    }
    file.write_all(buf).await.map_err(fatal)?;
    file.flush().await.map_err(fatal)?;
    seg.done.fetch_add(buf.len() as u64, Relaxed);
    if let Some(p) = job.paths().get_mut(pid) {
        p.bytes += buf.len() as u64;
        p.strikes = 0;
    }
    buf.clear();
    Ok(())
}
