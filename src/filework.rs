//! Work on photo files, done in the background one at a time and in order: rotating,
//! rating and removing, saving a crop, and reading a picture for the clipboard.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};

use crate::library::listing::ImageEntry;
use crate::media::crop::{self, Area, Format, Replaced};
use crate::media::develop::Develop;
use crate::media::developed::DevelopedCache;
use crate::media::load::{self, DevelopSlot, Rendition, Source};
use crate::media::lut::Look;
use crate::media::orientation::Orientation;
use crate::media::pixels::Pixels;
use crate::media::rate::{self, RateOutcome};
use crate::media::remove::{self, Removal};
use crate::media::rotate::{self, RotateOutcome};
use crate::media::xmp::Rating;
use crate::repaint::Repaint;
use crate::thumbs::store::ThumbStore;

/// Which picture of a file, turned how, which part of it, and with what look.
#[derive(Clone, Debug, PartialEq)]
pub struct Cut {
    pub rendition: Rendition,
    pub orientation: Orientation,
    pub area: Area,
    /// The RAW settings of the photo, neutral for other files.
    pub develop: Develop,
    pub look: Option<Look>,
}

#[derive(Clone)]
pub enum Job {
    Rotate(Orientation),
    Rate(Rating),
    /// Removes the file. `permanently` is the user's consent to delete it for good where
    /// there is no recycle bin.
    Remove {
        permanently: bool,
    },
    /// Writes the part of the picture as a new file beside the original.
    SaveCrop(Cut),
    /// Writes the part of the picture as a new JPEG beside the original, with its look.
    SaveCopy(Cut),
    /// Writes the part of the picture in the place of the original, without its look:
    /// originals keep their colours.
    Overwrite(Cut),
    /// Reads the part of the picture for the clipboard.
    Copy(Cut),
}

pub enum Outcome {
    Rotated(RotateOutcome),
    Rated(RateOutcome),
    Removed(Removal),
    CropSaved(PathBuf),
    CopySaved(PathBuf),
    /// The file now holds the crop; `entry` describes it as it is now.
    Overwritten {
        entry: ImageEntry,
        original: Replaced,
    },
    /// Upright pixels, ready for the clipboard.
    Picture(Pixels),
}

pub struct Done {
    pub entry: ImageEntry,
    pub job: Job,
    pub result: Result<Outcome, String>,
}

pub struct FileWorker {
    jobs: Sender<(ImageEntry, Job)>,
    done: Receiver<Done>,
    pending: usize,
}

impl FileWorker {
    pub fn new(store: ThumbStore, developed: DevelopedCache, repaint: Repaint) -> Self {
        let (job_tx, job_rx) = mpsc::channel::<(ImageEntry, Job)>();
        let (done_tx, done_rx) = mpsc::channel();
        std::thread::spawn(move || {
            for (entry, job) in job_rx {
                let result =
                    run(&entry, job.clone(), &store, &developed).map_err(|error| error.to_string());
                if done_tx.send(Done { entry, job, result }).is_err() {
                    return;
                }
                repaint.request();
            }
        });
        Self {
            jobs: job_tx,
            done: done_rx,
            pending: 0,
        }
    }

    pub fn submit(&mut self, entry: ImageEntry, job: Job) {
        if self.jobs.send((entry, job)).is_ok() {
            self.pending += 1;
        }
    }

    pub fn poll(&mut self) -> Vec<Done> {
        let done: Vec<Done> = self.done.try_iter().collect();
        self.pending = self.pending.saturating_sub(done.len());
        done
    }

    pub fn is_idle(&self) -> bool {
        self.pending == 0
    }
}

fn run(
    entry: &ImageEntry,
    job: Job,
    store: &ThumbStore,
    developed: &DevelopedCache,
) -> Result<Outcome, Box<dyn std::error::Error>> {
    let path = &entry.id.path;
    let render = |cut: Cut| {
        let key = entry.id.cache_key();
        let slot = DevelopSlot {
            cache: developed,
            key: &key,
        };
        // A photo with settings is developed with them, whatever the viewer shows by now.
        let film = if cut.develop.is_neutral() {
            None
        } else {
            load::load_film(path)?
        };
        match film {
            Some(film) => {
                let pixels = film.negative.render(&cut.develop);
                Ok((
                    crop::cut(&pixels, cut.orientation, cut.area),
                    Source::RawDeveloped,
                ))
            }
            None => crop::render(
                path,
                entry.kind,
                cut.rendition,
                cut.orientation,
                cut.area,
                Some(slot),
            ),
        }
        .map(|(pixels, source)| match &cut.look {
            Some(look) => (look.graded(&pixels), source),
            None => (pixels, source),
        })
    };
    match job {
        Job::Rotate(orientation) => {
            let outcome = rotate::persist(path, entry.kind, orientation)?;
            if outcome == RotateOutcome::Saved {
                store.set_orientation(entry.id.cache_key(), orientation);
            }
            Ok(Outcome::Rotated(outcome))
        }
        Job::Rate(rating) => {
            let outcome = rate::persist(path, entry.kind, rating)?;
            if outcome == RateOutcome::Saved {
                store.set_rating(entry.id.cache_key(), rating);
            }
            Ok(Outcome::Rated(outcome))
        }
        Job::Remove { permanently } => Ok(Outcome::Removed(remove::remove(path, permanently)?)),
        Job::SaveCrop(cut) => {
            let (pixels, source) = render(cut)?;
            let saved = crop::save(path, &pixels, Format::for_source(source))?;
            Ok(Outcome::CropSaved(saved))
        }
        Job::SaveCopy(cut) => {
            let (pixels, _) = render(cut)?;
            Ok(Outcome::CopySaved(crop::save_look(path, &pixels)?))
        }
        Job::Overwrite(cut) => {
            let (pixels, source) = render(Cut { look: None, ..cut })?;
            let original = crop::overwrite(path, entry.kind, &pixels, source)?;
            let entry = ImageEntry::from_path(path)?;
            Ok(Outcome::Overwritten { entry, original })
        }
        Job::Copy(cut) => Ok(Outcome::Picture(render(cut)?.0)),
    }
}
