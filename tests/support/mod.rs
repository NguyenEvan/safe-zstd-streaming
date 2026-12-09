use std::io::Write;
use std::process::{Command, Stdio};
use std::thread;

pub(super) fn run_zstd(args: &[&str], input: &[u8]) -> Vec<u8> {
    let mut child = Command::new("zstd")
        .args(["-q", "-c"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start the official zstd CLI");
    let mut stdin = child.stdin.take().expect("open zstd stdin");

    thread::scope(|scope| {
        let writer = scope.spawn(move || stdin.write_all(input));
        let result = child.wait_with_output().expect("read zstd CLI output");
        let write_result = writer.join().expect("join zstd stdin writer");
        assert!(
            result.status.success(),
            "zstd failed: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        write_result.expect("write input to zstd CLI");
        result.stdout
    })
}
