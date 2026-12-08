//! Job lifecycle: probe, plan, parallel segment workers, checkpointing, finalization.

use crate::iface::{self, NetIf};
use crate::net;
use crate::probe::{self, Probe};
use crate::store::{self, Download, Store};
use anyhow::{Context, Result, anyhow, bail, ensure};
use reqwest::header::{CONTENT_RANGE, IF_RANGE, RANGE, RETRY_AFTER};
use reqwest::{Client, StatusCode, Url};
use std::collections::HashMap;
use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::net::IpAddr;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};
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

#[derive(Debug, Clone)]
pub enum Event {
    Progress { id: i64, downloaded: u64, total: Option<u64>, speed_bps: u64, active: usize, paths: Vec<PathStat> },
    State { id: i64, status: String, error: Option<String> },
}

/// Per network path numbers for one download. `id` is empty for the OS default route.
#[derive(Debug, Clone, PartialEq)]
pub struct PathStat {
    pub id: String,
    pub name: String,
    pub connections: usize,
    pub bytes: u64,
    pub speed_bps: u64,
}

/// How long a path that kept failing sits out before it is tried again.
const PATH_COOLDOWN: Duration = Duration::from_secs(20);
/// How often adapters are re-checked and idle paths refilled with workers.
const PATH_CHECK: Duration = Duration::from_secs(3);

const PENDING: u8 = 0;
const ACTIVE: u8 = 1;
const DONE: u8 = 2;
const FAILED: u8 = 3;
const STATE_NAMES: [&str; 4] = ["pending", "active", "done", "failed"];

/// Bytes buffered per worker before a write. Progress only counts bytes already written.
const WRITE_BUF: usize = 1 << 20;

struct Seg {
    id: i64,
    start: u64,
    end: Option<u64>,
    done: AtomicU64,
    state: AtomicU8,
    iface: Mutex<Option<String>>,
}

struct Job {
    url: String,
    tmp: PathBuf,
    size: Option<u64>,
    ranges: bool,
    validator: Option<String>,
    segs: Vec<Seg>,
    /// Which pieces a worker has taken (or finished).
    claimed: Mutex<Vec<bool>>,
    /// Per network path: live workers, limits and byte counts.
    paths: Mutex<HashMap<String, PathState>>,
}

struct PathState {
    name: String,
    live: usize,
    /// Max workers; lowered when the server rate-limits.
    cap: usize,
    failed_at: Option<Instant>,
    bytes: u64,
}

#[derive(Clone)]
pub struct Engine(Arc<Inner>);

struct Inner {
    store: Store,
    client: Client,
    cfg: Config,
    events: broadcast::Sender<Event>,
    running: Mutex<HashMap<i64, JoinHandle<()>>>,
}

impl Engine {
    pub fn new(db: &Path, cfg: Config) -> Result<Engine> {
        let store = Store::open(db)?;
        store.park_interrupted()?;
        Ok(Engine(Arc::new(Inner {
            store,
            client: net::client(None)?,
            cfg,
            events: broadcast::channel(1024).0,
            running: Mutex::new(HashMap::new()),
        })))
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.0.events.subscribe()
    }

    pub fn store(&self) -> &Store {
        &self.0.store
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

    /// Inspect `url`, create the job, and start it.
    pub async fn add(&self, url: &str, dest_dir: &Path) -> Result<i64> {
        net::check_url(&Url::parse(url).context("invalid URL")?)?;
        let p = probe::probe(&self.0.client, url).await?;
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
        self.start(id)?;
        Ok(id)
    }

    fn plan(&self, size: Option<u64>, ranges: bool) -> Vec<(u64, Option<u64>)> {
        let c = &self.0.cfg;
        match size {
            None => vec![(0, None)],
            Some(0) => vec![],
            Some(n) if !ranges || n < c.min_split => vec![(0, Some(n - 1))],
            Some(n) => probe::plan(n, n.div_ceil(c.segment_size).max(c.workers as u64))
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
        }
    }

    async fn download(&self, id: i64, fresh: bool) -> Result<()> {
        let store = &self.0.store;
        let d = store.get(id)?;
        let p = if fresh {
            let (size, etag, last_modified) = (d.size, d.etag.clone(), d.last_modified.clone());
            Probe { size, ranges: d.ranges, etag, last_modified, filename: d.filename.clone() }
        } else {
            probe::probe(&self.0.client, &d.url).await?
        };
        let tmp = temp_path(&d);
        let progressed = store.segments(id)?.iter().any(|s| s.done > 0);
        let changed = (p.size, &p.etag, &p.last_modified, p.ranges) != (d.size, &d.etag, &d.last_modified, d.ranges);
        let restart = changed || (progressed && (!p.ranges || !tmp.exists()));
        if restart {
            store.replan(id, p.size, p.etag.as_deref(), p.last_modified.as_deref(), p.ranges, &self.plan(p.size, p.ranges))?;
        }

        let file = std::fs::OpenOptions::new().create(true).write(true).truncate(restart).open(&tmp)?;
        // ponytail: plain set_len preallocation; NTFS zero-fills up to each write offset, which stays
        // cheap because segments are handed out in file order. Mark the file sparse if that shows up.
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
            segs.push(Seg {
                id: s.id,
                start: s.start,
                end: s.end,
                done: AtomicU64::new(s.done),
                state: AtomicU8::new(PENDING),
                iface: Mutex::new(None),
            });
        }
        let job = Arc::new(Job {
            url: d.url,
            tmp,
            size: p.size,
            ranges: p.ranges,
            validator: Probe::validator(p.etag.as_deref(), p.last_modified.as_deref()),
            claimed: Mutex::new(vec![false; segs.len()]),
            paths: Mutex::new(HashMap::new()),
            segs,
        });

        let mut saved: Vec<(u64, u8)> = job.segs.iter().map(|s| (s.done.load(Relaxed), PENDING)).collect();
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
        let mut clients: HashMap<String, (Option<IpAddr>, Client)> = HashMap::new();
        let mut workers = JoinSet::new();
        let mut check = tokio::time::interval(PATH_CHECK);
        let mut stalled_since: Option<Instant> = None;
        let res: Result<()> = 'run: loop {
            tokio::select! {
                _ = check.tick() => {
                    if !job.claimed().contains(&false) {
                        if workers.is_empty() {
                            break 'run Ok(());
                        }
                        continue;
                    }
                    let paths = match self.paths() {
                        Ok(p) => p,
                        Err(e) if workers.is_empty() => break 'run Err(e),
                        Err(_) => continue,
                    };
                    let per = if paths.len() <= 1 { cfg.workers } else { cfg.workers.div_ceil(paths.len()).max(2) };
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
                            workers.spawn(worker(job.clone(), client.clone(), pid.clone(), cfg.max_retries));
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
        saved.iter_mut().for_each(|s| s.1 = u8::MAX); // force a full final write
        self.checkpoint(&job, &mut saved)?;
        res?;
        ensure!(job.segs.iter().all(|s| s.state.load(Relaxed) == DONE), "download ended with unfinished segments");
        Ok(())
    }

    /// Write segments whose progress or state changed since the last checkpoint.
    fn checkpoint(&self, job: &Job, saved: &mut [(u64, u8)]) -> Result<()> {
        let mut rows = Vec::new();
        for (s, last) in job.segs.iter().zip(saved.iter_mut()) {
            let now = (s.done.load(Relaxed), s.state.load(Relaxed));
            if now != *last {
                *last = now;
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

impl Job {
    fn done(&self) -> u64 {
        self.segs.iter().map(|s| s.done.load(Relaxed)).sum()
    }

    fn claimed(&self) -> std::sync::MutexGuard<'_, Vec<bool>> {
        self.claimed.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Piece `b` starts right where piece `a` ends, so one stream can run through both.
    fn adjacent(&self, a: usize, b: usize) -> bool {
        self.segs[a].end.is_some_and(|e| e + 1 == self.segs[b].start)
    }

    /// Take the start of the largest unclaimed stretch, or its middle when another stream is
    /// already running into it, so connections split the remaining work evenly.
    fn claim_new(&self) -> Option<usize> {
        let mut c = self.claimed();
        let mut best: Option<(usize, usize)> = None;
        let mut i = 0;
        while i < c.len() {
            if c[i] {
                i += 1;
                continue;
            }
            let start = i;
            while i + 1 < c.len() && !c[i + 1] && self.adjacent(i, i + 1) {
                i += 1;
            }
            let len = i - start + 1;
            if best.is_none_or(|(_, l)| len > l) {
                best = Some((start, len));
            }
            i += 1;
        }
        let (start, len) = best?;
        let fed = start > 0 && self.adjacent(start - 1, start) && self.segs[start - 1].state.load(Relaxed) == ACTIVE;
        let pick = if fed { start + len / 2 } else { start };
        c[pick] = true;
        Some(pick)
    }

    /// Continue the current stream into the next piece if nobody has it and it has no partial data.
    fn claim_next(&self, i: usize) -> Option<usize> {
        let n = i + 1;
        let mut c = self.claimed();
        let ok = n < c.len() && !c[n] && self.adjacent(i, n) && self.segs[n].done.load(Relaxed) == 0;
        ok.then(|| {
            c[n] = true;
            n
        })
    }

    fn paths(&self) -> std::sync::MutexGuard<'_, HashMap<String, PathState>> {
        self.paths.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Register `pid` and reserve room for new workers on it (0 while cooling down).
    fn room(&self, pid: &str, name: &str, cap: usize) -> usize {
        let unclaimed = self.claimed().iter().filter(|c| !**c).count();
        let mut m = self.paths();
        let p = m.entry(pid.to_owned()).or_insert_with(|| PathState { name: name.to_owned(), live: 0, cap, failed_at: None, bytes: 0 });
        if p.failed_at.is_some_and(|t| t.elapsed() < PATH_COOLDOWN) {
            return 0;
        }
        let n = p.cap.saturating_sub(p.live).min(unclaimed);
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
        let benched = |p: &PathState| p.failed_at.is_some_and(|t| t.elapsed() < PATH_COOLDOWN);
        if !m.iter().any(|(id, p)| id != pid && !benched(p)) {
            return false;
        }
        m.get_mut(pid).expect("registered path").failed_at = Some(Instant::now());
        true
    }

    fn release(&self, i: usize) {
        self.segs[i].state.store(PENDING, Relaxed);
        self.claimed()[i] = false;
    }

    fn activate(&self, i: usize, pid: &str) {
        self.segs[i].state.store(ACTIVE, Relaxed);
        *self.segs[i].iface.lock().unwrap_or_else(|e| e.into_inner()) = (!pid.is_empty()).then(|| pid.to_owned());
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

/// Claim pieces and stream them until nothing is left to claim.
async fn worker(job: Arc<Job>, client: Client, pid: String, max_retries: u32) -> Result<()> {
    let res = work(&job, &client, &pid, max_retries).await;
    if let Some(p) = job.paths().get_mut(&pid) {
        p.live -= 1;
    }
    res
}

async fn work(job: &Job, client: &Client, pid: &str, max_retries: u32) -> Result<()> {
    while let Some(mut cur) = job.claim_new() {
        job.activate(cur, pid);
        let mut failures = 0;
        loop {
            let before = job.done();
            match fetch(job, client, &mut cur, pid).await {
                Ok(()) => break,
                Err(SegErr::Fatal(e)) => {
                    job.segs[cur].state.store(FAILED, Relaxed);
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
                        job.segs[cur].state.store(FAILED, Relaxed);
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
    let seg = &job.segs[*cur];
    if !job.ranges {
        seg.done.store(0, Relaxed); // no ranges: every attempt restarts from byte 0
    }
    let from = seg.start + seg.done.load(Relaxed);
    let mut req = client.get(&job.url);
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
                write(&mut file, &mut buf, job, *cur, pid).await?; // keep what arrived
                return Err(net_err(e));
            }
        };
        let mut data = &chunk[..];
        while !data.is_empty() {
            let seg = &job.segs[*cur];
            let left = seg.end.map_or(u64::MAX, |e| e + 1 - seg.start - seg.done.load(Relaxed) - buf.len() as u64);
            let take = (data.len() as u64).min(left) as usize;
            buf.extend_from_slice(&data[..take]);
            data = &data[take..];
            if buf.len() >= WRITE_BUF || take as u64 == left {
                write(&mut file, &mut buf, job, *cur, pid).await?;
            }
            if take as u64 == left {
                seg.state.store(DONE, Relaxed);
                match job.claim_next(*cur) {
                    Some(next) => {
                        *cur = next;
                        job.activate(next, pid);
                    }
                    None => return Ok(()), // dropping the response closes this stream
                }
            }
        }
    }
    write(&mut file, &mut buf, job, *cur, pid).await?;
    let seg = &job.segs[*cur];
    match seg.end {
        None => {
            seg.state.store(DONE, Relaxed); // unknown size: end of stream is end of file
            Ok(())
        }
        Some(_) => Err(SegErr::Retry(None, anyhow!("connection closed early at byte {}", seg.start + seg.done.load(Relaxed)))),
    }
}

async fn write(file: &mut tokio::fs::File, buf: &mut Vec<u8>, job: &Job, i: usize, pid: &str) -> Result<(), SegErr> {
    if buf.is_empty() {
        return Ok(());
    }
    file.write_all(buf).await.map_err(fatal)?;
    file.flush().await.map_err(fatal)?;
    job.segs[i].done.fetch_add(buf.len() as u64, Relaxed);
    if let Some(p) = job.paths().get_mut(pid) {
        p.bytes += buf.len() as u64;
    }
    buf.clear();
    Ok(())
}
