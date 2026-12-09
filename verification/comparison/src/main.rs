use std::error::Error;
use std::hint::black_box;
use std::io::Write;
use std::time::{Duration, Instant};
use zstd_streaming::{Decoder, Encoder};

const CHUNK_SIZE: usize = 4096;
const SAMPLES: usize = 21;
type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn main() -> Result<()> {
    let version = zstd::zstd_safe::version_number();
    assert_eq!(version, 10600, "the comparison must use Zstd 1.6.0");
    let mut input = Vec::new();
    for index in 0..65_536 {
        writeln!(
            input,
            "INFO request_id={index:05} status=200 path=/health latency_ms={}",
            index % 31
        )?;
    }

    let wrapper = encode_wrapper(&input)?;
    let reference = encode_reference(&input)?;
    assert!(zstd::stream::decode_all(wrapper.as_slice())? == input);
    let mut decoder = Decoder::new()?;
    let mut decoded = Vec::new();
    for chunk in reference.chunks(CHUNK_SIZE) {
        decoder.push(chunk, &mut decoded)?;
    }
    decoder.finish(&mut decoded)?;
    assert!(decoded == input);

    let mut wrapper_times = Vec::with_capacity(SAMPLES);
    let mut reference_times = Vec::with_capacity(SAMPLES);
    for sample in 0..SAMPLES {
        if sample % 2 == 0 {
            wrapper_times.push(measure(encode_wrapper, &input, wrapper.len())?);
            reference_times.push(measure(encode_reference, &input, reference.len())?);
        } else {
            reference_times.push(measure(encode_reference, &input, reference.len())?);
            wrapper_times.push(measure(encode_wrapper, &input, wrapper.len())?);
        }
    }

    println!("Both wrappers decoded the other's frame byte for byte.");
    println!(
        "Zstd 1.6.0, {} bytes, {CHUNK_SIZE}-byte input chunks, {SAMPLES} samples",
        input.len()
    );
    report(
        "Project wrapper",
        &mut wrapper_times,
        input.len(),
        wrapper.len(),
    );
    report(
        "zstd 0.13.3",
        &mut reference_times,
        input.len(),
        reference.len(),
    );
    Ok(())
}

fn encode_wrapper(input: &[u8]) -> Result<Vec<u8>> {
    let mut encoder = Encoder::new()?;
    let mut frame = Vec::new();
    for chunk in input.chunks(CHUNK_SIZE) {
        encoder.push(chunk, &mut frame)?;
    }
    encoder.finish(&mut frame)?;
    Ok(frame)
}

fn encode_reference(input: &[u8]) -> Result<Vec<u8>> {
    let mut encoder = zstd::stream::write::Encoder::new(Vec::new(), 0)?;
    for chunk in input.chunks(CHUNK_SIZE) {
        encoder.write_all(chunk)?;
    }
    Ok(encoder.finish()?)
}

fn measure(
    encode: fn(&[u8]) -> Result<Vec<u8>>,
    input: &[u8],
    expected_size: usize,
) -> Result<Duration> {
    let start = Instant::now();
    let result = encode(black_box(input))?;
    let elapsed = start.elapsed();
    assert_eq!(black_box(result).len(), expected_size);
    Ok(elapsed)
}

fn report(name: &str, samples: &mut [Duration], input_size: usize, compressed_size: usize) {
    samples.sort_unstable();
    let median = samples[samples.len() / 2].as_secs_f64();
    let throughput = (input_size as f64 / (1024.0 * 1024.0)) / median;
    println!(
        "{name}: {:.2} ms median, {throughput:.1} MiB/s, {compressed_size} compressed bytes",
        median * 1000.0
    );
}
