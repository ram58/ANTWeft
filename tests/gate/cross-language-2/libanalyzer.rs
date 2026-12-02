// antweft: edition = "2021"
use std::ffi::CStr;
use std::os::raw::{c_char, c_double, c_uint};
use std::slice;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PacketMeta {
    pub timestamp_ns: u64,
    pub packet_id: u32,
    pub flags: u32,
    pub risk_score: f64,
}

// Context-free callback signature (tests Gap #4)
pub type AnomalyCallback = extern "C" fn(packet_id: c_uint, entropy: c_double, tag: *const c_char);

// Links to the single Shared Native Core (tests Gap #3)
extern "C" {
    fn core_process_chunk(data: *const u8, len: usize, out_meta: *mut PacketMeta) -> u32;
    fn core_get_total_bytes() -> u64;
    fn core_fire_hook_if_high_risk(meta: *const PacketMeta, tag: *const c_char);
}

/// Tests Gap #5: (*const u8, usize) slice pair marshaling from Python `bytes`
/// Tests Gap #4: Context-free callback invoked from Rust
/// Tests Gap #3: Calling into shared C library and reading shared atomic state
#[no_mangle]
pub extern "C" fn rust_analyze_buffer(
    data: *const u8,
    len: usize,
    threshold: f64,
    cb: Option<AnomalyCallback>,
) -> f64 {
    if data.is_null() || len == 0 {
        return -1.0;
    }

    let bytes = unsafe { slice::from_raw_parts(data, len) };

    let mut meta = PacketMeta {
        timestamp_ns: 1_760_000_000,
        packet_id: 0,
        flags: 0,
        risk_score: 0.0,
    };

    // 1. Call shared C core
    let crc = unsafe { core_process_chunk(data, len, &mut meta as *mut PacketMeta) };

    // 2. Compute Shannon entropy
    let mut counts = [0usize; 256];
    for &b in bytes {
        counts[b as usize] += 1;
    }

    let n = len as f64;
    let mut entropy = 0.0f64;
    for &c in &counts {
        if c > 0 {
            let p = (c as f64) / n;
            entropy -= p * p.log2();
        }
    }

    meta.risk_score = (entropy / 8.0).min(1.0);

    // 3. Trigger direct Rust -> Python callback if entropy exceeds threshold
    if entropy >= threshold {
        if let Some(callback) = cb {
            let tag = b"rust-entropy-spike\0";
            callback(crc, entropy, tag.as_ptr() as *const c_char);
        }
        let core_tag = b"rust-escalated-to-core\0";
        unsafe {
            core_fire_hook_if_high_risk(&meta as *const PacketMeta, core_tag.as_ptr() as *const c_char);
        }
    }

    entropy
}

#[no_mangle]
pub extern "C" fn rust_observe_core_bytes() -> u64 {
    unsafe { core_get_total_bytes() }
}
