//! Append-only log of battery readings: one line per change, per keyboard half.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;

use crate::battery::{Sample, Source};

type Samples = HashMap<String, HashMap<Source, Vec<Sample>>>;

pub struct History {
    path: PathBuf,
    samples: Samples,
    /// The file ends in the middle of a line: the next line must start on a
    /// new one.
    unterminated: bool,
}

/// `at <tab> device <tab> source <tab> raw`.
fn parse(line: &str) -> Option<(&str, Source, Sample)> {
    let mut fields = line.split('\t');
    let at = fields.next()?.parse().ok()?;
    let device = fields.next()?;
    let source = fields.next()?.parse().ok()?;
    let raw: u8 = fields.next()?.parse().ok()?;
    (raw <= 100 && fields.next().is_none()).then_some((device, source, Sample { at, raw }))
}

fn push(samples: &mut Samples, device: &str, source: Source, sample: Sample) {
    match samples.get_mut(device) {
        Some(sources) => sources.entry(source).or_default().push(sample),
        None => {
            samples.insert(device.to_owned(), HashMap::from([(source, vec![sample])]));
        }
    }
}

impl History {
    /// Reads the log at `path`; a log that does not exist yet is empty. Lines
    /// that do not parse (a write cut short, a hand edit, stray bytes) are
    /// skipped.
    pub fn load(path: PathBuf) -> io::Result<Self> {
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error),
        };
        let mut samples = Samples::new();
        for (device, source, sample) in String::from_utf8_lossy(&bytes).lines().filter_map(parse) {
            push(&mut samples, device, source, sample);
        }
        let unterminated = bytes.last().is_some_and(|&last| last != b'\n');
        Ok(Self { path, samples, unterminated })
    }

    /// Readings of one half, oldest first.
    pub fn samples(&self, device: &str, source: Source) -> &[Sample] {
        self.samples
            .get(device)
            .and_then(|sources| sources.get(&source))
            .map_or(&[], Vec::as_slice)
    }

    /// Logs `sample` unless it repeats the half's last reading. Returns
    /// whether it was logged.
    pub fn record(&mut self, device: &str, source: Source, sample: Sample) -> io::Result<bool> {
        if self.samples(device, source).last().is_some_and(|last| last.raw == sample.raw) {
            return Ok(false);
        }
        if let Some(directory) = self.path.parent() {
            fs::create_dir_all(directory)?;
        }
        let mut file = OpenOptions::new().create(true).append(true).open(&self.path)?;
        if self.unterminated {
            writeln!(file)?;
            self.unterminated = false;
        }
        writeln!(file, "{}\t{device}\t{source}\t{}", sample.at, sample.raw)?;
        push(&mut self.samples, device, source, sample);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!("blueclaw-history-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        directory.join("nested").join("history.tsv")
    }

    #[test]
    fn readings_survive_a_restart_per_half() {
        let path = scratch("restart");
        let mut history = History::load(path.clone()).unwrap();
        assert!(history.record("kbd", Source::Central, Sample { at: 10, raw: 80 }).unwrap());
        assert!(history.record("kbd", Source::Peripheral(0), Sample { at: 11, raw: 60 }).unwrap());
        assert!(history.record("kbd", Source::Central, Sample { at: 20, raw: 79 }).unwrap());
        assert!(history.record("other", Source::Central, Sample { at: 21, raw: 5 }).unwrap());

        let reloaded = History::load(path).unwrap();
        assert_eq!(
            reloaded.samples("kbd", Source::Central),
            [Sample { at: 10, raw: 80 }, Sample { at: 20, raw: 79 }]
        );
        assert_eq!(reloaded.samples("kbd", Source::Peripheral(0)), [Sample { at: 11, raw: 60 }]);
        assert_eq!(reloaded.samples("other", Source::Central), [Sample { at: 21, raw: 5 }]);
        assert!(reloaded.samples("kbd", Source::Peripheral(1)).is_empty());
    }

    #[test]
    fn an_unchanged_reading_is_not_logged_again() {
        let path = scratch("repeat");
        let mut history = History::load(path.clone()).unwrap();
        assert!(history.record("kbd", Source::Central, Sample { at: 1, raw: 50 }).unwrap());
        assert!(!history.record("kbd", Source::Central, Sample { at: 2, raw: 50 }).unwrap());
        assert!(history.record("kbd", Source::Central, Sample { at: 3, raw: 49 }).unwrap());
        assert_eq!(fs::read_to_string(path).unwrap().lines().count(), 2);
    }

    #[test]
    fn damaged_lines_are_skipped() {
        let path = scratch("damaged");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut log = b"5\tkbd\tcentral\t70\ngarbage\n6\tkbd\tleft\t60\n7\tkbd\tcentral\t69\textra\n".to_vec();
        // Not UTF-8, and a percentage no keyboard can report.
        log.extend_from_slice(b"\xff\xfe\n9\tkbd\tcentral\t254\n8\tkbd\tcentral\t6\n");
        fs::write(&path, log).unwrap();
        let history = History::load(path).unwrap();
        assert_eq!(
            history.samples("kbd", Source::Central),
            [Sample { at: 5, raw: 70 }, Sample { at: 8, raw: 6 }]
        );
    }

    #[test]
    fn a_line_cut_short_does_not_swallow_the_next_reading() {
        let path = scratch("cut");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "5\tkbd\tcentral\t70\n6\tkbd\tcent").unwrap();
        let mut history = History::load(path.clone()).unwrap();
        assert!(history.record("kbd", Source::Central, Sample { at: 7, raw: 69 }).unwrap());
        assert!(history.record("kbd", Source::Central, Sample { at: 8, raw: 68 }).unwrap());

        let reloaded = History::load(path).unwrap();
        assert_eq!(
            reloaded.samples("kbd", Source::Central),
            [Sample { at: 5, raw: 70 }, Sample { at: 7, raw: 69 }, Sample { at: 8, raw: 68 }]
        );
    }
}
