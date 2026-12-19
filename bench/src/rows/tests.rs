use std::path::PathBuf;

use super::{Walk, write_walk};

/// A file in the system's temporary folder, removed when dropped.
struct TempFile(PathBuf);

impl TempFile {
    fn new(name: &str) -> Self {
        Self(std::env::temp_dir().join(format!("achart-bench-{}-{name}", std::process::id())))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        // A file left behind in the temporary folder does no harm.
        drop(std::fs::remove_file(&self.0));
    }
}

/// The file holds the walk's bars: a walk from it gives the bars the node's walk gives, in
/// batches of 1,000, 1 and 499 bars, each going on from where the last stopped.
#[test]
fn a_walk_from_the_file_gives_the_nodes_bars() {
    let file = TempFile::new("same");
    write_walk(&file.0, 1_500).unwrap_or_else(|error| panic!("writing: {error}"));
    let mut node = Walk::from_node().unwrap_or_else(|error| panic!("{error}"));
    let mut read = Walk::from_file(&file.0);
    for (call, count) in [1_000, 1, 499].into_iter().enumerate() {
        let walked = node
            .bars(count)
            .unwrap_or_else(|error| panic!("walking: {error}"));
        let from_file = read
            .bars(count)
            .unwrap_or_else(|error| panic!("reading: {error}"));
        assert_eq!(from_file, walked, "call {call}, {count} bars");
    }
}

#[test]
fn a_walk_past_the_end_of_the_file_fails() {
    let file = TempFile::new("short");
    write_walk(&file.0, 10).unwrap_or_else(|error| panic!("writing: {error}"));
    let mut read = Walk::from_file(&file.0);
    assert!(read.bars(10).is_ok(), "the 10 bars the file holds");
    assert!(read.next_bar().is_err(), "an 11th bar");
}
