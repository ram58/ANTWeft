// Go functions with the basic types. Plain Go: no cgo, no annotations.
package basics

import (
	"errors"
	"fmt"
	"strings"
	"unicode/utf8"
)

func Add(a, b int64) int64        { return a + b }
func AddInt(a, b int) int          { return a + b }
func Small(x int8, y uint8) int16  { return int16(x) + int16(y) }
func Wide(x uint64) uint64         { return x }
func Half(x float32) float32       { return x / 2 }
func Mean(a, b float64) float64    { return (a + b) / 2 }
func Not(b bool) bool              { return !b }
func Runes(s string) int           { return utf8.RuneCountInString(s) }
func Shout(s string) string        { return strings.ToUpper(s) + "!" }
func Empty() string                { return "" }
func Sum(data []byte) uint32 {
	var s uint32
	for _, b := range data {
		s += uint32(b)
	}
	return s
}
func Reverse(data []byte) []byte {
	out := make([]byte, len(data))
	for i, b := range data {
		out[len(data)-1-i] = b
	}
	return out
}

var kept []string

// Go may keep what it's given: Antweft copies strings into Go memory.
func Keep(s string) int  { kept = append(kept, s); return len(kept) }
func Kept(i int) string { return kept[i] }

func Parse(s string) (int, error) {
	var n int
	if _, err := fmt.Sscanf(s, "%d", &n); err != nil {
		return 0, fmt.Errorf("not a number: %q", s)
	}
	return n, nil
}

func Check(ok bool) error {
	if !ok {
		return errors.New("check failed")
	}
	return nil
}

func Boom(i int) int {
	xs := []int{1, 2, 3}
	return xs[i]
}

func Tick() {}

// antweft: skip
func Hidden() int { return 1 }

func Pair() (int, int) { return 1, 2 }
