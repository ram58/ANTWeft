package main

/*
#cgo CFLAGS: -I.
#cgo LDFLAGS: -L. -lcore_ring -lanalyzer
#include "core_ring.h"

// Forward declarations for Rust FFI symbols
extern PacketMeta rust_analyze_payload(uint64_t packet_id, const uint8_t* data, size_t len, AnomalyCallback cb);
extern uint64_t rust_read_c_global_counter(void);
*/
import "C"
import (
	"sync"
	"unsafe"
)

//export GoIngestBatch
func GoIngestBatch(
	numWorkers C.int,
	iterations C.int,
	payload *C.uint8_t,
	payloadLen C.size_t,
	pyCallback C.AnomalyCallback,
) C.uint64_t {
	workers := int(numWorkers)
	iters := int(iterations)
	if workers <= 0 {
		workers = 1
	}

	var wg sync.WaitGroup
	var mu sync.Mutex
	var combinedHash uint64

	wg.Add(workers)
	for w := 0; w < workers; w++ {
		go func(workerID int) {
			defer wg.Done()
			for i := 0; i < iters; i++ {
				pktID := C.uint64_t(workerID*100000 + i)

				// 1. Go directly calls common C function
				cHash := C.core_process_chunk(payload, payloadLen, C.uint32_t(workerID))

				// 2. Go calls Rust analyzer (which ALSO calls common C function + fires Python callback)
				meta := C.rust_analyze_payload(pktID, payload, payloadLen, pyCallback)

				mu.Lock()
				combinedHash ^= uint64(cHash) ^ uint64(meta.checksum)
				mu.Unlock()
			}
		}(w)
	}
	wg.Wait()

	// Verify shared C global state consistency between Go and Rust
	// Other callers may still be adding to the counter, so Rust's reading must fall between two
	// readings through Go; a separate copy of the counter would fall outside them.
	goBefore := uint64(C.core_get_global_counter())
	rustSeen := uint64(C.rust_read_c_global_counter())
	goAfter := uint64(C.core_get_global_counter())
	if rustSeen < goBefore || rustSeen > goAfter {
		// Split-brain static linking detected! Return sentinel error code
		return C.uint64_t(0xFFFFFFFFFFFFFFFF)
	}

	return C.uint64_t(combinedHash ^ uint64(unsafe.Sizeof(C.PacketMeta{})))
}

func main() {}
