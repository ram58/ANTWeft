#include "vector_core.hpp"
#include <atomic>
#include <cmath>
#include <algorithm>
#include <utility>

namespace {
std::atomic<uint64_t> g_queries_served{0};
}

namespace antweft_ai {

VectorIndex::VectorIndex(int32_t dim) : dim_(dim > 0 ? dim : 1) {}

int32_t VectorIndex::add_vector(const float* data, size_t len) {
    if (!data || static_cast<int32_t>(len) != dim_) {
        return -1;
    }
    vectors_.emplace_back(data, data + len);
    return static_cast<int32_t>(vectors_.size() - 1);
}

size_t VectorIndex::size() const {
    return vectors_.size();
}

int32_t VectorIndex::dimension() const {
    return dim_;
}

} // namespace antweft_ai

extern "C" {

uint64_t vec_get_queries_served(void) {
    return g_queries_served.load(std::memory_order_seq_cst);
}

void vec_reset_metrics(void) {
    g_queries_served.store(0, std::memory_order_seq_cst);
}

float vec_cosine_similarity(const float* a, size_t a_len, const float* b, size_t b_len) {
    if (!a || !b || a_len == 0 || a_len != b_len) {
        return -2.0f;
    }
    double dot = 0.0;
    double norm_a = 0.0;
    double norm_b = 0.0;
    for (size_t i = 0; i < a_len; ++i) {
        dot += static_cast<double>(a[i]) * static_cast<double>(b[i]);
        norm_a += static_cast<double>(a[i]) * static_cast<double>(a[i]);
        norm_b += static_cast<double>(b[i]) * static_cast<double>(b[i]);
    }
    g_queries_served.fetch_add(1, std::memory_order_seq_cst);
    if (norm_a <= 0.0 || norm_b <= 0.0) {
        return 0.0f;
    }
    return static_cast<float>(dot / (std::sqrt(norm_a) * std::sqrt(norm_b)));
}

int32_t vec_topk_search(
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
) {
    if (!query || !corpus || !out_ids || !out_scores || dim <= 0 || k <= 0) {
        return -1;
    }
    if (static_cast<int32_t>(query_len) != dim || corpus_flat_len % static_cast<size_t>(dim) != 0) {
        return -2;
    }
    int32_t num_docs = static_cast<int32_t>(corpus_flat_len / static_cast<size_t>(dim));
    if (k > num_docs) {
        k = num_docs;
    }
    if (static_cast<size_t>(k) > out_cap) {
        return -3;
    }

    std::vector<std::pair<float, int32_t>> scored;
    scored.reserve(static_cast<size_t>(num_docs));

    for (int32_t doc = 0; doc < num_docs; ++doc) {
        const float* doc_vec = corpus + (static_cast<size_t>(doc) * static_cast<size_t>(dim));
        float sim = vec_cosine_similarity(query, query_len, doc_vec, static_cast<size_t>(dim));
        scored.emplace_back(sim, doc);
        if (on_progress && (doc == 0 || doc + 1 == num_docs)) {
            on_progress(doc + 1, num_docs, "cpp-simd-scan");
        }
    }

    std::partial_sort(
        scored.begin(),
        scored.begin() + k,
        scored.end(),
        [](const auto& lhs, const auto& rhs) { return lhs.first > rhs.first; }
    );

    for (int32_t i = 0; i < k; ++i) {
        out_ids[i] = scored[static_cast<size_t>(i)].second;
        out_scores[i] = scored[static_cast<size_t>(i)].first;
    }

    return k;
}

} // extern "C"
