use zstd_streaming::{
    CompressionDictionary, DecodeError, Decoder, DictionaryError, Encoder, WindowLimitError,
};

// Trained from synthetic request logs with zstd --train --maxdict=1024 --dictID=44123.
const FORMATTED_DICTIONARY: &[u8] = include_bytes!("data/sample-logs.dict");

// Checks copies of caller bytes, ID-less frames, and reuse across separate encoders.
#[test]
fn one_raw_dictionary_round_trips_two_idless_frames() {
    let mut state = 0x1234_5678u32;
    let bytes: Vec<u8> = (0..4096)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect();
    let dictionary = {
        let supplied = bytes.clone();
        CompressionDictionary::new(&supplied).expect("prepare raw dictionary")
    };

    for input in [&bytes[128..1810], &bytes[911..3182]] {
        let frame = encode(input, &dictionary);
        // The low two bits of the header descriptor say how many ID bytes follow.
        assert_eq!(frame[4] & 0b11, 0);
        assert_eq!(decode(&frame, &bytes), input);

        // These inputs match the raw dictionary, so the frame depends on it.
        let mut decoder = Decoder::new().expect("allocate decoder without dictionary");
        assert!(matches!(
            decoder.push(&frame, &mut Vec::new()),
            Err(DecodeError::Zstd(_))
        ));
    }
}

// Checks that a dictionary ID error in a later chunk blocks retrying the decoder.
#[test]
fn an_advertised_dictionary_id_must_match() {
    let dictionary =
        CompressionDictionary::new(FORMATTED_DICTIONARY).expect("prepare formatted dictionary");
    let input =
        b"INFO request_id=7 status=200 path=/health latency_ms=8 region=us-east\n".repeat(4);
    let frame = encode(&input, &dictionary);
    assert_eq!(decode(&frame, FORMATTED_DICTIONARY), input);

    let mut different_id = FORMATTED_DICTIONARY.to_vec();
    // The four bytes after the dictionary magic number store its ID in little-endian order.
    different_id[4..8].copy_from_slice(&44124u32.to_le_bytes());
    let missing = Decoder::new().expect("allocate decoder without dictionary");
    let mismatched = Decoder::with_dictionary(&different_id).expect("load different dictionary ID");

    for mut decoder in [missing, mismatched] {
        let mut output = Vec::new();
        // The first chunk ends at the magic number, before the advertised ID.
        let (magic, rest) = frame.split_at(4);
        decoder
            .push(magic, &mut output)
            .expect("accept the prefix before the dictionary ID");
        assert!(matches!(
            decoder.push(rest, &mut output),
            Err(DecodeError::Zstd(_))
        ));
        assert!(output.is_empty());
        assert!(matches!(
            decoder.push(&frame, &mut output),
            Err(DecodeError::ContextUnavailable)
        ));
    }
}

// Checks that a formatted dictionary missing its tables fails during setup.
#[test]
fn a_truncated_formatted_dictionary_is_rejected_during_setup() {
    let header_only = &FORMATTED_DICTIONARY[..8];
    assert!(matches!(
        CompressionDictionary::new(header_only),
        Err(DictionaryError::PreparationFailed)
    ));
    assert!(matches!(
        Decoder::with_dictionary(header_only),
        Err(DictionaryError::SetupFailed(_))
    ));
    assert!(matches!(
        Decoder::with_window_log_max(27, Some(header_only)),
        Err(WindowLimitError::Dictionary(DictionaryError::SetupFailed(
            _
        )))
    ));
}

// Checks that one decoder can enforce a window limit and use a supplied dictionary.
#[test]
fn a_window_limited_decoder_can_decode_with_a_dictionary() {
    let dictionary =
        CompressionDictionary::new(FORMATTED_DICTIONARY).expect("prepare formatted dictionary");
    let input = b"INFO request_id=7 status=200 path=/health latency_ms=8 region=us-east\n";
    let frame = encode(input, &dictionary);
    let mut decoder = Decoder::with_window_log_max(27, Some(FORMATTED_DICTIONARY))
        .expect("set limit and load dictionary");
    let mut output = Vec::new();
    decoder
        .push(&frame, &mut output)
        .expect("decode dictionary frame");
    decoder
        .finish(&mut output)
        .expect("finish dictionary frame");
    assert_eq!(output, input);
}

fn encode(input: &[u8], dictionary: &CompressionDictionary) -> Vec<u8> {
    let mut encoder = Encoder::with_dictionary(dictionary).expect("attach compression dictionary");
    let mut frame = Vec::new();
    for chunk in input.chunks(257) {
        encoder
            .push(chunk, &mut frame)
            .expect("encode dictionary chunk");
    }
    encoder.finish(&mut frame).expect("finish dictionary frame");
    frame
}

fn decode(frame: &[u8], bytes: &[u8]) -> Vec<u8> {
    let mut decoder = {
        let supplied = bytes.to_vec();
        Decoder::with_dictionary(&supplied).expect("load decompression dictionary")
    };
    let mut output = Vec::new();
    for chunk in frame.chunks(7) {
        decoder
            .push(chunk, &mut output)
            .expect("decode dictionary chunk");
    }
    decoder
        .finish(&mut output)
        .expect("finish dictionary decoding");
    output
}
