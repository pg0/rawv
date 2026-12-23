//! The RAW settings of each photo, kept in one JSON file in rawv's data folder and written
//! by a background thread.
//!
//! A photo is known by its path and modification time: rotating and rating it from rawv
//! keep both, another picture saved under the same name does not.
//!
//! Every write reads the file again under a lock file and changes only the photos at hand,
//! so two running rawv do not undo each other. A file that cannot be understood is moved
//! aside, never written over.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;

use parking_lot::RwLock;
use serde::{Deserialize, Serialize};

use crate::library::listing::FileId;
use crate::media::develop::Develop;
use crate::repaint::Repaint;

#[derive(Default, Serialize, Deserialize)]
struct Stored {
    photos: BTreeMap<String, Develop>,
}

#[derive(Default)]
struct Known {
    photos: HashMap<String, Develop>,
    /// Photos changed here. Their values are newer than any read from the file.
    own: HashSet<String>,
}

/// What the store knows now, shared with the threads that render photos.
#[derive(Clone, Default)]
pub struct Settings(Arc<RwLock<Known>>);

impl Settings {
    /// The settings of the photo `id`, neutral where it has none.
    pub fn of(&self, id: &FileId) -> Develop {
        let known = self.0.read();
        if known.photos.is_empty() {
            return Develop::default();
        }
        known.photos.get(&key(id)).copied().unwrap_or_default()
    }
}

fn key(id: &FileId) -> String {
    // Windows ignores the case of a path.
    format!(
        "{}|{}",
        id.path.to_string_lossy().to_lowercase(),
        id.modified_nanos
    )
}

/// Photos to give a value, neutral meaning none; empty to only read the file again.
type Changes = Vec<(String, Develop)>;

pub struct DevelopStore {
    settings: Settings,
    /// Changed and not yet handed to the writer.
    unsaved: HashSet<String>,
    writes: Option<Sender<Changes>>,
    failures: Receiver<String>,
    pending: Arc<AtomicUsize>,
    writer: Option<JoinHandle<()>>,
}

impl DevelopStore {
    /// Reads the settings kept in `path`. Also returns what to tell the user if the file
    /// there could not be used.
    pub fn open(path: &Path, repaint: Repaint) -> (Self, Option<String>) {
        let (stored, failure) = match locked(path, || read(path)) {
            Ok((stored, moved)) => (stored, moved),
            Err(error) => (
                Stored::default(),
                Some(format!("RAW settings cannot be read \u{b7} {error}")),
            ),
        };
        let settings = Settings::default();
        settings.0.write().photos.extend(stored.photos);
        let (writes, inbox) = mpsc::channel();
        let (report, failures) = mpsc::channel();
        let pending = Arc::new(AtomicUsize::new(0));
        let writer = {
            let path = path.to_path_buf();
            let (known, pending) = (settings.clone(), Arc::clone(&pending));
            std::thread::spawn(move || {
                write_loop(&path, &inbox, &known, &pending, &report, &repaint);
            })
        };
        let store = Self {
            settings,
            unsaved: HashSet::new(),
            writes: Some(writes),
            failures,
            pending,
            writer: Some(writer),
        };
        (store, failure)
    }

    pub fn settings(&self) -> Settings {
        self.settings.clone()
    }

    pub fn of(&self, id: &FileId) -> Develop {
        self.settings.of(id)
    }

    /// Gives a photo settings, for now in memory only: [`Self::save`] writes them.
    pub fn set(&mut self, id: &FileId, develop: Develop) {
        let key = key(id);
        let mut known = self.settings.0.write();
        if develop.is_neutral() {
            known.photos.remove(&key);
        } else {
            known.photos.insert(key.clone(), develop);
        }
        known.own.insert(key.clone());
        self.unsaved.insert(key);
    }

    pub fn save(&mut self) {
        if self.unsaved.is_empty() {
            return;
        }
        let known = self.settings.0.read();
        let changes = self
            .unsaved
            .drain()
            .map(|key| {
                let develop = known.photos.get(&key).copied().unwrap_or_default();
                (key, develop)
            })
            .collect();
        drop(known);
        self.send(changes);
    }

    /// Takes in what another running rawv has written since.
    pub fn refresh(&self) {
        self.send(Vec::new());
    }

    /// What went wrong while writing.
    pub fn poll(&mut self) -> Option<String> {
        self.failures.try_iter().last()
    }

    pub fn is_idle(&self) -> bool {
        self.pending.load(Ordering::Acquire) == 0
    }

    /// Writes what is left and ends the writer.
    pub fn close(&mut self) {
        self.save();
        self.writes = None;
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }

    fn send(&self, changes: Changes) {
        if let Some(writes) = &self.writes {
            self.pending.fetch_add(1, Ordering::Release);
            if writes.send(changes).is_err() {
                self.pending.fetch_sub(1, Ordering::Release);
            }
        }
    }
}

fn write_loop(
    path: &Path,
    inbox: &Receiver<Changes>,
    known: &Settings,
    pending: &AtomicUsize,
    report: &Sender<String>,
    repaint: &Repaint,
) {
    // Changes not in the file yet: a failed write is tried again with the next one.
    let mut unwritten: HashMap<String, Develop> = HashMap::new();
    while let Ok(changes) = inbox.recv() {
        unwritten.extend(changes);
        let done = locked(path, || {
            let (mut stored, moved) = read(path)?;
            for (key, develop) in &unwritten {
                if develop.is_neutral() {
                    stored.photos.remove(key);
                } else {
                    stored.photos.insert(key.clone(), *develop);
                }
            }
            if !unwritten.is_empty() {
                write(path, &stored)?;
            }
            Ok((stored, moved))
        });
        match done {
            Ok((stored, moved)) => {
                unwritten.clear();
                let mut known = known.0.write();
                let Known { photos, own } = &mut *known;
                photos.retain(|key, _| own.contains(key));
                for (key, develop) in stored.photos {
                    if !own.contains(&key) {
                        photos.insert(key, develop);
                    }
                }
                drop(known);
                if let Some(failure) = moved {
                    let _ = report.send(failure);
                }
            }
            Err(error) => {
                let _ = report.send(format!("RAW settings not saved \u{b7} {error}"));
            }
        }
        pending.fetch_sub(1, Ordering::Release);
        repaint.request();
    }
}

/// Runs `work` while no other rawv reads or writes `path`.
fn locked<T>(path: &Path, work: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let lock: File = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_extension("lock"))?;
    lock.lock()?;
    work()
}

/// The stored settings. A file that is not understood is renamed, and the message says so.
fn read(path: &Path) -> io::Result<(Stored, Option<String>)> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok((Stored::default(), None));
        }
        Err(error) => return Err(error),
    };
    if let Ok(stored) = serde_json::from_slice(&bytes) {
        return Ok((stored, None));
    }
    let aside = (1..)
        .map(|number| path.with_extension(format!("broken{number}.json")))
        .find(|aside| !aside.exists())
        .unwrap_or_else(|| path.with_extension("broken.json"));
    std::fs::rename(path, &aside)?;
    let name = aside.file_name().unwrap_or_default().to_string_lossy();
    let message = format!("RAW settings were unreadable \u{b7} kept as {name}");
    Ok((Stored::default(), Some(message)))
}

/// Writes the whole file beside the old one and puts it in its place.
fn write(path: &Path, stored: &Stored) -> io::Result<()> {
    let part: PathBuf = path.with_extension("part");
    let mut file = File::create(&part)?;
    file.write_all(&serde_json::to_vec_pretty(stored)?)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&part, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::develop::Control;
    use crate::media::formats::Kind;
    use crate::media::orientation::Orientation;
    use crate::media::probe::test_support::jpeg_with_exif;
    use crate::media::{rate, rotate};

    /// An empty folder of this test's own.
    fn folder(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("rawv-develops-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create folder");
        path
    }

    fn id(path: &Path, modified_nanos: u128) -> FileId {
        FileId {
            path: path.to_path_buf(),
            modified_nanos,
            size: 100,
        }
    }

    fn brighter(value: i16) -> Develop {
        let mut develop = Develop::default();
        develop.set(Control::Exposure, value);
        develop
    }

    fn open(path: &Path) -> (DevelopStore, Option<String>) {
        DevelopStore::open(path, Repaint::default())
    }

    #[test]
    fn settings_come_back_and_neutral_ones_are_removed() {
        let file = folder("round").join("develop.json");
        let photo = id(Path::new(r"C:\Photos\A.ARW"), 7);
        let (mut store, failure) = open(&file);
        assert_eq!(failure, None);
        store.set(&photo, brighter(150));
        store.close();

        let (mut store, _) = open(&file);
        assert_eq!(store.of(&photo), brighter(150));
        // Windows ignores case; another picture under the same name has another time.
        assert_eq!(
            store.of(&id(Path::new(r"c:\photos\a.arw"), 7)),
            brighter(150)
        );
        assert_eq!(store.of(&id(&photo.path, 8)), Develop::default());
        store.set(&photo, Develop::default());
        store.close();
        let text = std::fs::read_to_string(&file).expect("read");
        assert!(!text.contains("a.arw"), "{text}");
    }

    #[test]
    fn a_broken_file_is_kept_aside_and_does_not_stop_the_start() {
        let folder = folder("broken");
        let file = folder.join("develop.json");
        let photo = id(&folder.join("a.arw"), 1);
        for (round, content) in ["not json", "{\"photos\":17}"].into_iter().enumerate() {
            std::fs::write(&file, content).expect("write");
            let (mut store, failure) = open(&file);
            assert!(failure.is_some_and(|text| text.contains("unreadable")));
            store.set(&photo, brighter(50));
            store.close();
            let aside = folder.join(format!("develop.broken{}.json", round + 1));
            assert_eq!(std::fs::read_to_string(aside).expect("aside"), content);
            assert_eq!(open(&file).0.of(&photo), brighter(50));
        }
    }

    #[test]
    fn two_running_stores_keep_each_others_photos() {
        let folder = folder("two");
        let file = folder.join("develop.json");
        let (a, b) = (id(&folder.join("a.arw"), 1), id(&folder.join("b.arw"), 1));
        let (mut first, _) = open(&file);
        let (mut second, _) = open(&file);
        first.set(&a, brighter(100));
        first.close();
        second.set(&b, brighter(200));
        second.close();
        // The writer of the second also learned what the first had written.
        assert_eq!(second.of(&a), brighter(100));
        let (store, _) = open(&file);
        assert_eq!((store.of(&a), store.of(&b)), (brighter(100), brighter(200)));
    }

    #[test]
    fn rotating_and_rating_keep_the_key() {
        let folder = folder("key");
        let path = folder.join("photo.jpg");
        std::fs::write(&path, jpeg_with_exif(1, false, &[0x55u8; 600])).expect("write");
        let read = || crate::library::listing::ImageEntry::from_path(&path).expect("entry");
        let before = read().id;
        let (mut store, _) = open(&folder.join("develop.json"));
        store.set(&before, brighter(10));

        rotate::persist(&path, Kind::Jpeg, Orientation::from_exif(6)).expect("rotate");
        rate::persist(&path, Kind::Jpeg, 4).expect("rate");
        let after = read().id;
        assert!(after.size > before.size, "rating grows the file");
        assert_eq!(store.of(&after), brighter(10));
        store.close();
    }
}
