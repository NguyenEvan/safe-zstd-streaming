mod support;

use zstd_streaming::Encoder;

// Checks that moving an encoder lets the new owner drop its native context.
#[test]
fn moved_encoder_can_be_dropped() {
    let original = Encoder::new().expect("context allocation failed");
    let moved = original;
    drop(moved);
}

// Checks that writing an empty frame preserves bytes already in the output vector.
#[test]
fn finishing_appends_an_empty_frame_to_existing_output() {
    let prefix = b"prefix";
    let mut compressed = prefix.to_vec();
    let mut encoder = Encoder::new().expect("context allocation failed");
    encoder.push(&[], &mut compressed).expect("empty chunk");
    assert_eq!(compressed, prefix);

    encoder.finish(&mut compressed).expect("finish empty frame");
    assert!(compressed.starts_with(prefix));
    // Zstd frame magic bytes appear immediately after the existing bytes.
    assert!(compressed[prefix.len()..].starts_with(&[0x28, 0xb5, 0x2f, 0xfd]));
}

// Checks that three pushes and one finish produce a frame the Zstd CLI can decode.
#[test]
#[ignore = "requires the official zstd CLI on PATH"]
fn three_log_chunks_round_trip_through_zstd_cli() {
    let line = b"INFO request_id=42 status=200 path=/health latency_ms=1\n";
    let log_size: usize = 12 * 1024;
    let mut log = line.repeat(log_size.div_ceil(line.len()));
    log.truncate(log_size);

    let mut compressed = Vec::new();
    let mut encoder = Encoder::new().expect("context allocation failed");
    for chunk in log.chunks(4 * 1024) {
        encoder
            .push(chunk, &mut compressed)
            .expect("compress log chunk");
    }
    encoder.finish(&mut compressed).expect("finish log frame");
    assert_eq!(support::run_zstd(&["-d"], &compressed), log);
}

// Checks that repeated scratch-buffer fills during both push and finish preserve every byte.
#[test]
#[ignore = "requires the official zstd CLI on PATH"]
fn large_input_round_trips_across_multiple_output_buffers() {
    let mut state = 0x1234_5678u32;
    let input: Vec<u8> = (0..268 * 1024)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect();

    let mut compressed = Vec::new();
    let mut encoder = Encoder::new().expect("context allocation failed");
    encoder
        .push(&input, &mut compressed)
        .expect("compress binary chunk");
    let bytes_before_finish = compressed.len();
    encoder
        .finish(&mut compressed)
        .expect("finish binary frame");

    // Each operation wrote more than one 4 KiB scratch buffer can hold.
    assert!(bytes_before_finish > 4 * 1024);
    assert!(compressed.len() - bytes_before_finish > 4 * 1024);
    assert_eq!(support::run_zstd(&["-d"], &compressed), input);
}
