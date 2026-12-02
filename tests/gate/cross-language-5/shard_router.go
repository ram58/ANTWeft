package main

/*
#include "vector_core.hpp"

extern float    rust_hnsw_rerank(const float* query, size_t query_len, const float* candidate, size_t candidate_len, ProgressCb on_progress);
extern uint64_t rust_observed_queries(void);
*/
import "C"
import (
	"sync"
	"unsafe"
)

//export GoDistributedSearch
func GoDistributedSearch(
	query *C.float,
	queryLen C.size_t,
	workers C.int,
	itersPerWorker C.int,
	onProgress C.ProgressCb,
) C.int {
	if query == nil || queryLen == 0 || workers <= 0 || itersPerWorker <= 0 {
		return -1
	}

	n := int(queryLen)
	srcSlice := unsafe.Slice((*float32)(unsafe.Pointer(query)), n)
	baseCopy := make([]float32, n)
	copy(baseCopy, srcSlice)

	numWorkers := int(workers)
	numIters := int(itersPerWorker)

	var wg sync.WaitGroup
	wg.Add(numWorkers)

	for w := 0; w < numWorkers; w++ {
		go func() {
			defer wg.Done()
			localVec := make([]float32, n)
			copy(localVec, baseCopy)
			ptr := (*C.float)(unsafe.Pointer(&localVec[0]))

			for i := 0; i < numIters; i++ {
				C.vec_cosine_similarity(ptr, queryLen, ptr, queryLen)
				C.rust_hnsw_rerank(ptr, queryLen, ptr, queryLen, onProgress)
			}
		}()
	}

	wg.Wait()
	return 0
}

//export GoVerifyVectorSplitBrain
func GoVerifyVectorSplitBrain() C.int {
	cppCount := C.vec_get_queries_served()
	rustCount := C.rust_observed_queries()
	if cppCount > 0 && cppCount == rustCount {
		return 1
	}
	return 0
}

func main() {}
