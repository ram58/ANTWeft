// Go slices, structs, pointers and enums.
package shapes

import (
	"errors"
	"strings"
)

type Kind int

const (
	Open Kind = iota
	Closed
	Dashed = Kind(7)
	Back   Kind = -1
)

type Point struct {
	X, Y float64
}

type Tag struct {
	Name   string
	Weight *uint8
}

type Shape struct {
	Label  string
	Kind   Kind
	Points []Point
	Tags   []Tag
	Origin *Point
	Data   []byte
	ID     int16
	Shown  bool
}

func Total(xs []float64) float64 {
	s := 0.0
	for _, x := range xs {
		s += x
	}
	return s
}

func Evens(n int) []int {
	out := []int{}
	for i := 0; i < n; i += 2 {
		out = append(out, i)
	}
	return out
}

func Upper(words []string) []string {
	out := make([]string, len(words))
	for i, w := range words {
		out[i] = strings.ToUpper(w)
	}
	return out
}

func Transpose(rows [][]int64) [][]int64 {
	if len(rows) == 0 {
		return [][]int64{}
	}
	out := make([][]int64, len(rows[0]))
	for j := range out {
		out[j] = make([]int64, len(rows))
		for i := range rows {
			out[j][i] = rows[i][j]
		}
	}
	return out
}

func Chunks(data []byte, size int) [][]byte {
	var out [][]byte
	for len(data) > size {
		out = append(out, data[:size])
		data = data[size:]
	}
	return append(out, data)
}

func Half(x int) *int {
	if x%2 != 0 {
		return nil
	}
	h := x / 2
	return &h
}

func OrZero(x *int64) int64 {
	if x == nil {
		return 0
	}
	return *x
}

func Greet(name *string) string {
	if name == nil {
		return "hello stranger"
	}
	return "hello " + *name
}

func Next(k Kind) Kind {
	switch k {
	case Open:
		return Closed
	case Closed:
		return Dashed
	}
	return Open
}

func Mid(a, b Point) Point { return Point{(a.X + b.X) / 2, (a.Y + b.Y) / 2} }

func Grid(n int) []Point {
	out := make([]Point, n)
	for i := range out {
		out[i] = Point{float64(i), float64(-i)}
	}
	return out
}

func First(ps []Point) *Point {
	if len(ps) == 0 {
		return nil
	}
	return &ps[0]
}

func Square(label string, side float64) Shape {
	w := uint8(9)
	return Shape{
		Label:  label,
		Kind:   Closed,
		Points: []Point{{0, 0}, {side, 0}, {side, side}, {0, side}},
		Tags:   []Tag{{"square", &w}, {"flat", nil}},
		Data:   []byte{1, 2, 3},
		ID:     -7,
		Shown:  true,
	}
}

func Describe(s Shape) string {
	var b strings.Builder
	b.WriteString(s.Label)
	for _, t := range s.Tags {
		b.WriteString(" " + t.Name)
		if t.Weight != nil {
			b.WriteString(":" + string(rune('0'+*t.Weight%10)))
		}
	}
	if s.Origin != nil {
		b.WriteString(" origin")
	}
	return b.String()
}

func Kinds(ks []Kind) []Kind {
	out := make([]Kind, len(ks))
	for i, k := range ks {
		out[i] = Next(k)
	}
	return out
}

func Parse(text string) (Point, error) {
	var p Point
	if text == "" {
		return p, errors.New("empty")
	}
	p.X = float64(len(text))
	return p, nil
}
