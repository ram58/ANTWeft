package main

/*
#include "core_ring.h"
#include <stdlib.h>

// Forward declaration of Rust exported symbol linked via Shared Native Core
extern double rust_analyze_buffer(const uint8_t *data, size_t len, double threshold, AnomalyCallback cb);
extern uint64_t rust_observe_core_bytes(void);

// Bridge helper so Go can invoke a C function pointer safely
static inline void invoke_c_callback(AnomalyCallback cb, uint32_t id, double ent, const char *tag) {
    if (cb != NULL) {
        cb(id, ent, tag);
    }
}
*/
import "C"
import (
	"sync"
	"unsafe"
)

// GoConcurrentIngest spawns `workers` goroutines that hammer BOTH C (`core_process_chunk`)
// and Rust (`rust_analyze_buffer`) concurrently while firing context-free callbacks
// from OS threads managed by the Go runtime scheduler (torture-testing Python GIL acquisition).
//
//export GoConcurrentIngest
func GoConcurrentIngest(payload *C.uint8_t, length C.size_t, workers C.int, iterations C.int, cb C.AnomalyCallback) C.uint64_t {
	if payload == nil || length == 0 || workers <= 0 || iterations <= 0 {
		return 0
	}

	// Copy into Go-owned slice once so goroutines don't violate cgo pointer rules
	raw := C.GoBytes(unsafe.Pointer(payload), C.int(length))

	var wg sync.WaitGroup
	numWorkers := int(workers)
	numIters := int(iterations)

	for w := 0; w < numWorkers; w++ {
		wg.Add(1)
		go func(workerID int) {
			defer wg.Done()

			// Allocate C-side buffer to obey strict cgo pointer passing rules
			cBuf := C.CBytes(raw)
			defer C.free(cBuf)

			cTag := C.CString("go-goroutine-alert")
			defer C.free(unsafe.Pointer(cTag))

			for i := 0; i < numIters; i++ {
				var meta C.PacketMeta
				meta.timestamp_ns = C.uint64_t(workerID*10000 + i)

				// Path A: Go -> C shared core
				crc := C.core_process_chunk((*C.uint8_t)(cBuf), length, &meta)

				// Path B: Go -> Rust -> C shared core + callback
				entropy := C.rust_analyze_buffer((*C.uint8_t)(cBuf), length, C.double(6.5), cb)

				// Path C: Direct Go OS-thread -> Python callback every 10th iteration
				if i%10 == 0 && entropy > 5.0 {
					C.invoke_c_callback(cb, crc, entropy, cTag)
				}
			}
		}(w)
	}

	wg.Wait()
	return C.core_get_total_bytes()
}

//export GoCheckSplitBrain
func GoCheckSplitBrain() C.int {
	goSees := C.core_get_total_bytes()
	rustSees := C.rust_observe_core_bytes()
	if goSees == rustSees && goSees > 0 {
		return 1
	}
	return 0
}

func main() {}
