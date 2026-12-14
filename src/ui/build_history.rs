//! Every match's grown builds, kept on disk by seed for the Check Tactics
//! panel's replays. A replay plays a match back without the buy detour growing
//! a build, so its builds exist only from the match's first run; the panel kept
//! those in memory alone, 2000 builds deep, and a reporter's session (every
//! league's fixtures) or a restart lost them before the replay was opened
//! (2026-12-13).
//!
//! Only what this machine simulated is here: every match for single player and
//! a multiplayer host, only the matches it watched for a guest.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Mutex, Once};
use std::time::Duration;

use serde::{Deserialize, Serialize};

// Beside the DLL, as the mod's other runtime files.
const FILE: &str = "match-builds-history.json";
// Bumped when [`Saved`] changes shape; a file of another version is dropped.
const VERSION: u32 = 1;
// Matches kept, the newest staying. A match is about 1.7 KB of JSON; a
// reporter's session files some 150 at a time.
const KEPT: usize = 2000;
// How often the writer looks for something new to write.
const FLUSH_EVERY: Duration = Duration::from_secs(15);
const LANES: usize = 5;

// One seat's grown build.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Saved {
    // 0 blue, 1 red.
    pub(crate) side: u8,
    pub(crate) lane: u8,
    pub(crate) champion: String,
    pub(crate) keys: Vec<String>,
    // Whether the detour gave the athlete its pins.
    pub(crate) pins: bool,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    seed: u64,
    seats: Vec<Saved>,
}

#[derive(Deserialize)]
struct Document {
    version: u32,
    matches: Vec<Entry>,
}

#[derive(Serialize)]
struct EntryRef<'a> {
    seed: u64,
    seats: &'a [Saved],
}

#[derive(Serialize)]
struct DocumentRef<'a> {
    version: u32,
    matches: Vec<EntryRef<'a>>,
}

struct History {
    by_seed: HashMap<u64, Vec<Saved>>,
    // Oldest first.
    order: VecDeque<u64>,
    // Something is not on disk yet.
    dirty: bool,
}

impl History {
    fn new() -> Self {
        Self {
            by_seed: HashMap::new(),
            order: VecDeque::new(),
            dirty: false,
        }
    }

    fn trim(&mut self) {
        while self.order.len() > KEPT {
            if let Some(old) = self.order.pop_front() {
                self.by_seed.remove(&old);
            }
        }
    }

    // Puts the file's matches ahead of those filed since the game started,
    // which win where both have a match.
    fn merge_older(&mut self, read: Vec<Entry>) {
        let mut order = VecDeque::with_capacity(read.len() + self.order.len());
        for entry in read {
            if entry.seed == 0 || self.by_seed.contains_key(&entry.seed) {
                continue;
            }
            order.push_back(entry.seed);
            self.by_seed.insert(entry.seed, entry.seats);
        }
        order.extend(self.order.drain(..));
        self.order = order;
        self.trim();
    }
}

static HISTORY: Mutex<Option<History>> = Mutex::new(None);
static START: Once = Once::new();

// Starts the thread that reads the file once and writes it while there is
// anything new, so neither happens on the simulation's thread.
fn start() {
    START.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("riot_items_build_history".into())
            .spawn(run);
    });
}

fn run() {
    let path = crate::config::mod_dir().join(FILE);
    let read = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Document>(&bytes).ok())
        .filter(|document| document.version == VERSION)
        .map_or_else(Vec::new, |document| document.matches);
    if let Ok(mut guard) = HISTORY.lock() {
        guard.get_or_insert_with(History::new).merge_older(read);
    }
    loop {
        std::thread::sleep(FLUSH_EVERY);
        let text = {
            let Ok(mut guard) = HISTORY.lock() else {
                return;
            };
            let Some(history) = guard.as_mut().filter(|history| history.dirty) else {
                continue;
            };
            history.dirty = false;
            let document = DocumentRef {
                version: VERSION,
                matches: history
                    .order
                    .iter()
                    .filter_map(|seed| {
                        Some(EntryRef {
                            seed: *seed,
                            seats: history.by_seed.get(seed)?,
                        })
                    })
                    .collect(),
            };
            serde_json::to_vec(&document)
        };
        if let Ok(text) = text {
            write(&path, &text);
        }
    }
}

// Through a second file, so a game closed mid-write leaves the last whole one.
fn write(path: &Path, text: &[u8]) {
    let part = path.with_extension("json.part");
    if std::fs::write(&part, text).is_ok() && std::fs::rename(&part, path).is_err() {
        let _ = std::fs::remove_file(&part);
    }
}

// Files a seat's grown build under its match. Called from the buy detour, on
// the simulation's thread, once a seat for each copy of a match; the copies
// grow the same build, so a second leaves nothing new to write.
pub(crate) fn record(
    seed: u64,
    side: u64,
    lane: usize,
    champion: &str,
    keys: &[String],
    pins: bool,
) {
    if seed == 0 || side > 1 || lane >= LANES {
        return;
    }
    start();
    let saved = Saved {
        side: side as u8,
        lane: lane as u8,
        champion: champion.to_string(),
        keys: keys.to_vec(),
        pins,
    };
    let Ok(mut guard) = HISTORY.lock() else {
        return;
    };
    let history = guard.get_or_insert_with(History::new);
    match history.by_seed.get_mut(&seed) {
        Some(seats) => {
            match seats
                .iter_mut()
                .find(|known| known.side == saved.side && known.lane == saved.lane)
            {
                Some(known) if *known == saved => return,
                Some(known) => *known = saved,
                None => seats.push(saved),
            }
        }
        None => {
            history.by_seed.insert(seed, vec![saved]);
            history.order.push_back(seed);
            history.trim();
        }
    }
    history.dirty = true;
}

// The build filed for a seat of a match, if any. Nothing until the file has
// been read, a moment after the first call.
pub(crate) fn find(seed: u64, side: usize, lane: usize) -> Option<Saved> {
    start();
    let guard = HISTORY.lock().ok()?;
    let found = guard
        .as_ref()?
        .by_seed
        .get(&seed)?
        .iter()
        .find(|known| known.side as usize == side && known.lane as usize == lane)
        .cloned();
    found
}

// How many seats of a match are filed, for the panel's test log.
pub(crate) fn seats_filed(seed: u64) -> usize {
    HISTORY
        .lock()
        .ok()
        .and_then(|guard| Some(guard.as_ref()?.by_seed.get(&seed)?.len()))
        .unwrap_or(0)
}
