use super::Reader;

#[test]
fn a_claimed_length_reserves_no_more_than_the_bytes_left() {
    let bytes = [0; 16];
    let reader = Reader::new(&bytes);
    // 16 bytes hold two u64s, whatever length the message claims.
    let capacity = reader.vec_for::<u64>(1_000_000).capacity();
    assert!((2..1_000_000).contains(&capacity), "{capacity}");
    assert!(reader.vec_for::<u64>(1).capacity() >= 1);
    // Sizing room for a zero-sized type mustn't divide by zero.
    assert_eq!(reader.vec_for::<()>(5).capacity(), usize::MAX);
}
