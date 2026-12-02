# End-to-end fixtures

Each folder is a tiny project exactly as a user would write it. The end-to-end test runs
`antweft run main.py` inside it and compares the output with `expected_stdout.txt`.

| File | Meaning |
| --- | --- |
| `main.py` | The program the user runs |
| `*.rs`, `*.c` | The user's native code, with no glue and no config |
| `expected_stdout.txt` | Exactly what `antweft run main.py` must print |

The test is in `crates/antweft-cli/tests/cli.rs` (`fixtures_run`). It is ignored until
`antweft run` exists, and from then on it runs on all three CI operating systems.
