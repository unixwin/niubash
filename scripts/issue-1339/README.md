# Windows one-shot memory sample

Use a clean Windows x64 test VM with CPython 3.11+ and trusted niu.exe and
node.exe (Node 24). From this directory, substitute your own test binaries.

    python -m unittest -v test_fixture
    python -I sample.py bin/niu.exe bin/node.exe

The first command checks structure layout and mocked failure paths.
The second runs one fixed, small Node assertion via niu -c with NUL stdin.
The job allows 512 MiB total commit and four active processes. The observer
stops after five seconds and polls about every 50 ms. Keep JSON lines local.
Exit 0 requires a successful marker and samples from both processes.
Exit 1 includes missed samples or a platform mismatch. Exit 2 indicates
a setup or sampling error or timeout. Job peak is an aggregate.

Windows execution remains unverified. This fixture measures a normal baseline.
