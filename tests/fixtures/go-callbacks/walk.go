// Callbacks: Go calling Python functions.
package walk

import (
	"strings"
	"sync"
)

type Mood int

const (
	Calm Mood = iota
	Loud
)

type Pt struct {
	X, Y float64
}

type Visitor func(word string)

func Apply(xs []int64, f func(int64) int64) []int64 {
	out := make([]int64, len(xs))
	for i, x := range xs {
		out[i] = f(x)
	}
	return out
}

func Words(text string, visit Visitor) int {
	n := 0
	for _, w := range strings.Fields(text) {
		visit(w)
		n++
	}
	return n
}

func Fold(xs []float64, start float64, f func(acc, x float64) float64) float64 {
	for _, x := range xs {
		start = f(start, x)
	}
	return start
}

func Flip(m Mood, f func(Mood) Mood) Mood { return f(m) }

func Moved(p Pt, f func(Pt) Pt) Pt { return f(p) }

func Lists(f func([]int32) []int32) []int32 { return f([]int32{1, 2, 3}) }

func Maybe(f func(*int64) *string) []string {
	four := int64(4)
	out := []string{}
	for _, v := range []*int64{&four, nil} {
		if s := f(v); s != nil {
			out = append(out, *s)
		} else {
			out = append(out, "<nil>")
		}
	}
	return out
}

func Counts(f func(map[string]int64) map[string]int64) map[string]int64 {
	return f(map[string]int64{"a": 1})
}

// Calls f from 4 goroutines and waits for them.
func ParSum(n int64, f func(int64) int64) int64 {
	var wg sync.WaitGroup
	var mu sync.Mutex
	total := int64(0)
	for k := int64(0); k < 4; k++ {
		wg.Add(1)
		go func(from, to int64) {
			defer wg.Done()
			s := int64(0)
			for i := from; i < to; i++ {
				s += f(i)
			}
			mu.Lock()
			total += s
			mu.Unlock()
		}(n*k/4, n*(k+1)/4)
	}
	wg.Wait()
	return total
}

type Bag struct {
	items []int64
}

func NewBag(items []int64) *Bag { return &Bag{items: items} }

func (b *Bag) Each(f func(int64)) {
	for _, i := range b.items {
		f(i)
	}
}

// Not carried: a callback returning (value, error).
func Fallible(f func(int64) (int64, error)) {}
