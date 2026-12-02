// Go maps (and map[T]struct{} as sets).
package words

import (
	"sort"
	"strings"
)

type Stats struct {
	Name   string
	Counts map[string]int
}

func Count(text string) map[string]int {
	m := map[string]int{}
	for _, w := range strings.Fields(text) {
		m[w]++
	}
	return m
}

func Total(m map[string]int) int {
	t := 0
	for _, v := range m {
		t += v
	}
	return t
}

func Keys(m map[string][]int) []string {
	ks := make([]string, 0, len(m))
	for k := range m {
		ks = append(ks, k)
	}
	sort.Strings(ks)
	return ks
}

func Unique(xs []int64) map[int64]struct{} {
	s := map[int64]struct{}{}
	for _, x := range xs {
		s[x] = struct{}{}
	}
	return s
}

func Has(s map[string]struct{}, w string) bool {
	_, ok := s[w]
	return ok
}

func Describe(s Stats) Stats {
	out := Stats{Name: strings.ToUpper(s.Name), Counts: map[string]int{}}
	for k, v := range s.Counts {
		out.Counts[k] = v * 10
	}
	return out
}

func Empty() map[string]bool { return map[string]bool{} }
