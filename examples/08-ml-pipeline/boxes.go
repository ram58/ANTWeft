package boxes

import "sort"

// NMS keeps the highest-scoring boxes, dropping any that overlaps a kept one by more than
// `iou` (intersection over union). Boxes are (x1, y1, x2, y2). Returns the kept indices, best
// first.
// antweft: array boxes[n][4], scores[n]
func NMS(boxes []float32, scores []float32, n int, iou float32) []int64 {
	order := make([]int, n)
	for i := range order {
		order[i] = i
	}
	sort.SliceStable(order, func(a, b int) bool { return scores[order[a]] > scores[order[b]] })
	area := func(i int) float32 {
		return (boxes[4*i+2] - boxes[4*i]) * (boxes[4*i+3] - boxes[4*i+1])
	}
	removed := make([]bool, n)
	var keep []int64
	for _, i := range order {
		if removed[i] {
			continue
		}
		keep = append(keep, int64(i))
		for _, j := range order {
			if removed[j] || j == i {
				continue
			}
			x1 := max(boxes[4*i], boxes[4*j])
			y1 := max(boxes[4*i+1], boxes[4*j+1])
			x2 := min(boxes[4*i+2], boxes[4*j+2])
			y2 := min(boxes[4*i+3], boxes[4*j+3])
			inter := max(0, x2-x1) * max(0, y2-y1)
			if inter/(area(i)+area(j)-inter) > iou {
				removed[j] = true
			}
		}
	}
	return keep
}
