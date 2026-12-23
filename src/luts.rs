//! The user's LUT folder: its `.cube` files and the tables read from them, both off the
//! interface thread.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::library::natural;
use crate::media::lut::Lut;
use crate::repaint::Repaint;
use crate::workers::{self, WantedPool};

/// Parsed tables held at most: the chosen one and a few used before.
const KEPT_TABLES: usize = 4;

#[derive(Clone, PartialEq, Eq, Hash)]
enum Task {
    /// The number tells a new listing from the one before.
    List(PathBuf, u32),
    Read(PathBuf),
}

enum Answer {
    Listed(Result<Vec<String>, String>),
    Read(Result<Arc<Lut>, String>),
}

pub struct LutShelf {
    pool: WantedPool<Task, Answer>,
    names: Vec<String>,
    listing: Option<Task>,
    listings: u32,
    reading: Option<PathBuf>,
    /// The tables used last, or why one could not be read, the latest first.
    tables: Vec<(PathBuf, Result<Arc<Lut>, String>)>,
}

impl LutShelf {
    pub fn new(repaint: Repaint) -> Self {
        // Two threads: a table on a share that does not answer holds only one of them.
        let pool = WantedPool::new(2, repaint, |task: &Task| match task {
            Task::List(folder, _) => Answer::Listed(workers::guarded(|| {
                list(folder).map_err(|error| error.to_string())
            })),
            Task::Read(path) => Answer::Read(workers::guarded(|| {
                Lut::read(path)
                    .map(Arc::new)
                    .map_err(|error| error.to_string())
            })),
        });
        Self {
            pool,
            names: Vec::new(),
            listing: None,
            listings: 0,
            reading: None,
            tables: Vec::new(),
        }
    }

    /// The file names in the folder listed last, in natural order.
    pub fn names(&self) -> &[String] {
        &self.names
    }

    pub fn list(&mut self, folder: &Path) {
        self.listings += 1;
        self.listing = Some(Task::List(folder.to_path_buf(), self.listings));
        self.publish();
    }

    /// The table of `path`, or why there is none; `None` while it is being read.
    pub fn table(&mut self, path: &Path) -> Option<&Result<Arc<Lut>, String>> {
        let Some(at) = self.tables.iter().position(|(known, _)| known == path) else {
            if self.reading.as_deref() != Some(path) {
                self.reading = Some(path.to_path_buf());
                self.publish();
            }
            return None;
        };
        self.tables[..=at].rotate_right(1);
        self.tables.first().map(|(_, table)| table)
    }

    /// Reads `path` again the next time, if it could not be read before.
    pub fn retry(&mut self, path: &Path) {
        self.tables
            .retain(|(known, table)| known != path || table.is_ok());
    }

    /// Takes in finished work. Returns what to tell the user about what failed.
    pub fn poll(&mut self) -> Option<String> {
        let mut failure = None;
        for (task, answer) in self.pool.poll() {
            match (task, answer) {
                (Task::Read(path), Answer::Read(table)) => {
                    if let Err(reason) = &table {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        failure = Some(format!("LUT {name} \u{b7} {reason}"));
                    }
                    if self.reading.as_ref() == Some(&path) {
                        self.reading = None;
                    }
                    self.tables.retain(|(known, _)| known != &path);
                    self.tables.insert(0, (path, table));
                    self.tables.truncate(KEPT_TABLES);
                }
                (task, Answer::Listed(names)) if self.listing.as_ref() == Some(&task) => {
                    self.listing = None;
                    self.names = names.unwrap_or_else(|reason| {
                        failure = Some(format!("Cannot read the LUT folder \u{b7} {reason}"));
                        Vec::new()
                    });
                }
                _ => {}
            }
        }
        self.publish();
        failure
    }

    pub fn is_idle(&self) -> bool {
        self.pool.is_idle()
    }

    fn publish(&self) {
        let read = self.reading.clone().map(Task::Read);
        self.pool
            .set_wanted(read.into_iter().chain(self.listing.clone()).collect());
    }
}

fn list(folder: &Path) -> std::io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        let cube = path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("cube"));
        if cube && path.is_file() {
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    names.sort_by(|a, b| natural::compare(a, b));
    Ok(names)
}
