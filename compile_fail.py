"""Check ownership and borrow errors. Run with `py compile_fail.py`."""

import pathlib
import re
import subprocess


def check_example(example: str, expected_code: str) -> bool:
    result = subprocess.run(
        [
            "cargo", "build", "--locked", "--example", example,
            "--features", "compile-fail", "--message-format", "short",
        ],
        cwd=pathlib.Path(__file__).resolve().parent,
        capture_output=True,
        text=True,
    )
    output = result.stdout + result.stderr
    codes = set(re.findall(r"error\[(E\d{4})\]", output))
    if result.returncode != 0 and codes == {expected_code}:
        print(f"ok   {example} rejected with {expected_code}")
        return True

    print(output, end="")
    print(f"FAIL {example} expected rejection with {expected_code}")
    return False


def main() -> int:
    examples = (
        ("cf_drop_moved_encoder", "E0382"),
        ("cf_push_after_finish", "E0382"),
        ("cf_push_after_decoder_finish", "E0382"),
        ("cf_drop_dictionary_before_encoder", "E0505"),
    )
    results = [check_example(example, code) for example, code in examples]
    return 0 if all(results) else 1


if __name__ == "__main__":
    raise SystemExit(main())
