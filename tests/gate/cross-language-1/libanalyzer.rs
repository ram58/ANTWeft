// antweft: edition = "2021"
use std::ffi::CString;
use std::os::raw::c_char;
use std::slice;

#[repr(C, align(8))]
#[derive(Debug, Copy, Clone)]
pub struct PacketMeta {
    pub packet_id: u64,
    pub checksum: u32,
    pub flags: u16,
    pub severity: u8,
    pub reserved: u8,
    pub entropy_score: f64,
}

pub type AnomalyCallback = extern "C" fn(meta: *const PacketMeta, tag: *const c_char);

// External symbols from C common library (libcore_ring)
extern "C" {
    fn core_process_chunk(data: *const u8, len: usize, seed: u32) -> u32;
    fn core_get_global_counter() -> u64;
    fn core_dispatch_alert(meta: *const PacketMeta, tag: *const c_char, cb: AnomalyCallback);
}

/// Computes Shannon entropy + calls C common function + fires callback across FFI
#[no_mangle]
pub extern "C" fn rust_analyze_payload(
    packet_id: u64,
    data: *const u8,
    len: usize,
    cb: Option<AnomalyCallback>,
) -> PacketMeta {
    if data.is_null() || len == 0 {
        return PacketMeta {
            packet_id,
            checksum: 0,
            flags: 0xDEAD,
            severity: 0,
            reserved: 0,
            entropy_score: 0.0,
        };
    }

    let bytes = unsafe { slice::from_raw_parts(data, len) };

    // 1. Call common C function
    let checksum = unsafe { core_process_chunk(data, len, 0xCAFEBABE) };

    // 2. Calculate Shannon entropy
    let mut counts = [0usize; 256];
    for &b in bytes {
        counts[b as usize] += 1;
    }
    let len_f = len as f64;
    let mut entropy = 0.0f64;
    for &c in &counts {
        if c > 0 {
            let p = (c as f64) / len_f;
            entropy -= p * p.log2();
        }
    }

    let severity = if entropy > 7.2 {
        3 // CRITICAL
    } else if entropy > 5.0 {
        2 // WARN
    } else {
        1 // INFO
    };

    let meta = PacketMeta {
        packet_id,
        checksum,
        flags: 0x0001,
        severity,
        reserved: 0,
        entropy_score: entropy,
    };

    // 3. Trigger callback down into C -> back up to Python/Go
    if severity >= 2 {
        if let Some(callback_fn) = cb {
            let tag = CString::new("RUST_HIGH_ENTROPY_DETECTED").unwrap();
            unsafe {
                core_dispatch_alert(&meta as *const PacketMeta, tag.as_ptr(), callback_fn);
            }
        }
    }

    meta
}

#[no_mangle]
pub extern "C" fn rust_read_c_global_counter() -> u64 {
    unsafe { core_get_global_counter() }
}
