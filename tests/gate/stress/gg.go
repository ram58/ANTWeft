// the Go side of the four-language stress test.
package gg

import (
	"sync"
	"errors"
	"strings"
	"sync/atomic"
)

type Acct struct {
	Owner string
	cents int64
}

var made atomic.Int64

func NewAcct(owner string) *Acct {
	made.Add(1)
	return &Acct{Owner: owner}
}

func (a *Acct) Pay(c int64) int64 {
	a.cents += c
	return a.cents
}

func (a Acct) Cents() int64 { return a.cents }

func Join(parts []string, sep string) string { return strings.Join(parts, sep) }

func Square(xs []int64) []int64 {
	out := make([]int64, len(xs))
	for i, x := range xs {
		out[i] = x * x
	}
	return out
}

func Invert(m map[string]int) map[int]string {
	out := map[int]string{}
	for k, v := range m {
		out[v] = k
	}
	return out
}

func Div(a, b int64) (int64, error) {
	if b == 0 {
		return 0, errors.New("division by zero")
	}
	return a / b, nil
}

func Crash(i int) int {
	xs := []int{1, 2, 3}
	return xs[i]
}

// Python called back from 4 goroutines (waited for), and from this one.
func ParSum(n int64, f func(int64) int64) int64 {
	var wg sync.WaitGroup
	sums := make([]int64, 4)
	for k := int64(0); k < 4; k++ {
		wg.Add(1)
		go func(k int64) {
			defer wg.Done()
			for i := n * k / 4; i < n*(k+1)/4; i++ {
				sums[k] += f(i)
			}
		}(k)
	}
	wg.Wait()
	return sums[0] + sums[1] + sums[2] + sums[3]
}

func EachSum(xs []int64, f func(int64) int64) int64 {
	s := int64(0)
	for _, x := range xs {
		s += f(x)
	}
	return s
}
