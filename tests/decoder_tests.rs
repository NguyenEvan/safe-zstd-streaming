mod support;

use zstd_streaming::{DecodeError, Decoder, Encoder, WindowLimitError};

// Checks recovery across small input chunks and repeated output-buffer fills.
#[test]
fn a_frame_round_trips_across_input_chunk_sizes() {
    let input = b"request_id=42 status=200\n".repeat(14_000);
    let frame = encode(&input);

    for chunk_size in [1, 17, 4096] {
        let mut decoder = Decoder::new().expect("allocate decoder");
        let mut output = Vec::new();
        for chunk in frame.chunks(chunk_size) {
            decoder
                .push(chunk, &mut output)
                .expect("decode frame chunk");
        }
        decoder.finish(&mut output).expect("finish decoding frame");
        assert_eq!(output, input, "input chunk size {chunk_size}");
    }
}

// Checks that the decoder reads a frame with a checksum from the official CLI.
#[test]
#[ignore = "requires the official zstd CLI on PATH"]
fn decodes_a_frame_produced_by_the_zstd_cli() {
    let input: Vec<u8> = (0..132 * 1024).map(|i| (i % 251) as u8).collect();
    let frame = support::run_zstd(&["--check"], &input);
    let mut decoder = Decoder::new().expect("allocate decoder");
    let mut output = Vec::new();
    for chunk in frame.chunks(23) {
        decoder
            .push(chunk, &mut output)
            .expect("decode CLI frame chunk");
    }
    decoder
        .finish(&mut output)
        .expect("finish decoding CLI frame");
    assert_eq!(output, input);
}

// Checks that a valid empty frame still completes and preserves prior output.
#[test]
fn an_empty_frame_completes_without_appending_bytes() {
    let frame = encode(&[]);
    let mut decoder = Decoder::new().expect("allocate decoder");
    let mut output = b"prefix".to_vec();
    decoder
        .push(&[], &mut output)
        .expect("empty chunk before frame");
    decoder
        .push(&frame, &mut output)
        .expect("decode empty frame");
    decoder
        .push(&[], &mut output)
        .expect("empty chunk after frame");
    decoder.finish(&mut output).expect("finish empty frame");
    assert_eq!(output, b"prefix");
}

// Checks that a partial chunk can succeed, and EOF then reports a missing frame end.
#[test]
fn an_incomplete_frame_reports_truncation_at_eof() {
    let frame = encode(b"content whose frame ends early");
    let mut decoder = Decoder::new().expect("allocate decoder");
    let mut output = Vec::new();
    decoder
        .push(&frame[..frame.len() - 1], &mut output)
        .expect("decode partial chunk");
    assert!(matches!(
        decoder.finish(&mut output),
        Err(DecodeError::TruncatedFrame)
    ));
}

// Checks that EOF before any frame is different from decoding a valid empty frame.
#[test]
fn eof_without_input_reports_truncation() {
    let decoder = Decoder::new().expect("allocate decoder");
    assert!(matches!(
        decoder.finish(&mut Vec::new()),
        Err(DecodeError::TruncatedFrame)
    ));
}

// Checks that remaining bytes in a chunk are rejected at the first frame boundary.
#[test]
fn a_second_frame_in_the_same_chunk_is_trailing_data() {
    let mut frames = encode(b"first frame");
    frames.extend_from_slice(&encode(b"second frame"));

    let mut decoder = Decoder::new().expect("allocate decoder");
    let mut output = Vec::new();
    assert!(matches!(
        decoder.push(&frames, &mut output),
        Err(DecodeError::TrailingData)
    ));
    assert_eq!(output, b"first frame");
}

// Checks that a completed decoder rejects nonempty later chunks and stays unavailable.
#[test]
fn bytes_in_a_later_chunk_are_trailing_data() {
    let frame = encode(b"first frame");
    let mut decoder = Decoder::new().expect("allocate decoder");
    let mut output = Vec::new();
    decoder
        .push(&frame, &mut output)
        .expect("decode first frame");
    assert!(matches!(
        decoder.push(b"trailing", &mut output),
        Err(DecodeError::TrailingData)
    ));
    assert_eq!(output, b"first frame");
    assert!(matches!(
        decoder.finish(&mut output),
        Err(DecodeError::ContextUnavailable)
    ));
}

// Checks that an oversized header is rejected before output for whole and split input.
#[test]
fn a_window_above_the_limit_retires_the_decoder_regardless_of_chunking() {
    let (frame, _) = frame_with_two_kib_window();
    for split_at in [0, 2, 4, 5] {
        let (prefix, rest) = frame.split_at(split_at);
        let mut decoder = Decoder::with_window_log_max(10, None).expect("set 1 KiB limit");
        let mut output = b"prefix".to_vec();
        decoder
            .push(prefix, &mut output)
            .expect("accept incomplete header");
        assert!(matches!(
            decoder.push(rest, &mut output),
            Err(DecodeError::WindowTooLarge)
        ));
        assert_eq!(output, b"prefix");
        assert!(matches!(
            decoder.push(&frame, &mut output),
            Err(DecodeError::ContextUnavailable)
        ));
    }
}

// Checks that a frame at the exact limit decodes, and that zero selects Zstd's default.
#[test]
fn a_window_at_the_limit_is_accepted() {
    let (frame, input) = frame_with_two_kib_window();
    for window_log_max in [11, 0] {
        let mut decoder = Decoder::with_window_log_max(window_log_max, None).expect("set limit");
        let mut output = Vec::new();
        decoder
            .push(&frame, &mut output)
            .expect("decode allowed frame");
        decoder.finish(&mut output).expect("finish allowed frame");
        assert_eq!(output, input);
    }
}

// Checks that Zstd rejects unsupported exponents during decoder setup.
#[test]
fn an_invalid_window_log_is_rejected_at_construction() {
    for invalid in [-1, 9, i32::MAX] {
        assert!(matches!(
            Decoder::with_window_log_max(invalid, None),
            Err(WindowLimitError::InvalidWindowLog(log)) if log == invalid
        ));
    }
}

// Checks that exactly the byte cap succeeds across two output vectors.
#[test]
fn exact_output_limit_allows_frame_completion() {
    let (frame, second_block) = two_block_frame();
    let mut decoder = Decoder::with_window_log_max(11, None)
        .expect("set window limit")
        .with_output_limit(512)
        .expect("set output limit");
    let mut first_output = b"prefix".to_vec();
    decoder
        .push(&frame[..second_block], &mut first_output)
        .expect("decode first block");
    assert_eq!(&first_output[..6], b"prefix");
    assert_eq!(&first_output[6..], &[b'a'; 256]);

    let mut second_output = Vec::new();
    decoder
        .push(&frame[second_block..], &mut second_output)
        .expect("decode last block at the limit");
    decoder
        .finish(&mut second_output)
        .expect("finish at the limit");
    assert_eq!(second_output, [b'b'; 256]);
}

// Checks that replacing the output vector cannot bypass the cap and that the failed decoder cannot retry.
#[test]
fn one_byte_over_the_output_limit_rejects_the_batch_and_retires_the_decoder() {
    let (frame, second_block) = two_block_frame();
    let mut decoder = Decoder::new()
        .expect("allocate decoder")
        .with_output_limit(511)
        .expect("set output limit");
    let mut first_output = Vec::new();
    decoder
        .push(&frame[..second_block], &mut first_output)
        .expect("decode first block within the limit");
    assert_eq!(first_output, [b'a'; 256]);

    let mut second_output = b"prefix".to_vec();
    assert!(matches!(
        decoder.push(&frame[second_block..], &mut second_output),
        Err(DecodeError::OutputLimitExceeded { limit: 511 })
    ));
    assert_eq!(second_output, b"prefix");
    assert!(matches!(
        decoder.push(&frame[second_block..], &mut second_output),
        Err(DecodeError::ContextUnavailable)
    ));
}

// Checks that a newly set cap includes bytes already delivered for the frame.
#[test]
fn setting_an_output_limit_counts_earlier_output() {
    let (frame, second_block) = two_block_frame();
    let mut decoder = Decoder::new().expect("allocate decoder");
    let mut output = Vec::new();
    decoder
        .push(&frame[..second_block], &mut output)
        .expect("decode first block before setting the cap");
    output.clear();
    assert!(matches!(
        decoder.with_output_limit(255),
        Err(DecodeError::OutputLimitExceeded { limit: 255 })
    ));
}

// Checks that a zero output cap allows an empty frame and rejects a nonempty one.
#[test]
fn zero_output_limit_allows_only_empty_output() {
    let mut empty = Decoder::new()
        .expect("allocate decoder")
        .with_output_limit(0)
        .expect("set zero output limit");
    let mut output = Vec::new();
    empty
        .push(&encode(&[]), &mut output)
        .expect("decode empty frame");
    empty.finish(&mut output).expect("finish empty frame");

    let mut nonempty = Decoder::new()
        .expect("allocate decoder")
        .with_output_limit(0)
        .expect("set zero output limit");
    assert!(matches!(
        nonempty.push(&encode(b"a"), &mut output),
        Err(DecodeError::OutputLimitExceeded { limit: 0 })
    ));
    assert!(output.is_empty());
}

fn two_block_frame() -> (Vec<u8>, usize) {
    // 2 KiB window and 512-byte content size (stored as 512 minus 256).
    let mut frame = vec![0x28, 0xb5, 0x2f, 0xfd, 0x40, 0x08, 0x00, 0x01];
    // Two 256-byte raw blocks let each push deliver a known amount of output.
    frame.extend_from_slice(&[0x00, 0x08, 0x00]);
    frame.extend_from_slice(&[b'a'; 256]);
    let second_block = frame.len();
    frame.extend_from_slice(&[0x01, 0x08, 0x00]);
    frame.extend_from_slice(&[b'b'; 256]);
    (frame, second_block)
}

fn frame_with_two_kib_window() -> (Vec<u8>, [u8; 256]) {
    let input = [b'a'; 256];
    // Magic, descriptor for a two-byte content size, 2 KiB window, and content
    // size 256 (stored as size minus 256). The whole output fits in scratch, so
    // Zstd could take the single-pass shortcut if it received the whole frame.
    let mut frame = vec![0x28, 0xb5, 0x2f, 0xfd, 0x40, 0x08, 0x00, 0x00];
    // Last raw block, 256 bytes. The three-byte block header is little-endian.
    frame.extend_from_slice(&[0x01, 0x08, 0x00]);
    frame.extend_from_slice(&input);
    (frame, input)
}

fn encode(input: &[u8]) -> Vec<u8> {
    let mut encoder = Encoder::new().expect("allocate encoder");
    let mut frame = Vec::new();
    encoder.push(input, &mut frame).expect("encode input");
    encoder.finish(&mut frame).expect("finish encoding");
    frame
}
