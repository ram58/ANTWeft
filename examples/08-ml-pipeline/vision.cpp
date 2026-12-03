#include "vision.hpp"

#include <algorithm>
#include <cstdlib>

static const float MEAN[3] = {0.485f, 0.456f, 0.406f};
static const float STD[3] = {0.229f, 0.224f, 0.225f};

extern "C" float *preprocess(const uint8_t *img, size_t h, size_t w, size_t oh, size_t ow) {
    float *out = static_cast<float *>(std::malloc(sizeof(float) * 3 * oh * ow + 1));
    if (!out) return nullptr;
    const float sy = float(h) / float(oh), sx = float(w) / float(ow);
    for (size_t y = 0; y < oh; y++) {
        float fy = std::clamp((float(y) + 0.5f) * sy - 0.5f, 0.0f, float(h - 1));
        size_t y0 = size_t(fy), y1 = std::min(y0 + 1, h - 1);
        float dy = fy - float(y0);
        for (size_t x = 0; x < ow; x++) {
            float fx = std::clamp((float(x) + 0.5f) * sx - 0.5f, 0.0f, float(w - 1));
            size_t x0 = size_t(fx), x1 = std::min(x0 + 1, w - 1);
            float dx = fx - float(x0);
            for (size_t c = 0; c < 3; c++) {
                auto at = [&](size_t yy, size_t xx) { return float(img[(yy * w + xx) * 3 + c]); };
                float top = at(y0, x0) * (1 - dx) + at(y0, x1) * dx;
                float bottom = at(y1, x0) * (1 - dx) + at(y1, x1) * dx;
                float v = (top * (1 - dy) + bottom * dy) / 255.0f;
                out[(c * oh + y) * ow + x] = (v - MEAN[c]) / STD[c];
            }
        }
    }
    return out;
}
