#ifndef VECTOR_CORE_HPP
#define VECTOR_CORE_HPP

#include <cstdint>
#include <cstddef>

#ifdef __cplusplus
#include <vector>

namespace antweft_ai {

class VectorIndex {
public:
    explicit VectorIndex(int32_t dim);
    int32_t add_vector(const float* data, size_t len);
    size_t size() const;
    int32_t dimension() const;

private:
    int32_t dim_;
    std::vector<std::vector<float>> vectors_;
};

} // namespace antweft_ai

extern "C" {
#endif

typedef void (*ProgressCb)(int32_t step, int32_t total, const char* stage_name);

uint64_t vec_get_queries_served(void);
void     vec_reset_metrics(void);

float    vec_cosine_similarity(const float* a, size_t a_len, const float* b, size_t b_len);

/* Caller-allocated output buffers: out_ids and out_scores of capacity out_cap */
int32_t  vec_topk_search(
    const float* query,
    size_t query_len,
    const float* corpus,
    size_t corpus_flat_len,
    int32_t dim,
    int32_t k,
    int32_t* out_ids,
    float* out_scores,
    size_t out_cap,
    ProgressCb on_progress
);

#ifdef __cplusplus
}
#endif

#endif // VECTOR_CORE_HPP
