#pragma once
#include <cstddef>
#include <cstdint>

extern "C" {
/// Resizes an RGB image (bilinear, half-pixel centres) and normalises it with ImageNet's mean
/// and standard deviation, channel-first: the input most vision models expect.
// antweft: array img[h][w][3], return[3][oh][ow]
/* antweft: owned */
float *preprocess(const uint8_t *img, size_t h, size_t w, size_t oh, size_t ow);
}
