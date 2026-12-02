// Go through every boundary form, for the leak test.
package gostuff

import (
	"errors"
	"strings"
)

type Item struct {
	Name  string
	Sizes []float64
	Note  *string
}

func Rebuild(items []Item) []Item {
	out := make([]Item, len(items))
	for i, it := range items {
		n := "again"
		out[i] = Item{strings.ToUpper(it.Name), append([]float64(nil), it.Sizes...), &n}
	}
	return out
}

func Words(s string) []string { return strings.Fields(s) }

func Fail(s string) (string, error) { return "", errors.New("no: " + s) }

func Boom(i int) int { return []int{1}[i] }

func Index(words []string) map[string]int {
	m := map[string]int{}
	for i, w := range words {
		m[w] = i
	}
	return m
}

// callbacks taking and returning text and lists.
func Relabel(ws []string, f func(string) []string) [][]string {
	out := make([][]string, len(ws))
	for i, w := range ws {
		out[i] = f(w)
	}
	return out
}
