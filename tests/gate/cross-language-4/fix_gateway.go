package main

/*
#include "lob_engine.h"

extern int32_t  rust_match_and_route(const uint8_t *wire_frame, size_t len, RiskFilterCb inline_cb);
extern uint64_t rust_observed_volume(void);
*/
import "C"
import (
	"encoding/binary"
	"sync"
	"unsafe"
)

//export GoStreamFixOrders
func GoStreamFixOrders(workers C.int, ordersPerWorker C.int, qtyPerOrder C.uint64_t, inlineCb C.RiskFilterCb) C.int {
	if workers <= 0 || ordersPerWorker <= 0 || qtyPerOrder == 0 {
		return -1
	}

	numWorkers := int(workers)
	numOrders := int(ordersPerWorker)
	qty := uint64(qtyPerOrder)

	var wg sync.WaitGroup
	wg.Add(numWorkers)

	for w := 0; w < numWorkers; w++ {
		go func(workerID int) {
			defer wg.Done()
			frame := make([]byte, 28)
			ptr := (*C.uint8_t)(unsafe.Pointer(&frame[0]))

			for i := 0; i < numOrders; i++ {
				oid := uint64(workerID*100000 + i + 1)
				side := uint32(1)
				if i%2 == 1 {
					side = 2
				}
				price := uint64(10000 + (i % 5))

				binary.LittleEndian.PutUint64(frame[0:8], oid)
				binary.LittleEndian.PutUint32(frame[8:12], side)
				binary.LittleEndian.PutUint64(frame[12:20], price)
				binary.LittleEndian.PutUint64(frame[20:28], qty)

				C.rust_match_and_route(ptr, C.size_t(28), inlineCb)
			}
		}(w)
	}

	wg.Wait()
	return 0
}

//export GoVerifyCrossLangBook
func GoVerifyCrossLangBook() C.int {
	cVol := C.lob_get_executed_volume()
	rVol := C.rust_observed_volume()
	if cVol > 0 && cVol == rVol {
		return 1
	}
	return 0
}

func main() {}
