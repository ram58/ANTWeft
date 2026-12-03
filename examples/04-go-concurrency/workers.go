package workers

import "sync"

// SumSquares adds up i*i for i below n, split across goroutines.
func SumSquares(n int64, goroutines int64) int64 {
	var mu sync.Mutex
	var wg sync.WaitGroup
	var total int64
	chunk := n / goroutines
	for g := int64(0); g < goroutines; g++ {
		start, end := g*chunk, (g+1)*chunk
		if g == goroutines-1 {
			end = n
		}
		wg.Add(1)
		go func() {
			defer wg.Done()
			var s int64
			for i := start; i < end; i++ {
				s += i * i
			}
			mu.Lock()
			total += s
			mu.Unlock()
		}()
	}
	wg.Wait()
	return total
}
