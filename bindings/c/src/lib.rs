//! Synchronous C ABI v1. See ../include/pentimento_renderer.h.
//!
//! The foreign caller supplies only integers. Rust owns all allocations. A
//! caller may fill only the initialized input returned by reserve, within its
//! exact length. All borrows expire before the next call for that session.
//! Operations on a session stay on its creating thread, without re-entry.
//! Release by closing the session or exiting the owning thread. No pointer
//! received from foreign code is dereferenced. No renderer callbacks escape.
//!
//! Export names are reserved by this library. The unsafe attributes below
//! only opt into those symbols, which cannot be named with safe Rust exports.
#![deny(unsafe_code)]
#![cfg(not(target_arch = "wasm32"))]

use pentimento_renderer::agent::{MAX_REQUEST_BYTES, Session};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::atomic::{AtomicU64, Ordering},
};

const INVALID: u32 = 1;
const EXPIRED: u32 = 2;
const LIMIT: u32 = 3;
const UNAVAILABLE: u32 = 4;
const PANIC: u32 = 5;

#[derive(Default)]
struct Context {
    worker: Session,
    request: Vec<u8>,
    reply: String,
}

thread_local! {
    static SESSIONS: RefCell<BTreeMap<u64,Box<Context>>> = const { RefCell::new(BTreeMap::new()) };
}
static NEXT: AtomicU64 = AtomicU64::new(1);

#[repr(C)]
pub struct Buffer<P> {
    status: u32,
    size: u32,
    data: P,
}

type Input = Buffer<*mut u8>;
type Output = Buffer<*const u8>;

impl<P: Default> Buffer<P> {
    fn error(status: u32) -> Self {
        Self {
            status,
            size: 0,
            data: P::default(),
        }
    }
}

impl Output {
    fn read(bytes: &[u8]) -> Result<Self, u32> {
        Ok(Self {
            status: 0,
            size: u32::try_from(bytes.len()).map_err(|_| LIMIT)?,
            data: bytes.as_ptr(),
        })
    }
}

// Remove the context during execution. Re-entry cannot alias its state and
// an unwinding operation permanently retires the affected session.
fn access<P: Default>(
    id: u64,
    action: impl FnOnce(&mut Context) -> Result<Buffer<P>, u32>,
) -> Buffer<P> {
    catch_unwind(AssertUnwindSafe(|| {
        SESSIONS
            .try_with(|sessions| {
                let Some(mut ctx) = sessions.borrow_mut().remove(&id) else {
                    return Buffer::error(EXPIRED);
                };
                let result = action(&mut ctx).unwrap_or_else(Buffer::error);
                sessions.borrow_mut().insert(id, ctx);
                result
            })
            .unwrap_or_else(|_| Buffer::error(UNAVAILABLE))
    }))
    .unwrap_or_else(|_| Buffer::error(PANIC))
}

// SAFETY: The unique versioned symbol matches the C header's uint64_t(void).
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn pentimento_v1_open() -> u64 {
    catch_unwind(|| {
        let Ok(id) = NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        else {
            return 0;
        };
        SESSIONS
            .try_with(|s| {
                s.borrow_mut().insert(id, Box::default());
                id
            })
            .unwrap_or(0)
    })
    .unwrap_or(0)
}

// SAFETY: This library alone exports this versioned name and the signature
// matches the header. The caller never supplies a pointer for deallocation.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn pentimento_v1_close(id: u64) -> u32 {
    catch_unwind(|| {
        SESSIONS
            .try_with(|s| {
                let old = s.borrow_mut().remove(&id);
                if old.is_some() { 0 } else { EXPIRED }
            })
            .unwrap_or(UNAVAILABLE)
    })
    .unwrap_or(PANIC)
}

// SAFETY: This versioned symbol is unique and returns the header's repr(C)
// writable buffer. Only Rust-owned initialized request bytes are exposed.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn pentimento_v1_reserve(id: u64, size: u32) -> Input {
    access(id, |ctx| {
        ctx.request.clear();
        let n = usize::try_from(size).map_err(|_| LIMIT)?;
        if n == 0 {
            return Err(INVALID);
        }
        if n > MAX_REQUEST_BYTES {
            return Err(LIMIT);
        }
        ctx.request.try_reserve(n).map_err(|_| UNAVAILABLE)?;
        ctx.request.resize(n, 0);
        Ok(Input {
            status: 0,
            size,
            data: ctx.request.as_mut_ptr(),
        })
    })
}

// SAFETY: The name is reserved for this exact uint64_t to repr(C) export.
// The read-only output remains owned by the session until its next call.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn pentimento_v1_submit(id: u64) -> Output {
    access(id, |ctx| {
        let bytes = std::mem::take(&mut ctx.request);
        if bytes.is_empty() {
            return Err(INVALID);
        }
        let request = std::str::from_utf8(&bytes).map_err(|_| INVALID)?;
        ctx.reply = ctx.worker.request_json(request);
        ctx.request = bytes;
        ctx.request.clear();
        Output::read(ctx.reply.as_bytes())
    })
}

// SAFETY: This unique name matches the header's two uint64_t parameters
// and read-only repr(C) result. The renderer retains the output allocation.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn pentimento_v1_output(id: u64, handle: u64) -> Output {
    access(id, |ctx| {
        ctx.request.clear();
        Output::read(ctx.worker.output_bytes(handle).ok_or(EXPIRED)?)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thread_affinity_and_expiration() {
        let id = pentimento_v1_open();
        assert_ne!(id, 0);
        assert_eq!(
            std::thread::spawn(move || pentimento_v1_close(id))
                .join()
                .unwrap(),
            EXPIRED
        );
        assert_eq!(pentimento_v1_reserve(id, 0).status, INVALID);
        assert_eq!(pentimento_v1_reserve(id, u32::MAX).status, LIMIT);
        assert_eq!(pentimento_v1_submit(id).status, INVALID);
        assert_eq!(pentimento_v1_output(id, 1).status, EXPIRED);
        assert_eq!(pentimento_v1_close(id), 0);
        assert_eq!(pentimento_v1_close(id), EXPIRED);
    }

    #[test]
    fn unwinding_retires_only_the_affected_context() {
        let id = pentimento_v1_open();
        let other = pentimento_v1_open();
        let result: Output = access(id, |_| panic!("simulated failure"));
        assert_eq!(result.status, PANIC);
        assert_eq!(pentimento_v1_close(id), EXPIRED);
        assert_eq!(pentimento_v1_close(other), 0);
    }
}
