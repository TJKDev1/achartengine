use alloc::string::String;

use super::{Clipboard, MemoryClipboard};

#[test]
fn a_memory_clipboard_reads_back_what_was_written_and_nothing_before() {
    let mut clipboard = MemoryClipboard::default();
    assert_eq!(clipboard.read_text(), Ok(None), "empty");
    assert_eq!(clipboard.write_text("BTC"), Ok(()));
    assert_eq!(clipboard.read_text(), Ok(Some(String::from("BTC"))));
    assert_eq!(clipboard.write_text("ETH"), Ok(()));
    assert_eq!(
        clipboard.read_text(),
        Ok(Some(String::from("ETH"))),
        "in place of what it held"
    );
}
