# Pentimento native C interface v1

Use the synchronous shared library for trusted native code that needs a persistent scene and direct access to linear pixels or encoded frames. The initial target is C11 on Linux x86-64. Build the header and shared object from the same checkout. Other platforms and distribution packages are unqualified. The [Rust renderer](../../crates/renderer/README.md) remains independent of this adapter.

## Compile and verify

From the repository root with Rust 1.99.1 and GCC, build the library and run the [C consumer](contract.c). Add `--no-default-features` to the Cargo commands to exclude wgpu. Use `--release` and `target/release` in place of the CI profile and directory for optimized rendering.

```sh
cargo +1.99.1 test --locked --profile ci -p pentimento-renderer-c
cargo +1.99.1 build --locked --profile ci -p pentimento-renderer-c
gcc -std=c11 -Wall -Wextra -Werror -O1 -g -fno-omit-frame-pointer \
  -fsanitize=address,undefined -no-pie -Ibindings/c/include bindings/c/contract.c \
  -pthread -Ltarget/ci -lpentimento_renderer_c -Wl,-rpath,"$PWD/target/ci" \
  -o target/ci/test-renderer-c
target/ci/test-renderer-c
```

The test instruments the C consumer. It checks the header layout, UTF-8 and envelope errors, thread affinity, state reuse, signed floating-point output transport, invalidation and double close. The Rust tests cover handle ownership and unwinding. The shared library itself uses the standard Rust build.

## Call sequence

Use [pentimento_renderer.h](include/pentimento_renderer.h) with normal C alignment. Every function is synchronous. One host thread may create multiple independent sessions. A session stays on its creating thread and expires at close or thread exit. Never unload the library with active sessions, threads executing it or outstanding borrows. The interface provides no isolation from process aborts, memory exhaustion or caller misuse.

1. Open a session with `pentimento_v1_open()`. Zero means the session is unavailable. Keep the returned nonzero integer opaque.
2. Call `pentimento_v1_reserve(id, length)` with 1 to 16,777,216 bytes. Check the status before copying one exact UTF-8 [v1 request](../../docs/render-agent.md#exchange) into the writable buffer. Exclude any C terminator. A new reservation cancels the old one.
3. Call `pentimento_v1_submit(id)` once. A successful transport returns a borrowed JSON reply. Parse precisely its byte count, including the request ID and the `result` or `error` field. The renderer retains the protocol's command-specific errors. A malformed envelope can return a JSON error even when the ABI status is zero.
4. For `rgba32f` or `exr_chunks`, use the result's integer handle with `pentimento_v1_output(id, handle)`. This borrows the entire file or little-endian premultiplied RGBA32F buffer without base64 or extra copies. Use memcpy into aligned floats before interpreting individual channels. Use the protocol's `release` command when finished.
5. Repeat requests against the prepared scene or call `pentimento_v1_close(id)` once.

All buffers belong to the library. A borrow ends **before the next call on the same session**, including failed calls. Never access a previous pointer after that boundary, free library memory, write to read-only data, pass buffers to other threads or call back into the session during an operation. No foreign allocation is turned into a Rust reference. Only the versioned symbol exports require unsafe attributes.

| ABI status | Meaning | Recovery |
| --- | --- | --- |
| PEN_OK | Transport succeeded | Inspect the result |
| PEN_INVALID | Empty reservation, missing request or invalid UTF-8 | Reserve a fresh request |
| PEN_EXPIRED | Wrong thread, unknown session or expired output | Use the original thread and a live session or output |
| PEN_LIMIT | Buffer size exceeds limits | Reduce size or use staged uploads |
| PEN_UNAVAILABLE | Thread-local storage or request allocation unavailable | Retry with available resources |
| PEN_PANIC | Caught unwinding Rust panic | Discard the handle |
