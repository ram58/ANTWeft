package main

/*
#include "core_ring.h"

typedef struct {
    uint64_t packet_id;
    double   shannon_entropy;
    double   combined_risk;
    int32_t  flagged;
} AnalysisReport;

extern double          rust_analyze_buffer(const uint8_t *data, size_t len, double threshold, AnomalyCallback cb);
extern AnalysisReport* rust_create_report(const uint8_t *data, size_t len, double threshold);
extern void            rust_free_report(AnalysisReport *ptr);
extern uint64_t        rust_observe_core_bytes(void);
*/
import "C"
import (
	"sync"
	"unsafe"
)

//export GoConcurrentIngest
func GoConcurrentIngest(payload *C.uint8_t, length C.size_t, workers C.int, iterations C.int, cb C.AnomalyCallback) C.int {
	if payload == nil || length == 0 || workers <= 0 || iterations <= 0 {
		return -1
	}

	buf := C.GoBytes(unsafe.Pointer(payload), C.int(length))
	numWorkers := int(workers)
	numIters := int(iterations)

	var wg sync.WaitGroup
	wg.Add(numWorkers)

	for w := 0; w < numWorkers; w++ {
		go func(workerID int) {
			defer wg.Done()
			localBuf := make([]byte, len(buf))
			copy(localBuf, buf)
			ptr := (*C.uint8_t)(unsafe.Pointer(&localBuf[0]))

			for i := 0; i < numIters; i++ {
				var meta C.PacketMeta
				C.core_process_chunk(ptr, length, &meta)
				C.rust_analyze_buffer(ptr, length, C.double(7.0), cb)

				rep := C.rust_create_report(ptr, length, C.double(7.0))
				if rep != nil {
					C.rust_free_report(rep)
				}
			}
		}(w)
	}

	wg.Wait()
	return 0
}

//export GoCheckSplitBrain
func GoCheckSplitBrain() C.int {
	cBytes := C.core_get_total_bytes()
	rBytes := C.rust_observe_core_bytes()
	if cBytes > 0 && cBytes == rBytes {
		return 1
	}
	return 0
}

func main() {}
