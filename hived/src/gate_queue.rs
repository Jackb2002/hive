//! One queue of stop gates for the machine (docs/components/hooks.md#one-gate-at-a-time).
//!
//! Kept in memory by the hived serving the port: it is short-lived state, so no table. A gate
//! asks with `POST /gate` (which is also its heartbeat) and leaves with `POST /gate/release`.
//! An entry not heard from within the lease is dropped, so a dead session frees its slot.
//! A hived that just started (a restart or a hand-over) lost the memory: a `running` check-in
//! it doesn't know is taken back as running, a waiter rejoins with the time it first got, and
//! nothing new is granted for the grace period, until running gates have checked in. The same
//! pause follows a running gate's lease running out: after the machine slept, that gate may
//! still be there, and its next check-in takes the slot back.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// An entry not heard from for this long is dropped.
pub const LEASE: Duration = Duration::from_secs(30);
/// A new queue grants nothing for this long (gates check in every 2 s).
pub const GRACE: Duration = Duration::from_secs(5);
/// Override [`LEASE`] and [`GRACE`], in milliseconds, for tests. Read only by debug builds.
pub const LEASE_ENV: &str = "HIVED_GATE_LEASE_MS";
pub const GRACE_ENV: &str = "HIVED_GATE_GRACE_MS";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GateState {
    Waiting,
    Running,
}

/// `POST /gate`'s body.
#[derive(Debug, Clone, Deserialize)]
pub struct Check {
    /// Unique to one run of one gate.
    pub id: String,
    pub project: String,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub session: Option<String>,
    #[serde(default)]
    pub agent: Option<String>,
    /// The project's `[checks] max_parallel`; anything but a number from 1 counts as 1.
    #[serde(default)]
    pub max_parallel: Value,
    pub state: GateState,
    /// The `since` of an earlier answer, so a rejoining gate keeps its place.
    #[serde(default)]
    pub since: Option<u64>,
}

/// `POST /gate`'s answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Answer {
    /// The gate holds a slot.
    pub granted: bool,
    /// Its place among the waiting, from 1; 0 once granted.
    pub position: usize,
    /// Slots in use.
    pub running: usize,
    /// When the gate joined, in Unix milliseconds.
    pub since: u64,
}

/// One gate as `GET /api/projects/{p}` shows it in `gates`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GateView {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    pub state: GateState,
    /// Place in the machine's line, from 1; 0 while running.
    pub position: usize,
    /// The task whose claim is on `branch`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
}

#[derive(Debug)]
struct Entry {
    check: Check,
    max: usize,
    running: bool,
    since: u64,
    seq: u64,
    heard: Instant,
}

#[derive(Debug)]
struct Inner {
    /// Nothing is granted until the grace period after this.
    held_since: Instant,
    entries: Vec<Entry>,
    /// Ids that left: a heartbeat still on its way must not bring one back.
    released: HashMap<String, Instant>,
    /// Projects that have had a gate here.
    seen: HashSet<String>,
    seq: u64,
}

impl Inner {
    fn expire(&mut self, now: Instant, lease: Duration) {
        let gone = |e: &Entry| now.saturating_duration_since(e.heard) >= lease;
        if self.entries.iter().any(|e| e.running && gone(e)) {
            self.held_since = now;
        }
        self.entries.retain(|e| !gone(e));
        self.released
            .retain(|_, at| now.saturating_duration_since(*at) < lease);
    }

    fn running(&self) -> usize {
        self.entries.iter().filter(|e| e.running).count()
    }

    /// Place among the waiting of the entry joined at `key`.
    fn position(&self, key: (u64, u64)) -> usize {
        1 + self
            .entries
            .iter()
            .filter(|e| !e.running && (e.since, e.seq) < key)
            .count()
    }
}

#[derive(Debug)]
pub struct Queue {
    lease: Duration,
    grace: Duration,
    inner: Mutex<Inner>,
}

impl Queue {
    pub fn new(lease: Duration, grace: Duration) -> Self {
        Queue {
            lease,
            grace,
            inner: Mutex::new(Inner {
                held_since: Instant::now(),
                entries: Vec::new(),
                released: HashMap::new(),
                seen: HashSet::new(),
                seq: 0,
            }),
        }
    }

    /// [`LEASE`] and [`GRACE`], or in a debug build what the environment says.
    pub fn from_env() -> Self {
        let read = |name: &str, default: Duration| {
            cfg!(debug_assertions)
                .then(|| std::env::var(name).ok()?.trim().parse().ok())
                .flatten()
                .map_or(default, Duration::from_millis)
        };
        Queue::new(read(LEASE_ENV, LEASE), read(GRACE_ENV, GRACE))
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A gate asks for a slot, or says it still holds one.
    pub fn check(&self, check: Check) -> Answer {
        self.check_at(check, Instant::now())
    }

    /// [`Queue::check`] at a given time.
    pub fn check_at(&self, check: Check, now: Instant) -> Answer {
        let wall = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let max = max_parallel(&check.max_parallel);
        let mut q = self.lock();
        q.expire(now, self.lease);
        if q.released.contains_key(&check.id) {
            return Answer {
                granted: false,
                position: 0,
                running: q.running(),
                since: check.since.unwrap_or(wall),
            };
        }
        q.seen.insert(check.project.clone());
        let i = match q.entries.iter().position(|e| e.check.id == check.id) {
            Some(i) => i,
            None => {
                q.seq += 1;
                let entry = Entry {
                    since: check.since.filter(|s| *s > 0).map_or(wall, |s| s.min(wall)),
                    seq: q.seq,
                    max,
                    running: false,
                    heard: now,
                    check: check.clone(),
                };
                q.entries.push(entry);
                q.entries.len() - 1
            }
        };
        let e = &mut q.entries[i];
        e.heard = now;
        e.max = max;
        e.running |= check.state == GateState::Running;
        let (running, since, key) = (e.running, e.since, (e.since, e.seq));
        let mut granted = running;
        if !granted
            && q.position(key) == 1
            && now.saturating_duration_since(q.held_since) >= self.grace
            && q.running() < max
        {
            q.entries[i].running = true;
            granted = true;
        }
        Answer {
            granted,
            position: if granted { 0 } else { q.position(key) },
            running: q.running(),
            since,
        }
    }

    /// The gate is done with its slot, or leaves the line.
    pub fn release(&self, id: &str) {
        self.release_at(id, Instant::now());
    }

    pub fn release_at(&self, id: &str, now: Instant) {
        let mut q = self.lock();
        q.expire(now, self.lease);
        q.entries.retain(|e| e.check.id != id);
        q.released.insert(id.to_string(), now);
    }

    /// The project's gates: running first, then the waiting in line order.
    pub fn view(&self, project: &str) -> Vec<GateView> {
        self.view_at(project, Instant::now())
    }

    pub fn view_at(&self, project: &str, now: Instant) -> Vec<GateView> {
        let mut q = self.lock();
        q.expire(now, self.lease);
        let mut views: Vec<GateView> = q
            .entries
            .iter()
            .filter(|e| e.check.project == project)
            .map(|e| GateView {
                branch: e.check.branch.clone(),
                agent: e.check.agent.clone(),
                state: if e.running {
                    GateState::Running
                } else {
                    GateState::Waiting
                },
                position: if e.running {
                    0
                } else {
                    q.position((e.since, e.seq))
                },
                task: None,
            })
            .collect();
        views.sort_by_key(|v| v.position);
        views
    }

    /// Whether this project has had a gate here since the queue started.
    pub fn has_seen(&self, project: &str) -> bool {
        self.lock().seen.contains(project)
    }
}

/// A whole number from 1, given as a number or its digits; anything else is 1.
fn max_parallel(v: &Value) -> usize {
    v.as_u64()
        .or_else(|| v.as_str()?.trim().parse().ok())
        .filter(|n| *n > 0)
        .map_or(1, |n| usize::try_from(n).unwrap_or(usize::MAX))
}
