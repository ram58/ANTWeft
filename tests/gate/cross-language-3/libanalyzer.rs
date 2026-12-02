// antweft: edition = "2021"

use std::ffi::c_char;
use std::slice;

#[repr(C)]
#[derive(Copy, Clone)]
pub struct PacketMeta {
    pub packet_id: u64,
    pub crc32: u32,
    pub payload_len: u32,
    pub risk_score: f64,
}

#[repr(C)]
pub struct AnalysisReport {
    pub packet_id: u64,
    pub shannon_entropy: f64,
    pub combined_risk: f64,
    pub flagged: i32,
}

pub type AnomalyCallback = extern "C" fn(u64, f64, *const c_char);

extern "C" {
    fn core_get_total_bytes() -> u64;
    fn core_process_chunk(buf: *const u8, len: usize, out_meta: *mut PacketMeta) -> i32;
    fn core_fire_hook_if_high_risk(meta: PacketMeta, tag: *const c_char);
}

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

    let mut meta = PacketMeta {
        packet_id: 0,
        crc32: 0,
        payload_len: 0,
        risk_score: 0.0,
    };

    let rc = unsafe { core_process_chunk(data, len, &mut meta) };
    if rc != 0 {
        return -2.0;
    }

    let bytes = unsafe { slice::from_raw_parts(data, len) };
    let mut counts = [0usize; 256];
    for &b in bytes {
        counts[b as usize] += 1;
    }

    let len_f = len as f64;
    let mut entropy = 0.0;
    for &c in &counts {
        if c > 0 {
            let p = (c as f64) / len_f;
            entropy -= p * p.log2();
        }
    }

    if entropy >= threshold {
        if let Some(callback) = cb {
            let src = b"rust-analyzer\0";
            callback(meta.packet_id, entropy, src.as_ptr() as *const c_char);
        }
        let tag = b"rust-escalated\0";
        unsafe { core_fire_hook_if_high_risk(meta, tag.as_ptr() as *const c_char) };
    }

    entropy
}

#[no_mangle]
pub extern "C" fn rust_create_report(
    data: *const u8,
    len: usize,
    threshold: f64,
) -> *mut AnalysisReport {
    let entropy = rust_analyze_buffer(data, len, threshold, None);
    if entropy < 0.0 {
        return std::ptr::null_mut();
    }

    let mut meta = PacketMeta {
        packet_id: 0,
        crc32: 0,
        payload_len: 0,
        risk_score: 0.0,
    };
    unsafe { core_process_chunk(data, len, &mut meta) };

    let report = Box::new(AnalysisReport {
        packet_id: meta.packet_id,
        shannon_entropy: entropy,
        combined_risk: (entropy / 8.0 + meta.risk_score) * 0.5,
        flagged: if entropy >= threshold { 1 } else { 0 },
    });
    Box::into_raw(report)
}

#[no_mangle]
pub extern "C" fn rust_free_report(ptr: *mut AnalysisReport) {
    if !ptr.is_null() {
        unsafe {
            drop(Box::from_raw(ptr));
        }
    }
}

#[no_mangle]
pub extern "C" fn rust_observe_core_bytes() -> u64 {
    unsafe { core_get_total_bytes() }
}
